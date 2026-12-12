//! 弹幕（ADR 061；ADR 074 起是覆盖层穿透层上的 `danmaku` 图层）：从右往左飘的一行字，画在整块屏幕大的透明、点击穿透的
//! 穿透层（[`super::PASSTHROUGH`]）顶上。多轨异步播放，入队即返回。诊断按编号关联投递和前端开始动画的回执。
//!
//! 这里不碰任何业务（谁说的、她的设置）：样子由调用方给（[`Style`]）。穿透层的显隐（这一层有没有内容）、铺在哪块屏、
//! 那条道让开避让区都交给覆盖层（[`super`]）；“停下”经覆盖层的 `clear_transient()` 调 [`clear`] 清屏。原来在
//! `foundation/output/danmaku.rs`（ADR 061 拆出来，ADR 074 并进覆盖层）。

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kotone_core::cancel::CancellationToken;
use kotone_core::overlay::Layer;
use tauri::{AppHandle, Emitter, Manager};

/// 一条弹幕最多留多久（前端飘完会提前收）。
const LIFETIME: Duration = Duration::from_secs(60);
/// 弹幕同时最多几条轨道（从上往下排，避免多条并发重叠）。
pub const MAX_TRACKS: u8 = 4;
/// 同时在屏的弹幕上限（超过时淘汰最早的一条）。
const MAX_ACTIVE: usize = 16;

/// 发给弹幕窗口的一条（`kotone://danmaku`）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DanmakuPresentation {
    id: u64,
    text: String,
    started_at_ms: u64,
    expires_at_ms: u64,
    speed_px_per_sec: u32,
    font_size: u32,
    opacity_percent: u32,
    top_offset_px: u32,
    color: String,
    emote: String,
    /// 第几条轨道（0..MAX_TRACKS，0 = 最上面一条）。
    track: u8,
}

/// 弹幕的样子（速度、字号、不透明度、位置、颜色、表情）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Style {
    pub speed_px_per_sec: u32,
    pub font_size: u32,
    pub opacity_percent: u32,
    pub top_offset_px: u32,
    pub color: String,
    pub emote: String,
}

/// 弹幕的状态（全进程一份，在 [`super::Overlay`] 里）。
#[derive(Default)]
pub struct Danmaku {
    /// 当前在屏的所有弹幕（多轨并发，最多 [`MAX_ACTIVE`] 条）。
    active: Mutex<Vec<DanmakuPresentation>>,
    generation: AtomicU64,
    done: tokio::sync::Notify,
    /// 保留给兼容与单测的槽位控制。
    slot: Slot,
    /// 正在等一条弹幕飘完的数（算“正在输出”）。
    waiting: AtomicUsize,
}

/// 唯一的弹幕位置：一次一条，飘完（或收起）再下一条；清屏时拿着它的那条一起停。不碰窗口，单独测得了。
#[derive(Default)]
pub struct Slot {
    lock: Arc<tokio::sync::Mutex<()>>,
    /// 等着或拿着弹幕位置的（算“正在输出”：以前它们拿着播报锁）。
    holders: Arc<AtomicUsize>,
    /// 拿着弹幕位置的那条：清屏时停。
    current: Mutex<CancellationToken>,
}

/// 拿着弹幕位置（丢掉就让给下一条）。
pub struct SlotGuard {
    _lock: tokio::sync::OwnedMutexGuard<()>,
    _holder: Holder,
    stop: CancellationToken,
}

struct Holder(Arc<AtomicUsize>);

impl Holder {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count.clone())
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Slot {
    /// 等弹幕位置空出来（前一条飘完）。`cancel` 取消就不等了。
    pub async fn take(&self, cancel: &CancellationToken) -> Result<SlotGuard, String> {
        let holder = Holder::new(&self.holders);
        let lock = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("提醒已取消".into()),
            lock = self.lock.clone().lock_owned() => lock,
        };
        let stop = CancellationToken::default();
        *self.current.lock().unwrap() = stop.clone();
        Ok(SlotGuard {
            _lock: lock,
            _holder: holder,
            stop,
        })
    }

    /// 清屏：拿着弹幕位置的那条停下（它收起自己的弹幕、让出位置）。
    pub fn clear(&self) {
        self.current.lock().unwrap().cancel();
    }

    /// 有等着或拿着弹幕位置的。
    pub fn busy(&self) -> bool {
        self.holders.load(Ordering::SeqCst) != 0
    }
}

impl SlotGuard {
    /// 清屏时取消。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn stop_token(&self) -> &CancellationToken {
        &self.stop
    }

    /// 在这个位置上显示一条（清屏以后不再显示）。
    #[allow(dead_code)]
    pub fn show(&self, app: &AppHandle, text: &str, style: &Style) -> Result<u64, String> {
        self.stop
            .run_if_active(|| show(app, text, style))
            .ok_or_else(|| "提醒输出已停止".to_string())?
    }

    /// 等这一条飘完：取消、清屏时提前结束（返回原因）。
    #[allow(dead_code)]
    pub async fn wait(
        &self,
        app: &AppHandle,
        id: u64,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err("提醒已取消".into()),
            _ = self.stop.cancelled() => Err("提醒输出已停止".into()),
            _ = wait(app, id) => Ok(()),
        }
    }
}

/// 兼容接口：保留给测试验证槽位状态。
#[allow(dead_code)]
pub async fn take_slot(app: &AppHandle, cancel: &CancellationToken) -> Result<SlotGuard, String> {
    let overlay = state(app).ok_or("弹幕不可用")?;
    overlay.danmaku.slot.take(cancel).await
}

fn state(app: &AppHandle) -> Option<tauri::State<'_, super::Overlay>> {
    app.try_state::<super::Overlay>()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 选择最空的一条弹幕轨道（0..MAX_TRACKS）：优先找没有在飘的轨；全占满时挑条数最少且最后一条开始最早的轨。
fn pick_track(active: &[DanmakuPresentation]) -> u8 {
    let mut best_track = 0u8;
    let mut best_key = (usize::MAX, u64::MAX);
    for track in 0..MAX_TRACKS {
        let mut count = 0usize;
        let mut latest_start = 0u64;
        for item in active.iter().filter(|p| p.track == track) {
            count += 1;
            latest_start = latest_start.max(item.started_at_ms);
        }
        let key = (count, latest_start);
        if key < best_key {
            best_key = key;
            best_track = track;
        }
    }
    best_track
}

const FULLSCREEN: &str = "独占全屏游戏无法使用弹幕提醒，请切换为无边框全屏或窗口化，或使用语音提醒";
const CANCELLED: &str = "提醒已取消";

/// 只记内部运行编号和预定义原因。消息、调用方名称、系统错误详情都不进这条日志。
fn diagnostic(run: Option<&str>, via: &'static str, result: &Result<u64, String>) -> String {
    let run = run
        .and_then(|id| id.strip_prefix("run-"))
        .and_then(|id| id.parse::<u64>().ok())
        .map_or_else(|| "-".into(), |n| format!("run-{n}"));
    let status = match result {
        Ok(id) => format!("queued id={id}"),
        Err(e) if e == FULLSCREEN => "blocked reason=exclusive_fullscreen".into(),
        Err(e) if e == CANCELLED => "cancelled".into(),
        Err(e) if e == "弹幕窗口不可用" || e == "弹幕不可用" => {
            "blocked reason=unavailable".into()
        }
        Err(_) => "failed reason=overlay".into(),
    };
    format!("danmaku: run={run} via={via} {status}")
}

/// 立刻发一条弹幕。入队、界面播放、玩家实际看到是三个不同阶段。
pub(crate) fn enqueue(
    app: &AppHandle,
    text: &str,
    style: &Style,
    run: Option<&str>,
    via: &'static str,
) -> Result<u64, String> {
    let result = try_enqueue(app, text, style);
    kotone_core::log::log(&diagnostic(run, via, &result));
    result
}

fn try_enqueue(app: &AppHandle, text: &str, style: &Style) -> Result<u64, String> {
    if super::exclusive_fullscreen() {
        return Err(FULLSCREEN.into());
    }
    let overlay = state(app).ok_or("弹幕不可用")?;
    let window = app
        .get_webview_window(super::PASSTHROUGH)
        .ok_or("弹幕窗口不可用")?;
    let monitor = super::cover_foreground_monitor(&window)?;
    window
        .set_ignore_cursor_events(true)
        .map_err(|e| e.to_string())?;
    let danmaku = &overlay.danmaku;
    let id = danmaku.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let started_at_ms = now_ms();
    let top_offset_px =
        super::lane_offset(app, monitor.as_ref(), style.top_offset_px, style.font_size);
    let snapshot = {
        let mut active = danmaku.active.lock().unwrap();
        active.retain(|p| p.expires_at_ms > started_at_ms);
        while active.len() >= MAX_ACTIVE {
            active.remove(0);
        }
        let track = pick_track(&active);
        active.push(DanmakuPresentation {
            id,
            text: text.to_string(),
            started_at_ms,
            expires_at_ms: started_at_ms + LIFETIME.as_millis() as u64,
            speed_px_per_sec: style.speed_px_per_sec,
            font_size: style.font_size,
            opacity_percent: style.opacity_percent,
            top_offset_px,
            color: style.color.clone(),
            emote: style.emote.clone(),
            track,
        });
        active.clone()
    };
    if let Err(error) = app.emit_to(super::PASSTHROUGH, "kotone://danmaku", &snapshot) {
        hide(app, id);
        return Err(error.to_string());
    }
    super::set_layer(app, Layer::Danmaku, true);
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(LIFETIME).await;
        hide(&handle, id);
    });
    Ok(id)
}

/// 显示一条弹幕（兼容旧入口，直接走多轨非阻塞入队）。
pub fn show(app: &AppHandle, text: &str, style: &Style) -> Result<u64, String> {
    enqueue(app, text, style, None, "stream")
}

/// 收起这一条（已经不在屏上就什么都不做）。注意：先释放 `active` 锁再操作图层与事件，避免锁序风险。
pub fn hide(app: &AppHandle, id: u64) {
    let Some(overlay) = state(app) else {
        return;
    };
    let danmaku = &overlay.danmaku;
    let snapshot = {
        let mut active = danmaku.active.lock().unwrap();
        let before = active.len();
        active.retain(|p| p.id != id);
        if active.len() == before {
            return;
        }
        active.clone()
    };
    if snapshot.is_empty() {
        super::set_layer(app, Layer::Danmaku, false);
        let _ = app.emit_to(
            super::PASSTHROUGH,
            "kotone://danmaku",
            Option::<DanmakuPresentation>::None,
        );
    } else {
        let _ = app.emit_to(super::PASSTHROUGH, "kotone://danmaku", &snapshot);
    }
    danmaku.done.notify_waiters();
}

impl Danmaku {
    /// 清屏的状态那一半（不碰窗口）：清空在屏队列与槽位。
    pub fn clear_slot(&self) {
        self.slot.clear();
    }

    /// 唯一的弹幕位置（测试里拿着它看清屏停没停）。
    #[cfg(test)]
    pub fn slot(&self) -> &Slot {
        &self.slot
    }
}

/// 清屏：收起所有正在飘的弹幕（停止按钮用它；“停下”经覆盖层的 `clear_transient()`）。
pub fn clear(app: &AppHandle) {
    let Some(overlay) = state(app) else {
        return;
    };
    overlay.danmaku.clear_slot();
    hide_current(app);
}

/// 收起当前所有正在飘的弹幕（没有就什么都不做）。返回刚才有没有在飘的。
pub fn hide_current(app: &AppHandle) -> bool {
    let Some(overlay) = state(app) else {
        return false;
    };
    let had_any = {
        let mut active = overlay.danmaku.active.lock().unwrap();
        let had = !active.is_empty();
        active.clear();
        had
    };
    if had_any {
        super::set_layer(app, Layer::Danmaku, false);
        let _ = app.emit_to(
            super::PASSTHROUGH,
            "kotone://danmaku",
            Option::<DanmakuPresentation>::None,
        );
        overlay.danmaku.done.notify_waiters();
    }
    had_any
}

/// 等这一条飘完（或被收起）。
pub async fn wait(app: &AppHandle, id: u64) {
    let Some(overlay) = state(app) else {
        return;
    };
    let danmaku = &overlay.danmaku;
    let _waiting = Waiting::new(danmaku);
    loop {
        // Register before inspecting state so a completion between the check and
        // await cannot be lost (Notify::notify_waiters does not retain a permit).
        let notified = danmaku.done.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if !danmaku.active.lock().unwrap().iter().any(|p| p.id == id) {
            return;
        }
        notified.await;
    }
}

/// 有投递在等弹幕飘完吗（发后即忘的弹幕不再阻塞语音试听与状态判断）。
pub fn busy(app: &AppHandle) -> bool {
    state(app)
        .is_some_and(|o| o.danmaku.slot.busy() || o.danmaku.waiting.load(Ordering::SeqCst) != 0)
}

struct Waiting<'a>(&'a Danmaku);

impl<'a> Waiting<'a> {
    fn new(danmaku: &'a Danmaku) -> Self {
        danmaku.waiting.fetch_add(1, Ordering::SeqCst);
        Self(danmaku)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.waiting.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 只出弹幕：发后即忘（入队即返回，不阻塞调用方，多轨并发飘屏）。
pub async fn deliver(
    app: &AppHandle,
    text: &str,
    style: &Style,
    cancel: &CancellationToken,
    run: Option<&str>,
    via: &'static str,
) -> Result<(), String> {
    if cancel.is_cancelled() {
        kotone_core::log::log(&diagnostic(run, via, &Err(CANCELLED.into())));
        return Err(CANCELLED.into());
    }
    enqueue(app, text, style, run, via).map(|_| ())
}

/// 投递被丢下（取消、停下、调用方不等了）：它显示的那条也收起。
#[allow(dead_code)]
pub struct HideOnDrop {
    pub app: AppHandle,
    pub id: u64,
}

impl Drop for HideOnDrop {
    fn drop(&mut self) {
        hide(&self.app, self.id);
    }
}

#[tauri::command]
pub fn danmaku_started(app: AppHandle, window: tauri::WebviewWindow, id: u64) {
    if window.label() != super::PASSTHROUGH {
        return;
    }
    let Some(overlay) = state(&app) else { return };
    let active = overlay.danmaku.active.lock().unwrap();
    let Some(item) = active.iter().find(|p| p.id == id) else {
        return;
    };
    let elapsed = now_ms().saturating_sub(item.started_at_ms);
    drop(active);
    kotone_core::log::log(&format!(
        "danmaku: id={id} animation_started delay_ms={elapsed}"
    ));
}

#[tauri::command]
pub fn finish_danmaku(app: AppHandle, id: u64) {
    hide(&app, id);
}

#[tauri::command]
pub fn get_danmaku(app: AppHandle) -> Vec<DanmakuPresentation> {
    let Some(overlay) = state(&app) else {
        return Vec::new();
    };
    let now = now_ms();
    let active = overlay.danmaku.active.lock().unwrap();
    active
        .iter()
        .filter(|p| p.expires_at_ms > now)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn diagnostics_link_runs_to_animation_ids_without_logging_private_data() {
        assert_eq!(
            diagnostic(Some("run-303"), "fallback_expired", &Ok(44)),
            "danmaku: run=run-303 via=fallback_expired queued id=44"
        );
        assert!(diagnostic(None, "direct", &Err(FULLSCREEN.into()))
            .ends_with("blocked reason=exclusive_fullscreen"));
        assert_eq!(
            diagnostic(Some("run-1\nprivate"), "direct", &Err("private".into())),
            "danmaku: run=- via=direct failed reason=overlay"
        );
    }

    /// 一次一条：第二条等第一条让出位置；等着的也算“正在输出”；清屏停的是拿着位置的那条；取消就不等了。
    #[tokio::test]
    async fn one_danmaku_at_a_time_and_clear_stops_the_holder() {
        let slot = Arc::new(Slot::default());
        let none = CancellationToken::default();
        assert!(!slot.busy());
        let first = slot.take(&none).await.unwrap();
        assert!(slot.busy());
        let second = {
            let slot = slot.clone();
            tokio::spawn(async move {
                let guard = slot.take(&CancellationToken::default()).await.unwrap();
                guard.stop_token().is_cancelled()
            })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!second.is_finished(), "前一条还在飘：后一条等着");
        slot.clear();
        assert!(
            first.stop_token().is_cancelled(),
            "清屏停的是拿着位置的那条"
        );
        drop(first);
        assert!(!second.await.unwrap(), "下一条拿到的是新的、没被停的位置");
        assert!(!slot.busy());
        // 等着时取消：不等了
        let held = slot.take(&none).await.unwrap();
        let cancel = CancellationToken::default();
        cancel.cancel();
        assert_eq!(slot.take(&cancel).await.err().unwrap(), "提醒已取消");
        drop(held);
        assert!(!slot.busy());
    }

    #[test]
    fn multi_track_picks_empty_track_first_then_least_loaded() {
        let mut active = Vec::new();
        for expected in 0..MAX_TRACKS {
            let track = pick_track(&active);
            assert_eq!(track, expected);
            active.push(DanmakuPresentation {
                id: expected as u64 + 1,
                text: "test".into(),
                started_at_ms: 1_000 + expected as u64 * 100,
                expires_at_ms: 61_000,
                speed_px_per_sec: 160,
                font_size: 32,
                opacity_percent: 100,
                top_offset_px: 120,
                color: "#FFFFFF".into(),
                emote: "none".into(),
                track,
            });
        }
        // All 4 occupied: track 0 started earliest, so it gets picked next.
        assert_eq!(pick_track(&active), 0);
    }
}
