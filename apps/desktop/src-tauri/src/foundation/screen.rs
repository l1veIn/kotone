//! 地基·看：截屏只有一条路（ADR 058 第 2 期，能力目录里的 `screen.capture`）。以前有三处各自截：自动化和 `game.look` 的
//! 游戏会话（`computer/session.rs`）、玩家开口那一刻和读聊天（`companion.rs`）、工具服务的 `screen.capture`，现在都从这里截。
//!
//! - 都是 GDI 截前台窗口的客户区（[`GdiForegroundCapturer`]），只截这个窗口、要它在前台，复制后再核对一次；
//! - Kotone 自己用的（游戏会话、开口那一刻、读聊天；`game.look` 是在它上面加编号元素的那一层）是“取景”：跨屏只截主要那块屏上
//!   的部分、超过 [`MAX_CAPTURE_PIXELS`] 等比缩小（[`view`]、[`foreground`]）；
//! - 外部 Agent 的 `screen.capture`（工具服务经 [`ScreenCapturer`] 调到这里）照旧严格：跨屏、太大直接拒绝，不裁不缩，
//!   截图的坐标和窗口一一对应（`docs/tool-service.md`）。
//!
//! **短窗帧复用**（收尾小修 11g，锚点第二层“听和看”的“OCR 统一调度”）：Kotone 自己的取景（[`view`]）经 [`FrameCache`]。
//! 同一个前台窗口、窗口现在的客户区和取景和截到的那一帧自己的一样、离上一次截不到 [`FRAME_REUSE`]，就不再截，直接给上一帧的
//! 副本（各自裁自己要的那块）；窗口换了、尺寸或位置变了、不在前台了、超过时窗、Kotone 自己发了按键鼠标（[`input_sent`]）就重新截。
//! 同时来的几个只截一次（排在截屏那把锁后面，轮到时先看前一个刚截的）；截屏时不拿着放帧的那把锁，Kotone 发按键鼠标
//! 只给锁外的代数加一，不会被正在进行的截屏挡住（第三批审查）。没人截的时候什么都不做：没有常驻线程、没有循环；一帧留着最多
//! [`FRAME_REUSE`]，到点由一个一次性的小线程放掉（不留大图）。外部 Agent 的 `screen.capture`（[`ScreenCapturer`]）不经它。

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kotone_core::tools::{
    CaptureBackendInfo, CapturedImage, PhysicalRect, ViewCapture, WindowCapturer, WindowIdentity,
    WindowInfo, WindowObserver, WindowToolError,
};
use kotone_platform_windows::window_tools::{GdiForegroundCapturer, WindowsWindowObserver};

/// Kotone 自己截图的像素上限（4K）：超过就等比缩小。
pub const MAX_CAPTURE_PIXELS: u64 = 3840 * 2160;

/// 一帧能给后来的调用方用多久。200 毫秒：一次 GDI 截 1080p 客户区加复制要十几到几十毫秒，几个调用方（三选一的截字、
/// 自动化的 `ocr()` / `color_at`、她的 `game.look`、开口那一刻的截图）同时来时一般前后差不到这么多；游戏画面 200 毫秒里
/// 变不了多少（卡片、聊天、血条这些字都比这慢），而人看的反应时间也在这个量级。更长就可能拿到已经过时的画面（这一次的按键
/// 已经生效了），更短就碰不到一起。Kotone 自己发了按键鼠标的话，不管多新都作废（[`input_sent`]）。
pub const FRAME_REUSE: Duration = Duration::from_millis(200);

/// 截图这一边（真的接 GDI；测试用假的、数截了几次）。
pub(crate) trait FrameSource: Send + Sync {
    /// 窗口现在的样子（前台、客户区、所在显示器）。
    fn inspect(&self, identity: &WindowIdentity) -> Result<WindowInfo, String>;
    /// 真的截一次（地基的取景）。
    fn capture(&self, identity: &WindowIdentity) -> Result<ViewCapture, String>;
}

/// 可选截屏护盾钩子：应用启动时由 `lib.rs` 注入覆盖层临时屏蔽逻辑，避免 `kotone_lib` 单测链接 `tauri::WebviewWindow` / `comctl32 v6`。
type CaptureShieldFn = fn() -> Box<dyn Send>;
static CAPTURE_SHIELD: OnceLock<CaptureShieldFn> = OnceLock::new();

/// 启动时登记截屏前临时屏蔽覆盖层的钩子。
pub fn set_capture_shield(f: CaptureShieldFn) {
    let _ = CAPTURE_SHIELD.set(f);
}

/// 真的截图。
struct Gdi;

impl FrameSource for Gdi {
    fn inspect(&self, identity: &WindowIdentity) -> Result<WindowInfo, String> {
        WindowsWindowObserver
            .inspect(identity)
            .map_err(|e| e.to_string())
    }

    fn capture(&self, identity: &WindowIdentity) -> Result<ViewCapture, String> {
        let _shield = CAPTURE_SHIELD.get().map(|f| f());
        GdiForegroundCapturer
            .capture_foreground_view(identity, MAX_CAPTURE_PIXELS)
            .map_err(|e| format!("截图失败：{e}"))
    }
}

/// 一帧是谁的、截到的取景什么样：窗口现在还是这样才能复用。存的时候用截到的那一帧自己的几何（客户区、取景），
/// 比的时候用窗口现在的样子（[`FrameKey::now`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameKey {
    identity: WindowIdentity,
    client: PhysicalRect,
    view: PhysicalRect,
}

impl FrameKey {
    /// 窗口现在的样子：要在前台、能截（和真截时同一个判断），不然不复用。
    fn now(info: &WindowInfo) -> Option<Self> {
        let view = kotone_platform_windows::window_tools::view_rect(info).ok()?;
        Some(Self {
            identity: info.identity,
            client: info.client_rect?,
            view,
        })
    }

    /// 截到的这一帧自己的几何；身份用比对时那一份（`now` 里 `inspect` 查到的，调用方传进来的可能缺进程启动时间，
    /// 第三批复审）。
    fn of(now: &FrameKey, capture: &ViewCapture) -> Self {
        Self {
            identity: now.identity,
            client: capture.image.client_rect,
            view: capture.view,
        }
    }
}

struct Frame {
    key: FrameKey,
    at: Instant,
    /// 截之前读到的代数（[`FrameCache::generation`]）：和现在的不一样就作废。
    generation: u64,
    capture: ViewCapture,
}

#[derive(Default)]
struct Slot {
    frame: Option<Frame>,
    /// 放帧的小线程已经在等了。
    janitor: bool,
}

/// 短窗帧复用（见模块说明）。
///
/// 两把锁、一个计数：`slot` 只在看 / 换留着的那一帧时拿一下，截屏时不拿；`capturing` 在截屏的整个过程里拿着，同时来的
/// 几个排在它后面、轮到时先看看前一个刚截的能不能用（只截一次）；`generation` 是锁外的计数，Kotone 发按键鼠标
/// （[`input_sent`]）只给它加一，不等任何锁，所以不会被正在进行的截屏挡住。复用前、存帧前各比一次代数。
pub(crate) struct FrameCache {
    source: Arc<dyn FrameSource>,
    reuse: Duration,
    slot: Arc<Mutex<Slot>>,
    capturing: Mutex<()>,
    /// 第几代：Kotone 发了按键鼠标就加一，之前截的（包括正在截的）都不留、不复用。
    generation: AtomicU64,
    /// 真的截了几次（测试和粗测用）。
    captures: AtomicUsize,
}

impl FrameCache {
    pub(crate) fn new(source: Arc<dyn FrameSource>, reuse: Duration) -> Self {
        Self {
            source,
            reuse,
            slot: Arc::new(Mutex::new(Slot::default())),
            capturing: Mutex::new(()),
            generation: AtomicU64::new(0),
            captures: AtomicUsize::new(0),
        }
    }

    /// 取这个窗口的一帧：能复用就给上一帧的副本，不能就截一次（同时来的只截一次）。
    /// 结果和直接截一模一样（同一个取景，错也是同样的错）；截失败的不留。
    pub(crate) fn view(&self, identity: &WindowIdentity) -> Result<ViewCapture, String> {
        let key = self
            .source
            .inspect(identity)
            .ok()
            .and_then(|info| FrameKey::now(&info));
        if let Some(hit) = self.reusable(key) {
            return Ok(hit);
        }
        let _capturing = self.capturing.lock().unwrap();
        // 排在别人后面的：前一个刚截的也许就能用
        if let Some(hit) = self.reusable(key) {
            return Ok(hit);
        }
        // 旧的不要了（换了窗口、过了时窗、作废了）：先放掉再截，不同时拿着两张大图
        self.slot.lock().unwrap().frame = None;
        let generation = self.generation.load(Ordering::SeqCst);
        self.captures.fetch_add(1, Ordering::SeqCst);
        // 截的时候不拿 slot：发按键（invalidate）、放帧的小线程都不用等它
        let capture = self.source.capture(identity)?;
        if let Some(now) = key {
            let mut slot = self.slot.lock().unwrap();
            // 存帧前再比一次代数：截的过程中 Kotone 发了按键鼠标，这一帧不留
            if self.generation.load(Ordering::SeqCst) == generation {
                slot.frame = Some(Frame {
                    key: FrameKey::of(&now, &capture),
                    at: Instant::now(),
                    generation,
                    capture: capture.clone(),
                });
                self.release_later(&mut slot);
            }
        }
        Ok(capture)
    }

    /// 留着的那一帧能不能给：窗口还是截到时的样子、没过时窗、代数没变。
    fn reusable(&self, key: Option<FrameKey>) -> Option<ViewCapture> {
        let key = key?;
        let slot = self.slot.lock().unwrap();
        let frame = slot.frame.as_ref()?;
        let fresh = frame.key == key
            && frame.at.elapsed() < self.reuse
            && frame.generation == self.generation.load(Ordering::SeqCst);
        fresh.then(|| frame.capture.clone())
    }

    /// Kotone 自己发了按键鼠标：之前截的（包括正在截的）都作废。只给代数加一，不等锁；`slot` 这会儿空着就顺手把帧放掉，
    /// 正被别人拿着就不等（那一帧代数不对，不会再给出去，到点由放帧的小线程放掉）。
    pub(crate) fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut slot) = self.slot.try_lock() {
            slot.frame = None;
        }
    }

    /// 到点放掉留着的帧：一个一次性的小线程（已经有一个在等就不再开），放完就退出。
    fn release_later(&self, slot: &mut Slot) {
        if slot.janitor {
            return;
        }
        slot.janitor = true;
        let (shared, reuse) = (self.slot.clone(), self.reuse);
        let spawned = std::thread::Builder::new()
            .name("kotone-frame-release".into())
            .spawn(move || loop {
                let wait = {
                    let mut slot = shared.lock().unwrap();
                    match slot.frame.as_ref().map(|f| f.at.elapsed()) {
                        Some(age) if age < reuse => reuse - age,
                        _ => {
                            slot.frame = None;
                            slot.janitor = false;
                            return;
                        }
                    }
                };
                std::thread::sleep(wait);
            });
        if spawned.is_err() {
            // 开不了线程：不留这一帧（宁可下次重截）
            slot.janitor = false;
            slot.frame = None;
        }
    }

    /// 现在留着一帧吗（测试用）。
    #[cfg(test)]
    fn holding(&self) -> bool {
        self.slot.lock().unwrap().frame.is_some()
    }

    /// 真的截了几次（测试用）。
    #[cfg(test)]
    pub(crate) fn captures(&self) -> usize {
        self.captures.load(Ordering::SeqCst)
    }
}

/// 全进程共用的那一份（第一次截图时才建）。
static FRAMES: OnceLock<FrameCache> = OnceLock::new();

fn frames() -> &'static FrameCache {
    FRAMES.get_or_init(|| FrameCache::new(Arc::new(Gdi), FRAME_REUSE))
}

/// 截这个窗口的取景区域（跨屏只截主要那块屏上的部分，超过上限等比缩小；都写进 `image.warnings`）。
/// 经短窗帧复用（[`FrameCache`]）：同一个窗口 [`FRAME_REUSE`] 内再要，给的是同一帧。
pub fn view(identity: &WindowIdentity) -> Result<ViewCapture, String> {
    frames().view(identity)
}

/// Kotone 自己刚发了按键鼠标（全仓库唯一发按键的 `computer::session::WindowsInject` 调）：留着的帧作废，下一次重新截，
/// 免得自动化按了键马上看、看到的还是按之前的画面。
pub fn input_sent() {
    if let Some(frames) = FRAMES.get() {
        frames.invalidate();
    }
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

#[cfg(test)]
#[path = "screen_tests.rs"]
mod tests;
