//! 覆盖层在哪块屏（ADR 074）：前台窗口（游戏）所在显示器的整块、工作区和缩放，窗口自己所在的工作区，窗口显示着时占的地方，
//! 前台游戏窗口的取景区域（`game` 坐标空间）。只问系统，哪个线程都能调。原来在 `foundation/screen_corner.rs`。

use kotone_core::overlay::layout::Rect;

/// 一块显示器（物理像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monitor {
    /// 整块屏（`screen` 坐标空间、穿透层铺满的就是它）。
    pub rect: Rect,
    /// 工作区（去掉任务栏；悬浮窗摆在这里面）。
    pub work: Rect,
    /// 那块屏的缩放（逻辑像素 × scale = 物理像素）。
    pub scale: f64,
}

/// 给设置页展示的显示器信息（供用户选择覆盖层锁定的显示器）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    /// 系统设备标识（如 `\\.\DISPLAY1`）。
    pub id: String,
    /// 面向玩家的展示名（如 `显示器 1（2560×1440 · 主屏）`）。
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub is_primary: bool,
}

/// 主显示器。
#[cfg(windows)]
pub fn primary() -> Option<Monitor> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    // SAFETY: 只读主显示器信息
    monitor(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}

#[cfg(not(windows))]
pub fn primary() -> Option<Monitor> {
    None
}

/// 枚举当前所有已连接的显示器（主屏排前面，其余按左上角坐标排序）。
#[cfg(windows)]
pub fn list() -> Vec<MonitorInfo> {
    enumerate()
        .into_iter()
        .enumerate()
        .map(|(idx, (id, mon, is_primary))| {
            let w = mon.rect.width();
            let h = mon.rect.height();
            let suffix = if is_primary { " · 主屏" } else { "" };
            MonitorInfo {
                id,
                name: format!("显示器 {}（{w}×{h}{suffix}）", idx + 1),
                width: w,
                height: h,
                scale: mon.scale,
                is_primary,
            }
        })
        .collect()
}

#[cfg(not(windows))]
pub fn list() -> Vec<MonitorInfo> {
    Vec::new()
}

/// 根据设置 `output.overlay.monitor` 选定覆盖层目标显示器：
/// - 空或 `"auto"`：跟随前台窗口（默认）；
/// - `"primary"`：始终固定主显示器；
/// - 具体设备 ID（如 `\\.\DISPLAY1`）：固定到对应显示器（若该显示器已断开则回退主屏）。
pub fn resolve(target: &str) -> Option<Monitor> {
    let trimmed = target.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return foreground_nearest();
    }
    if trimmed.eq_ignore_ascii_case("primary") {
        return primary().or_else(foreground_nearest);
    }
    #[cfg(windows)]
    {
        for (id, mon, _) in enumerate() {
            if id.eq_ignore_ascii_case(trimmed) {
                return Some(mon);
            }
        }
    }
    primary().or_else(foreground_nearest)
}

#[cfg(windows)]
fn enumerate() -> Vec<(String, Monitor, bool)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
    };

    const MONITORINFOF_PRIMARY: u32 = 1;

    unsafe extern "system" fn callback(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let out = &mut *(lparam.0 as *mut Vec<(String, Monitor, bool)>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _).as_bool() {
            if let Some(mon) = monitor(hmon) {
                let len = info
                    .szDevice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(info.szDevice.len());
                let id = String::from_utf16_lossy(&info.szDevice[..len]);
                let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
                out.push((id, mon, is_primary));
            }
        }
        BOOL(1)
    }

    let mut out: Vec<(String, Monitor, bool)> = Vec::new();
    // SAFETY: 只读系统显示器列表，回调指针在调用期间有效。
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(callback),
            LPARAM(&mut out as *mut _ as isize),
        );
    }
    out.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.1.rect.left.cmp(&b.1.rect.left))
            .then_with(|| a.1.rect.top.cmp(&b.1.rect.top))
    });
    out
}

/// 设置页命令：枚举本机可用显示器列表。
#[tauri::command]
pub fn list_overlay_monitors() -> Vec<MonitorInfo> {
    list()
}

/// 前台窗口（游戏）所在的显示器：角落的小窗出现在玩家正在用的那块屏上（没有前台窗口时给主屏）。
#[cfg(windows)]
pub fn foreground() -> Option<Monitor> {
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTOPRIMARY};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: 只读当前前台窗口所在的显示器（窗口没了时 MONITOR_DEFAULTTOPRIMARY 给主屏）
    monitor(unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY) })
}

#[cfg(not(windows))]
pub fn foreground() -> Option<Monitor> {
    None
}

/// 同 [`foreground`]，但前台窗口不在任何一块屏上时给离它最近的那块（弹幕一直这么找，照旧）。
#[cfg(windows)]
pub fn foreground_nearest() -> Option<Monitor> {
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: 只读当前前台窗口所在的显示器
    monitor(unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST) })
}

#[cfg(not(windows))]
pub fn foreground_nearest() -> Option<Monitor> {
    None
}

#[cfg(windows)]
fn monitor(monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<Monitor> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: 只读这块显示器的信息和 DPI
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let (mut x, mut y) = (0u32, 0u32);
    let scale = match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
        Ok(()) if x > 0 => x as f64 / 96.0,
        _ => 1.0,
    };
    Some(Monitor {
        rect: rect(info.rcMonitor),
        work: rect(info.rcWork),
        scale,
    })
}

#[cfg(windows)]
fn rect(r: windows::Win32::Foundation::RECT) -> Rect {
    Rect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// 窗口自己所在显示器的工作区和缩放（挪已经显示着的窗口、拖完记位置时用）。
#[cfg(windows)]
pub(crate) fn window_area<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
) -> Option<(Rect, f64)> {
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTOPRIMARY};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let hwnd = window.hwnd().ok()?;
    // SAFETY: 只读这个窗口所在的显示器（窗口没了时 MONITOR_DEFAULTTOPRIMARY 给主屏）和它的 DPI
    let area = monitor(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) })?.work;
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    Some((area, if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 }))
}

#[cfg(not(windows))]
pub(crate) fn window_area<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
) -> Option<(Rect, f64)> {
    let monitor = window.current_monitor().ok()??;
    let wa = monitor.work_area();
    Some((
        Rect::at(
            wa.position.x,
            wa.position.y,
            (wa.size.width as i32, wa.size.height as i32),
        ),
        monitor.scale_factor(),
    ))
}

/// 窗口显示着（没最小化）时它占的地方。直接问系统：显示 / 隐藏走的是原始的 `SW_SHOWNA` / `SW_HIDE`，
/// tao 记的可见状态不准（见 `window.rs` 的 `hide_window`）。
#[cfg(windows)]
pub(crate) fn shown_rect<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) -> Option<Rect> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindowVisible};
    let hwnd = window.hwnd().ok()?;
    let mut r = RECT::default();
    // SAFETY: 只读这个窗口的可见状态和位置
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        GetWindowRect(hwnd, &mut r).ok()?;
    }
    Some(rect(r))
}

#[cfg(not(windows))]
pub(crate) fn shown_rect<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) -> Option<Rect> {
    if !window.is_visible().ok()? {
        return None;
    }
    let p = window.outer_position().ok()?;
    let s = window.outer_size().ok()?;
    Some(Rect::at(p.x, p.y, (s.width as i32, s.height as i32)))
}

/// 前台窗口的取景区域（`game` 坐标空间，和 ADR 060 `GameSession::view_rect` 同一个：客户区和它所在显示器的交集）。
/// 只在前台是游戏时调（[`super::current_game`]）；拿不到、最小化了时 None。
pub fn foreground_view() -> Option<Rect> {
    use kotone_core::tools::WindowObserver;
    let info = kotone_platform_windows::window_tools::WindowsWindowObserver
        .foreground_window()
        .ok()??;
    let client = info.client_rect?;
    if client.width == 0 || client.height == 0 {
        return None;
    }
    let view = info
        .monitor_rect
        .and_then(|monitor| kotone_core::tools::capture_view(&client, &monitor))
        .unwrap_or(client);
    Some(Rect::at(
        view.x,
        view.y,
        (view.width as i32, view.height as i32),
    ))
}
