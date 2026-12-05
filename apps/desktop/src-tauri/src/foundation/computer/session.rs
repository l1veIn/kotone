//! 绑定一个游戏窗口后的共享底层（地基·电脑操作，ADR 060）：窗口身份、前台检查与等待、只截这个窗口
//! （纯色画面判独占全屏）、窗口比例 → 屏幕物理像素、发按键鼠标（经 [`Hands`] 记着按住的键 / 鼠标键，收尾松开）。
//!
//! 截图和“窗口比例 → 屏幕”用同一个取景区域（[`GameSession::view_rect`]）：客户区和它所在显示器的
//! 交集。窗口没跨屏时就是整个客户区（和以前一样）；跨屏时只截、只点主要那块屏上的部分；超过 4K
//! 像素的取景等比缩小，比例不变，坐标照样对得上。
//!
//! 全仓库只有这里的 [`WindowsInject`] 调 `kotone_platform_windows::inject` 发按键和鼠标：自动化程序（Lua，
//! [`super::ProgramHands`]）与一步一步操作（`game.act`，[`super::ActOnWindow`]）都经同一个 [`GameSession`]，不各写一套。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use kotone_core::computer::input::{Button, Hands, Inject, Input};
use kotone_core::inject::InjectError;
use kotone_core::input_lock::Lease;
use kotone_core::tools::{
    PhysicalRect, ViewCapture, WindowIdentity, WindowInfo, WindowObserver, WindowToolError,
};
use kotone_platform_windows::inject;
use kotone_platform_windows::window_tools::WindowsWindowObserver;
use kotone_tools::image::RgbaImage;

/// 窗口还在不在：最多每隔这么久真正查一次。
const ALIVE_INTERVAL_MS: u64 = 500;

/// 窗口这一边：前台、窗口信息、截图、某一点上是谁的窗口（真的接 Windows；测试用假的）。
pub trait WindowPort: Send + Sync {
    fn foreground_window(&self) -> Result<Option<WindowInfo>, WindowToolError>;
    fn inspect(&self, identity: &WindowIdentity) -> Result<WindowInfo, WindowToolError>;
    /// 地基的截屏（ADR 058：只有一条路）。
    fn capture_view(&self, identity: &WindowIdentity) -> Result<ViewCapture, String>;
    /// 屏幕物理像素上最上层可点的窗口属于哪个进程。
    fn process_at(&self, x: i32, y: i32) -> Option<u32>;
}

/// 真的窗口。
pub struct Windows;

impl WindowPort for Windows {
    fn foreground_window(&self) -> Result<Option<WindowInfo>, WindowToolError> {
        WindowsWindowObserver.foreground_window()
    }

    fn inspect(&self, identity: &WindowIdentity) -> Result<WindowInfo, WindowToolError> {
        WindowsWindowObserver.inspect(identity)
    }

    fn capture_view(&self, identity: &WindowIdentity) -> Result<ViewCapture, String> {
        crate::foundation::screen::view(identity)
    }

    fn process_at(&self, x: i32, y: i32) -> Option<u32> {
        kotone_platform_windows::game_window::process_at(x, y)
    }
}

/// 真的按键鼠标：全仓库只有这一处调 `kotone_platform_windows::inject` 发按键和鼠标（ADR 060）。
pub struct WindowsInject;

fn platform_button(button: Button) -> inject::MouseButton {
    match button {
        Button::Left => inject::MouseButton::Left,
        Button::Right => inject::MouseButton::Right,
        Button::Middle => inject::MouseButton::Middle,
    }
}

impl Inject for WindowsInject {
    fn send(&self, input: &Input) -> Result<(), InjectError> {
        let sent = Self::send_now(input);
        // 发过按键鼠标：地基留着的那一帧作废，下一次看重新截（短窗帧复用，收尾小修 11g）
        crate::foundation::screen::input_sent();
        sent
    }

    fn key_known(&self, keys: &str) -> bool {
        inject::key_spec_valid(keys)
    }
}

impl WindowsInject {
    fn send_now(input: &Input) -> Result<(), InjectError> {
        match input {
            Input::KeyPress { keys } => inject::key_down_up(keys),
            Input::KeyDown { keys } => inject::key_down(keys),
            Input::KeyUp { keys } => inject::key_up(keys),
            Input::Type { text } => inject::send_unicode(text),
            Input::MoveTo { x, y } => inject::mouse_move_to(*x, *y),
            Input::MoveBy { dx, dy } => inject::mouse_move_by(*dx, *dy),
            Input::Button { button, down } => inject::mouse_button(platform_button(*button), *down),
            Input::Click { button, count } => inject::mouse_click(platform_button(*button), *count),
            Input::Wheel {
                clicks,
                horizontal: false,
            } => inject::mouse_wheel(*clicks),
            Input::Wheel {
                clicks,
                horizontal: true,
            } => inject::mouse_hwheel(*clicks),
        }
    }
}

pub struct GameSession {
    pub target: WindowIdentity,
    started: Instant,
    window: Arc<dyn WindowPort>,
    hands: Hands,
    /// 游戏窗口已关闭或身份变化。
    gone: AtomicBool,
    last_inspect: AtomicU64,
}

impl GameSession {
    pub fn new(target: WindowIdentity) -> Self {
        Self::with(target, Arc::new(Windows), Arc::new(WindowsInject))
    }

    /// 接上给定的窗口和按键鼠标（测试用假的）。
    pub fn with(
        target: WindowIdentity,
        window: Arc<dyn WindowPort>,
        inject: Arc<dyn Inject>,
    ) -> Self {
        Self {
            target,
            started: Instant::now(),
            window,
            hands: Hands::new(inject),
            gone: AtomicBool::new(false),
            last_inspect: AtomicU64::new(0),
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// 游戏窗口此刻在前台。
    pub fn focused_now(&self) -> bool {
        matches!(
            self.window.foreground_window(),
            Ok(Some(w)) if w.identity.handle == self.target.handle && w.identity.pid == self.target.pid
        )
    }

    /// 节流地确认窗口还在；不在了返回 false（之后 [`is_gone`](Self::is_gone) 也为 true）。
    pub fn check_alive(&self) -> bool {
        if self.is_gone() {
            return false;
        }
        let now = self.elapsed_ms();
        if now.saturating_sub(self.last_inspect.load(Ordering::Relaxed)) < ALIVE_INTERVAL_MS {
            return true;
        }
        self.last_inspect.store(now, Ordering::Relaxed);
        if self.window.inspect(&self.target).is_err() {
            self.gone.store(true, Ordering::SeqCst);
            return false;
        }
        true
    }

    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }

    /// 窗口当前信息（标题、客户区……）。
    pub fn inspect(&self) -> Result<WindowInfo, String> {
        self.window
            .inspect(&self.target)
            .map_err(|e| format!("游戏窗口不可用：{e}"))
    }

    /// 取景区域：客户区和它所在显示器的交集（窗口没跨屏时就是整个客户区）。截图与“窗口比例 →
    /// 屏幕”用同一个区域，所以跨屏的窗口截到的是主要那块屏上的部分，点的也落在那一块里。
    pub fn view_rect(&self) -> Result<PhysicalRect, String> {
        let info = self.inspect()?;
        let client = info.client_rect.ok_or("拿不到游戏窗口的客户区位置")?;
        if client.width == 0 || client.height == 0 {
            return Err("游戏窗口客户区为空（可能最小化了）".into());
        }
        Ok(info
            .monitor_rect
            .and_then(|monitor| kotone_core::tools::capture_view(&client, &monitor))
            .unwrap_or(client))
    }

    /// 截游戏的取景区域（调用方先确认它在前台）：跨屏只截主要那块屏上的部分，超过 4K 像素
    /// 等比缩小（图里的比例仍对应整个取景区域）。纯色画面按独占全屏报错。
    /// 返回（图像，取景区域的屏幕物理位置，截图提示）。
    pub fn capture_view(&self) -> Result<(RgbaImage, PhysicalRect, Vec<String>), String> {
        // 地基的截屏（ADR 058：只有一条路）
        let capture = self.window.capture_view(&self.target)?;
        let image = capture.image;
        if image
            .warnings
            .iter()
            .any(|w| w.code == kotone_platform_windows::window_tools::WARNING_UNIFORM_PIXELS)
        {
            return Err("截到的是纯色画面，游戏可能是独占全屏：请改成无边框窗口".into());
        }
        let notes = image
            .warnings
            .iter()
            .filter(|w| {
                matches!(
                    w.code.as_str(),
                    kotone_platform_windows::window_tools::WARNING_PARTIAL_VIEW
                        | kotone_platform_windows::window_tools::WARNING_DOWNSCALED
                )
            })
            .map(|w| w.message.clone())
            .collect();
        let rgba =
            RgbaImage::new(image.width, image.height, image.rgba).map_err(|e| e.to_string())?;
        Ok((rgba, capture.view, notes))
    }

    /// 截游戏的取景区域，只要图像（见 [`capture_view`](Self::capture_view)）。
    pub fn capture(&self) -> Result<RgbaImage, String> {
        Ok(self.capture_view()?.0)
    }

    /// 窗口比例（0–1，相对取景区域，和截图一致）→ 屏幕物理像素（按当前位置）。
    pub fn screen_point(&self, x: f64, y: f64) -> Result<(i32, i32), String> {
        Ok(ratio_to_screen(&self.view_rect()?, x, y))
    }

    /// 屏幕物理像素上最上层可点的窗口属于哪个进程。
    pub fn process_at(&self, x: i32, y: i32) -> Option<u32> {
        self.window.process_at(x, y)
    }

    pub fn key_known(&self, keys: &str) -> bool {
        self.hands.key_known(keys)
    }

    /// 发一个不用记账的事件（按一下、打字、移动、点、滚）。
    pub fn send(&self, input: Input) -> Result<(), String> {
        self.hands.send(input)
    }

    /// 按下一个键并记账（收尾时由 [`release_all`](Self::release_all) 松开）。
    pub fn key_down(&self, key: &str) -> Result<(), String> {
        self.hands.key_down(key)
    }

    pub fn key_up(&self, key: &str) -> Result<(), String> {
        self.hands.key_up(key)
    }

    pub fn mouse_down(&self, button: Button) -> Result<(), String> {
        self.hands.mouse_down(button)
    }

    pub fn mouse_up(&self, button: Button) -> Result<(), String> {
        self.hands.mouse_up(button)
    }

    /// 松开所有按住的键与鼠标键。
    pub fn release_all(&self) {
        self.hands.release_all();
    }

    /// 拿着输入锁的这一次里做 `f`：期间的按键都经它，锁被收回时统一松开按着的、之后再按都失败（ADR 060）。
    pub fn with_lease<T>(&self, lease: &Arc<Lease>, f: impl FnOnce() -> T) -> T {
        self.hands.with_lease(lease, f)
    }
}

/// 窗口比例 → 区域内的屏幕物理像素（不越出区域；区域一般是 [`GameSession::view_rect`]）。
pub fn ratio_to_screen(rect: &PhysicalRect, x: f64, y: f64) -> (i32, i32) {
    kotone_core::tools::view_ratio_to_screen(rect, x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_maps_inside_the_client_area() {
        let rect = PhysicalRect {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        };
        assert_eq!(ratio_to_screen(&rect, 0.0, 0.0), (100, 50));
        assert_eq!(ratio_to_screen(&rect, 0.5, 0.5), (500, 350));
        assert_eq!(ratio_to_screen(&rect, 1.0, 1.0), (899, 649));
        assert_eq!(ratio_to_screen(&rect, -3.0, 9.0), (100, 649));
    }
}
