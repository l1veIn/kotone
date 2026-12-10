//! 窗口小工具：不抢焦点地显示、隐藏，关掉 WebView 的浏览器行为。

use super::*;

/// 显示窗口但不抢焦点（焦点必须留在游戏/目标窗口，否则注入会打错窗口）。
/// Windows 上用 SW_SHOWNA；其他平台回退普通 show。
///
/// 注意：本函数绕开 tao 的 window_flags 缓存直接操作 Win32 状态，因此隐藏必须
/// 走对称的 `hide_window`（见下），不能混用 Tauri 的 hide()/show()。
///
/// 盖在游戏上的窗口（覆盖层的穿透层、悬浮窗）经 `foundation/overlay` 的 `show` / `hide` 调这一对（ADR 074）。
#[cfg(windows)]
pub(crate) fn show_window_no_focus<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    set_visible(win, true);
}

/// 隐藏窗口（与 show_window_no_focus 对称的原始 Win32 路径）。
///
/// 为什么不能用 Tauri 的 hide()：窗口经 SW_SHOWNA 显示后，tao 的 window_flags
/// 缓存仍停留在「不可见」（创建时 visible:false）；tao 的 set_visible(false)
/// 走 apply_diff，对缓存新旧值做 diff——diff 为空则提前返回，根本到不了
/// ShowWindow(SW_HIDE)（tao 0.35 window_state.rs）。这正是「停止后悬浮窗
/// 不隐藏」的根因：显隐机制不对称，与 runtime 编排无关。
#[cfg(windows)]
pub(crate) fn hide_window<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    set_visible(win, false);
}

/// 原生窗口和 WebView2 控制器保持同一个显隐状态。先看实际状态，重复的显隐事件是幂等的。
/// with_webview 把这件事排到 UI 线程上做，不阻塞调用方。
/// （原来在语音输入的输入条 `overlay.rs` 里，带着输入条自己的降级规则；输入条删掉以后只留通用的这一段，ADR 056。）
#[cfg(windows)]
fn set_visible<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>, visible: bool) {
    sync_window_visible(win, move || visible);
}

/// 在 UI 线程上根据实时状态回调 `should_show` 同步原生窗口与 WebView2 控制器显隐，
/// 避免多线程并发调用 `set_layer(true)` / `set_layer(false)` 时因投递顺序错乱把窗口卡死在隐藏状态。
#[cfg(windows)]
pub(crate) fn sync_window_visible<R: tauri::Runtime, F>(
    win: &tauri::WebviewWindow<R>,
    should_show: F,
) where
    F: FnOnce() -> bool + Send + 'static,
{
    let window = win.clone();
    let _ = win.with_webview(move |webview| unsafe {
        use windows::core::BOOL;
        use windows::Win32::UI::WindowsAndMessaging::{
            IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNA,
        };
        let visible = should_show();
        let _ = (|| -> windows::core::Result<bool> {
            let hwnd = window
                .hwnd()
                .map_err(|_| windows::core::Error::from_win32())?;
            let mut controller_visible = BOOL::default();
            webview.controller().IsVisible(&mut controller_visible)?;
            if IsWindowVisible(hwnd).as_bool() == visible && controller_visible.as_bool() == visible
            {
                return Ok(false);
            }
            if visible {
                webview.controller().SetIsVisible(true)?;
                let _ = ShowWindow(hwnd, SW_SHOWNA);
            } else {
                let _ = ShowWindow(hwnd, SW_HIDE);
                webview.controller().SetIsVisible(false)?;
            }
            Ok(true)
        })();
    });
}

#[cfg(not(windows))]
pub(crate) fn sync_window_visible<R: tauri::Runtime, F>(
    win: &tauri::WebviewWindow<R>,
    should_show: F,
) where
    F: FnOnce() -> bool + Send + 'static,
{
    if should_show() {
        let _ = win.show();
    } else {
        let _ = win.hide();
    }
}

/// 玩家自己要打开窗口时（正常启动、托盘、第二个实例、点消息提示）：显示、取消最小化、拿到前面，
/// 再把键盘焦点交给窗口里的页面。
///
/// 设置窗口建的时候不要焦点（`focus: false`，见 [`create_startup_windows`]）。桌面端开了 Tauri 的
/// `unstable`（多 WebView），页面是窗口的子 WebView：激活窗口不会自己把键盘焦点交给它，
/// 要显式 `Webview::set_focus`，不然打开后页面收不到键，得先点一下。
pub(crate) fn show_and_focus<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    let _ = win.show();
    let _ = win.unminimize();
    let _ = win.set_focus();
    let _ = AsRef::<tauri::Webview<R>>::as_ref(win).set_focus();
}

/// 想让玩家之后看到、但现在不能拿前台的窗口（[`crate::foundation::attention::present`]）：没显示的放到所有窗口最后面、
/// 不激活地显示（盖不到游戏，也点不到它）；然后闪任务栏按钮，闪完按钮一直亮着，等玩家切出来点它。
/// 已经显示着的（包括最小化了的）不动，只闪任务栏。
///
/// 显示和放到最后面是同一次 `SetWindowPos`（`SWP_SHOWWINDOW`），在窗口自己的线程里做：先放到最后面再
/// `SW_SHOWNA`，第一次显示时窗口又回到了最上面（2026-11-25 真机，盖在测试窗口上面）。
pub(crate) fn show_behind<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    #[cfg(windows)]
    {
        let window = win.clone();
        let _ = win.with_webview(move |webview| {
            use windows::Win32::UI::WindowsAndMessaging::{
                IsWindowVisible, SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                SWP_SHOWWINDOW,
            };
            let Ok(hwnd) = window.hwnd() else { return };
            // SAFETY: 只显示这个窗口自己、改它的叠放次序，不激活
            unsafe {
                if IsWindowVisible(hwnd).as_bool() {
                    return;
                }
                let _ = webview.controller().SetIsVisible(true);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        });
    }
    #[cfg(not(windows))]
    show_window_no_focus(win);
    let _ = win.request_user_attention(Some(tauri::UserAttentionType::Informational));
}

#[cfg(not(windows))]
fn show_window_no_focus<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    let _ = win.show();
}

#[cfg(not(windows))]
fn hide_window<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    let _ = win.hide();
}

/// 控制窗口是否被录屏/截屏排除（`WDA_EXCLUDEFROMCAPTURE` vs `WDA_NONE`）。
///
/// Windows 要求 `SetWindowDisplayAffinity` 在窗口所属线程（主线程）调用，因此统一经 `run_on_main_thread` 投递；
/// 默认覆盖层允许被 OBS 捕捉（`excluded = false`），仅当玩家开启「防录屏隐藏覆盖层」或琴音自己 `game.look` 截图瞬间设为 `true`。
pub(crate) fn set_capture_excluded(window: &tauri::WebviewWindow, excluded: bool) {
    #[cfg(windows)]
    {
        let win = window.clone();
        let _ = window.run_on_main_thread(move || {
            apply_capture_affinity_on_main_thread(&win, excluded);
        });
    }
    #[cfg(not(windows))]
    let _ = (window, excluded);
}

/// 同步版本：在主线程设置显示亲和性并等待完成（最多 120ms），供 `game.look` 截图前短暂避开覆盖层使用。
pub(crate) fn set_capture_excluded_sync(window: &tauri::WebviewWindow, excluded: bool) -> bool {
    #[cfg(windows)]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let win = window.clone();
        if window
            .run_on_main_thread(move || {
                let ok = apply_capture_affinity_on_main_thread(&win, excluded);
                let _ = tx.send(ok);
            })
            .is_err()
        {
            return false;
        }
        rx.recv_timeout(std::time::Duration::from_millis(120))
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let _ = (window, excluded);
        false
    }
}

#[cfg(windows)]
fn apply_capture_affinity_on_main_thread(window: &tauri::WebviewWindow, excluded: bool) -> bool {
    let Ok(hwnd) = window.hwnd() else {
        return false;
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };
    let affinity = if excluded {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    // SAFETY: hwnd 来自活着的 Tauri 窗口且当前已在窗口所属 UI 线程执行。
    unsafe { SetWindowDisplayAffinity(windows::Win32::Foundation::HWND(hwnd.0), affinity).is_ok() }
}

/// 兼容旧入口：排除出截屏。
#[allow(dead_code)]
pub(crate) fn exclude_from_capture(window: &tauri::WebviewWindow) {
    set_capture_excluded(window, true);
}

/// 把 WebView2 收敛为桌面应用壳：关闭右键浏览器菜单、开发者工具和浏览器快捷键。
///
/// 前端还有 capture 阶段的快捷键拦截作为跨平台兜底；Windows 侧必须从
/// WebView2 Settings 关闭 accelerator keys，才能在 DOM 收到事件前拦住
/// Ctrl+F、F5、Ctrl+Shift+R 等浏览器行为。
#[cfg(windows)]
pub(crate) fn harden_webview<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>) {
    let label = win.label().to_string();
    let _ = win.with_webview(move |webview| unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
        use windows::core::Interface;

        let result = (|| -> windows::core::Result<()> {
            let core = webview.controller().CoreWebView2()?;
            let settings = core.Settings()?;
            if cfg!(debug_assertions) {
                // 开发构建保留右键菜单与开发者工具，便于查看报错
                settings.SetAreDefaultContextMenusEnabled(true)?;
                settings.SetAreDevToolsEnabled(true)?;
            } else {
                settings.SetAreDefaultContextMenusEnabled(false)?;
                settings.SetAreDevToolsEnabled(false)?;
            }
            let settings3: ICoreWebView2Settings3 = settings.cast()?;
            settings3.SetAreBrowserAcceleratorKeysEnabled(false)?;
            Ok(())
        })();
        if let Err(error) = result {
            log::log(&format!("webview hardening failed ({label}): {error}"));
        }
    });
}

#[cfg(not(windows))]
fn harden_webview<R: tauri::Runtime>(_win: &tauri::WebviewWindow<R>) {}

/// 计算剥离原生 Win32 标题栏与可调边框后、置位 `WS_POPUP` 的窗口样式掩码。
///
/// 即便配置了 `decorations: false`，部分窗口在创建或首次合成帧时仍可能带着
/// `WS_CAPTION` / `WS_THICKFRAME` / `WS_SYSMENU` 闪出原生白色标题栏；
/// 剥掉这些非客户区样式位并设 `WS_POPUP` 可从 Win32 层面根除闪框。
pub(crate) fn borderless_popup_style(style: u32) -> u32 {
    const STRIP_MASK: u32 = 0x00C0_0000 // WS_CAPTION (WS_BORDER | WS_DLGFRAME)
        | 0x0004_0000 // WS_THICKFRAME
        | 0x0002_0000 // WS_MINIMIZEBOX
        | 0x0001_0000 // WS_MAXIMIZEBOX
        | 0x0008_0000; // WS_SYSMENU
    const WS_POPUP_BIT: u32 = 0x8000_0000;
    (style & !STRIP_MASK) | WS_POPUP_BIT
}

/// 剥掉原生 Win32 窗口标题栏与边框样式（无边框覆盖层 / 悬浮窗专用）。
pub(crate) fn strip_window_frame<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        };
        // SAFETY: hwnd 来自活着的 Tauri 窗口；只改当前窗口样式并用 SWP_FRAMECHANGED 刷新非客户区，
        // 不激活窗口、不改变位置与尺寸。
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let next = borderless_popup_style(current);
            let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, next as i32 as isize);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(test)]
mod tests {
    use super::borderless_popup_style;

    #[test]
    fn strips_overlapped_window_to_pure_popup() {
        // WS_OVERLAPPEDWINDOW = WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU
        const WS_OVERLAPPEDWINDOW_BITS: u32 = 0x00CF_0000;
        const WS_POPUP_BIT: u32 = 0x8000_0000;
        assert_eq!(
            borderless_popup_style(WS_OVERLAPPEDWINDOW_BITS),
            WS_POPUP_BIT
        );
    }

    #[test]
    fn preserves_visibility_and_clip_flags() {
        const PRESERVED: u32 = 0x1000_0000 | 0x0400_0000 | 0x0200_0000; // WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN
        const STRIPPED: u32 = 0x00CF_0000;
        const WS_POPUP_BIT: u32 = 0x8000_0000;
        assert_eq!(
            borderless_popup_style(PRESERVED | STRIPPED),
            PRESERVED | WS_POPUP_BIT
        );
    }

    #[test]
    fn borderless_popup_style_is_idempotent() {
        let sample = 0x16CF_0000;
        let once = borderless_popup_style(sample);
        assert_eq!(borderless_popup_style(once), once);
    }

    #[cfg(windows)]
    #[test]
    fn bitmasks_match_win32_constants() {
        use windows::Win32::UI::WindowsAndMessaging::{
            WS_CAPTION, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
            WS_OVERLAPPEDWINDOW, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
        };
        assert_eq!(WS_CAPTION.0, 0x00C0_0000);
        assert_eq!(WS_THICKFRAME.0, 0x0004_0000);
        assert_eq!(WS_MINIMIZEBOX.0, 0x0002_0000);
        assert_eq!(WS_MAXIMIZEBOX.0, 0x0001_0000);
        assert_eq!(WS_SYSMENU.0, 0x0008_0000);
        assert_eq!(WS_POPUP.0, 0x8000_0000);
        assert_eq!(WS_OVERLAPPEDWINDOW.0, 0x00CF_0000);
        assert_eq!(WS_VISIBLE.0, 0x1000_0000);
        assert_eq!(WS_CLIPSIBLINGS.0, 0x0400_0000);
        assert_eq!(WS_CLIPCHILDREN.0, 0x0200_0000);
    }
}
