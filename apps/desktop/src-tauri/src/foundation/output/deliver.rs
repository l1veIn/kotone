//! 投递（ADR 061）：把一段话说出来、显示成弹幕——伙伴、自动化、插件、外部 Agent、Kotone 自己的提示都经这里。
//! 说的那一半排地基唯一的说话队列（[`super::speech`]），弹幕那一半用唯一的弹幕位置（覆盖层的 [`crate::foundation::overlay::danmaku`]）。
//! 以前在 `companion/assistant.rs`（投递、插件的话、推送的语音、唤醒应答、试听）。
//!
//! 声音用当前会话的角色的、音量语速照设置（[`super::voice`]）；弹幕的样子、默认回答方式照输出的设置 `output.*`（ADR 061
//! 第 5 期从 `assistant.*` 挪过来）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_core::assistant::TtsEngine;
use kotone_core::cancel::CancellationToken;
use kotone_core::catalog::Caller;
use kotone_core::output::args::Say;
use kotone_core::output::settings::{DanmakuConfig, OutputConfig};
use kotone_core::output::{DeliveryKind, OutputKind, OutputStatus};
use kotone_core::output::{Offer, DEFAULT_URGENCY};
use kotone_core::speech::SpeechRequest;
use tauri::{AppHandle, Manager};

use super::speech::{Granted, SpeechRuntime, Turn, Unspoken};
use super::voice;
use crate::foundation::overlay::danmaku::{self, SlotGuard};

/// 谁要说（决定在说话队列里排哪、能不能被掐掉、多久不用说了）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum By {
    /// 伙伴自己的话（回答、填充话、“交给我”、“没听清”）：排在别人前面，不被别人掐掉，不过期。合成费用记给让她跑这一轮的
    /// 那一方（[`her_caller`]）。
    Her,
    /// 别人：谁说的（合成费用记给它，ADR 067）、来源、多要紧（0–3）、多久以后不用说了（None 不过期）、念不出来 / 过时了
    /// 改不改弹幕（ADR 061 的 `fallback`）。
    Others {
        caller: Caller,
        source: String,
        urgency: u8,
        expires: Option<Duration>,
        fallback: bool,
        key: Option<String>,
    },
}

impl By {
    /// Kotone 自己的瞬时提示（“自动化没能运行”、热键 / 轮盘的结果）：8 秒未轮到自动过期，避免连按堆积成复读机。
    pub fn kotone() -> Self {
        By::Others {
            caller: Caller::Kotone,
            source: "Kotone".into(),
            urgency: DEFAULT_URGENCY,
            expires: Some(Duration::from_secs(8)),
            fallback: true,
            key: None,
        }
    }

    /// 带替换 key 的 Kotone 瞬时提示（同类新提示直接替换队列里未播的旧提示，如快捷轮盘报错）。
    pub fn kotone_keyed(key: impl Into<String>) -> Self {
        By::Others {
            caller: Caller::Kotone,
            source: "Kotone".into(),
            urgency: DEFAULT_URGENCY,
            expires: Some(Duration::from_secs(8)),
            fallback: true,
            key: Some(key.into()),
        }
    }

    /// 别人的一句 `say`（ADR 061 的参数：urgency、expires、fallback）：`caller` 说的，来源写 `source`（[`source_of`]）。
    pub fn say(caller: Caller, source: String, say: &Say) -> Self {
        By::Others {
            caller,
            source,
            urgency: say.urgency,
            expires: Some(say.expires),
            fallback: say.fallback,
            key: None,
        }
    }

    /// 自动化程序里只给了话的 `say()`（ADR 061：缺省 urgency 1、10 秒不用说了、改弹幕）。`caller` 是这条自动化。
    pub fn automation(caller: Caller, name: &str) -> Self {
        Self::say(caller, automation_source(name), &Say::new(""))
    }

    /// 谁说的（记最近的输出用）：她的话算让她跑这一轮的那一方（[`her_caller`]）。
    fn caller(&self) -> Caller {
        match self {
            By::Her => her_caller(),
            By::Others { caller, .. } => caller.clone(),
        }
    }

    /// 排进队列的那一句。只出声、由队列念的别人的话可以合并（`mergeable`）。
    pub(crate) fn offer(&self, text: String, mergeable: bool) -> Offer {
        match self {
            By::Her => Offer::her(text).by(her_caller()),
            By::Others {
                caller,
                source,
                urgency,
                expires,
                fallback,
                key,
            } => {
                let offer = Offer::others(caller.clone(), source.clone(), text, *urgency)
                    .expires(*expires)
                    .fallback(*fallback)
                    .mergeable(mergeable);
                match key {
                    Some(k) => offer.key(k.clone()),
                    None => offer,
                }
            }
        }
    }
}

/// 她现在的话算谁说的（合成费用记给谁，ADR 067）：正在跑的那一轮是谁让她跑的（玩家说的是她自己，自动化 `ask()` 叫她的
/// 是那条自动化，外部 Agent 交给她的是那个外部 Agent）；没有在跑的一轮是她自己。
pub fn her_caller() -> Caller {
    kotone_core::usage::current_turn().map_or_else(Caller::companion, |turn| turn.source)
}

/// 自动化的来源（ADR 061：卡片、说话队列里都写“自动化 · 名字”）。
pub fn automation_source(name: &str) -> String {
    match name.trim() {
        "" => "自动化".into(),
        name => format!("自动化 · {name}"),
    }
}

/// 外部 Agent 的来源（ADR 061：“外部 Agent · Claude”）。
pub fn external_agent_source(name: &str) -> String {
    match name.trim() {
        "" => "外部 Agent".into(),
        name => format!("外部 Agent · {name}"),
    }
}

/// 一个调用方在卡片、说话队列里的来源（ADR 061：“英雄联盟 · …”“自动化 · 连败安慰”“外部 Agent · Claude”）。自动化的名字
/// 由调用方另给（[`automation_source`]：`Caller` 里只有 id）。
pub fn source_of(caller: &kotone_core::catalog::Caller) -> String {
    use kotone_core::catalog::Caller;
    match caller {
        Caller::ExternalAgent { name, .. } => external_agent_source(name),
        Caller::Plugin { id } => format!("插件 · {id}"),
        Caller::Automation { id, .. } => automation_source(id),
        Caller::Companion { .. } => "伙伴".into(),
        Caller::Player | Caller::Kotone => "Kotone".into(),
    }
}

/// 输出的设置（`output.*`）。
fn config(app: &AppHandle) -> OutputConfig {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .output
        .clone()
}

/// 弹幕的样子（`output.danmaku`）。
pub fn style(config: &DanmakuConfig) -> danmaku::Style {
    danmaku::Style {
        speed_px_per_sec: config.speed_px_per_sec,
        font_size: config.font_size,
        opacity_percent: config.opacity_percent,
        top_offset_px: config.top_offset_px,
        color: config.color.clone(),
        emote: config.emote.clone(),
    }
}

/// 现在的弹幕样子。
fn current_style(app: &AppHandle) -> danmaku::Style {
    style(&config(app).danmaku)
}

fn runtime(app: &AppHandle) -> Result<Arc<SpeechRuntime>, String> {
    super::speech_runtime(app).ok_or_else(|| "说话队列不可用".to_string())
}

/// 向玩家交付一段文字：说出来（排说话队列）和 / 或显示成弹幕，说不出来改弹幕。`kinds` 为空时用默认回答方式
/// （`output.defaultDelivery`）。
/// future 被丢掉时（工具期限、服务关闭）语音停下、弹幕收起。
pub async fn deliver(
    app: &AppHandle,
    text: String,
    kinds: Vec<DeliveryKind>,
    by: By,
) -> Result<Vec<DeliveryKind>, String> {
    deliver_with(app, text, kinds, by, CancellationToken::default()).await
}

/// [`deliver`]，可以从外面停下（程序里的 `say()`，ADR 045 D3）：`cancel` 取消后排队、说话、等弹幕都马上结束，语音停下、
/// 弹幕收起。
pub async fn deliver_with(
    app: &AppHandle,
    text: String,
    kinds: Vec<DeliveryKind>,
    by: By,
    cancel: CancellationToken,
) -> Result<Vec<DeliveryKind>, String> {
    deliver_traced(app, text, kinds, by, cancel, None).await
}

/// 跟随执行记录编号，不把玩家写的自动化名称或播报内容放进投递日志。
pub(crate) async fn deliver_automation(
    app: &AppHandle,
    text: String,
    kinds: Vec<DeliveryKind>,
    by: By,
    cancel: CancellationToken,
    run_id: &str,
) -> Result<Vec<DeliveryKind>, String> {
    deliver_traced(app, text, kinds, by, cancel, Some(run_id)).await
}

async fn deliver_traced(
    app: &AppHandle,
    text: String,
    kinds: Vec<DeliveryKind>,
    by: By,
    cancel: CancellationToken,
    run: Option<&str>,
) -> Result<Vec<DeliveryKind>, String> {
    let delivery = if kinds.is_empty() {
        config(app).default_delivery
    } else {
        kinds
    };
    let use_voice = delivery.contains(&DeliveryKind::Voice);
    let with_danmaku = delivery.contains(&DeliveryKind::Danmaku);
    if !use_voice {
        // 弹幕不排说话队列、也不等待飘完（发后即忘，多轨并发）；记进最近的输出（ADR 073 第 2 期）
        if with_danmaku {
            let shown =
                danmaku::deliver(app, &text, &current_style(app), &cancel, run, "direct").await;
            let status = match &shown {
                Ok(()) => OutputStatus::Delivered,
                Err(_) if cancel.is_cancelled() => OutputStatus::Stopped,
                Err(_) => OutputStatus::Unspoken,
            };
            super::remember(app, OutputKind::Danmaku, by.caller(), &text, status);
            shown?;
        }
        return Ok(delivery);
    }
    let offer = by.offer(text.clone(), !with_danmaku);
    let fallback = offer.fallback;
    let granted = match runtime(app) {
        Ok(runtime) => tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("提醒已取消".into()),
            granted = runtime.take_turn(offer) => granted,
        },
        Err(error) if with_danmaku => Err(Unspoken::Failed(error)),
        Err(error) => return Err(error),
    };
    let display = VoiceDisplay {
        with_danmaku,
        fallback_to_danmaku: fallback,
        run,
    };
    speak_and_show(app, granted, &text, display, &cancel, None).await?;
    Ok(delivery)
}

/// 兼容旧签名：弹幕已改为多轨发后即忘，无需提前占锁阻塞说话队列。
pub async fn reserve_danmaku(
    _app: &AppHandle,
    _kinds: &[DeliveryKind],
    _cancel: &CancellationToken,
) -> Result<Option<SlotGuard>, String> {
    Ok(None)
}

/// 已经拿到了这一轮再交付（她整段念的话：先排到她、再把字显示在气泡上，字和声音一起出来）。
pub async fn deliver_in_turn_mirrored(
    app: &AppHandle,
    turn: Turn,
    _slot: Option<SlotGuard>,
    kinds: Vec<DeliveryKind>,
    mirror_device: Option<String>,
) -> Result<Vec<DeliveryKind>, String> {
    let text = turn.text().to_string();
    let with_danmaku = kinds.contains(&DeliveryKind::Danmaku);
    speak_and_show(
        app,
        Ok(Granted::Turn(turn)),
        &text,
        VoiceDisplay {
            with_danmaku,
            fallback_to_danmaku: true,
            run: None,
        },
        &CancellationToken::default(),
        mirror_device,
    )
    .await?;
    Ok(kinds)
}

/// 排她的一轮（整段念的话先拿到再显示气泡）。
pub async fn her_turn(app: &AppHandle, text: &str) -> Result<Turn, Unspoken> {
    let runtime = runtime(app).map_err(Unspoken::Failed)?;
    runtime.hold(Offer::her(text).by(her_caller())).await
}

/// 排她边生成边念的那一路（字还没来）：轮到了才放出声音。念不出来她自己停（不改弹幕）。
pub async fn her_stream_turn(app: &AppHandle) -> Result<Turn, Unspoken> {
    let runtime = runtime(app).map_err(Unspoken::Failed)?;
    runtime
        .hold(Offer::her("").fallback(false).by(her_caller()))
        .await
}

struct VoiceDisplay<'a> {
    with_danmaku: bool,
    fallback_to_danmaku: bool,
    run: Option<&'a str>,
}

impl VoiceDisplay<'_> {
    /// 语音队列按文字去重，不比较来源或输出方式。即使同文语音已在播，
    /// 这次自动化明确要求的弹幕也可能是这一条消息唯一的屏幕提示。
    fn route_without_turn(&self, reason: &Unspoken) -> Option<&'static str> {
        match reason {
            Unspoken::Stopped => None,
            Unspoken::Refused(kotone_core::output::Refused::Duplicate)
            | Unspoken::Dropped(kotone_core::output::Dropped::Replaced) => {
                (self.with_danmaku && self.run.is_some()).then_some("voice_dedup")
            }
            _ if self.with_danmaku => Some("with_voice_unspoken"),
            _ if self.fallback_to_danmaku && reason.falls_back() => Some(fallback_reason(reason)),
            _ => None,
        }
    }
}

fn fallback_reason(reason: &Unspoken) -> &'static str {
    match reason {
        Unspoken::Cut => "fallback_interrupted",
        Unspoken::TooLate => "fallback_expired",
        Unspoken::Failed(_) => "fallback_voice_error",
        _ => "fallback_queue",
    }
}

/// 说（拿到一轮的话）、发弹幕（发后即忘、不阻塞也不卡住下一条）、说不出来改弹幕（调用方标了 `fallback` 才改，ADR 061）。
async fn speak_and_show(
    app: &AppHandle,
    granted: Result<Granted, Unspoken>,
    own_text: &str,
    display: VoiceDisplay<'_>,
    cancel: &CancellationToken,
    mirror_device: Option<String>,
) -> Result<(), String> {
    let VoiceDisplay {
        with_danmaku,
        fallback_to_danmaku,
        run,
    } = display;
    let style = current_style(app);
    let mut errors = Vec::new();
    let mut fallback = None;
    match granted {
        Err(Unspoken::Stopped) => return Err("提醒输出已停止".into()),
        Err(unspoken) => {
            if !matches!(
                unspoken,
                Unspoken::Refused(kotone_core::output::Refused::Duplicate)
                    | Unspoken::Dropped(kotone_core::output::Dropped::Replaced)
            ) {
                errors.push(format!("语音未完成：{}", unspoken.reason()));
            }
            fallback = display
                .route_without_turn(&unspoken)
                .map(|via| (own_text.to_string(), via));
        }
        Ok(Granted::Merged(rx)) => {
            // 合并进别的一句里一起念：等那句念完（念不出来由领头的那条改弹幕）
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("提醒已取消".into()),
                result = Granted::wait_merged(rx) => result,
            };
            match result {
                Ok(()) => {}
                Err(Unspoken::WithOthers(inner)) if *inner == Unspoken::Stopped => {
                    return Err("提醒输出已停止".into())
                }
                Err(unspoken) => errors.push(format!("语音未完成：{}", unspoken.reason())),
            }
        }
        Ok(Granted::Turn(turn)) => {
            let text = turn.text().to_string();
            if with_danmaku {
                if turn.stop_token().is_cancelled() {
                    return Err("提醒输出已停止".into());
                }
                if let Err(error) = danmaku::enqueue(app, &text, &style, run, "with_voice") {
                    errors.push(error);
                }
            }
            let result = match voice::speaker_and_request(app, &text) {
                Ok((speaker, request)) => {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Err("提醒已取消".into()),
                        result = turn.speak_mirrored(speaker, request, mirror_device) => result,
                    }
                }
                Err(error) => Err(Unspoken::Failed(error)),
            };
            // 说完就让出这一轮（弹幕已异步飘屏，不再傻等飘完）
            turn.finish(&result);
            match result {
                Ok(()) => {}
                Err(Unspoken::Stopped) => return Err("提醒输出已停止".into()),
                Err(unspoken) => {
                    errors.push(format!("语音未完成：{}", unspoken.reason()));
                    if !with_danmaku && fallback_to_danmaku && !cancel.is_cancelled() {
                        fallback = Some((text, fallback_reason(&unspoken)));
                    }
                }
            }
        }
    }
    if let Some((text, reason)) = fallback {
        if let Err(error) = danmaku::deliver(app, &text, &style, cancel, run, reason).await {
            if cancel.is_cancelled() {
                return Err(error);
            }
            errors.push(error);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("；"))
    }
}

/// 马上用弹幕显示一句（边生成边念的回答：声音另外在念，不排说话队列；照以前直接换掉正在飘的那条）。
pub fn show_danmaku(app: &AppHandle, text: &str) {
    if let Err(error) = danmaku::show(app, text, &current_style(app)) {
        kotone_core::log::log(&format!("assistant: 弹幕没能显示：{error}"));
    }
}

/// 唤醒应答（“嗯？/我在”）、通话里的追问：掐掉正在念的话，马上用当前语音说这一句，念完才返回。玩家正在说话时不说
/// （“正在录音，不播应答”）。`before` 由调用方给：先停她边生成边念的回答、再停所有语音引擎（以前的样子）。阻塞，
/// 从普通线程调用；不改弹幕。
///
/// 出错的说法照以前：被停下、被打断、刚好开麦都带“取消”或“正在录音”（通话追问靠它判断玩家是不是抢着说了，
/// [`cut_in_error`]）。
pub fn cut_in(
    app: &AppHandle,
    text: &str,
    before: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    cut_in_mirrored(app, text, None, before)
}

pub fn cut_in_mirrored(
    app: &AppHandle,
    text: &str,
    mirror_device: Option<String>,
    before: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let runtime = runtime(app)?;
    let spoken = super::spoken(app);
    let turn = runtime
        .take_now(Offer::cut_in(text).by(her_caller()), before)
        .map_err(|unspoken| cut_in_error(&unspoken))?;
    let (speaker, request) = voice::speaker_and_request(app, text)?;
    spoken(text);
    let result =
        tauri::async_runtime::block_on(turn.speak_mirrored(speaker, request, mirror_device));
    turn.finish(&result);
    if result.is_ok() {
        spoken(text);
    }
    result.map_err(|unspoken| cut_in_error(&unspoken))
}

/// 唤醒应答、追问没说出来的说法（照以前 `speaker.speak` 的报错）：玩家正在说话是“正在录音”，被停下、被打断、刚好开麦都
/// 带“取消”。
pub fn cut_in_error(unspoken: &Unspoken) -> String {
    match unspoken {
        Unspoken::Stopped | Unspoken::Cut => "播报已取消".into(),
        Unspoken::Failed(error) if error.contains("录音已开始") => {
            "正在录音，应答已取消".into()
        }
        other => other.reason(),
    }
}

fn unspoken_text(unspoken: Unspoken) -> String {
    match unspoken {
        Unspoken::Stopped => "提醒输出已停止".into(),
        other => other.reason(),
    }
}

/// 试听回答方式（设置页）：正在播报（或显示提醒）时不试。照以前不看麦克风（开着麦时语音那一下会报“录音已开始”）。
#[tauri::command]
pub async fn preview_reminder(app: AppHandle, kind: String) -> Result<(), String> {
    const BUSY: &str = "正在执行提醒，请稍后测试";
    if super::busy(&app) {
        return Err(BUSY.into());
    }
    if kind == "danmaku" {
        return danmaku::deliver(
            &app,
            "打野有闪了。",
            &current_style(&app),
            &CancellationToken::default(),
            None,
            "preview",
        )
        .await;
    }
    if kind != "voice" {
        return Err("未知回答方式".into());
    }
    let text = "打野有闪了。该打小龙了。";
    // 玩家点的试听：用她的声音，合成费用记成玩家的（ADR 067）
    let turn = runtime(&app)?
        .take_now(
            Offer::her(text).only_if_idle().by(Caller::Player),
            || Ok(()),
        )
        .map_err(|_| BUSY.to_string())?;
    let engine = voice::engine(&app);
    let started = Instant::now();
    // 试听没声音时要能查：记下用的引擎、花了多久、结果。
    let log_result = |result: &Result<(), String>| {
        kotone_core::log::log(&format!(
            "speech preview: engine={engine:?} took={}ms result={}",
            started.elapsed().as_millis(),
            match result {
                Ok(()) => "played".to_string(),
                Err(e) => format!("error: {e}"),
            }
        ));
    };
    let speaker =
        voice::speaker_for_engine(&app, engine).inspect_err(|e| log_result(&Err(e.clone())))?;
    let result = turn
        .speak(speaker, voice::request(&app, engine, text))
        .await;
    turn.finish(&result);
    let result = result.map_err(unspoken_text);
    log_result(&result);
    result
}

/// 试听一个声音（ADR 048，声音设置页的“试听”）：用这个声音念 `text`，不管现在选的是哪一家。音量、语速照设置。
/// 和“试听语音”一样只在空闲时试，正在播别的就报错；在线声音的结果按声音落盘（`cache::disk::also`），再听不花钱。
pub async fn try_voice(
    app: &AppHandle,
    engine: TtsEngine,
    voice_id: &str,
    text: &str,
) -> Result<(), String> {
    const BUSY: &str = "正在播报，请稍后再试听";
    if super::busy(app) {
        return Err(BUSY.into());
    }
    let turn = runtime(app)?
        .take_now(
            Offer::her(text).only_if_idle().by(Caller::Player),
            || Ok(()),
        )
        .map_err(|_| BUSY.to_string())?;
    let config = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone();
    let speaker = voice::speaker_for_engine(app, engine)?;
    let voice_id = match engine {
        TtsEngine::System => voice_id.trim_start_matches("system/").to_string(),
        _ => voice_id.to_string(),
    };
    let request = SpeechRequest {
        text: text.to_string(),
        voice_id: (!voice_id.is_empty()).then_some(voice_id),
        volume: config.speech_volume,
        rate: config.speech_rate,
    };
    let result = turn.speak(speaker, request).await;
    turn.finish(&result);
    result.map_err(unspoken_text)
}

#[cfg(test)]
mod tests {
    use kotone_core::output::Refused;

    use super::*;

    #[test]
    fn fallback_logs_distinguish_interruption_expiry_and_voice_failure() {
        assert_eq!(fallback_reason(&Unspoken::Cut), "fallback_interrupted");
        assert_eq!(fallback_reason(&Unspoken::TooLate), "fallback_expired");
        assert_eq!(
            fallback_reason(&Unspoken::Failed("private".into())),
            "fallback_voice_error"
        );
    }

    #[test]
    fn voice_dedup_cannot_swallow_an_explicit_automation_danmaku() {
        let mut display = VoiceDisplay {
            with_danmaku: true,
            fallback_to_danmaku: false,
            run: Some("run-3"),
        };
        let duplicate = Unspoken::Refused(Refused::Duplicate);
        assert_eq!(display.route_without_turn(&duplicate), Some("voice_dedup"));
        assert_eq!(
            display.route_without_turn(&Unspoken::Dropped(kotone_core::output::Dropped::Replaced)),
            Some("voice_dedup")
        );
        assert_eq!(
            display.route_without_turn(&Unspoken::TooLate),
            Some("with_voice_unspoken")
        );
        assert_eq!(display.route_without_turn(&Unspoken::Stopped), None);
        display.run = None;
        assert_eq!(display.route_without_turn(&duplicate), None);
        display.with_danmaku = false;
        assert_eq!(display.route_without_turn(&Unspoken::TooLate), None);
        display.fallback_to_danmaku = true;
        assert_eq!(
            display.route_without_turn(&Unspoken::TooLate),
            Some("fallback_expired")
        );
        assert_eq!(display.route_without_turn(&duplicate), None);
    }

    /// 唤醒应答、追问没说出来时的说法照以前：通话追问靠“取消 / 正在录音”判断玩家是不是抢着说了（`voice_ask.rs`），
    /// 唤醒应答靠“取消”判断（`wake.rs`）。
    #[test]
    fn cut_in_errors_read_like_before() {
        let spoke_over = |e: &str| e.contains("取消") || e.contains("正在录音");
        for unspoken in [
            Unspoken::Stopped,
            Unspoken::Cut,
            Unspoken::Refused(Refused::PlayerTalking),
            Unspoken::Failed("播报已取消".into()),
            Unspoken::Failed("录音已开始，已停止语音提醒".into()),
        ] {
            let error = cut_in_error(&unspoken);
            assert!(spoke_over(&error), "{unspoken:?} → {error}");
        }
        assert_eq!(
            cut_in_error(&Unspoken::Refused(Refused::PlayerTalking)),
            "正在录音，不播应答"
        );
        assert!(cut_in_error(&Unspoken::Stopped).contains("取消"));
        assert_eq!(
            cut_in_error(&Unspoken::Failed("语音设备不可用".into())),
            "语音设备不可用"
        );
    }
}
