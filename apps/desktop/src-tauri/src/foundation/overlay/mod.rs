//! 覆盖层（ADR 074，地基·输出）：桌面那一半。纯逻辑在 `kotone_core::overlay`（图层、坐标空间、避让区、摆位、TTL 和限流）。
//!
//! 屏幕上盖在游戏上面的视觉输出都由这里调度，和听觉通道只有一个说话队列（ADR 061）对称：
//!
//! - **穿透层**（窗口 [`PASSTHROUGH`]）：整块屏幕大、透明、点击穿透、不可聚焦的一个窗口，上面按图层叠放——[`danmaku`]
//!   （顶部飘字，ADR 061）、标注（ADR 074 第 2 期）、`media`（预留，0.2.0 不实现）。哪一层有内容记在 [`Overlay`] 里，
//!   全空时隐藏（[`set_layer`]）。窗口的 label 现在还叫 `danmaku`，第 2 期页面升级成 `routes/overlay/` 时一起改。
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

pub mod danmaku;
pub mod floating;
pub mod monitor;

use std::sync::Mutex;

use kotone_core::overlay::layout::{self, Rect};
use kotone_core::overlay::{Layer, Layers, Space};
use tauri::{AppHandle, Manager};

use monitor::Monitor;

/// 穿透层的窗口（`tauri.conf.json` 里的 label）。
pub const PASSTHROUGH: &str = "danmaku";
/// 弹幕那一条有多高（字号的几倍：`Danmaku.svelte` 行高 1.35、表情 1.4em）。
const LANE_EM: f64 = 1.4;
/// 弹幕离屏幕上边最多多远（逻辑像素，和设置 `output.danmaku.topOffsetPx` 的上限一样）。
const MAX_LANE_OFFSET: u32 = 2_160;

/// 覆盖层的状态（全进程一份）。
#[derive(Default)]
pub struct Overlay {
    /// 唯一的弹幕位置和正在飘的那条。
    pub danmaku: danmaku::Danmaku,
    /// 穿透层上哪几层有内容。
    layers: Mutex<Layers>,
}

/// 建好覆盖层。
pub fn init() -> Overlay {
    Overlay::default()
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
pub fn set_layer(app: &AppHandle, layer: Layer, occupied: bool) {
    let empty = {
        let Some(overlay) = state(app) else {
            return;
        };
        let mut layers = overlay.layers.lock().unwrap();
        layers.set(layer, occupied);
        layers.is_empty()
    };
    let Some(window) = app.get_webview_window(PASSTHROUGH) else {
        return;
    };
    if occupied {
        show(&window);
    } else if empty {
        hide(&window);
    }
}

/// 把穿透层铺满前台窗口（游戏）所在的那块屏，返回那块屏（量不到时铺满主屏、返回 None）。
pub fn cover_foreground_monitor(window: &tauri::WebviewWindow) -> Result<Option<Monitor>, String> {
    if let Some(found) = monitor::foreground_nearest() {
        let r = found.rect;
        window
            .set_position(tauri::PhysicalPosition::new(r.left, r.top))
            .map_err(|e| e.to_string())?;
        window
            .set_size(tauri::PhysicalSize::new(
                r.width() as u32,
                r.height() as u32,
            ))
            .map_err(|e| e.to_string())?;
        return Ok(Some(found));
    }
    let primary = window
        .primary_monitor()
        .map_err(|e| e.to_string())?
        .ok_or("无法确定弹幕显示器")?;
    window
        .set_position(*primary.position())
        .map_err(|e| e.to_string())?;
    window
        .set_size(*primary.size())
        .map_err(|e| e.to_string())?;
    Ok(None)
}

/// 前台的游戏（游戏配置 id）：按游戏的避让区、`game` 坐标空间看它。
/// 现在直接读游戏库插件的状态（和 `attention::popup_blocked` 一样）；ADR 069：改成从总线读前台游戏。
fn current_game() -> Option<String> {
    crate::plugins::game_library::games::states()
        .into_iter()
        .find(|s| s.focused)
        .map(|s| s.game)
}

/// 现在要避开的几块（物理像素）：全局的避让区，加上前台游戏的；`game` 空间的按前台游戏窗口的取景区域换算，没有前台游戏时
/// 不算。没设避让区（默认）时直接返回空的，不问系统。
pub fn avoid_rects(app: &AppHandle, monitor: &Monitor) -> Vec<Rect> {
    let config = match app.try_state::<crate::SharedState>() {
        Some(shared) => shared.settings.read().unwrap().output.overlay.clone(),
        None => return Vec::new(),
    };
    if config.is_empty() {
        return Vec::new();
    }
    let game = current_game();
    let zones = config.zones_for(game.as_deref());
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
pub fn clear_transient(app: &AppHandle) {
    danmaku::clear(app);
    floating::clear_transient(app);
}

#[cfg(test)]
mod tests {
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
