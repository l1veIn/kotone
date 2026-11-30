//! 地基·看：截屏只有一条路（ADR 058 第 2 期，能力目录里的 `screen.capture`）。以前有三处各自截：自动化和 `game.look` 的
//! 游戏会话（`computer/session.rs`）、玩家开口那一刻和读聊天（`companion.rs`）、工具服务的 `screen.capture`，现在都从这里截。
//!
//! - 都是 GDI 截前台窗口的客户区（[`GdiForegroundCapturer`]），只截这个窗口、要它在前台，复制后再核对一次；
//! - Kotone 自己用的（游戏会话、开口那一刻、读聊天；`game.look` 是在它上面加编号元素的那一层）是“取景”：跨屏只截主要那块屏上
//!   的部分、超过 [`MAX_CAPTURE_PIXELS`] 等比缩小（[`view`]、[`foreground`]）；
//! - 外部 Agent 的 `screen.capture`（工具服务经 [`ScreenCapturer`] 调到这里）照旧严格：跨屏、太大直接拒绝，不裁不缩，
//!   截图的坐标和窗口一一对应（`docs/tool-service.md`）。

use kotone_core::tools::{
    CaptureBackendInfo, CapturedImage, ViewCapture, WindowCapturer, WindowIdentity, WindowInfo,
    WindowObserver, WindowToolError,
};
use kotone_platform_windows::window_tools::{GdiForegroundCapturer, WindowsWindowObserver};

/// Kotone 自己截图的像素上限（4K）：超过就等比缩小。
pub const MAX_CAPTURE_PIXELS: u64 = 3840 * 2160;

/// 截这个窗口的取景区域（跨屏只截主要那块屏上的部分，超过上限等比缩小；都写进 `image.warnings`）。
pub fn view(identity: &WindowIdentity) -> Result<ViewCapture, String> {
    GdiForegroundCapturer
        .capture_foreground_view(identity, MAX_CAPTURE_PIXELS)
        .map_err(|e| format!("截图失败：{e}"))
}

/// 截现在的前台窗口（[`view`]）：返回窗口和截到的图。
pub fn foreground() -> Result<(WindowInfo, CapturedImage), String> {
    let window = WindowsWindowObserver
        .foreground_window()
        .map_err(|e| format!("找不到前台窗口：{e}"))?
        .ok_or("当前没有前台窗口")?;
    let image = view(&window.identity)?.image;
    Ok((window, image))
}

/// 工具服务的截图后端（外部 Agent 的 `screen.capture`）：同一个 GDI 截法，照旧严格。
pub struct ScreenCapturer;

impl WindowCapturer for ScreenCapturer {
    fn backend_info(&self) -> CaptureBackendInfo {
        GdiForegroundCapturer.backend_info()
    }

    fn capture_foreground_client(
        &self,
        identity: &WindowIdentity,
        max_pixels: u64,
    ) -> Result<CapturedImage, WindowToolError> {
        GdiForegroundCapturer.capture_foreground_client(identity, max_pixels)
    }
}
