//! 伙伴的入口：把呼叫来的一句话交给她（或外部 Agent）、文字交给她、呼叫按钮、开麦前后停播和压低音量、停下她正在念的话。
//! 说话排队、投递、弹幕、用谁的声音念（选语音引擎、拼合成请求）都在地基的输出（`foundation/output/`，ADR 061；第 5 期把
//! 声音那一半也挪了过去）。

use std::sync::{Arc, Mutex, RwLock};

use kotone_core::assistant::{AssistantHandler, AssistantPlan, AssistantRequest};
use kotone_core::cancel::CancellationToken;
use kotone_core::settings::Settings;
use kotone_platform_windows::output_volume::OutputVolumeLease;
use kotone_script::schedule::AutomationScheduler;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

pub struct AssistantRuntime {
    pub scheduler: Result<Arc<AutomationScheduler>, String>,
    pub handler: Arc<dyn AssistantHandler>,
    typed_request: Mutex<Option<CancellationToken>>,
    capture_output_volume: Mutex<CaptureOutputVolume>,
}

enum CaptureOutputVolume {
    Open(Option<OutputVolumeLease>),
    Closed,
}

/// 助手入口的请求去向：
/// - 默认交给她（内置琴音 Agent，ADR 014 §4）：立即返回，结果在后台播出；
/// - `assistant.route = agent` 时原文转交外部 Agent（经工具服务发布 `user.request`）。
///
/// 以前 `agent.inGame` 关掉时走旧的单次陪玩（截图 + OCR + 一次大模型调用），ADR 053 退掉了。
///
/// 呼叫（语音）与文字入口都经过这里，因此两者行为一致（0.1.x 的提醒助手退掉了，ADR 052）。
struct RoutingHandler {
    app: AppHandle,
    settings: Arc<RwLock<Settings>>,
}

/// 请求来源：呼叫（唤醒词、呼叫键、呼叫按钮）/ 工具提交 / 其余语音（按会话 ID 前缀区分）。
fn request_source(session_id: &str) -> &'static str {
    if session_id.starts_with("assistant-wake-") {
        "wake"
    } else if session_id.starts_with("assistant-tool-") {
        "tool"
    } else {
        "assistant-voice"
    }
}

impl AssistantHandler for RoutingHandler {
    fn handle(
        &self,
        request: AssistantRequest,
        cancel: CancellationToken,
    ) -> kotone_core::assistant::AssistantFuture<'_> {
        let route = self.settings.read().unwrap().assistant.route;
        if route != kotone_core::assistant::AssistantRoute::Agent {
            return Box::pin(async move {
                if cancel.is_cancelled() {
                    return Err("助手指令已取消".into());
                }
                let message = match request_source(&request.session_id) {
                    "tool" => super::agent::submit_from_assistant(&self.app, request.text, "tool")?,
                    "wake" => match crate::foundation::hearing::wake::take_active_origin(&self.app)
                    {
                        crate::foundation::hearing::wake::WakeOrigin::PlayerMic => {
                            super::agent::submit_from_assistant(
                                &self.app,
                                request.text,
                                "wake-voice",
                            )?
                        }
                        crate::foundation::hearing::wake::WakeOrigin::ChannelShare {
                            processes,
                            permission_mode,
                            mirror_device,
                        } => super::agent::submit_channel_share_from_assistant(
                            &self.app,
                            request.text,
                            processes,
                            permission_mode,
                            mirror_device,
                        )?,
                    },
                    _ => super::agent::submit_from_assistant(&self.app, request.text, "voice")?,
                };
                Ok(AssistantPlan {
                    message,
                    reminders: vec![],
                })
            });
        }
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err("助手指令已取消".into());
            }
            let submitted = crate::exits::tool_service::submit_user_request(
                &self.app,
                &request.text,
                // 外部 Agent 的来源只有三种：唤醒也算语音
                match request_source(&request.session_id) {
                    "wake" => "assistant-voice",
                    other => other,
                },
            )?;
            let id = submitted["requestId"].as_str().unwrap_or_default();
            Ok(AssistantPlan {
                message: format!("已转交 Agent（请求 {id}）"),
                reminders: vec![],
            })
        })
    }
}

pub fn initialize(app: &AppHandle, settings: Arc<RwLock<Settings>>) -> AssistantRuntime {
    // 提醒与程序共用自动化调度器（ADR 013）；0.1.x 的 reminders.json 只读导入一次，不改不删（导入以后在
    // 「自动化」里看得到、能取消，ADR 052）。
    // ADR 045：调度器只剩程序循环，提醒由程序里的 `say()` / `danmaku()` 投递（经地基的输出 `foundation/output/deliver.rs`）。
    let scheduler =
        AutomationScheduler::open(kotone_core::settings::kotone_dir().join("automation-runs.json"));
    if let Ok(scheduler) = &scheduler {
        match scheduler
            .import_legacy_reminders(&kotone_core::settings::kotone_dir().join("reminders.json"))
        {
            Ok(0) => {}
            Ok(n) => {
                kotone_core::log::log(&format!("automation: imported {n} legacy reminder records"))
            }
            Err(e) => kotone_core::log::log(&format!("automation: reminders import skipped: {e}")),
        }
        let handle = app.clone();
        scheduler.set_on_changed(Arc::new(move || {
            let _ = handle.emit("kotone://automations-updated", ());
        }));
    }
    AssistantRuntime {
        scheduler,
        handler: Arc::new(RoutingHandler {
            app: app.clone(),
            settings,
        }),
        typed_request: Mutex::new(None),
        capture_output_volume: Mutex::new(CaptureOutputVolume::Open(None)),
    }
}

pub fn start(app: &AppHandle) {
    let state = app.state::<AssistantRuntime>();
    if let Ok(scheduler) = &state.scheduler {
        let scheduler = scheduler.clone();
        tauri::async_runtime::spawn(async move {
            let _ = scheduler.start().await;
        });
    }
}

pub fn shutdown(app: &AppHandle) {
    if let Some(state) = app.try_state::<AssistantRuntime>() {
        *state.capture_output_volume.lock().unwrap() = CaptureOutputVolume::Closed;
        crate::foundation::output::clear_speech(app);
        crate::foundation::output::stop_current(app, || {});
        if let Some(token) = state.typed_request.lock().unwrap().as_ref() {
            token.cancel();
        }
        if let Ok(scheduler) = &state.scheduler {
            scheduler.shutdown();
        }
        crate::foundation::output::voice::silence(app);
    }
}

/// 唤醒应答、通话追问开口以前（`foundation::output::deliver::cut_in` 的 `before`）：她正在边生成边念就先停下（打断），
/// 再停所有语音引擎——以前的立即插话就这样。
pub fn before_cut_in(app: &AppHandle) -> Result<(), String> {
    if super::voice_reply::interrupt() {
        super::follow_up::interrupted();
    }
    crate::foundation::output::voice::cancel_all(app)
}

/// 她这会儿在出声没有——“她在说话”只有这一种判断：音乐压低（`Host::she_is_audible`）、唤醒和通话的
/// 半双工（没有回声消除时她说话就不听）都用它。算进去的：说话队列里在念、排着的一切（她整段念的话、应答和追问、
/// 填充话、提醒、插件的话、推送）、等弹幕飘完的投递，加上边生成边念的回答（[`super::voice_reply`]）。
pub fn she_is_audible(app: &AppHandle) -> bool {
    audible(crate::foundation::output::busy(app))
}

pub(crate) fn audible(output_busy: bool) -> bool {
    output_busy || super::voice_reply::active()
}

/// 呼叫键打断（ADR 029 §五）：她正在说（或回答正等着念）就立刻停下，气泡收起那句话，
/// 回答念完后也不再接着听（[`super::follow_up::interrupted`]）。阻塞（停播最多等语音服务 2 秒）。
/// 返回是否打断了什么。
pub fn interrupt_speech(app: &AppHandle) -> bool {
    if !crate::foundation::output::busy(app)
        && !crate::bubble::is_speaking(app)
        && !super::voice_reply::active()
    {
        return false;
    }
    super::follow_up::interrupted();
    // 边生成边念的回答先停（等输出设备关掉），对话里只留已经念出来的部分
    super::voice_reply::interrupt();
    stop_speech(app.clone());
    crate::bubble::stop_speaking(app);
    kotone_core::log::log("assistant: call key interrupted the speech");
    true
}

/// 按了呼叫键：这一下要开始听（空闲或停在提示上）时，先打断她正在说的话，再开始听。
/// 正在听时再按是“说完了”，不打断。
pub async fn interrupt_before_call(app: &AppHandle) {
    let state = app.state::<crate::SharedState>().orchestrator.state();
    if !matches!(
        state,
        kotone_stt::hearing::orchestrator::OrchestratorState::Idle
            | kotone_stt::hearing::orchestrator::OrchestratorState::Success
            | kotone_stt::hearing::orchestrator::OrchestratorState::Error
    ) {
        return;
    }
    let app = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || interrupt_speech(&app)).await;
}

pub fn before_capture(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AssistantRuntime>();
    let speech = crate::foundation::output::speech_runtime(app);
    let lower_speaker_volume = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .lower_speaker_volume_while_listening;
    {
        // Pair the volume lease with actual captures, including overlapping capture teardown.
        let mut volume = state.capture_output_volume.lock().unwrap();
        if let Some(speech) = &speech {
            speech.capture_started();
        }
        if let CaptureOutputVolume::Open(lease @ None) = &mut *volume {
            if lower_speaker_volume {
                match OutputVolumeLease::acquire() {
                    Ok(acquired) => *lease = Some(acquired),
                    Err(error) => kotone_core::log::log(&format!(
                        "录音开始前降低扬声器音量失败（继续录音）：{error}"
                    )),
                }
            }
        }
    }
    // 停播失败（语音服务忙或已停止）不该让录音开不了：记下来，照常开始。
    if let Err(error) = crate::foundation::output::voice::cancel_all(app) {
        kotone_core::log::log(&format!("录音开始前停止播报失败（继续录音）：{error}"));
    }
    // 边生成边念的回答也停（等输出设备关掉才开麦）：玩家开口就是打断她。
    // 通话里开着回声消除、玩家在她说话时开口（ADR 033）：只压低着，识别出来再决定停不停。
    if super::voice_reply::ducked_for().is_none() && super::voice_reply::interrupt() {
        super::follow_up::interrupted();
    }
    Ok(())
}

pub fn after_capture(app: &AppHandle) {
    if let Some(state) = app.try_state::<AssistantRuntime>() {
        let speech = crate::foundation::output::speech_runtime(app);
        let mut volume = state.capture_output_volume.lock().unwrap();
        if speech.as_ref().map_or(0, |s| s.captures()) == 1 {
            if let CaptureOutputVolume::Open(lease) = &mut *volume {
                drop(lease.take());
            }
        }
        drop(volume);
        if let Some(speech) = speech {
            speech.capture_ended();
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 文字交给她（工具服务 `assistant.submit` 以 `assistant-tool` 前缀调用）：和呼叫走同一个 [`RoutingHandler`]。
pub async fn submit_text(
    app: &AppHandle,
    text: String,
    session_prefix: &str,
) -> Result<AssistantPlan, String> {
    let state = app.state::<AssistantRuntime>();
    let scheduler = state.scheduler.as_ref().map_err(Clone::clone)?.clone();
    let cancel = CancellationToken::default();
    {
        let mut slot = state.typed_request.lock().unwrap();
        if slot.is_some() {
            return Err("上一条助手指令仍在处理".into());
        }
        *slot = Some(cancel.clone());
    }
    struct RequestGuard<'a>(&'a Mutex<Option<CancellationToken>>);
    impl Drop for RequestGuard<'_> {
        fn drop(&mut self) {
            if let Some(token) = self.0.lock().unwrap().take() {
                token.cancel();
            }
        }
    }
    let _request_guard = RequestGuard(&state.typed_request);
    let request = AssistantRequest {
        session_id: format!("{session_prefix}-{}", kotone_core::clock::new_session_id()),
        text,
        received_at_ms: now_ms(),
    };
    let id = request.session_id.clone();
    let received = request.received_at_ms;
    let result = state
        .handler
        .handle(request, cancel.clone())
        .await
        .and_then(|plan| {
            cancel
                .run_if_active(|| scheduler.schedule_batch(&id, received, &plan.reminders))
                .ok_or_else(|| "助手指令已取消".to_string())??;
            Ok(plan)
        });
    result
}

/// 呼叫琴音的按钮（聊天页）：和呼叫键一样，按一次就在气泡里听。
/// ADR 028：语音识别没就绪（本地识别未启动）时先启动，准备好再开始听；不让玩家先去点「启动」。
#[tauri::command]
pub async fn assistant_call(app: AppHandle) -> Result<(), String> {
    let state = app.state::<crate::SharedState>();
    let timeout = {
        let settings = state.settings.read().unwrap();
        settings.assistant.wake.no_speech_timeout_ms
    };
    // 通话中再点一下 = 挂断（同呼叫键，ADR 033 D1）
    if super::call::active() {
        super::call::hang_up_by_key(&app).await;
        return Ok(());
    }
    ensure_voice_ready(&app).await?;
    interrupt_before_call(&app).await;
    state.orchestrator.call_assistant(None, timeout).await;
    // 选了通话就接通（ADR 033）：这句说完以后一直在听，直到挂断。说一句就走、录音笔不接通
    // （按钮没有“再按一下”，录音笔也照说一句就走，ADR 033 2026-11-26 修订）
    super::call::start(&app);
    Ok(())
}

/// 等“听”就绪（ADR 056）：就绪直接走；本地模型没加载就加载（在线识别没 Key 时返回原因），正在加载 / 卸下就等它
/// 稳定下来。
async fn ensure_voice_ready(app: &AppHandle) -> Result<(), String> {
    use kotone_stt::hearing::local_model::LocalModelPhase;
    for _ in 0..150 {
        if crate::foundation::hearing::ready(app) {
            return Ok(());
        }
        match crate::foundation::hearing::phase(app) {
            LocalModelPhase::Unloaded | LocalModelPhase::Loaded => {
                crate::foundation::hearing::load(app).await?;
                return Ok(());
            }
            LocalModelPhase::Loading | LocalModelPhase::Unloading => {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        }
    }
    Err("语音识别还在准备，稍后再试".into())
}

/// 停下她正在念的话（停止按钮、呼叫键打断、通话里说“退下”）：正在念的那一句停掉（没人在念时停掉轮到的那一句），
/// 边生成边念的回答停下，弹幕收起。排着的别的话不清（“停下一切”另外清空说话队列，`foundation/stop.rs`）。
#[tauri::command]
pub fn stop_speech(app: AppHandle) {
    // 停语音期间下一句不开口：不然它刚排进语音引擎就会被这次停下清掉。
    crate::foundation::output::stop_current(&app, || {
        super::voice_reply::interrupt();
        crate::foundation::output::voice::silence(&app);
        crate::foundation::overlay::danmaku::clear(&app);
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use kotone_core::output::{Offer, SpeechQueueConfig};
    use kotone_core::speech::{SpeechOutput, SpeechRequest};

    use super::audible;
    use crate::foundation::output::speech::fakes::PlayingSpeaker;
    use crate::foundation::output::speech::SpeechRuntime;

    /// 插件用她的声音在放（排在说话队列里）：算她在出声（音乐压低；通话里没有回声消除时不把这句当成玩家说的）。
    /// 以前在这里拿播报锁测，ADR 061 换成说话队列。
    #[tokio::test]
    async fn plugin_speech_counts_as_her_voice() {
        let speaker = Arc::new(PlayingSpeaker::default());
        let runtime = SpeechRuntime::new(SpeechQueueConfig::default());
        assert!(!audible(runtime.busy()));
        let plugin = {
            let runtime = runtime.clone();
            let speaker: Arc<dyn SpeechOutput> = speaker.clone();
            tokio::spawn(async move {
                let request = SpeechRequest {
                    text: "我去拿龙了".into(),
                    voice_id: None,
                    volume: 80,
                    rate: 0,
                };
                runtime
                    .say(
                        Offer::others(
                            kotone_core::catalog::Caller::plugin("voice-chat"),
                            "插件 · voice-chat",
                            "我去拿龙了",
                            1,
                        )
                        .mergeable(true),
                        speaker,
                        request,
                        |_| {},
                    )
                    .await
                    .result
            })
        };
        let started = std::time::Instant::now();
        while speaker.started() == 0 {
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "等不到插件的话开始放"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            audible(runtime.busy()),
            "插件用她的声音在放：算她在出声（音乐压低；通话里没有回声消除时不把这句当成玩家说的）"
        );
        speaker.release();
        plugin.await.unwrap().unwrap();
        assert!(!audible(runtime.busy()));
    }
}
