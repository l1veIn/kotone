//! 屏幕标注（ADR 074 第 2 期，`overlay.draw` / `overlay.clear`）：桌面那一半。参数、换算、上限、TTL 的规则在
//! `kotone_core::overlay::draw`（[`Board`]）；这里量显示器和游戏窗口、把画板上的图形发给穿透层（`kotone://overlay-annotations`）、
//! 到点拿掉。
//!
//! - **只在变的时候重画**：画、清、到点拿掉时把整份发给穿透层一次（[`publish`]）；页面只在收到时重画 SVG，不跑动画循环。
//!   页面自己也照每个图形的到点时间拿掉（漏了事件也不会一直留着）。
//! - **空了就隐藏**：画板空了、弹幕也没在飘，穿透层隐藏（[`super::set_layer`]）。
//! - **画在哪**：穿透层铺满前台窗口（游戏）所在的那块屏（和弹幕同一个窗口、同一块屏）；`game` 坐标照前台窗口的取景区域
//!   （ADR 060 `GameSession::view_rect` 的同一块）。
//! - **画不了**：游戏独占全屏（桌面透明窗在上面看不到，ADR 074 风险一节）、上限、太快、全压在避让区上——返回原因。
//! - **“停下”**：覆盖层的 `clear_transient()` 经 [`Annotations::clear_all`] 一次全清。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use kotone_core::catalog::Caller;
use kotone_core::overlay::draw::{self, Board, Frames, Mark};
use kotone_core::overlay::{Layer, Space};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

/// 发给穿透层的事件：屏上全部的标注（[`Mark`] 的数组，空 = 全没了）。
pub const EVENT: &str = "kotone://overlay-annotations";

/// 画板（全进程一份，在 [`super::Overlay`] 里）。
#[derive(Default)]
pub struct Annotations {
    board: Mutex<Board>,
    /// 到点定时器的代数（新的作废旧的）。
    timer: AtomicU64,
}

impl Annotations {
    /// 全清（“停下”）：返回清掉了几个。
    pub fn clear_all(&self) -> usize {
        self.board.lock().unwrap().clear_all()
    }

    /// 屏上的全部。
    pub fn marks(&self) -> Vec<Mark> {
        self.board.lock().unwrap().marks()
    }

    /// 画一组（规则在 [`Board::draw`]）。
    pub fn draw(
        &self,
        caller: &Caller,
        args: &draw::DrawArgs,
        planned: draw::Planned,
        now: u64,
    ) -> Result<draw::Drawn, String> {
        self.board.lock().unwrap().draw(
            caller,
            args.key.clone(),
            planned,
            &args.color,
            args.ttl_ms,
            now,
        )
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

fn state(app: &AppHandle) -> Option<tauri::State<'_, super::Overlay>> {
    app.try_state::<super::Overlay>()
}

/// `overlay.draw`：`caller` 画一组（伙伴的内置动作、程序里的 `draw{}`）。返回 [`draw::Drawn`]（key、画上几个、截掉几个、
/// 避让区里没画的几个）。
pub fn draw(app: &AppHandle, caller: &Caller, args: &Value) -> Result<Value, String> {
    draw_checked(app, caller, args).inspect_err(|reason| {
        kotone_core::log::log(&format!("覆盖层：{} 的标注没画：{reason}", caller.label()));
    })
}

fn draw_checked(app: &AppHandle, caller: &Caller, args: &Value) -> Result<Value, String> {
    let args = draw::parse(args)?;
    if super::exclusive_fullscreen() {
        return Err(
            "游戏独占全屏时画不了标注（桌面上的透明窗口盖不到独占全屏的游戏）：请切换为无边框全屏或窗口化".into(),
        );
    }
    let overlay = state(app).ok_or("覆盖层还没准备好")?;
    let window = app
        .get_webview_window(super::PASSTHROUGH)
        .ok_or("覆盖层窗口不可用")?;
    let monitor = super::cover_foreground_monitor(&window)?.ok_or("量不到游戏所在的显示器")?;
    window
        .set_ignore_cursor_events(true)
        .map_err(|e| e.to_string())?;
    // `game` 坐标：和 `game.look` 同一个判断、同一块取景区域（前台是 Kotone 自己、没有前台窗口时说原因）
    let game = match args.space {
        Space::Game => {
            let view = crate::foundation::computer::foreground_game_view()?;
            Some(kotone_core::overlay::layout::Rect::at(
                view.x,
                view.y,
                (view.width as i32, view.height as i32),
            ))
        }
        Space::Screen => None,
    };
    let frames = Frames {
        screen: monitor.rect,
        game,
        scale: monitor.scale,
    };
    let avoid = super::avoid_rects(app, &monitor);
    let planned = draw::plan(&args, &frames, &avoid)?;
    let drawn = overlay.annotations.draw(caller, &args, planned, now_ms())?;
    if drawn.truncated > 0 || drawn.skipped > 0 {
        kotone_core::log::log(&format!(
            "覆盖层：{} 的标注截掉 {} 个（超过同时在屏的上限）、避让区里没画 {} 个",
            caller.label(),
            drawn.truncated,
            drawn.skipped
        ));
    }
    publish(app);
    serde_json::to_value(drawn).map_err(|e| e.to_string())
}

/// `overlay.clear`：清掉 `caller` 自己画的（给 `key` 只清那一组）。返回 `{cleared}`。
pub fn clear(app: &AppHandle, caller: &Caller, args: &Value) -> Result<Value, String> {
    let key = draw::parse_clear(args)?;
    let cleared = clear_own(app, caller, key.as_deref());
    Ok(json!({"cleared": cleared}))
}

/// 清掉 `caller` 自己画的，返回清掉了几个（程序里的 `clear()` 直接用）。
pub fn clear_own(app: &AppHandle, caller: &Caller, key: Option<&str>) -> usize {
    let Some(overlay) = state(app) else {
        return 0;
    };
    let cleared = overlay.annotations.board.lock().unwrap().clear(caller, key);
    if cleared > 0 {
        publish(app);
    }
    cleared
}

/// 把屏上的全部发给穿透层、按有没有内容显示 / 隐藏穿透层、排下一次到点。
pub(super) fn publish(app: &AppHandle) {
    let Some(overlay) = state(app) else {
        return;
    };
    let marks = overlay.annotations.marks();
    let _ = app.emit_to(super::PASSTHROUGH, EVENT, &marks);
    super::set_layer(app, Layer::Annotations, !marks.is_empty());
    schedule(app);
}

/// 排下一次到点（新的作废旧的；空了不排）。
fn schedule(app: &AppHandle) {
    let Some(overlay) = state(app) else {
        return;
    };
    let generation = overlay.annotations.timer.fetch_add(1, Ordering::SeqCst) + 1;
    let Some(deadline) = overlay.annotations.board.lock().unwrap().next_deadline() else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(
            deadline.saturating_sub(now_ms()),
        ))
        .await;
        let Some(overlay) = state(&app) else {
            return;
        };
        if overlay.annotations.timer.load(Ordering::SeqCst) != generation {
            return;
        }
        let expired = overlay.annotations.board.lock().unwrap().expire(now_ms());
        if expired {
            publish(&app);
        } else {
            schedule(&app);
        }
    });
}

/// 页面刚加载好：拿屏上现在的（窗口第一次建的时候，事件可能比页面先到）。
#[tauri::command]
pub fn get_overlay_annotations(app: AppHandle) -> Vec<Mark> {
    state(&app).map_or_else(Vec::new, |o| o.annotations.marks())
}
