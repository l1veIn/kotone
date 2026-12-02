//! Windows 注入生产实现：raw `windows` crate 直调 Win32（SendInput / 焦点恢复）。
//! 端口（Injector / FocusBackend / SendOps / send_sequence、按键发法 `output::game_chat::KeysMethod`）在 kotone-core；
//! 这里只给原语（按键、打字、鼠标、剪贴板、挡键窗口、控制台通道的文件）。
//! 非 Windows 编译为保持可编译的兜底实现（运行时明确报错，MVP Windows-first）。

#[cfg(windows)]
mod windows_imp {
    //! Windows 注入实现：raw `windows` crate 直调 Win32，时序 1:1 对齐 LeagueAkari
    //! `native/win32-x64/src/input/input.cc`（docs/tech-research.md §5.0）。
    //!
    //! 与 input.cc 的对应关系：
    //! - `sendString`（KEYEVENTF_UNICODE 逐 UTF-16 code unit down+up）→ `send_unicode`
    //! - `sendKey`（VK + MapVirtualKeyW scan code，down → 20ms → up）→ `key_down_up`
    //! - `IsProcessForeground`（GetForegroundWindow + GetWindowThreadProcessId）→ `is_process_foreground`
    //! - `getPidsByName`（Toolhelp 快照拿进程名）→ `process_name_from_pid`
    //!
    //! 合规红线：只做 SendInput + 剪贴板；不读写游戏内存、不 hook 渲染、不做驱动注入。

    use std::time::Duration;

    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_BACK, VK_CONTROL,
        VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F13, VK_F2, VK_F3,
        VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HOME, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT,
        VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
        MOUSEINPUT, MOUSE_EVENT_FLAGS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_CAPITAL, VK_INSERT, VK_LWIN, VK_NEXT, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5,
        VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS, VK_PRIOR,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, IsWindow,
        SetCursorPos, SetForegroundWindow, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    use kotone_core::computer::input::{Button, Inject, Input};
    use kotone_core::inject::{
        ClipboardTransaction, FocusBackend, ForegroundInfo, InjectError, TargetWindow,
    };
    use kotone_core::output::game_chat::ChatTarget;
    use kotone_core::output::game_chat::{ConsoleLine, KeyPorts};

    /// 游戏可能在低帧率下迟于输入流处理按键；50ms 保持让最终 Enter 更可靠。
    const KEY_HOLD_MS: u64 = 50;

    /// Kotone 发出的每个模拟输入都在 `dwExtraInfo` 里带这个标记（ASCII "KTNI"），低级钩子据此
    /// 分清“琴音按的”和“玩家按的”：玩家一动，正在进行的 `game.act` 就停下（ADR 019 决定 7，
    /// 照 dsh-computer-use-win 的做法）。
    pub const KOTONE_INPUT_TAG: usize = 0x4B54_4E49;
    /// 单次 SendInput 批量的 UTF-16 code unit 上限（每单元 2 个事件）
    const UNICODE_CHUNK_UNITS: usize = 64;

    /// 发到游戏聊天的按键发法（`kotone_core::output::game_chat::KeysMethod`，ADR 061 第 4 期）要的、不是按键的那几样：
    /// 剪贴板、挡键窗口（ADR 032 决定 1）、等待、Source 2 控制台通道（写文件；触发键交回发法经地基的按键原语按）。
    /// 以前这里是 `WindowsInjector`（自己组时序、自己发键）；按键现在只经地基的原语。
    pub struct WindowsKeyPorts {
        /// 控制台通道这一行走不走、走哪个 cfg 目录（生产是 [`crate::console_chat::route`]；录制测试换成临时目录）。
        route: ConsoleRouting,
    }

    type ConsoleRouting = std::sync::Arc<
        dyn Fn(&ChatTarget) -> Result<crate::console_chat::Route, &'static str> + Send + Sync,
    >;

    impl WindowsKeyPorts {
        pub fn new() -> Self {
            Self::with_route(crate::console_chat::route)
        }

        /// 控制台通道的选路换成给定的（录制测试：临时 cfg 目录，不碰游戏目录）；写文件、按触发键照旧是真的。
        pub fn with_route(
            route: impl Fn(&ChatTarget) -> Result<crate::console_chat::Route, &'static str>
                + Send
                + Sync
                + 'static,
        ) -> Self {
            Self {
                route: std::sync::Arc::new(route),
            }
        }
    }

    impl Default for WindowsKeyPorts {
        fn default() -> Self {
            Self::new()
        }
    }

    impl KeyPorts for WindowsKeyPorts {
        fn clipboard(&self, text: &str) -> Result<Box<dyn ClipboardTransaction + '_>, InjectError> {
            Ok(Box::new(WindowsClipboardTransaction::begin(text)?))
        }

        fn send_window(&self) -> Box<dyn std::any::Any> {
            Box::new(crate::input_gate::SendWindow::open())
        }

        fn console_route(
            &self,
            profile: &ChatTarget,
        ) -> Result<Box<dyn ConsoleLine + '_>, &'static str> {
            (self.route)(profile).map(|route| Box::new(WinConsole(route)) as Box<dyn ConsoleLine>)
        }

        fn sleep_ms(&self, ms: u64) {
            std::thread::sleep(Duration::from_millis(ms));
        }
    }

    struct WinConsole(crate::console_chat::Route);

    impl ConsoleLine for WinConsole {
        fn send(
            &self,
            text: &str,
            press: &dyn Fn(&str) -> Result<(), InjectError>,
        ) -> Result<(), InjectError> {
            crate::console_chat::send_with(&self.0, text, press)
        }
    }

    /// 本平台的按键鼠标原语接成地基的 [`Inject`]：只给命令行 `kotone send`（另一个进程，用不到桌面端的地基）。桌面端
    /// 一律经 `foundation/computer` 的 `WindowsInject`（ADR 060：桌面那一半只有它一处调这里）。
    pub struct PlatformInject;

    impl Inject for PlatformInject {
        fn send(&self, input: &Input) -> Result<(), InjectError> {
            match input {
                Input::KeyPress { keys } => key_down_up(keys),
                Input::KeyDown { keys } => key_down(keys),
                Input::KeyUp { keys } => key_up(keys),
                Input::Type { text } => send_unicode(text),
                Input::MoveTo { x, y } => mouse_move_to(*x, *y),
                Input::MoveBy { dx, dy } => mouse_move_by(*dx, *dy),
                Input::Button { button, down } => mouse_button(platform_button(*button), *down),
                Input::Click { button, count } => mouse_click(platform_button(*button), *count),
                Input::Wheel {
                    clicks,
                    horizontal: false,
                } => mouse_wheel(*clicks),
                Input::Wheel {
                    clicks,
                    horizontal: true,
                } => mouse_hwheel(*clicks),
            }
        }

        fn key_known(&self, keys: &str) -> bool {
            key_spec_valid(keys)
        }
    }

    fn platform_button(button: Button) -> MouseButton {
        match button {
            Button::Left => MouseButton::Left,
            Button::Right => MouseButton::Right,
            Button::Middle => MouseButton::Middle,
        }
    }

    /// 持锁读取全部可复制格式；不支持的句柄格式在修改前失败。
    /// 检查序号和恢复也持同一个系统剪贴板锁，避免 check-then-write 竞态。
    struct WindowsClipboardTransaction {
        formats: Vec<(u32, Vec<u8>)>,
        written_sequence: u32,
        restored: bool,
    }

    fn clipboard_error(error: impl std::fmt::Display) -> InjectError {
        InjectError::new(format!("剪贴板操作失败: {error}"))
    }

    fn restorable_format(format: u32) -> bool {
        // CF_TEXT/OEMTEXT/UNICODETEXT/LOCALE, DIB/DIBV5, HDROP, registered HGLOBAL formats.
        matches!(format, 1 | 7 | 8 | 13 | 15 | 16 | 17 | 0xc000..=0xffff)
    }

    impl WindowsClipboardTransaction {
        fn begin(text: &str) -> Result<Self, InjectError> {
            use clipboard_win::{raw, Clipboard};
            let _clipboard = Clipboard::new_attempts(10).map_err(clipboard_error)?;
            let available: Vec<_> = raw::EnumFormats::new().collect();
            let has_dib = available.iter().any(|format| matches!(format, 8 | 17));
            let mut formats = Vec::new();
            let mut total = 0usize;
            for format in available {
                // CF_BITMAP 可由保留的 DIB 重新合成；不能把 HBITMAP 当 HGLOBAL 复制。
                if format == 2 && has_dib {
                    continue;
                }
                if !restorable_format(format) {
                    return Err(InjectError::new("当前剪贴板含无法安全备份的内容。请先保存剪贴板内容，或关闭游戏适配的「剪贴板粘贴」后重试"));
                }
                let size = raw::size(format)
                    .map(|n| n.get())
                    .ok_or_else(|| clipboard_error("无法读取原内容大小"))?;
                total = total.saturating_add(size);
                if total > 64 * 1024 * 1024 {
                    return Err(clipboard_error(
                        "原内容超过 64 MiB，请先保存内容或关闭剪贴板粘贴",
                    ));
                }
                let mut bytes = Vec::new();
                raw::get_vec(format, &mut bytes).map_err(clipboard_error)?;
                formats.push((format, bytes));
            }
            if let Err(error) = raw::set_string(text) {
                let _ = Self::restore_formats(&formats);
                return Err(clipboard_error(error));
            }
            let Some(sequence) = raw::seq_num() else {
                let _ = Self::restore_formats(&formats);
                return Err(clipboard_error("无法记录剪贴板版本"));
            };
            Ok(Self {
                formats,
                written_sequence: sequence.get(),
                restored: false,
            })
        }

        fn restore_formats(formats: &[(u32, Vec<u8>)]) -> Result<(), InjectError> {
            clipboard_win::raw::empty().map_err(clipboard_error)?;
            for (format, bytes) in formats {
                clipboard_win::raw::set_without_clear(*format, bytes).map_err(clipboard_error)?;
            }
            Ok(())
        }
    }

    impl ClipboardTransaction for WindowsClipboardTransaction {
        fn restore(&mut self) -> Result<(), InjectError> {
            if self.restored {
                return Ok(());
            }
            let _clipboard = clipboard_win::Clipboard::new_attempts(10).map_err(clipboard_error)?;
            self.restored = true;
            if clipboard_win::raw::seq_num().map(|n| n.get()) != Some(self.written_sequence) {
                return Ok(()); // 用户或其它程序已经复制新内容，保留它。
            }
            Self::restore_formats(&self.formats)
        }
    }

    impl Drop for WindowsClipboardTransaction {
        fn drop(&mut self) {
            let _ = self.restore();
        }
    }

    // ---------- 原语 1：Unicode 逐字输入 ----------

    /// `str::encode_utf16()` 逐 code unit 发 KEYEVENTF_UNICODE down+up；
    /// 代理对（emoji 等）按 u16 单元遍历天然正确（对齐 input.cc 的 u16string 处理）。
    pub fn send_unicode(text: &str) -> Result<(), InjectError> {
        if text.is_empty() {
            return Ok(());
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        let result = (|| {
            for chunk in units.chunks(UNICODE_CHUNK_UNITS) {
                let mut inputs: Vec<INPUT> = Vec::with_capacity(chunk.len() * 2);
                for &unit in chunk {
                    inputs.push(unicode_input(unit, false));
                    inputs.push(unicode_input(unit, true));
                }
                send_inputs(&inputs)?;
            }
            Ok(())
        })();
        record_inject("inject_unicode", format!("units={}", units.len()), &result);
        result
    }

    fn unicode_input(unit: u16, up: bool) -> INPUT {
        let mut flags = KEYEVENTF_UNICODE;
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        keyboard_input(VIRTUAL_KEY(0), unit, flags)
    }

    // ---------- 原语 2：单键 / 组合键 down+up ----------

    /// 解析键名（如 "Enter"、"Ctrl+V"）并发送 down+up；
    /// scan code 经 MapVirtualKeyW(MAPVK_VK_TO_VSC)，比只填 wVk 更接近真实键盘。
    /// down 成功后一定补 up（包括中途出错），不留悬键。
    pub fn key_down_up(spec: &str) -> Result<(), InjectError> {
        let (mods, main) = parse_key_spec(spec)?;
        let mut first_err: Option<InjectError> = None;

        for &vk in &mods {
            if let Err(e) = vk_event(vk, true) {
                first_err.get_or_insert(e);
            }
        }
        let main_down = vk_event(main, true);
        if let Err(e) = main_down {
            // 主键没按下：只需把已按下的修饰键补 up
            for &vk in mods.iter().rev() {
                let _ = vk_event(vk, false);
            }
            let result = Err(e);
            record_inject("inject_keys", format!("spec={spec}"), &result);
            return result;
        }
        std::thread::sleep(Duration::from_millis(KEY_HOLD_MS));
        if let Err(e) = vk_event(main, false) {
            first_err.get_or_insert(e);
        }
        for &vk in mods.iter().rev() {
            if let Err(e) = vk_event(vk, false) {
                first_err.get_or_insert(e);
            }
        }
        let result = match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        };
        record_inject("inject_keys", format!("spec={spec}"), &result);
        result
    }

    /// 鼠标键。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MouseButton {
        Left,
        Right,
        Middle,
    }

    fn mouse_input(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data as _,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: KOTONE_INPUT_TAG,
                },
            },
        }
    }

    /// 相对移动鼠标 (dx, dy)（不带 ABSOLUTE）：游戏用原始输入读鼠标时，转视角只认相对移动
    /// （照 Cradle `gui_utils.py` 的 `MOVE_BY`）。普通桌面上会受“提高指针精确度”影响，
    /// 实际移动的像素数不保证等于 dx / dy。
    pub fn mouse_move_by(dx: i32, dy: i32) -> Result<(), InjectError> {
        send_inputs(&[mouse_input(dx, dy, 0, MOUSEEVENTF_MOVE)])
    }

    /// 把鼠标移到屏幕物理像素 (x, y)（自动化的 `mouse_move` / `click`）。用 SendInput 的绝对
    /// 坐标（虚拟桌面 0..65535），游戏读原始输入也能收到这次移动；移动后核对位置，偏差超过
    /// 2 像素（DPI 换算不一致等）时用 SetCursorPos 校正。
    pub fn mouse_move_to(x: i32, y: i32) -> Result<(), InjectError> {
        let (vx, vy, vw, vh) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2),
                GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2),
            )
        };
        let nx = ((i64::from(x - vx) * 65_535) / i64::from(vw - 1)) as i32;
        let ny = ((i64::from(y - vy) * 65_535) / i64::from(vh - 1)) as i32;
        send_inputs(&[mouse_input(
            nx,
            ny,
            0,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        )])?;
        let mut at = windows::Win32::Foundation::POINT::default();
        if unsafe { GetCursorPos(&mut at) }.is_ok()
            && ((at.x - x).abs() > 2 || (at.y - y).abs() > 2)
        {
            let _ = unsafe { SetCursorPos(x, y) };
        }
        Ok(())
    }

    /// 在当前位置按下或松开鼠标键。
    pub fn mouse_button(button: MouseButton, down: bool) -> Result<(), InjectError> {
        let flags = match (button, down) {
            (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
            (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
            (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        send_inputs(&[mouse_input(0, 0, 0, flags)])
    }

    /// 在当前位置点击 `count` 次：每次按下 → 停一下 → 松开（与按键的按住时长一致）。
    pub fn mouse_click(button: MouseButton, count: u8) -> Result<(), InjectError> {
        for i in 0..count.max(1) {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(KEY_HOLD_MS));
            }
            mouse_button(button, true)?;
            std::thread::sleep(Duration::from_millis(KEY_HOLD_MS));
            mouse_button(button, false)?;
        }
        Ok(())
    }

    /// 滚轮：正数向上（远离用户），每格 120。
    pub fn mouse_wheel(clicks: i32) -> Result<(), InjectError> {
        send_inputs(&[mouse_input(0, 0, clicks * 120, MOUSEEVENTF_WHEEL)])
    }

    /// 横向滚轮：正数向右，每格 120。
    pub fn mouse_hwheel(clicks: i32) -> Result<(), InjectError> {
        send_inputs(&[mouse_input(0, 0, clicks * 120, MOUSEEVENTF_HWHEEL)])
    }

    /// 只按下（脚本的 `key_down`）：先按修饰键再按主键。调用方负责之后调用 [`key_up`]。
    pub fn key_down(spec: &str) -> Result<(), InjectError> {
        let (mods, main) = parse_key_spec(spec)?;
        for &vk in &mods {
            vk_event(vk, true)?;
        }
        if let Err(e) = vk_event(main, true) {
            for &vk in mods.iter().rev() {
                let _ = vk_event(vk, false);
            }
            return Err(e);
        }
        Ok(())
    }

    /// 只松开（脚本的 `key_up`）：先松主键再松修饰键；全部尝试，返回第一个错误。
    pub fn key_up(spec: &str) -> Result<(), InjectError> {
        let (mods, main) = parse_key_spec(spec)?;
        let mut first_err = vk_event(main, false).err();
        for &vk in mods.iter().rev() {
            if let Err(e) = vk_event(vk, false) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    fn record_inject(activity: &str, detail: String, result: &Result<(), InjectError>) {
        let (outcome, error_code) = match result {
            Ok(()) => (Some("ok".into()), None),
            Err(e) if e.input_blocked => (Some("blocked".into()), Some("INJECTION_BLOCKED".into())),
            Err(e) if e.needs_elevation => {
                (Some("error".into()), Some("ELEVATION_REQUIRED".into()))
            }
            Err(_) => (Some("error".into()), Some("INJECTION_FAILED".into())),
        };
        kotone_core::process_log::record_activity(
            activity,
            kotone_core::process_log::EventData {
                detail: Some(detail),
                outcome,
                error_code,
                ..Default::default()
            },
        );
    }

    fn vk_event(vk: VIRTUAL_KEY, down: bool) -> Result<(), InjectError> {
        let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) } as u16;
        let flags = if down {
            KEYBD_EVENT_FLAGS(0)
        } else {
            KEYEVENTF_KEYUP
        };
        send_inputs(&[keyboard_input(vk, scan, flags)])
    }

    fn keyboard_input(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: KOTONE_INPUT_TAG,
                },
            },
        }
    }

    fn send_inputs(inputs: &[INPUT]) -> Result<(), InjectError> {
        // 前台程序权限比 Kotone 高时 SendInput 会“成功”但输入被丢掉：先查，查到就明确报错。
        if let Some(error) = super::elevation_refusal() {
            return Err(error);
        }
        let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        // 发送窗口据此判断“钩子有没有认出 Kotone 自己的键”（ADR 032 决定 1 第 7 条）。
        let keyboard_sent = inputs
            .iter()
            .take(sent as usize)
            .filter(|input| input.r#type == INPUT_KEYBOARD)
            .count();
        if keyboard_sent > 0 {
            crate::input_gate::GATE.note_submitted(keyboard_sent as u64);
        }
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            let err = windows::core::Error::from_win32();
            // 0/N 全部未落地 = 系统级拦截。两类成因需要不同指引：
            // 1) UIPI：目标进程完整性级别更高（如管理员运行的游戏），SendInput 被
            //    拒绝——Win32 文档明示返回值与 GetLastError 均不保证指示 UIPI，但
            //    ERROR_ACCESS_DENIED 出现时优先归因提权场景（提权可解）；
            // 2) 安全软件主动防御 / 反作弊内核层拦截——与目标窗口无关，连记事本都
            //    会失败，单独标记让前端弹窗引导排查（提权无法解决）。
            // 部分落地（N>0）仍是普通失败（时序/焦点干扰）。
            if sent == 0 {
                if is_access_denied(&err) {
                    return Err(InjectError::with_needs_elevation(format!(
                        "SendInput 被拒绝（0/{} 成功）：目标程序可能以更高权限运行\
                         （如管理员模式启动的游戏）。请以管理员身份运行 Kotone，\
                         或将目标程序改为普通权限: {err}",
                        inputs.len()
                    )));
                }
                return Err(InjectError::with_input_blocked(format!(
                    "SendInput 被系统拦截（0/{} 成功），通常是安全软件或游戏反作弊拦截了模拟输入: {err}",
                    inputs.len()
                )));
            }
            Err(InjectError::new(format!(
                "SendInput 被系统拦截（{}/{} 成功）: {err}",
                sent,
                inputs.len()
            )))
        }
    }

    fn is_access_denied(error: &windows::core::Error) -> bool {
        error.code() == windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult()
    }

    // ---------- 键名解析（纯逻辑，可单测） ----------

    /// 键名（含组合键，如 `Ctrl+S`）认不认识：`game.act` 动手前用它校验整份计划。
    pub fn key_spec_valid(spec: &str) -> bool {
        parse_key_spec(spec).is_ok()
    }

    /// 解析 "Enter" / "Ctrl+V" 形式：返回（修饰键列表, 主键）
    fn parse_key_spec(spec: &str) -> Result<(Vec<VIRTUAL_KEY>, VIRTUAL_KEY), InjectError> {
        let parts: Vec<&str> = spec
            .split('+')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let (main, mods) = parts
            .split_last()
            .ok_or_else(|| InjectError::new(format!("键名「{spec}」为空")))?;
        let main_vk = vk_from_name(main).ok_or_else(|| {
            InjectError::new(format!("无法识别的键名「{main}」（完整输入：{spec}）"))
        })?;
        let mut mod_vks = Vec::with_capacity(mods.len());
        for m in mods {
            mod_vks.push(vk_from_name(m).ok_or_else(|| {
                InjectError::new(format!("无法识别的修饰键「{m}」（完整输入：{spec}）"))
            })?);
        }
        Ok((mod_vks, main_vk))
    }

    fn vk_from_name(name: &str) -> Option<VIRTUAL_KEY> {
        let n = name.trim();
        if n.chars().count() == 1 {
            let c = n.chars().next()?.to_ascii_uppercase();
            match c {
                'A'..='Z' | '0'..='9' => return Some(VIRTUAL_KEY(c as u16)),
                _ => {}
            }
        }
        let vk = match n.to_ascii_lowercase().as_str() {
            "enter" | "return" => VK_RETURN,
            "esc" | "escape" => VK_ESCAPE,
            "tab" => VK_TAB,
            "space" => VK_SPACE,
            "backspace" => VK_BACK,
            "delete" | "del" => VK_DELETE,
            "shift" => VK_SHIFT,
            "ctrl" | "control" => VK_CONTROL,
            "alt" => VK_MENU,
            "up" => VK_UP,
            "down" => VK_DOWN,
            "left" => VK_LEFT,
            "right" => VK_RIGHT,
            "home" => VK_HOME,
            "end" => VK_END,
            "pageup" | "pgup" => VK_PRIOR,
            "pagedown" | "pgdn" => VK_NEXT,
            "insert" | "ins" => VK_INSERT,
            "capslock" => VK_CAPITAL,
            "win" | "windows" => VK_LWIN,
            "`" | "backquote" => VK_OEM_3,
            "-" | "minus" => VK_OEM_MINUS,
            "=" | "equal" | "equals" => VK_OEM_PLUS,
            "[" | "bracketleft" => VK_OEM_4,
            "]" | "bracketright" => VK_OEM_6,
            "\\" | "backslash" => VK_OEM_5,
            ";" | "semicolon" => VK_OEM_1,
            "'" | "apostrophe" | "quote" => VK_OEM_7,
            "," | "comma" => VK_OEM_COMMA,
            "." | "period" => VK_OEM_PERIOD,
            "/" | "slash" => VK_OEM_2,
            "f1" => VK_F1,
            "f2" => VK_F2,
            "f3" => VK_F3,
            "f4" => VK_F4,
            "f5" => VK_F5,
            "f6" => VK_F6,
            "f7" => VK_F7,
            "f8" => VK_F8,
            "f9" => VK_F9,
            "f10" => VK_F10,
            "f11" => VK_F11,
            "f12" => VK_F12,
            // F13–F24（ADR 032：控制台通道的触发键，普通键盘上没有，不会和玩家的键冲突）
            f if f.len() <= 3 && f.starts_with('f') => match f[1..].parse::<u16>() {
                Ok(n @ 13..=24) => VIRTUAL_KEY(VK_F13.0 + (n - 13)),
                _ => return None,
            },
            _ => return None,
        };
        Some(vk)
    }

    // ---------- 原语 3：前台进程查询（诊断/通配用，不阻塞发送） ----------

    /// 前台进程是否匹配进程名列表（大小写不敏感；空列表 = 通配恒 true）。
    /// 保留作诊断与「按前台游戏匹配 profile」类非阻塞用途；发送路径已不做
    /// 前台守卫（用户拍板：前台是什么窗口就往哪发）。
    pub fn is_process_foreground(process_names: &[String]) -> bool {
        if process_names.is_empty() {
            return true;
        }
        match foreground_process_name() {
            Some(name) => process_names.iter().any(|p| p.eq_ignore_ascii_case(&name)),
            None => false,
        }
    }

    /// 当前前台窗口所属进程的可执行文件名（如 "notepad.exe"）
    pub fn foreground_process_name() -> Option<String> {
        process_name_from_pid(foreground_pid()?)
    }

    /// 当前前台窗口所属进程 PID（无前台窗口时为 None）
    pub fn foreground_pid() -> Option<u32> {
        let mut pid: u32 = 0;
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return None;
            }
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 {
            None
        } else {
            Some(pid)
        }
    }

    /// Toolhelp 快照按 PID 查进程名（对齐 LeagueAkari tools.cc 的进程枚举路径）
    pub fn process_name_from_pid(pid: u32) -> Option<String> {
        unsafe {
            let snapshot: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let result = (|| {
                let mut entry = PROCESSENTRY32W {
                    dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                    ..Default::default()
                };
                Process32FirstW(snapshot, &mut entry).ok()?;
                loop {
                    if entry.th32ProcessID == pid {
                        let len = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        return Some(String::from_utf16_lossy(&entry.szExeFile[..len]));
                    }
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        return None;
                    }
                }
            })();
            let _ = CloseHandle(snapshot);
            result
        }
    }

    // ---------- 原语 4：目标窗口记忆与焦点恢复 ----------

    /// 生产焦点后端：GetForegroundWindow 捕获 + SetForegroundWindow 恢复
    /// （失败时 AttachThreadInput 附加到前台/目标线程后重试）。
    pub struct WinFocusBackend;

    impl FocusBackend for WinFocusBackend {
        fn foreground_window(&self) -> Option<TargetWindow> {
            let hwnd = unsafe { GetForegroundWindow() };
            if hwnd.0.is_null() {
                None
            } else {
                Some(TargetWindow(hwnd.0 as usize))
            }
        }

        fn modifier_keys_down(&self) -> bool {
            let snap = crate::keyboard::modifier_snapshot();
            snap.shift || snap.ctrl || snap.alt || snap.win
        }

        fn restore(&self, target: TargetWindow) -> bool {
            let hwnd = HWND(target.0 as *mut std::ffi::c_void);
            unsafe {
                // 窗口已关闭/失效：由调用方继续直发当前前台（前台守卫已移除）
                if !IsWindow(Some(hwnd)).as_bool() {
                    return false;
                }
                if SetForegroundWindow(hwnd).as_bool() {
                    return true;
                }
                // SetForegroundWindow 受限（焦点归属别的线程）：把本线程输入队列
                // 附加到前台线程与目标线程，取得前台切换权限后重试
                let cur = GetCurrentThreadId();
                let fg = GetForegroundWindow();
                let fg_tid = if fg.0.is_null() {
                    0
                } else {
                    GetWindowThreadProcessId(fg, None)
                };
                let target_tid = GetWindowThreadProcessId(hwnd, None);
                let attached_fg =
                    fg_tid != 0 && fg_tid != cur && AttachThreadInput(cur, fg_tid, true).as_bool();
                let attached_target = target_tid != 0
                    && target_tid != cur
                    && AttachThreadInput(cur, target_tid, true).as_bool();

                let ok = SetForegroundWindow(hwnd).as_bool();

                if attached_fg {
                    let _ = AttachThreadInput(cur, fg_tid, false);
                }
                if attached_target {
                    let _ = AttachThreadInput(cur, target_tid, false);
                }
                ok
            }
        }

        fn foreground_process_name(&self) -> Option<String> {
            foreground_process_name()
        }

        /// 前台窗口、进程名、是不是 Kotone 自己（发到游戏的入口按它挑游戏配置、拦 Kotone 自己的窗口）。
        fn foreground_info(&self) -> Option<ForegroundInfo> {
            let window = self.foreground_window()?;
            let pid = foreground_pid();
            Some(ForegroundInfo {
                window,
                process: pid.and_then(process_name_from_pid),
                own_process: pid == Some(std::process::id()),
            })
        }

        /// 某个窗口的进程（发到游戏的入口看语音输入开始收音的那个窗口归不归插件的发法，ADR 041 第 2 期）。
        fn window_info(&self, window: TargetWindow) -> Option<ForegroundInfo> {
            let hwnd = HWND(window.0 as *mut std::ffi::c_void);
            let mut pid: u32 = 0;
            // SAFETY: 只读窗口所属的进程号；窗口已经没了时 IsWindow 为 false、不再往下读。
            unsafe {
                if !IsWindow(Some(hwnd)).as_bool() {
                    return None;
                }
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid == 0 {
                return None;
            }
            Some(ForegroundInfo {
                window,
                process: process_name_from_pid(pid),
                own_process: pid == std::process::id(),
            })
        }
    }

    /// 全部进程：(PID, 父进程 PID, 可执行文件名)。
    pub fn process_list() -> Vec<(u32, u32, String)> {
        let mut out = Vec::new();
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return out;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snapshot, &mut entry).is_ok() {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    out.push((
                        entry.th32ProcessID,
                        entry.th32ParentProcessID,
                        String::from_utf16_lossy(&entry.szExeFile[..len]),
                    ));
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snapshot);
        }
        out
    }

    /// Toolhelp 快照按可执行文件名（大小写不敏感）查 PID；取首个匹配
    pub fn find_pid_by_name(name: &str) -> Option<u32> {
        unsafe {
            let snapshot: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let result = (|| {
                let mut entry = PROCESSENTRY32W {
                    dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                    ..Default::default()
                };
                Process32FirstW(snapshot, &mut entry).ok()?;
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    if exe.eq_ignore_ascii_case(name) {
                        return Some(entry.th32ProcessID);
                    }
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        return None;
                    }
                }
            })();
            let _ = CloseHandle(snapshot);
            result
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn access_denied_uses_hresult_not_raw_win32_code() {
            let denied = windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(5));
            assert!(is_access_denied(&denied));
            assert!(!is_access_denied(&windows::core::Error::from_hresult(
                windows::core::HRESULT::from_win32(87)
            )));
        }

        #[test]
        fn clipboard_backup_rejects_noncopyable_handle_formats() {
            assert!(restorable_format(13)); // Unicode
            assert!(restorable_format(15)); // Files
            assert!(restorable_format(17)); // DIBV5
            assert!(restorable_format(0xc001)); // Registered HGLOBAL
            assert!(!restorable_format(2)); // HBITMAP
            assert!(!restorable_format(14)); // HENHMETAFILE
            assert!(!restorable_format(0x200)); // Private handle ownership
        }

        #[test]
        fn vk_from_name_common_keys() {
            assert_eq!(vk_from_name("Enter"), Some(VK_RETURN));
            assert_eq!(vk_from_name("return"), Some(VK_RETURN));
            assert_eq!(vk_from_name("Esc"), Some(VK_ESCAPE));
            assert_eq!(vk_from_name("Space"), Some(VK_SPACE));
            assert_eq!(vk_from_name("Ctrl"), Some(VK_CONTROL));
            assert_eq!(vk_from_name("Control"), Some(VK_CONTROL));
            assert_eq!(vk_from_name("Alt"), Some(VK_MENU));
            assert_eq!(vk_from_name("F8"), Some(VK_F8));
            assert_eq!(vk_from_name("v"), Some(VIRTUAL_KEY(u16::from(b'V'))));
            assert_eq!(vk_from_name("A"), Some(VIRTUAL_KEY(u16::from(b'A'))));
            assert_eq!(vk_from_name("7"), Some(VIRTUAL_KEY(u16::from(b'7'))));
        }

        #[test]
        fn computer_use_key_names() {
            assert_eq!(vk_from_name("PageDown"), Some(VK_NEXT));
            assert_eq!(vk_from_name("pageup"), Some(VK_PRIOR));
            assert_eq!(vk_from_name("Win"), Some(VK_LWIN));
            assert_eq!(vk_from_name("/"), Some(VK_OEM_2));
            assert!(key_spec_valid("Ctrl+Shift+PageDown"));
            assert!(!key_spec_valid("Ctrl+Bogus"));
        }

        #[test]
        fn vk_from_name_knows_f13_to_f24() {
            assert_eq!(vk_from_name("F13"), Some(VK_F13));
            assert_eq!(vk_from_name("f23"), Some(VIRTUAL_KEY(0x86)));
            assert_eq!(vk_from_name("F24"), Some(VIRTUAL_KEY(0x87)));
            assert_eq!(vk_from_name("F25"), None);
            assert_eq!(vk_from_name("F0"), None);
            assert!(key_spec_valid("F23"));
        }

        #[test]
        fn vk_from_name_rejects_unknown() {
            assert_eq!(vk_from_name("NotAKey"), None);
            assert_eq!(vk_from_name("回车"), None);
            assert_eq!(vk_from_name(""), None);
        }

        #[test]
        fn parse_single_key() {
            let (mods, main) = parse_key_spec("Enter").unwrap();
            assert!(mods.is_empty());
            assert_eq!(main, VK_RETURN);
        }

        #[test]
        fn parse_combo_key() {
            let (mods, main) = parse_key_spec("Ctrl+V").unwrap();
            assert_eq!(mods, vec![VK_CONTROL]);
            assert_eq!(main, VIRTUAL_KEY(u16::from(b'V')));

            let (mods, main) = parse_key_spec("ctrl + shift + enter").unwrap();
            assert_eq!(mods, vec![VK_CONTROL, VK_SHIFT]);
            assert_eq!(main, VK_RETURN);
        }

        #[test]
        fn parse_invalid_key_errors() {
            assert!(parse_key_spec("").is_err());
            assert!(parse_key_spec("Ctrl+NotAKey").is_err());
            assert!(parse_key_spec("NotAKey+V").is_err());
        }

        #[test]
        fn foreground_process_name_is_available() {
            // 测试进程运行时必有某个前台窗口所属的进程可被枚举（也可能无前台窗口，
            // 此时为 None 属合法）；这里只验证函数不 panic、返回类型正确。
            let name = foreground_process_name();
            if let Some(n) = &name {
                assert!(!n.is_empty());
            }
            // 空列表 = 通配，恒 true
            assert!(is_process_foreground(&[]));
        }

        #[test]
        fn find_pid_by_name_finds_self() {
            // 用自身 exe 名验证 Toolhelp 反查链路
            let exe = std::env::current_exe().unwrap();
            let name = exe.file_name().unwrap().to_string_lossy().to_string();
            let pid = find_pid_by_name(&name);
            assert_eq!(pid, Some(std::process::id()));
            // 不存在的进程名 → None（不误报）
            assert!(find_pid_by_name("kotone-definitely-not-running-xyz.exe").is_none());
        }
    }
}

#[cfg(windows)]
pub use windows_imp::*;

/// 非 Windows 兜底：保持可编译，运行时返回明确错误（macOS/Linux 注入见 §3.7 平台策略）
#[cfg(not(windows))]
mod fallback {
    use kotone_core::computer::input::{Inject, Input};
    use kotone_core::inject::{ClipboardTransaction, FocusBackend, InjectError, TargetWindow};
    use kotone_core::output::game_chat::ChatTarget;
    use kotone_core::output::game_chat::{ConsoleLine, KeyPorts};

    pub fn send_unicode(_text: &str) -> Result<(), InjectError> {
        Err(InjectError::new(
            "send_unicode 仅 Windows 实现（MVP Windows-first）",
        ))
    }

    pub fn key_down_up(_key: &str) -> Result<(), InjectError> {
        Err(InjectError::new(
            "key_down_up 仅 Windows 实现（MVP Windows-first）",
        ))
    }

    pub fn key_down(_key: &str) -> Result<(), InjectError> {
        Err(InjectError::new("key_down 仅 Windows 实现"))
    }

    pub fn key_up(_key: &str) -> Result<(), InjectError> {
        Err(InjectError::new("key_up 仅 Windows 实现"))
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MouseButton {
        Left,
        Right,
        Middle,
    }

    pub fn mouse_move_to(_x: i32, _y: i32) -> Result<(), InjectError> {
        Err(InjectError::new("鼠标仅 Windows 实现"))
    }

    pub fn mouse_button(_button: MouseButton, _down: bool) -> Result<(), InjectError> {
        Err(InjectError::new("鼠标仅 Windows 实现"))
    }

    pub fn mouse_click(_button: MouseButton, _count: u8) -> Result<(), InjectError> {
        Err(InjectError::new("鼠标仅 Windows 实现"))
    }

    pub fn mouse_wheel(_clicks: i32) -> Result<(), InjectError> {
        Err(InjectError::new("鼠标仅 Windows 实现"))
    }

    pub fn mouse_move_by(_dx: i32, _dy: i32) -> Result<(), InjectError> {
        Err(InjectError::new("鼠标仅 Windows 实现"))
    }

    pub fn mouse_hwheel(_clicks: i32) -> Result<(), InjectError> {
        Err(InjectError::new("鼠标仅 Windows 实现"))
    }

    pub fn key_spec_valid(_spec: &str) -> bool {
        false
    }

    pub const KOTONE_INPUT_TAG: usize = 0x4B54_4E49;

    pub fn is_process_foreground(process_names: &[String]) -> bool {
        // 空列表 = 通配任意前台进程；非 Windows 无法校验，保守按通配处理
        process_names.is_empty()
    }

    pub fn foreground_process_name() -> Option<String> {
        None
    }

    pub fn foreground_pid() -> Option<u32> {
        None
    }

    pub fn process_name_from_pid(_pid: u32) -> Option<String> {
        None
    }

    pub fn find_pid_by_name(_name: &str) -> Option<u32> {
        None
    }

    pub fn process_list() -> Vec<(u32, u32, String)> {
        Vec::new()
    }

    /// 非 Windows 兜底焦点后端：无法捕获/恢复，恒返回空
    pub struct WinFocusBackend;

    impl FocusBackend for WinFocusBackend {
        fn foreground_window(&self) -> Option<TargetWindow> {
            None
        }
        fn restore(&self, _target: TargetWindow) -> bool {
            false
        }
    }

    /// 非 Windows 兜底：剪贴板、控制台通道都不支持，挡键窗口什么都不挡。
    #[derive(Default)]
    pub struct WindowsKeyPorts;

    impl WindowsKeyPorts {
        pub fn new() -> Self {
            Self
        }
    }

    impl KeyPorts for WindowsKeyPorts {
        fn clipboard(
            &self,
            _text: &str,
        ) -> Result<Box<dyn ClipboardTransaction + '_>, InjectError> {
            Err(InjectError::new("剪贴板仅 Windows 实现"))
        }
        fn send_window(&self) -> Box<dyn std::any::Any> {
            Box::new(())
        }
        fn console_route(
            &self,
            _profile: &ChatTarget,
        ) -> Result<Box<dyn ConsoleLine + '_>, &'static str> {
            Err("控制台通道仅 Windows 实现")
        }
        fn sleep_ms(&self, ms: u64) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }

    /// 非 Windows 兜底：运行时明确报错。
    pub struct PlatformInject;

    impl Inject for PlatformInject {
        fn send(&self, _input: &Input) -> Result<(), InjectError> {
            Err(InjectError::new(
                "当前平台暂不支持输入注入（MVP Windows-first）",
            ))
        }
        fn key_known(&self, _keys: &str) -> bool {
            false
        }
    }
}

#[cfg(not(windows))]
pub use fallback::*;

/// 前台程序以管理员身份运行、Kotone 没有时给的说明（给她转告玩家）。
pub const ELEVATION_REQUIRED: &str = "前台的游戏是以管理员身份运行的，Kotone 没有管理员权限：\
Windows 会把 Kotone 模拟的打字、按键和鼠标悄悄拦下来（字发不出去，也不会报错）。\
以管理员身份重启 Kotone 就好：设置 → 系统 →「以管理员身份重启」（那里也能打开“启动时以管理员身份运行”），\
或者右键 Kotone 选“以管理员身份运行”。";

/// 发往前台的模拟输入会不会被 Windows 拦下（UIPI）：前台程序以管理员身份运行而 Kotone 没有。
/// 这时 SendInput 照样返回成功（Win32 文档：返回值和 GetLastError 都不指示 UIPI），2026-11-21
/// 玩家实测字发不出去、也没有任何提示，所以每次发之前先查一次（一次进程查询，几十微秒）。
/// 打字、`game.act`、自动化的按键鼠标都经过这里（Windows 上的 `send_inputs`）。
pub fn elevation_refusal() -> Option<kotone_core::inject::InjectError> {
    static SELF_ELEVATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let pid = foreground_pid()?;
    if pid == std::process::id() {
        return None;
    }
    let me = *SELF_ELEVATED.get_or_init(crate::elevation::is_elevated);
    if !crate::elevation::decide_needs_elevation(crate::elevation::is_process_elevated(pid), me) {
        return None;
    }
    if let Some(listener) = ELEVATION_LISTENER.get() {
        listener();
    }
    Some(kotone_core::inject::InjectError::with_needs_elevation(
        ELEVATION_REQUIRED,
    ))
}

static ELEVATION_LISTENER: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> =
    std::sync::OnceLock::new();

/// 输入因为权限被拦下时叫一声（桌面端用它弹“以管理员身份重启”）。只设一次；回调要快、不阻塞。
pub fn set_elevation_listener(listener: impl Fn() + Send + Sync + 'static) {
    let _ = ELEVATION_LISTENER.set(Box::new(listener));
}
