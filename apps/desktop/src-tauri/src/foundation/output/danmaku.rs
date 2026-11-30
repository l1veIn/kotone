//! 弹幕（ADR 061）：从右往左飘的一行字，画在整块屏幕大的透明、点击穿透的 `danmaku` 窗口顶上。全局只有一个弹幕位置
//! （[`Slot`]）：投递的弹幕（只出弹幕的、语音 + 弹幕的、说不出来改弹幕的）一次一条、飘完再下一条，照以前。弹幕不出声，
//! 不排说话队列：语音 + 弹幕的那句念完就让出说话队列，弹幕接着飘、占着弹幕位置。她边生成边念时的弹幕
//! （[`show`]）照以前直接换掉正在飘的那条。
//!
//! 这里不碰任何业务（谁说的、她的设置）：样子由调用方给（[`Style`]）。ADR 074 以后收进 `foundation/overlay/`，
//! “停下”经覆盖层的 `clear_transient()` 调 [`clear`] 清屏。

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kotone_core::cancel::CancellationToken;
use tauri::{AppHandle, Emitter, Manager};

/// 一条弹幕最多留多久（前端飘完会提前收）。
const LIFETIME: Duration = Duration::from_secs(60);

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
    top_offset_px: u32,
    color: String,
    emote: String,
}

/// 弹幕的样子（速度、字号、位置、颜色、表情）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Style {
    pub speed_px_per_sec: u32,
    pub font_size: u32,
    pub top_offset_px: u32,
    pub color: String,
    pub emote: String,
}

/// 弹幕的状态（全进程一份，在 [`super::Output`] 里）。
#[derive(Default)]
pub struct Danmaku {
    presentation: Mutex<Option<DanmakuPresentation>>,
    generation: AtomicU64,
    done: tokio::sync::Notify,
    /// 唯一的弹幕位置。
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
    pub fn show(&self, app: &AppHandle, text: &str, style: &Style) -> Result<u64, String> {
        self.stop
            .run_if_active(|| show(app, text, style))
            .ok_or_else(|| "提醒输出已停止".to_string())?
    }

    /// 等这一条飘完：取消、清屏时提前结束（返回原因）。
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

/// 等弹幕位置空出来（语音 + 弹幕的投递在排说话队列以前先拿：字和声音一起出来，前一条弹幕飘完才轮到）。
pub async fn take_slot(app: &AppHandle, cancel: &CancellationToken) -> Result<SlotGuard, String> {
    let output = state(app).ok_or("弹幕不可用")?;
    output.danmaku.slot.take(cancel).await
}

fn state(app: &AppHandle) -> Option<tauri::State<'_, super::Output>> {
    app.try_state::<super::Output>()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 显示一条（换掉正在飘的那条），返回它的编号。独占全屏的游戏上显示不了。
pub fn show(app: &AppHandle, text: &str, style: &Style) -> Result<u64, String> {
    if crate::fullscreen::is_exclusive_fullscreen_active() == Some(true) {
        return Err(
            "独占全屏游戏无法使用弹幕提醒，请切换为无边框全屏或窗口化，或使用语音提醒".into(),
        );
    }
    let output = state(app).ok_or("弹幕不可用")?;
    let window = app.get_webview_window("danmaku").ok_or("弹幕窗口不可用")?;
    position_on_foreground_monitor(&window)?;
    window
        .set_ignore_cursor_events(true)
        .map_err(|e| e.to_string())?;
    let danmaku = &output.danmaku;
    let id = danmaku.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let started_at_ms = now_ms();
    let presentation = DanmakuPresentation {
        id,
        text: text.to_string(),
        started_at_ms,
        expires_at_ms: started_at_ms + LIFETIME.as_millis() as u64,
        speed_px_per_sec: style.speed_px_per_sec,
        font_size: style.font_size,
        top_offset_px: style.top_offset_px,
        color: style.color.clone(),
        emote: style.emote.clone(),
    };
    *danmaku.presentation.lock().unwrap() = Some(presentation.clone());
    if let Err(error) = app.emit_to("danmaku", "kotone://danmaku", &presentation) {
        hide(app, id);
        return Err(error.to_string());
    }
    crate::show_window_no_focus(&window);
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(LIFETIME).await;
        hide(&handle, id);
    });
    Ok(id)
}

/// 收起这一条（已经被换掉了就什么都不做）。
pub fn hide(app: &AppHandle, id: u64) {
    let Some(output) = state(app) else {
        return;
    };
    let danmaku = &output.danmaku;
    let mut presentation = danmaku.presentation.lock().unwrap();
    if presentation.as_ref().map(|p| p.id) != Some(id) {
        return;
    }
    *presentation = None;
    if let Some(window) = app.get_webview_window("danmaku") {
        crate::hide_window(&window);
    }
    let _ = app.emit_to(
        "danmaku",
        "kotone://danmaku",
        Option::<DanmakuPresentation>::None,
    );
    danmaku.done.notify_waiters();
}

/// 清屏：收起正在飘的弹幕，正在等它飘完的只出弹幕的投递一起停（ADR 074 的 `clear_transient()` 用它）。
pub fn clear(app: &AppHandle) {
    let Some(output) = state(app) else {
        return;
    };
    output.danmaku.slot.clear();
    let id = output
        .danmaku
        .presentation
        .lock()
        .unwrap()
        .as_ref()
        .map(|p| p.id);
    if let Some(id) = id {
        hide(app, id);
    }
}

/// 等这一条飘完（或被换掉、收起）。
pub async fn wait(app: &AppHandle, id: u64) {
    let Some(output) = state(app) else {
        return;
    };
    let danmaku = &output.danmaku;
    let _waiting = Waiting::new(danmaku);
    loop {
        // Register before inspecting state so a completion between the check and
        // await cannot be lost (Notify::notify_waiters does not retain a permit).
        let notified = danmaku.done.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if danmaku.presentation.lock().unwrap().as_ref().map(|p| p.id) != Some(id) {
            return;
        }
        notified.await;
    }
}

/// 有投递在等弹幕飘完吗（算“正在输出”：以前它们拿着播报锁）。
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

/// 只出弹幕：占着唯一的弹幕位置（前一条飘完才轮到）、显示、等它飘完。`cancel` 取消或清屏（[`clear`]）时收起。
/// future 被丢掉时也收起。
pub async fn deliver(
    app: &AppHandle,
    text: &str,
    style: &Style,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let slot = take_slot(app, cancel).await?;
    let id = slot.show(app, text, style)?;
    let _shown = HideOnDrop {
        app: app.clone(),
        id,
    };
    slot.wait(app, id, cancel).await
}

/// 投递被丢下（取消、停下、调用方不等了）：它显示的那条也收起。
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
pub fn finish_danmaku(app: AppHandle, id: u64) {
    hide(&app, id);
}

#[tauri::command]
pub fn get_danmaku(app: AppHandle) -> Option<DanmakuPresentation> {
    state(&app)?
        .danmaku
        .presentation
        .lock()
        .unwrap()
        .clone()
        .filter(|p| p.expires_at_ms > now_ms())
}

fn position_on_foreground_monitor(window: &tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let ok = unsafe {
            GetMonitorInfoW(
                MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
        };
        if ok.as_bool() {
            let r = info.rcMonitor;
            window
                .set_position(tauri::PhysicalPosition::new(r.left, r.top))
                .map_err(|e| e.to_string())?;
            window
                .set_size(tauri::PhysicalSize::new(
                    (r.right - r.left) as u32,
                    (r.bottom - r.top) as u32,
                ))
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
    }
    let monitor = window
        .primary_monitor()
        .map_err(|e| e.to_string())?
        .ok_or("无法确定弹幕显示器")?;
    window
        .set_position(*monitor.position())
        .map_err(|e| e.to_string())?;
    window.set_size(*monitor.size()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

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
}
