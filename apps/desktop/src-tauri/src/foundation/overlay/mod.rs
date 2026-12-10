//! 覆盖层（ADR 074，地基·输出）：桌面那一半。纯逻辑在 `kotone_core::overlay`（图层、坐标空间、避让区、摆位、TTL 和限流）。
//!
//! 屏幕上盖在游戏上面的视觉输出都由这里调度，和听觉通道只有一个说话队列（ADR 061）对称：
//!
//! - **穿透层**（窗口 [`PASSTHROUGH`]）：整块屏幕大、透明、点击穿透、不可聚焦的一个窗口，上面按图层叠放——[`danmaku`]
//!   （顶部飘字，ADR 061）、[`annotations`]（屏幕标注 `overlay.draw` / `overlay.clear`，ADR 074 第 2 期）、`media`（预留，
//!   0.2.0 不实现）。页面是 `routes/overlay/`（弹幕轨 + SVG 标注层）。哪一层有内容记在 [`Overlay`] 里，全空时隐藏
//!   （[`set_layer`]）；只在内容变了（画、清、到点、弹幕换一条）时重画，不跑常驻动画循环。
//! - **悬浮窗**（[`floating`]）：可交互的角窗（点卡片按钮、点 ×、拖动、在小窗打字，不能全穿透），覆盖层体系下的交互子窗。
//! - **显隐**（[`show`]、[`hide`]、[`hidden`]）：显示一律不抢焦点（`window.rs` 的 `SW_SHOWNA`，窗口建的时候
//!   `focus: false`）。游戏独占全屏、演示模式时悬浮窗不显示（[`hidden`]，即 `attention::floating_hidden`）；独占全屏时弹幕
//!   显示不了、报错叫玩家换无边框（[`exclusive_fullscreen`]）。这是不注入游戏进程、守反作弊红线的取舍：桌面透明窗在
//!   独占全屏的游戏上看不到，退回语音；玩家用无边框窗口就看得到。
//! - **在哪块屏、避开哪里**（[`monitor`]、[`avoid_rects`]）：游戏（前台窗口）在哪块屏就在哪块屏。避让区（`output.overlay`，
//!   全局的加上前台游戏的）换算成那块屏上的物理像素：悬浮窗没拖过、贴着角时让开（拖过的照玩家放的位置，不挪），
//!   弹幕那条道让开。没有避让区（默认）时和以前一模一样，也不多问系统一次。
//! - **“停下”**（ADR 062 第 1 件）：[`clear_transient`] 一次清掉弹幕和穿透层上的标注；悬浮窗不强行收起玩家正在拖、
//!   正在打字的，只收起临时的气泡（[`floating::clear_transient`]）。

pub mod annotations;
pub mod danmaku;
pub mod floating;
pub mod media;
pub mod monitor;
pub mod radial;

use std::sync::{Mutex, OnceLock};

use kotone_core::overlay::layout::{self, Rect};
use kotone_core::overlay::{Layer, Layers, OverlayConfig, Space};
use tauri::{AppHandle, Manager};

use monitor::Monitor;

static OVERLAY_APP: OnceLock<AppHandle> = OnceLock::new();

/// 启动时登记应用句柄，供地基截图（`foundation/screen.rs`）在需要时短暂对自身截屏隐藏覆盖层。
pub fn attach(app: &AppHandle) {
    let _ = OVERLAY_APP.set(app.clone());
    apply_capture_policy(app);
}

/// 当前是否开启「防录屏隐藏覆盖层」（默认 `false`：允许 OBS 等录屏软件捕捉覆盖层与悬浮窗）。
pub fn hide_from_capture(app: &AppHandle) -> bool {
    app.try_state::<crate::SharedState>()
        .is_some_and(|s| s.settings.read().unwrap().output.overlay.hide_from_capture)
}

/// 当前配置的覆盖层目标显示器（空或 `"auto"` = 跟随前台窗口，`"primary"` = 主屏，或具体设备 ID）。
pub fn monitor_target(app: &AppHandle) -> String {
    app.try_state::<crate::SharedState>()
        .map(|s| s.settings.read().unwrap().output.overlay.monitor.clone())
        .unwrap_or_default()
}

/// 按设置解析覆盖层与悬浮窗应该落到哪块显示器。
pub fn target_monitor(app: &AppHandle) -> Option<Monitor> {
    let target = monitor_target(app);
    monitor::resolve(&target)
}

/// 立即把「防录屏隐藏覆盖层」设置应用到穿透层和悬浮窗。
pub fn apply_capture_policy(app: &AppHandle) {
    let excluded = hide_from_capture(app);
    if let Some(window) = app.get_webview_window(PASSTHROUGH) {
        crate::set_capture_excluded(&window, excluded);
    }
    if let Some(window) = app.get_webview_window(floating::LABEL) {
        crate::set_capture_excluded(&window, excluded);
    }
}

/// 设置页或 Agent 修改 `output.overlay` 后立刻生效（防录屏开关、锁定显示器）。
pub fn settings_changed(app: &AppHandle, old: &OverlayConfig, next: &OverlayConfig) {
    if old.hide_from_capture != next.hide_from_capture {
        apply_capture_policy(app);
    }
    if old.monitor != next.monitor {
        if let Some(window) = app.get_webview_window(PASSTHROUGH) {
            let _ = cover_foreground_monitor(&window);
        }
        floating::floating_reposition(app.clone());
    }
}

/// RAII 守卫：当允许 OBS 捕捉覆盖层时，琴音自己 `game.look` / `screen_text` 截屏瞬间把正在显示的覆盖层/悬浮窗临时设为
/// `WDA_EXCLUDEFROMCAPTURE`，截完立刻恢复 `WDA_NONE`（用户显示器无闪烁，且琴音不会把自己的弹幕/标注认成游戏画面）。
pub struct SelfCaptureGuard {
    windows: Vec<tauri::WebviewWindow>,
}

impl Drop for SelfCaptureGuard {
    fn drop(&mut self) {
        for win in &self.windows {
            crate::set_capture_excluded(win, false);
        }
    }
}

/// 截屏前调用：仅在覆盖层当前允许被录屏且至少有一个覆盖窗口正在显示时短暂屏蔽。
pub fn suspend_for_self_capture() -> SelfCaptureGuard {
    let Some(app) = OVERLAY_APP.get() else {
        return SelfCaptureGuard {
            windows: Vec::new(),
        };
    };
    if hide_from_capture(app) {
        return SelfCaptureGuard {
            windows: Vec::new(),
        };
    }
    let mut masked = Vec::new();
    if has_content(app) {
        if let Some(win) = app.get_webview_window(PASSTHROUGH) {
            if crate::set_capture_excluded_sync(&win, true) {
                masked.push(win);
            }
        }
    }
    if let Some(win) = app.get_webview_window(floating::LABEL) {
        if monitor::shown_rect(&win).is_some() && crate::set_capture_excluded_sync(&win, true) {
            masked.push(win);
        }
    }
    if !masked.is_empty() {
        // 给 DWM 一帧时间完成显示亲和性合成
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    SelfCaptureGuard { windows: masked }
}

/// 穿透层的窗口（`tauri.conf.json` 里的 label）。
pub const PASSTHROUGH: &str = "overlay";
/// 弹幕那一条有多高（字号的几倍：`Danmaku.svelte` 行高 1.35、表情 1.4em）。
const LANE_EM: f64 = 1.4;
/// 弹幕离屏幕上边最多多远（逻辑像素，和设置 `output.danmaku.topOffsetPx` 的上限一样）。
const MAX_LANE_OFFSET: u32 = 2_160;

/// 覆盖层的状态（全进程一份）。
#[derive(Default)]
pub struct Overlay {
    /// 唯一的弹幕位置和正在飘的那条。
    pub danmaku: danmaku::Danmaku,
    /// 屏幕标注的画板。
    pub annotations: annotations::Annotations,
    /// 穿透层现在铺在哪块屏（物理像素）：换了屏，已经画着的标注位置就不对了，清掉（[`cover_foreground_monitor`]）。
    screen: Mutex<Option<Rect>>,
    /// 穿透层上哪几层有内容。
    layers: Mutex<Layers>,
}

/// 建好覆盖层。
pub fn init() -> Overlay {
    Overlay::default()
}

impl Overlay {
    /// “停下”清掉的状态那一半（不碰窗口）：弹幕位置上拿着的那条停下、标注全清。返回清掉了几个标注。
    pub fn clear_transient_state(&self) -> usize {
        self.danmaku.clear_slot();
        self.annotations.clear_all()
    }
}

fn state(app: &AppHandle) -> Option<tauri::State<'_, Overlay>> {
    app.try_state::<Overlay>()
}

/// 显示一个盖在游戏上面的窗口：不抢焦点（`SW_SHOWNA`）。
pub fn show(window: &tauri::WebviewWindow) {
    crate::show_window_no_focus(window);
}

/// 收起一个盖在游戏上面的窗口（和 [`show`] 对称的原始 Win32 路径）。
pub fn hide(window: &tauri::WebviewWindow) {
    crate::hide_window(window);
}

/// 悬浮窗现在不显示的原因（None = 可以显示）：游戏独占全屏、演示模式（`attention::floating_hidden`）。
pub fn hidden() -> Option<&'static str> {
    crate::foundation::attention::floating_hidden()
}

/// 游戏独占全屏：穿透层（弹幕）显示不了。
pub fn exclusive_fullscreen() -> bool {
    crate::foundation::attention::exclusive_fullscreen()
}

/// 穿透层上这一层有没有内容：有内容就显示穿透层（不抢焦点），哪一层都空了就隐藏（不留一个空的透明窗口在游戏上面）。
/// 在 UI 线程回调内重新核对最新 `layers` 状态，消除并发 `set_layer(true)` / `set_layer(false)` 的显隐竞态。
pub fn set_layer(app: &AppHandle, layer: Layer, occupied: bool) {
    {
        let Some(overlay) = state(app) else {
            return;
        };
        overlay.layers.lock().unwrap().set(layer, occupied);
    }
    let Some(window) = app.get_webview_window(PASSTHROUGH) else {
        return;
    };
    let handle = app.clone();
    crate::sync_window_visible(&window, move || {
        state(&handle).is_some_and(|o| !o.layers.lock().unwrap().is_empty())
    });
}

/// 把穿透层铺满目标显示器（按 `output.overlay.monitor` 解析：默认跟随前台窗口，锁定后固定在指定显示器）。
/// 使用 `pos → size → pos` 防止跨 DPI 显示器移动时 `WM_DPICHANGED` 导致尺寸/位置错位；换屏时自动清掉旧屏上的标注。
pub fn cover_foreground_monitor(window: &tauri::WebviewWindow) -> Result<Option<Monitor>, String> {
    if let Some(found) = target_monitor(window.app_handle()) {
        let r = found.rect;
        moved_to(window.app_handle(), r);
        let pos = tauri::PhysicalPosition::new(r.left, r.top);
        let size = tauri::PhysicalSize::new(r.width() as u32, r.height() as u32);
        window.set_position(pos).map_err(|e| e.to_string())?;
        window.set_size(size).map_err(|e| e.to_string())?;
        window.set_position(pos).map_err(|e| e.to_string())?;
        return Ok(Some(found));
    }
    let primary = window
        .primary_monitor()
        .map_err(|e| e.to_string())?
        .ok_or("无法确定弹幕显示器")?;
    let p = *primary.position();
    let s = *primary.size();
    moved_to(
        window.app_handle(),
        Rect::at(p.x, p.y, (s.width as i32, s.height as i32)),
    );
    window.set_position(p).map_err(|e| e.to_string())?;
    window.set_size(s).map_err(|e| e.to_string())?;
    window.set_position(p).map_err(|e| e.to_string())?;
    Ok(None)
}

/// 穿透层要铺到 `rect` 这块屏：和上一次不是同一块，就清掉已经画着的标注。
fn moved_to(app: &AppHandle, rect: Rect) {
    let Some(overlay) = state(app) else {
        return;
    };
    let previous = overlay.screen.lock().unwrap().replace(rect);
    if previous.is_some_and(|p| p != rect) {
        let cleared = overlay.annotations.clear_all();
        if cleared > 0 {
            kotone_core::log::log(&format!(
                "覆盖层：换了一块屏，清掉了画在原来那块屏上的 {cleared} 个标注"
            ));
            annotations::publish(app);
        }
    }
}

/// 穿透层上现在有没有内容（弹幕在飘、有标注）。
pub fn has_content(app: &AppHandle) -> bool {
    state(app).is_some_and(|o| !o.layers.lock().unwrap().is_empty())
}

/// 游戏进了独占全屏（ADR 074“独占全屏时自动隐藏”：桌面透明窗在上面看不到，盖上去 Windows 还可能把游戏最小化）：全屏监视
/// （`compatibility::start_fullscreen_monitor`，只在穿透层有内容时看）一看到就调——标注全清、正在飘的弹幕收起，穿透层跟着藏起来。
pub fn on_exclusive_fullscreen(app: &AppHandle) {
    let cleared = state(app).map_or(0, |o| o.annotations.clear_all());
    danmaku::clear(app);
    radial::clear_transient(app);
    if cleared > 0 {
        annotations::publish(app);
    }
    kotone_core::log::log(&format!(
        "覆盖层：游戏独占全屏，收起弹幕、清掉 {cleared} 个标注"
    ));
}

/// 前台的游戏（游戏 id）：按游戏的避让区、`game` 坐标空间看它。读游戏库的状态（`kotone_core::known_games::foreground`，和
/// `attention::popup_blocked` 一样；ADR 069 第 4 期以前读游戏中心）。
fn current_game() -> Option<String> {
    kotone_core::known_games::foreground()
}

/// 现在要避开的几块（物理像素）：全局的避让区，加上前台游戏的，再加上游戏插件在清单里声明的默认避让区（ADR 065 第 3 期，
/// 插件桥新宿主里的插件；玩家设了同 id 的以玩家的为准）；`game` 空间的按前台游戏窗口的取景区域换算，没有前台游戏时不算。
/// 没设避让区、也没有插件声明（默认）时直接返回空的，不问系统。
pub fn avoid_rects(app: &AppHandle, monitor: &Monitor) -> Vec<Rect> {
    let config = match app.try_state::<crate::SharedState>() {
        Some(shared) => shared.settings.read().unwrap().output.overlay.clone(),
        None => return Vec::new(),
    };
    let defaults = crate::plugins::host::avoid_zones();
    if config.is_empty() && defaults.is_empty() {
        return Vec::new();
    }
    let game = current_game();
    let zones = config.zones_with_defaults(game.as_deref(), &defaults);
    let view = (game.is_some() && zones.iter().any(|z| z.space == Space::Game))
        .then(monitor::foreground_view)
        .flatten();
    layout::avoid_rects(&zones, monitor.rect, view)
}

/// 弹幕离屏幕上边多远（逻辑像素）：设置里的 `offset`，那条道和避让区叠上了就挪到它下面（[`layout::lane_top`]）。
/// 没有避让区、量不到显示器时就是 `offset`。
pub fn lane_offset(app: &AppHandle, monitor: Option<&Monitor>, offset: u32, font_size: u32) -> u32 {
    let Some(monitor) = monitor else {
        return offset;
    };
    let avoid = avoid_rects(app, monitor);
    if avoid.is_empty() {
        return offset;
    }
    let scale = monitor.scale;
    let px = |logical: f64| (logical * scale).round() as i32;
    let top = monitor.rect.top + px(offset as f64);
    let moved = layout::lane_top(
        monitor.rect,
        top,
        px(font_size as f64 * LANE_EM),
        px(layout::GAP),
        &avoid,
    );
    if moved == top {
        return offset;
    }
    ((((moved - monitor.rect.top) as f64) / scale)
        .round()
        .max(0.0) as u32)
        .min(MAX_LANE_OFFSET)
}

/// 覆盖层清掉临时内容（ADR 074 `overlay.clear_transient()`，“停下”第 1 件，ADR 062）：收起正在飘的弹幕（等着飘的只出弹幕的
/// 投递一起停）、清掉穿透层上的标注（ADR 074 第 2 期）；悬浮窗只收起临时的气泡，玩家正在拖、正在打字的不动。
/// 返回清掉了几样（标注几个、正在飘的弹幕、收起的气泡各算一样）：“停下”拿它算停没停到东西（只有这些时说“停下”也算停下了）。
pub fn clear_transient(app: &AppHandle) -> usize {
    let cleared = state(app).map_or(0, |o| o.clear_transient_state());
    let danmaku = danmaku::hide_current(app);
    if cleared > 0 {
        annotations::publish(app);
    }
    let bubble = floating::clear_transient(app);
    let radial = radial::clear_transient(app);
    cleared + usize::from(danmaku) + usize::from(bubble) + usize::from(radial)
}

#[cfg(test)]
mod tests {
    use kotone_core::cancel::CancellationToken;
    use kotone_core::catalog::Caller;
    use kotone_core::overlay::draw;
    use kotone_core::overlay::layout::Rect;

    /// ADR 074 验收：`clear_transient()`（“停下”第 1 件）一次清掉弹幕和标注——弹幕位置上拿着的那条停下（它收起自己的弹幕），
    /// 画板上不管谁画的都清掉；清完新的照常能画。
    #[tokio::test]
    async fn the_stop_clears_danmaku_and_annotations_at_once() {
        let overlay = super::Overlay::default();
        let flying = overlay
            .danmaku
            .slot()
            .take(&CancellationToken::default())
            .await
            .unwrap();
        let frames = draw::Frames {
            screen: Rect::at(0, 0, (1920, 1080)),
            game: None,
            scale: 1.0,
        };
        let shapes = serde_json::json!({"shapes": [
            {"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.2},
            {"type": "arrow", "x1": 0.5, "y1": 0.5, "x2": 0.3, "y2": 0.3}
        ]});
        let program = Caller::Automation {
            id: "a-1".into(),
            author: kotone_core::catalog::caller::Author::Player,
        };
        for caller in [Caller::companion(), program] {
            let args = draw::parse(&shapes).unwrap();
            let planned = draw::plan(&args, &frames, &[]).unwrap();
            overlay
                .annotations
                .draw(&caller, &args, planned, 0)
                .unwrap();
        }
        assert_eq!(overlay.annotations.marks().len(), 4);
        assert_eq!(overlay.clear_transient_state(), 4);
        assert!(flying.stop_token().is_cancelled(), "正在飘的弹幕停下");
        assert!(overlay.annotations.marks().is_empty(), "标注全清");
        drop(flying);
        let args = draw::parse(&shapes).unwrap();
        let planned = draw::plan(&args, &frames, &[]).unwrap();
        overlay
            .annotations
            .draw(&Caller::companion(), &args, planned, 10)
            .unwrap();
        assert_eq!(overlay.annotations.marks().len(), 2);
    }

    /// 覆盖层是地基：`foundation/overlay/` 下的代码（含测试）不引用伙伴（照 `foundation/output` 的同一条）。
    #[test]
    fn overlay_does_not_reach_into_the_companion() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/foundation/overlay");
        let mut files = vec![dir.clone()];
        let mut checked = 0;
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            checked += 1;
            // 拼出来，免得这一行自己被查到
            for needle in [
                concat!("crate::", "companion"),
                concat!("super::super::", "companion"),
            ] {
                assert!(
                    !text
                        .lines()
                        .filter(|l| !l.trim_start().starts_with("//"))
                        .any(|l| l.contains(needle)),
                    "{} 引用了伙伴（{needle}）",
                    path.display()
                );
            }
        }
        assert!(checked >= 6, "只查到 {checked} 个文件");
    }

    /// `foundation/screen_corner.rs` 删掉了（ADR 074：已删语音输入条的 `"overlay"` 槽位和排队逻辑不留；贴角、让开的计算
    /// 并进 `kotone_core::overlay::layout`）。
    #[test]
    fn the_old_corner_queue_is_gone() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(!src.join("foundation/screen_corner.rs").exists());
        assert!(
            !src.join("floating").exists(),
            "悬浮窗挪进了 foundation/overlay/floating/"
        );
        let window = std::fs::read_to_string(src.join("window.rs")).unwrap();
        assert!(!window.contains(concat!("screen_", "corner")));
    }
}
