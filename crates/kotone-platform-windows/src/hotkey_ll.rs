//! Windows 低级键鼠钩子（WH_KEYBOARD_LL + WH_MOUSE_LL）热键源：
//! core `HotkeySource` 端口的实现。
//!
//! 背景：RegisterHotKey 在 LOL 等游戏前台不投递热键事件（实测日志实证）；
//! LeagueAkari 等游戏工具均用 LL 钩子解决。
//!
//! 线程模型：
//! - 钩子线程：安装 WH_KEYBOARD_LL / WH_MOUSE_LL + GetMessageW 消息循环
//!   （LL 钩子回调跑在安装线程上，该线程必须有消息循环）；
//!   退出时 UnhookWindowsHookEx（PostThreadMessageW(WM_QUIT) 触发）。
//! - 回调红线：只做「过滤 + channel 发送」，绝不写日志/做 IO/调业务；
//!   事件经 std::sync::mpsc 发给消费者线程，由它调用构造时注入的 sink。
//! - 匹配逻辑全部在 core 的 HookMatcher（kotone_core::hotkey），回调只是翻译层。
//!
//! 吞键策略：完整命中（主键 + 修饰键严格匹配）才 return 1 吞掉；
//! 另外，往游戏聊天里发字的窗口内玩家的按下也吞掉（`input_gate`，ADR 032）；
//! 其余按键一律 CallNextHookEx 放行。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_CONTROL, VK_MENU,
    VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG,
    MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};

use kotone_core::hotkey::{
    parse_hotkey, HookEvent, HookMatcher, HotkeyMode, HotkeySource, HotkeySpec, KeyAction, KeyGate,
    VK_ESCAPE, VK_XBUTTON1, VK_XBUTTON2,
};

/// 事件出口：构造 LlHookSource 时注入（Tauri 壳 spawn 进 runtime，CLI 送进自己的通道）
pub type HookSink = Box<dyn Fn(HookEvent) + Send + Sync>;

/// 捕获消息（热键录入）：组合键命中 / Esc 取消
enum CaptureMsg {
    Combo(HotkeySpec),
    Cancel,
}

/// 捕获结果（capture_next 回调入参）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureResult {
    /// 用户按下了组合键
    Captured(HotkeySpec),
    /// 用户按 Esc 或调用方 cancel_capture
    Cancelled,
    /// 超时未按键
    Timeout,
}

/// 合成输入预检结论。钩子安装失败或 `SendInput` 明确少发事件时返回 `Err`；
/// 安全软件可能只过滤 F24/标记事件，因此“未回环”不能直接证明真实链路不可用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    Verified,
    Inconclusive { observed: usize, expected: usize },
}

/// 钩子回调共享状态：匹配器 + 事件出口（OnceLock：回调必须是静态 fn）
struct HookShared {
    matcher: Mutex<HookMatcher>,
    tx: mpsc::Sender<(u64, HookEvent)>,
    rx: Arc<Mutex<mpsc::Receiver<(u64, HookEvent)>>>,
    consumer_started: Mutex<bool>,
    generation: AtomicU64,
    /// 捕获模式出口：Some 期间按键组合/Esc 走此通道而非正常事件流
    capture: Mutex<Option<(u64, mpsc::Sender<CaptureMsg>)>>,
    capture_generation: AtomicU64,
    /// 可用性探测出口：带专用 dwExtraInfo 的 F24 被钩子观察到时通知等待方。
    probe: Mutex<Option<ProbeRequest>>,
}

impl HookShared {
    fn new(spec: HotkeySpec, mode: HotkeyMode) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            matcher: Mutex::new(HookMatcher::new(spec, mode)),
            tx,
            rx: Arc::new(Mutex::new(rx)),
            consumer_started: Mutex::new(false),
            generation: AtomicU64::new(0),
            capture: Mutex::new(None),
            capture_generation: AtomicU64::new(0),
            probe: Mutex::new(None),
        }
    }
}

struct ProbeRequest {
    /// 只接受刚安装/刷新的 hook 线程回执，避免旧 hook 在退出竞态中造成假阳性。
    hook_thread_id: u32,
    tx: mpsc::Sender<()>,
}

static SHARED: OnceLock<HookShared> = OnceLock::new();

/// 在跑的钩子线程有几个（`game.act` 据此知道 Esc 停止能不能用，发到游戏据此决定挡不挡玩家的键）。
/// 是计数不是开关：重建钩子（[`LlHookSource::restart_hook_thread`]）时新线程先装好、旧线程后退出，
/// 用开关的话旧线程退出时会把它清成“没在跑”，新钩子明明在跑，挡键却再也打不开（每次启动都会重建一次）。
static HOOK_THREADS: AtomicU32 = AtomicU32::new(0);

/// 琴音操作游戏时的 Esc 停止（ADR 019，2026-11-17 用户改为“按 Esc 退出”）：开着时，玩家按的
/// Esc 被拦下、不传给游戏，并记一次“按了 Esc”；琴音自己发的 Esc（带 Kotone 标记）照常传给游戏。
static ESC_STOP_ARMED: AtomicBool = AtomicBool::new(false);
static ESC_STOP_PRESSED: AtomicBool = AtomicBool::new(false);
/// 拦下了 Esc 的按下，对应的松开也要拦下。
static ESC_SWALLOWING: AtomicBool = AtomicBool::new(false);

/// 低级键鼠钩子在运行。
pub fn hooks_running() -> bool {
    HOOK_THREADS.load(Ordering::SeqCst) > 0
}

/// 开 / 关 Esc 停止；每次打开都清掉上一次的“按了 Esc”。
pub fn arm_esc_stop(armed: bool) {
    ESC_STOP_PRESSED.store(false, Ordering::SeqCst);
    ESC_STOP_ARMED.store(armed, Ordering::SeqCst);
}

/// 打开之后玩家按过 Esc。
pub fn esc_stop_pressed() -> bool {
    ESC_STOP_PRESSED.load(Ordering::SeqCst)
}

/// 钩子里的 Esc 停止判定；返回 true = 吞掉这个事件。
fn esc_stop(vk: u32, down: bool, injected: bool, extra_info: usize) -> bool {
    let ours = injected && extra_info == crate::inject::KOTONE_INPUT_TAG;
    if vk != VK_ESCAPE || ours {
        return false;
    }
    if down {
        if ESC_STOP_ARMED.load(Ordering::SeqCst) {
            ESC_STOP_PRESSED.store(true, Ordering::SeqCst);
            ESC_SWALLOWING.store(true, Ordering::SeqCst);
            return true;
        }
        // 按住时自动重复的按下也一并吞掉
        ESC_SWALLOWING.load(Ordering::SeqCst)
    } else {
        ESC_SWALLOWING.swap(false, Ordering::SeqCst)
    }
}

/// 探测事件键码：F24 在普通键盘上不存在，发送时 `dwExtraInfo` 带 `KOTONE_INPUT_TAG`，
/// 让钩子在确认探测通过的同时顺便验证注入标记未被剥离并预热 `input_gate`；
/// 兼容会清除 flags/extraInfo 的输入过滤器时，短暂 probe 槽内仍按 F24 通过（但不预热挡键）。
const PROBE_VK: VIRTUAL_KEY = VIRTUAL_KEY(0x87); // VK_F24

/// 占位主键：需要拉起钩子基础设施但又不该注册任何真实主热键时使用
/// （可用性探测、热键录入、以及 runtime 未运行时的应用级具名热键）。
/// F24 在普通键盘上不存在，且占位期间匹配器处于禁用态，主键路径不会触发。
const SENTINEL_MAIN_KEY: &str = "F24";

/// LL 钩子热键源：首次 register 时启动钩子线程与消费者线程，
/// 之后改键/改模式只更新共享匹配器配置，不重建线程。
pub struct LlHookSource {
    sink: Arc<HookSink>,
    state: Mutex<LlHookState>,
    /// 覆盖“刷新 hook → 安装 probe 槽 → SendInput → 等回执”的完整临界区。
    probe_lock: Mutex<()>,
}

#[derive(Default)]
struct LlHookState {
    started: bool,
    hook_thread_id: Option<u32>,
}

impl LlHookSource {
    pub fn new(sink: HookSink) -> Self {
        Self {
            sink: Arc::new(sink),
            state: Mutex::new(LlHookState::default()),
            probe_lock: Mutex::new(()),
        }
    }

    /// 停止钩子线程（WM_QUIT → 消息循环退出 → UnhookWindowsHookEx）
    pub fn shutdown(&self) {
        let tid = self.state.lock().unwrap().hook_thread_id.take();
        if let Some(tid) = tid {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// 闭环检测低级键盘钩子是否真正可用。
    ///
    /// 仅 `SetWindowsHookExW` 成功并不足以证明钩子未被安全软件静默拦截。本探测
    /// 通过 `SendInput` 发送一组带专用标记的 F24 down/up，并等待本钩子回调确认；
    /// 回调会吞掉探测事件，避免传给当前前台窗口。完整回环返回 `Verified`；
    /// `SendInput` 已接受但未回环属于 `Inconclusive`，后续由用户的真实物理按键
    /// 完成判定，避免把“只过滤探测 F24”的环境误报成整个输入链路不可用。
    pub fn probe_available(&self, timeout: Duration) -> Result<ProbeOutcome, String> {
        let _probe_guard = self
            .probe_lock
            .try_lock()
            .map_err(|_| "低级键盘钩子自检已在进行中".to_string())?;
        if let Some(shared) = SHARED.get() {
            if shared.capture.lock().unwrap().is_some() {
                return Err("热键录入进行中，暂时无法执行钩子自检".into());
            }
        }

        let was_started = self.state.lock().unwrap().started;
        if !was_started {
            // 用禁用的 F24 占位 matcher 启动基础设施；探测结束后仍保持未注册状态。
            self.register(SENTINEL_MAIN_KEY, HotkeyMode::Toggle)?;
            if let Some(shared) = SHARED.get() {
                shared.matcher.lock().unwrap().set_enabled(false);
            }
        } else {
            // Windows 可能静默移除超时钩子；每次探测前先换成新 hook。
            if let Err(error) = self.restart_hook_thread() {
                self.unregister();
                return Err(error);
            }
        }

        let shared = SHARED.get().ok_or("LL 钩子未启动".to_string())?;
        let hook_thread_id = self
            .state
            .lock()
            .unwrap()
            .hook_thread_id
            .ok_or("LL 钩子线程未就绪".to_string())?;
        let outcome = self.send_probe_locked(shared, hook_thread_id, timeout)?;
        if outcome == ProbeOutcome::Verified {
            kotone_core::log::log("WH_KEYBOARD_LL availability probe passed");
        }
        Ok(outcome)
    }

    /// 在已有钩子线程上做一次轻量 F24 探测以预热 `input_gate`（不重启钩子线程）。
    /// 若 `GATE` 已预热、钩子未启动、或探测/录入进行中，直接返回；若输入过滤软件剥离了
    /// `LLKHF_INJECTED` 或 `KOTONE_INPUT_TAG`，探测吞掉 F24 但不会误开挡键。
    pub fn warm_input_gate(&self, timeout: Duration) {
        if crate::input_gate::GATE.is_primed() {
            return;
        }
        let Ok(_probe_guard) = self.probe_lock.try_lock() else {
            return;
        };
        if crate::input_gate::GATE.is_primed() {
            return;
        }
        let Some(shared) = SHARED.get() else {
            return;
        };
        if shared.capture.lock().unwrap().is_some() {
            return;
        }
        let Some(hook_thread_id) = self.state.lock().unwrap().hook_thread_id else {
            return;
        };
        match self.send_probe_locked(shared, hook_thread_id, timeout) {
            Ok(ProbeOutcome::Verified) if crate::input_gate::GATE.is_primed() => {
                kotone_core::log::log("inject_gate: primed by hook probe");
            }
            Ok(ProbeOutcome::Verified) => {
                kotone_core::log::log(
                    "inject_gate: hook probe passed without Kotone tag; key gating stays unprimed",
                );
            }
            Ok(ProbeOutcome::Inconclusive { observed, expected }) => {
                kotone_core::log::log(&format!(
                    "inject_gate: startup hook probe inconclusive ({observed}/{expected})"
                ));
            }
            Err(error) => {
                kotone_core::log::log(&format!("inject_gate: startup hook probe failed: {error}"));
            }
        }
    }

    /// 在持有 `probe_lock` 的前提下向当前钩子线程发一对 F24 探测事件并等待回执。
    fn send_probe_locked(
        &self,
        shared: &HookShared,
        hook_thread_id: u32,
        timeout: Duration,
    ) -> Result<ProbeOutcome, String> {
        let (tx, rx) = mpsc::channel::<()>();
        {
            let mut slot = shared.probe.lock().unwrap();
            if slot.is_some() {
                return Err("低级键盘钩子自检已在进行中".into());
            }
            *slot = Some(ProbeRequest { hook_thread_id, tx });
        }

        let inputs = [probe_input(false), probe_input(true)];
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            // 若只落地了 down，尽力补一个 up，避免残留悬键。
            if sent == 1 {
                let _ =
                    unsafe { SendInput(&[probe_input(true)], std::mem::size_of::<INPUT>() as i32) };
            }
            *shared.probe.lock().unwrap() = None;
            let error = windows::core::Error::from_win32();
            return Err(format!(
                "SendInput 探测事件被系统拦截（{sent}/{} 成功）：{error}",
                inputs.len()
            ));
        }

        // down/up 都必须由同一个新 hook 收到后才算通过；这样清理 probe 槽时不会
        // 把尚未处理的 F24 key-up 泄漏给前台窗口。
        let deadline = Instant::now() + timeout;
        let mut observed = 0;
        while observed < inputs.len() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if rx.recv_timeout(remaining).is_err() {
                break;
            }
            observed += 1;
        }
        *shared.probe.lock().unwrap() = None;
        if observed == inputs.len() {
            Ok(ProbeOutcome::Verified)
        } else {
            Ok(ProbeOutcome::Inconclusive {
                observed,
                expected: inputs.len(),
            })
        }
    }

    /// 捕获下一个按键组合（热键录入：设置页「点击录入」/ CLI --capture）。
    ///
    /// 非阻塞：装槽后起 waiter 线程等结果（recv_timeout），结果经 `cb` 回调。
    /// 未注册过热键时用占位配置（F24/Toggle，捕获优先于匹配）启动钩子
    /// 基础设施，捕获结束后恢复禁用。已有捕获进行中返回 Err。
    pub fn capture_next(
        &self,
        cb: Box<dyn Fn(CaptureResult) + Send + Sync>,
        timeout: Duration,
    ) -> Result<(), String> {
        // 并发守卫：已有捕获进行中
        if let Some(shared) = SHARED.get() {
            if shared.capture.lock().unwrap().is_some() {
                return Err("已有热键捕获进行中".into());
            }
        }

        // SendInput 明确少发事件时立即失败；合成 F24 未回环只记诊断，
        // 随后的真实物理按键才是 LL Hook 可用性的最终判据。
        if let ProbeOutcome::Inconclusive { observed, expected } =
            self.probe_available(Duration::from_millis(250))?
        {
            kotone_core::log::log(&format!(
                "WH_KEYBOARD_LL synthetic probe inconclusive ({observed}/{expected}); \
                 continuing with physical-key capture"
            ));
        }
        let shared = SHARED.get().ok_or("LL 钩子未启动".to_string())?;
        let (tx, rx) = mpsc::channel::<CaptureMsg>();
        let capture_id = shared.capture_generation.fetch_add(1, Ordering::SeqCst);
        {
            let mut slot = shared.capture.lock().unwrap();
            if slot.is_some() {
                return Err("已有热键捕获进行中".into());
            }
            *slot = Some((capture_id, tx));
            shared.matcher.lock().unwrap().set_capture_active(true);
        }
        kotone_core::log::log("llhook capture started");

        std::thread::Builder::new()
            .name("kotone-llhook-capture".into())
            .spawn(move || {
                let result = match rx.recv_timeout(timeout) {
                    Ok(CaptureMsg::Combo(spec)) => CaptureResult::Captured(spec),
                    Ok(CaptureMsg::Cancel) => CaptureResult::Cancelled,
                    Err(_) => CaptureResult::Timeout,
                };
                // 仅清理自己拥有的捕获；旧 waiter 不能关闭取消后新建的捕获。
                if let Some(shared) = SHARED.get() {
                    clear_capture(shared, capture_id);
                }
                kotone_core::log::log(&format!("llhook capture ended: {result:?}"));
                (cb)(result);
            })
            .map_err(|e| {
                clear_capture(shared, capture_id);
                format!("启动捕获线程失败: {e}")
            })?;
        Ok(())
    }

    /// 取消进行中的捕获（设置页关闭/超时兜底）：waiter 将收到 Cancelled
    pub fn cancel_capture(&self) {
        if let Some(shared) = SHARED.get() {
            let mut capture = shared.capture.lock().unwrap();
            if let Some((_, tx)) = capture.take() {
                shared.matcher.lock().unwrap().set_capture_active(false);
                let _ = tx.send(CaptureMsg::Cancel);
            }
        }
    }

    /// 在保持共享 matcher / 事件消费者不变的前提下重建键盘与鼠标 LL 钩子。
    ///
    /// 先确认新 hook 安装成功，再通知旧消息循环退出，因此重建失败不会把仍可用
    /// 的旧 hook 一并拆掉。短暂重叠期间 matcher 的按下态会自然去重事件。
    fn restart_hook_thread(&self) -> Result<(), String> {
        let old_tid = self.state.lock().unwrap().hook_thread_id;
        let new_tid = spawn_hook_thread()?;
        {
            let mut state = self.state.lock().unwrap();
            state.started = true;
            state.hook_thread_id = Some(new_tid);
        }
        if let Some(tid) = old_tid {
            if tid != new_tid {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
        }
        kotone_core::log::log("WH_KEYBOARD_LL + WH_MOUSE_LL hooks refreshed");
        Ok(())
    }

    /// 为「应用级具名热键」准备钩子基础设施（runtime 未运行时的常驻热键）。
    ///
    /// 从未注册过热键时用占位主键（F24）拉起钩子线程，并把匹配器置为禁用：
    /// 只剩具名热键参与匹配（见 core `HookMatcher::on_key` 的顺序），其余按键
    /// 全部放行。已启动过则什么都不做——主热键配置与使能状态保持原样。
    pub fn ensure_hook_ready(&self) -> Result<(), String> {
        if self.state.lock().unwrap().started {
            return Ok(());
        }
        self.register(SENTINEL_MAIN_KEY, HotkeyMode::Toggle)?;
        // 占位主键不参与匹配：与 probe / capture 的占位语义一致
        if let Some(shared) = SHARED.get() {
            shared.matcher.lock().unwrap().set_enabled(false);
        }
        kotone_core::log::log("llhook infrastructure ready for app-level hotkeys");
        Ok(())
    }

    /// 运行时开着、但没有主热键（语音输入插件关着，ADR 038）：钩子照常跑着给具名热键（呼叫键……），
    /// 主键用占位键并停用，按键全部放行；会话中的 Esc 取消照常（core `HookMatcher::on_key`）。
    pub fn register_without_main(&self) -> Result<(), String> {
        self.register(SENTINEL_MAIN_KEY, HotkeyMode::Toggle)?;
        if let Some(shared) = SHARED.get() {
            shared.matcher.lock().unwrap().set_enabled(false);
        }
        kotone_core::log::log("llhook registered without a main hotkey");
        Ok(())
    }

    /// 设置 / 清除一个被动具名热键：命中时照常发 `NamedHotkey` 事件，但按键不被吞掉。
    /// RegisterHotKey 做不到放行，所以只有钩子能用。（“听”没就绪时的提示现在走要听的键本身，
    /// [`HotkeySource::set_needs_hearing`]，ADR 056。）
    /// 钩子未安装时返回 Err；`None` / 空串 = 清除，钩子未安装时视为已清除。
    pub fn set_passive_hotkey(&self, id: &str, combo: Option<&str>) -> Result<(), String> {
        self.set_passive_hotkey_gated(id, combo, KeyGate::Always)
    }

    /// 同 [`Self::set_passive_hotkey`]，带门（ADR 054：只在游戏里管用的键，不在游戏里时也不提示）。
    pub fn set_passive_hotkey_gated(
        &self,
        id: &str,
        combo: Option<&str>,
        gate: KeyGate,
    ) -> Result<(), String> {
        let spec = match combo {
            Some(k) if !k.trim().is_empty() => Some(
                parse_hotkey(k)
                    .ok_or_else(|| format!("无法解析热键「{k}」（LL 钩子后端不支持该键名）"))?,
            ),
            _ => None,
        };
        let Some(shared) = SHARED.get() else {
            return if spec.is_some() {
                Err("低级键盘钩子尚未安装，提示热键无法注册".into())
            } else {
                Ok(())
            };
        };
        shared
            .matcher
            .lock()
            .unwrap()
            .set_passive_spec_gated(id, spec, gate);
        kotone_core::log::log(&format!("llhook passive hint {id}: {spec:?}"));
        Ok(())
    }
}

impl HotkeySource for LlHookSource {
    /// 注册/改键：首次调用安装钩子并启动事件泵；失败返回 Err（调用方回退 RegisterHotKey）
    fn register(&self, key: &str, mode: HotkeyMode) -> Result<(), String> {
        let spec = parse_hotkey(key)
            .ok_or_else(|| format!("无法解析热键「{key}」（LL 钩子后端不支持该键名）"))?;

        let mut state = self.state.lock().unwrap();
        if state.started {
            // 钩子已在跑：只更新匹配配置
            if let Some(shared) = SHARED.get() {
                shared.matcher.lock().unwrap().set_config(spec, mode);
            }
            kotone_core::log::log(&format!("llhook reconfigured: {key} ({mode:?})"));
            drop(state);
            if let Err(error) = self.restart_hook_thread() {
                self.unregister();
                return Err(error);
            }
            return Ok(());
        }

        // 分配共享状态与成功安装钩子是两个步骤：失败重试复用通道，不再重复 set OnceLock。
        let shared = SHARED.get_or_init(|| HookShared::new(spec, mode));
        shared.matcher.lock().unwrap().set_config(spec, mode);
        let mut consumer_started = shared.consumer_started.lock().unwrap();
        if !*consumer_started {
            let sink = self.sink.clone();
            let rx = shared.rx.clone();
            std::thread::Builder::new()
                .name("kotone-llhook-events".into())
                .spawn(move || consumer_main(rx, sink))
                .map_err(|e| format!("启动钩子事件线程失败: {e}"))?;
            *consumer_started = true;
        }
        drop(consumer_started);
        let thread_id = match spawn_hook_thread() {
            Ok(id) => id,
            Err(error) => {
                shared.matcher.lock().unwrap().set_enabled(false);
                return Err(error);
            }
        };

        state.started = true;
        state.hook_thread_id = Some(thread_id);
        kotone_core::log::log(&format!("llhook backend started: {key} ({mode:?})"));
        Ok(())
    }

    /// 注销：匹配器置为禁用（全部按键放行），钩子线程保留以便快速重注册
    fn unregister(&self) {
        if let Some(shared) = SHARED.get() {
            let mut matcher = shared.matcher.lock().unwrap();
            shared.generation.fetch_add(1, Ordering::SeqCst);
            matcher.set_enabled(false);
            // 日志可能等待磁盘或日志锁，不能让低层钩子回调一起等待。
            drop(matcher);
            kotone_core::log::log("llhook unregistered (matcher disabled)");
        }
    }

    /// 会话激活标志：Esc 取消使能
    fn set_cancel_active(&self, active: bool) {
        if let Some(shared) = SHARED.get() {
            shared.matcher.lock().unwrap().set_session_active(active);
        }
    }

    /// 注册/更新/注销一个具名辅助热键：更新匹配器的对应 spec；空/None = 注销
    fn set_named_hotkey(&self, id: &str, combo: Option<&str>) -> Result<(), String> {
        self.set_named_hotkey_mode(id, combo, HotkeyMode::Toggle)
    }

    fn set_named_hotkey_mode(
        &self,
        id: &str,
        combo: Option<&str>,
        mode: HotkeyMode,
    ) -> Result<(), String> {
        self.set_named_hotkey_gated(id, combo, mode, KeyGate::Always)
    }

    /// 带门的具名热键（ADR 054）：门由匹配器在回调里判（只读一个原子量），门关着时键原样放行。
    fn set_named_hotkey_gated(
        &self,
        id: &str,
        combo: Option<&str>,
        mode: HotkeyMode,
        gate: KeyGate,
    ) -> Result<(), String> {
        let spec = match combo {
            Some(k) if !k.trim().is_empty() => Some(
                parse_hotkey(k)
                    .ok_or_else(|| format!("无法解析具名热键「{k}」（LL 钩子后端不支持该键名）"))?,
            ),
            _ => None,
        };
        // 钩子没装上时静默接受 = 记一条「已注册」的假日志、实际永远不触发
        // （用户侧表现：配置完不生效，重启才好）。返回 Err 让调用方回退插件后端。
        let Some(shared) = SHARED.get() else {
            return Err("低级键盘钩子尚未安装，具名热键无法注册".into());
        };
        shared
            .matcher
            .lock()
            .unwrap()
            .set_named_spec_gated(id, spec, mode, gate);
        kotone_core::log::log(&format!("llhook named hotkey {id}: {spec:?} {gate:?}"));
        Ok(())
    }

    /// 主键的门（说话的第一个键带 `when`，ADR 054）。钩子没装上时只接受一直管用。
    fn set_main_gate(&self, gate: KeyGate) -> Result<(), String> {
        match SHARED.get() {
            Some(shared) => {
                shared.matcher.lock().unwrap().set_main_gate(gate);
                Ok(())
            }
            None if gate == KeyGate::Always => Ok(()),
            None => Err("低级键盘钩子尚未安装，主热键的“只在游戏里”无法设置".into()),
        }
    }

    /// 注销全部具名热键（主热键与 Esc 取消不受影响）
    fn clear_named_hotkeys(&self) {
        if let Some(shared) = SHARED.get() {
            shared.matcher.lock().unwrap().clear_named_specs();
        }
        kotone_core::log::log("llhook cleared all named hotkeys");
    }

    /// 要“听”的具名热键（ADR 056）：“听”没就绪时匹配器放行它（事件照发）。改键以后要再标一次。
    fn set_needs_hearing(&self, id: &str, needs: bool) {
        if let Some(shared) = SHARED.get() {
            shared.matcher.lock().unwrap().set_needs_hearing(id, needs);
        }
    }

    /// 主键要“听”（ADR 056）。改键（`register`）以后要再标一次。
    fn set_main_needs_hearing(&self, needs: bool) {
        if let Some(shared) = SHARED.get() {
            shared.matcher.lock().unwrap().set_main_needs_hearing(needs);
        }
    }
}

fn spawn_hook_thread() -> Result<u32, String> {
    let (boot_tx, boot_rx) = mpsc::channel::<Result<u32, String>>();
    std::thread::Builder::new()
        .name("kotone-llhook".into())
        .spawn(move || hook_thread_main(boot_tx))
        .map_err(|e| format!("启动钩子线程失败: {e}"))?;

    match boot_rx.recv() {
        Ok(Ok(tid)) => {
            // 日志留在调用线程，让安装线程直接进入消息泵，不阻塞全局输入。
            kotone_core::log::log("WH_KEYBOARD_LL + WH_MOUSE_LL hooks installed");
            Ok(tid)
        }
        Ok(Err(e)) => Err(format!("安装低层键鼠钩子失败: {e}")),
        Err(_) => Err("钩子线程启动后异常退出".into()),
    }
}

impl Drop for LlHookSource {
    fn drop(&mut self) {
        // 进程退出路径：通知钩子线程退出并卸钩（系统也会在进程结束时兜底清理）
        self.shutdown();
    }
}

/// 钩子线程主体：安装键盘/鼠标钩子 → 消息循环 → 退出时卸钩
fn hook_thread_main(boot: mpsc::Sender<Result<u32, String>>) {
    unsafe {
        let tid = GetCurrentThreadId();
        // WH_KEYBOARD_LL 的回调通过安装线程的消息泵分发。先显式创建消息队列，
        // 避免调用方收到 ready 后立即发送探测/用户立即按键，而线程尚无消息队列。
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let keyboard_hook =
            match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None::<HINSTANCE>, 0) {
                Ok(h) => h,
                Err(e) => {
                    let _ = boot.send(Err(format!("SetWindowsHookExW(WH_KEYBOARD_LL): {e}")));
                    return;
                }
            };
        let mouse_hook =
            match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None::<HINSTANCE>, 0) {
                Ok(h) => h,
                Err(e) => {
                    let _ = UnhookWindowsHookEx(keyboard_hook);
                    let _ = boot.send(Err(format!("SetWindowsHookExW(WH_MOUSE_LL): {e}")));
                    return;
                }
            };
        // hook 安装后不能做日志/IO：物理输入此时已可能等待本线程回调。
        // ready 后立即进入消息泵，安装成功日志由调用方记录。
        let _ = boot.send(Ok(tid));
        HOOK_THREADS.fetch_add(1, Ordering::SeqCst);

        // GetMessageW 返回 false = 收到 WM_QUIT
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
        HOOK_THREADS.fetch_sub(1, Ordering::SeqCst);

        let _ = UnhookWindowsHookEx(mouse_hook);
        let _ = UnhookWindowsHookEx(keyboard_hook);
        kotone_core::log::log("WH_KEYBOARD_LL + WH_MOUSE_LL hooks uninstalled");
    }
}

fn probe_input(up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(u32::from(PROBE_VK.0), MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: PROBE_VK,
                wScan: scan,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: crate::inject::KOTONE_INPUT_TAG,
            },
        },
    }
}

/// 把一个物理键盘/鼠标主键事件交给共享匹配器，并投递捕获或业务事件。
/// 返回 true 表示该事件应由钩子吞掉。
fn dispatch_key_event(shared: &HookShared, vk: u32, action: KeyAction) -> bool {
    let (outcome, generation) = {
        // 锁中毒（理论上的 panic 路径）也不能在 FFI 边界 unwrap：放行输入。
        let Ok(mut matcher) = shared.matcher.lock() else {
            return false;
        };
        // 修饰键以物理状态为准，键盘与鼠标回调共用这条同步路径。
        matcher.sync_modifiers(
            unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } < 0,
            unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } < 0,
            unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } < 0,
        );
        (
            matcher.on_key(vk, action),
            shared.generation.load(Ordering::SeqCst),
        )
    };

    let capture_tx = shared
        .capture
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|(_, tx)| tx.clone()));
    if let Some(tx) = capture_tx {
        if let Some(spec) = outcome.captured {
            let _ = tx.send(CaptureMsg::Combo(spec));
        } else if action == KeyAction::Down && vk == VK_ESCAPE {
            let _ = tx.send(CaptureMsg::Cancel);
        }
    } else if let Some(ev) = outcome.event {
        let _ = shared.tx.send((generation, ev));
    }
    outcome.swallow
}

/// MSLLHOOKSTRUCT.mouseData 高位字 → core 使用的侧键 VK 码。
fn xbutton_vk(mouse_data: u32) -> Option<u32> {
    match (mouse_data >> 16) as u16 {
        XBUTTON1 => Some(VK_XBUTTON1),
        XBUTTON2 => Some(VK_XBUTTON2),
        _ => None,
    }
}

/// 钩子回调：只做翻译（Win32 事件 → HookMatcher）与吞键判定。
/// 红线：禁止日志/IO/重活；事件经 channel 发给消费者线程。
unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        if let Some(shared) = SHARED.get() {
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let injected = kb.flags.contains(LLKHF_INJECTED);
            if esc_stop(kb.vkCode, down, injected, kb.dwExtraInfo) {
                return LRESULT(1);
            }
            // 闭环探测事件优先处理：确认收到后吞掉，不进入正常热键匹配，也不传给前台。
            // 某些输入过滤软件会清除 LLKHF_INJECTED 或 dwExtraInfo，但仍把事件
            // 交给钩子。probe 槽只开放短暂窗口，期间按 F24 键码识别比强依赖标记
            // 更兼容；线程 id 约束仍确保回执来自刚安装的新 hook。
            // 只有真正同时观察到 LLKHF_INJECTED 且 dwExtraInfo == KOTONE_INPUT_TAG 时才
            // 预热 input_gate，保证标记被剥离时不误开挡键。
            if acknowledge_probe(
                shared,
                &crate::input_gate::GATE,
                kb.vkCode,
                unsafe { GetCurrentThreadId() },
                injected,
                kb.dwExtraInfo,
            ) {
                return LRESULT(1);
            }
            // 跳过合成输入（如我们自己的 SendInput），避免自我触发
            if !injected {
                let action = match wparam.0 as u32 {
                    WM_KEYDOWN | WM_SYSKEYDOWN => Some(KeyAction::Down),
                    WM_KEYUP | WM_SYSKEYUP => Some(KeyAction::Up),
                    _ => None,
                };
                if let Some(action) = action {
                    if dispatch_key_event(shared, kb.vkCode, action) {
                        return LRESULT(1);
                    }
                }
            }
            // 往游戏聊天里发字的窗口内，挡住玩家的按下（ADR 032 决定 1）：排在 Esc 停止、
            // 探测、热键之后，它们没吞的事件才轮到这里。只读写原子变量。
            let ours = injected && kb.dwExtraInfo == crate::inject::KOTONE_INPUT_TAG;
            if crate::input_gate::GATE.on_key(down, ours, crate::input_gate::hook_now_ms()) {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None::<HHOOK>, code, wparam, lparam) }
}

fn clear_capture(shared: &HookShared, id: u64) {
    let mut slot = shared.capture.lock().unwrap();
    if slot.as_ref().is_some_and(|(current, _)| *current == id) {
        shared.matcher.lock().unwrap().set_capture_active(false);
        *slot = None;
    }
}

fn acknowledge_probe(
    shared: &HookShared,
    gate: &crate::input_gate::Gate,
    vk: u32,
    thread_id: u32,
    injected: bool,
    extra_info: usize,
) -> bool {
    if vk != u32::from(PROBE_VK.0) {
        return false;
    }
    let Ok(slot) = shared.probe.lock() else {
        return false;
    };
    if let Some(probe) = slot
        .as_ref()
        .filter(|probe| probe.hook_thread_id == thread_id)
    {
        if injected && extra_info == crate::inject::KOTONE_INPUT_TAG {
            gate.note_own_seen();
        }
        let _ = probe.tx.send(());
        return true;
    }
    false // 无探测槽时，物理 F24 仍进入正常匹配和热键录入。
}

/// 低层鼠标钩子：只翻译 XBUTTON1/XBUTTON2，其他鼠标操作完全放行。
unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        if let Some(shared) = SHARED.get() {
            let mouse = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            if mouse.flags & LLMHF_INJECTED == 0 {
                let action = match wparam.0 as u32 {
                    WM_XBUTTONDOWN => Some(KeyAction::Down),
                    WM_XBUTTONUP => Some(KeyAction::Up),
                    _ => None,
                };
                if let (Some(vk), Some(action)) = (xbutton_vk(mouse.mouseData), action) {
                    if dispatch_key_event(shared, vk, action) {
                        return LRESULT(1);
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(None::<HHOOK>, code, wparam, lparam) }
}

/// 消费者线程：钩子事件 → 构造时注入的 sink（调用方决定如何调度到业务层）
fn consumer_main(rx: Arc<Mutex<mpsc::Receiver<(u64, HookEvent)>>>, sink: Arc<HookSink>) {
    while let Ok((generation, ev)) = rx.lock().unwrap().recv() {
        if SHARED
            .get()
            .is_some_and(|shared| shared.generation.load(Ordering::SeqCst) != generation)
        {
            continue;
        }
        kotone_core::process_log::record_activity(
            "hotkey_fired",
            kotone_core::process_log::EventData {
                detail: Some(format!("{ev:?}")),
                ..Default::default()
            },
        );
        (sink)(ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_f24_is_not_a_probe_without_an_active_request() {
        let shared = HookShared::new(parse_hotkey("F24").unwrap(), HotkeyMode::Toggle);
        let gate = crate::input_gate::Gate::new();
        assert!(!acknowledge_probe(&shared, &gate, 0x87, 42, false, 0));
        assert!(!gate.is_primed());
        assert_eq!(
            shared
                .matcher
                .lock()
                .unwrap()
                .on_key(0x87, KeyAction::Down)
                .event,
            Some(HookEvent::Toggle)
        );
        let (tx, rx) = mpsc::channel();
        *shared.probe.lock().unwrap() = Some(ProbeRequest {
            hook_thread_id: 42,
            tx,
        });
        assert!(!acknowledge_probe(
            &shared,
            &gate,
            0x87,
            41,
            true,
            crate::inject::KOTONE_INPUT_TAG,
        ));
        assert!(!gate.is_primed(), "wrong hook thread must not prime gate");
        assert!(acknowledge_probe(
            &shared,
            &gate,
            0x87,
            42,
            true,
            crate::inject::KOTONE_INPUT_TAG,
        ));
        assert!(rx.try_recv().is_ok());
        assert!(gate.is_primed(), "matching tagged probe primes gate");
    }

    #[test]
    fn probe_primes_gate_only_when_injected_with_kotone_tag() {
        use crate::inject::KOTONE_INPUT_TAG;

        let down = probe_input(false);
        let up = probe_input(true);
        unsafe {
            assert_eq!(down.Anonymous.ki.wVk, PROBE_VK);
            assert_eq!(down.Anonymous.ki.dwExtraInfo, KOTONE_INPUT_TAG);
            assert_eq!(up.Anonymous.ki.wVk, PROBE_VK);
            assert_eq!(up.Anonymous.ki.dwExtraInfo, KOTONE_INPUT_TAG);
        }

        let shared = HookShared::new(parse_hotkey("F24").unwrap(), HotkeyMode::Toggle);
        let (tx, rx) = mpsc::channel();
        *shared.probe.lock().unwrap() = Some(ProbeRequest {
            hook_thread_id: 7,
            tx,
        });

        // 过滤软件剥离了 dwExtraInfo 或 LLKHF_INJECTED：探针照常通过（不破坏热键），但绝不预热挡键
        for (injected, extra_info, case) in [
            (true, 0usize, "dwExtraInfo stripped"),
            (false, KOTONE_INPUT_TAG, "LLKHF_INJECTED stripped"),
            (true, 0x4B54_4E50, "non-Kotone tag"),
        ] {
            let gate = crate::input_gate::Gate::new();
            assert!(
                acknowledge_probe(&shared, &gate, 0x87, 7, injected, extra_info),
                "{case}: probe should still pass"
            );
            assert!(rx.try_recv().is_ok(), "{case}: probe channel notified");
            assert!(
                !gate.is_primed(),
                "{case}: must not prime gate without both LLKHF_INJECTED and KOTONE_INPUT_TAG"
            );
            assert!(
                !gate.begin(true, 10).armed,
                "{case}: first send stays unarmed"
            );
        }

        // 同时保留 LLKHF_INJECTED 与 KOTONE_INPUT_TAG：探针通过且预热挡键，首句即受保护
        let gate = crate::input_gate::Gate::new();
        assert!(acknowledge_probe(
            &shared,
            &gate,
            0x87,
            7,
            true,
            KOTONE_INPUT_TAG,
        ));
        assert!(rx.try_recv().is_ok());
        assert!(gate.is_primed());
        let first = gate.begin(true, 100);
        assert!(first.armed, "first send after tagged probe is armed");
        assert!(
            gate.on_key(true, false, 110),
            "player down swallowed on first send"
        );
        gate.note_submitted(2);
        assert!(!gate.on_key(true, true, 120));
        assert!(!gate.end(first, 150).disabled_now);
    }

    #[test]
    fn stale_capture_cleanup_does_not_clear_a_new_capture() {
        let shared = HookShared::new(parse_hotkey("F8").unwrap(), HotkeyMode::Toggle);
        let (tx, _rx) = mpsc::channel();
        *shared.capture.lock().unwrap() = Some((2, tx));
        clear_capture(&shared, 1);
        assert!(shared.capture.lock().unwrap().is_some());
        clear_capture(&shared, 2);
        assert!(shared.capture.lock().unwrap().is_none());
    }
    #[test]
    fn xbutton_mouse_data_maps_to_hotkey_codes() {
        assert_eq!(xbutton_vk(u32::from(XBUTTON1) << 16), Some(VK_XBUTTON1));
        assert_eq!(xbutton_vk(u32::from(XBUTTON2) << 16), Some(VK_XBUTTON2));
        assert_eq!(xbutton_vk(0), None);
    }

    #[test]
    fn esc_stops_only_while_armed_and_never_eats_kotones_own_esc() {
        use crate::inject::KOTONE_INPUT_TAG;
        arm_esc_stop(false);
        assert!(
            !esc_stop(VK_ESCAPE, true, false, 0),
            "not armed: Esc goes to the game"
        );
        assert!(!esc_stop(VK_ESCAPE, false, false, 0));
        arm_esc_stop(true);
        assert!(!esc_stop(0x41, true, false, 0), "other keys pass");
        assert!(
            !esc_stop(VK_ESCAPE, true, true, KOTONE_INPUT_TAG),
            "琴音's own Esc passes"
        );
        assert!(!esc_stop(VK_ESCAPE, false, true, KOTONE_INPUT_TAG));
        assert!(!esc_stop_pressed());
        assert!(
            esc_stop(VK_ESCAPE, true, false, 0),
            "player's Esc is swallowed"
        );
        assert!(esc_stop_pressed());
        arm_esc_stop(false); // 松开前操作已结束：松开照样吞掉，游戏不会只收到一个松开
        assert!(esc_stop(VK_ESCAPE, false, false, 0));
        assert!(!esc_stop(VK_ESCAPE, false, false, 0));
        arm_esc_stop(true);
        assert!(!esc_stop_pressed(), "arming clears the last press");
        arm_esc_stop(false);
    }

    /// 重建钩子时旧线程后退出：不能把“钩子在跑”清掉（以前每次启动都会这样，发到游戏的挡键从没打开过）。
    /// 只装钩子、不发任何键。
    #[test]
    fn rebuilding_the_hook_keeps_it_counted_as_running() {
        fn wait_for(threads: u32) {
            let until = std::time::Instant::now() + Duration::from_secs(2);
            while HOOK_THREADS.load(Ordering::SeqCst) != threads {
                assert!(
                    std::time::Instant::now() < until,
                    "hook threads never became {threads}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let before = HOOK_THREADS.load(Ordering::SeqCst);
        let Ok(old) = spawn_hook_thread() else {
            eprintln!("no desktop to install a low-level hook on; skipped");
            return;
        };
        let new = spawn_hook_thread().expect("second hook thread");
        wait_for(before + 2);
        unsafe {
            let _ = PostThreadMessageW(old, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        wait_for(before + 1);
        assert!(hooks_running(), "the new hook is still running");
        unsafe {
            let _ = PostThreadMessageW(new, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        wait_for(before);
    }

    #[test]
    #[ignore = "manual Windows desktop integration smoke test"]
    fn send_input_round_trip_reaches_fresh_ll_hook() {
        let source = LlHookSource::new(Box::new(|_| {}));
        source
            .probe_available(Duration::from_secs(1))
            .map(|outcome| assert_eq!(outcome, ProbeOutcome::Verified))
            .expect("SendInput → WH_KEYBOARD_LL round trip should pass");
    }
}
