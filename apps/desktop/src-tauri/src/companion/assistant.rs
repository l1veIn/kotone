//! 助手入口和她的声音的桌面组装：把呼叫来的一句话交给她（或外部 Agent）；选语音引擎、拼合成请求（声音、音量、语速
//! 用当前角色的）、开麦前后停播和压低音量。说话排队、投递、弹幕在地基的输出（`foundation/output/`，ADR 061）。

use std::sync::{Arc, Mutex, RwLock};

use kotone_core::assistant::{
    AssistantConfig, AssistantHandler, AssistantPlan, AssistantRequest, TtsEngine,
};
use kotone_core::automation::AutomationScheduler;
use kotone_core::cancel::CancellationToken;
use kotone_core::settings::Settings;
use kotone_core::speech::{SpeechOutput, SpeechRequest, SpeechVoice};
use kotone_platform_windows::output_volume::OutputVolumeLease;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

pub struct AssistantRuntime {
    pub scheduler: Result<Arc<AutomationScheduler>, String>,
    pub handler: Arc<dyn AssistantHandler>,
    system_speaker: Result<Arc<dyn SpeechOutput>, String>,
    local_speaker: Mutex<Option<(std::path::PathBuf, Arc<kotone_tts::LocalSpeechOutput>)>>,
    /// 在线语音（OpenAI 兼容 / 火山）：每种一个输出线程，配置在每次播报时重新解析。
    online_speakers: Mutex<Vec<(TtsEngine, Arc<kotone_tts::LocalSpeechOutput>)>>,
    typed_request: Mutex<Option<CancellationToken>>,
    capture_output_volume: Mutex<CaptureOutputVolume>,
}

enum CaptureOutputVolume {
    Open(Option<OutputVolumeLease>),
    Closed,
}

impl AssistantRuntime {
    /// 系统语音不可用时的原因（统一模型清单 TTS 条目的就绪状态）。
    pub fn system_speech_error(&self) -> Option<String> {
        self.system_speaker.as_ref().err().cloned()
    }

    fn cancel_speech(&self) -> Result<(), String> {
        let local = self
            .local_speaker
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, speaker)| speaker.clone());
        // Always cancel both engines, including a voice that was queued before a
        // settings change. Do not hold the cache lock while waiting for playback.
        let system_result = self
            .system_speaker
            .as_ref()
            .map(|s| s.cancel())
            .unwrap_or(Ok(()));
        let local_result = local.map(|s| s.cancel()).unwrap_or(Ok(()));
        let online: Vec<_> = self
            .online_speakers
            .lock()
            .unwrap()
            .iter()
            .map(|(_, speaker)| speaker.clone())
            .collect();
        let online_result = online
            .into_iter()
            .map(|s| s.cancel())
            .fold(Ok(()), Result::and);
        system_result.and(local_result).and(online_result)
    }
}

/// 停掉所有语音引擎（正在念的、排在引擎里的）。阻塞（停播最多等语音服务 2 秒）。
pub(crate) fn cancel_speech(app: &AppHandle) -> Result<(), String> {
    match app.try_state::<AssistantRuntime>() {
        Some(state) => state.cancel_speech(),
        None => Ok(()),
    }
}

/// 实际用哪个语音引擎：“自动”（默认）时跟着她用的模型走（ADR 048）——她的 API 连接那一家有声音、有 Key
/// （DeepSeek / MiniMax / 阿里云百炼）就用那家，否则系统语音。
pub fn effective_engine(app: &AppHandle, config: &AssistantConfig) -> TtsEngine {
    config.tts_engine_auto(|| {
        app.try_state::<crate::SharedState>()?;
        crate::foundation::tts_online::her_voice(app)
    })
}

pub(crate) fn selected_speaker(
    app: &AppHandle,
    config: &AssistantConfig,
) -> Result<Arc<dyn SpeechOutput>, String> {
    speaker_for_engine(app, effective_engine(app, config))
}

pub(crate) fn speaker_for_engine(
    app: &AppHandle,
    engine: TtsEngine,
) -> Result<Arc<dyn SpeechOutput>, String> {
    let runtime = app.state::<AssistantRuntime>();
    if engine == TtsEngine::System {
        return runtime.system_speaker.clone();
    }
    let online_kind = kotone_tts::catalog::kind_of(engine);
    if let Some(kind) = online_kind {
        let mut online = runtime.online_speakers.lock().unwrap();
        if let Some((_, speaker)) = online
            .iter()
            .find(|(e, speaker)| *e == engine && !speaker.is_closed())
        {
            return Ok(speaker.clone());
        }
        let resolver_app = app.clone();
        let speaker = Arc::new(kotone_tts::LocalSpeechOutput::online(
            kind,
            Arc::new(move || crate::foundation::tts_online::config(&resolver_app, kind)),
        )?);
        online.retain(|(e, _)| *e != engine);
        online.push((engine, speaker.clone()));
        return Ok(speaker);
    }
    let settings = app.state::<crate::SharedState>();
    let path = kotone_stt::model::models_dir_from(&settings.settings.read().unwrap())
        .join("speech")
        .join(kotone_tts::KOKORO_MODEL_DIR);
    let mut local = runtime.local_speaker.lock().unwrap();
    if let Some((loaded_path, speaker)) = local.as_ref() {
        if loaded_path == &path && !speaker.is_closed() {
            return Ok(speaker.clone());
        }
        speaker.close()?;
    }
    let speaker = Arc::new(kotone_tts::LocalSpeechOutput::new(path.clone())?);
    *local = Some((path, speaker.clone()));
    Ok(speaker)
}

/// Prevent new output while the shared model directory is being moved. Close
/// the inference worker too: cancelling audio alone does not release weights.
/// 换模型目录期间独占说话队列（别的话等着，唤醒应答不播）；正在播报或显示提醒时不换。
pub fn prepare_model_migration(
    app: &AppHandle,
) -> Result<crate::foundation::output::speech::Turn, String> {
    const BUSY: &str = "正在播报或显示提醒，请稍后迁移模型目录";
    if crate::foundation::output::busy(app) {
        return Err(BUSY.into());
    }
    let guard = crate::foundation::output::speech_runtime(app)
        .ok_or(BUSY)?
        .take_now(
            kotone_core::output::Offer::exclusive("换模型目录"),
            || Ok(()),
        )
        .map_err(|_| BUSY.to_string())?;
    let state = app.state::<AssistantRuntime>();
    let mut local = state.local_speaker.lock().unwrap();
    if let Some((_, speaker)) = local.as_ref() {
        speaker.close()?;
    }
    // Keep a timed-out worker in the cache so retrying migration must still
    // cross its shutdown barrier, rather than moving files under live inference.
    local.take();
    Ok(guard)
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
                let message = super::agent::submit_from_assistant(
                    &self.app,
                    request.text,
                    match request_source(&request.session_id) {
                        "tool" => "tool",
                        "wake" => "wake-voice",
                        _ => "voice",
                    },
                )?;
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
    let speaker = kotone_platform_windows::speech::WindowsSpeechOutput::new()
        .map(|speaker| Arc::new(speaker) as Arc<dyn SpeechOutput>);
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
        system_speaker: speaker,
        local_speaker: Mutex::new(None),
        online_speakers: Mutex::new(Vec::new()),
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
        let _ = state.cancel_speech();
    }
}

/// 地基的输出用谁的声音念（ADR 061 第 1 期：现在是她设置里的语音引擎、当前角色的声音；第 5 期改成地基从当前会话取）。
/// 外壳启动时登记进 `foundation::output`。
pub fn output_voice() -> crate::foundation::output::Voice {
    fn engine(app: &AppHandle) -> TtsEngine {
        effective_engine(app, &config(app))
    }
    fn request(app: &AppHandle, engine: TtsEngine, text: &str) -> SpeechRequest {
        speech_request(engine, &config(app), text)
    }
    crate::foundation::output::Voice {
        engine,
        speaker: speaker_for_engine,
        request,
        spoken: super::voice_reply::remember_spoken,
    }
}

fn config(app: &AppHandle) -> AssistantConfig {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone()
}

/// 唤醒应答、通话追问开口以前（`foundation::output::deliver::cut_in` 的 `before`）：她正在边生成边念就先停下（打断），
/// 再停所有语音引擎——以前 `speak_now` 就这样。
pub fn before_cut_in(app: &AppHandle) -> Result<(), String> {
    if super::voice_reply::interrupt() {
        super::follow_up::interrupted();
    }
    cancel_speech(app)
}

pub fn silence(app: &AppHandle) {
    if let Some(state) = app.try_state::<AssistantRuntime>() {
        let _ = state.cancel_speech();
    }
}

/// 当前的语音引擎与一句话的合成请求（游戏语音“说给队友”用）。
pub fn speaker_and_request(
    app: &AppHandle,
    text: &str,
) -> Result<(Arc<dyn SpeechOutput>, kotone_core::speech::SpeechRequest), String> {
    let config = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone();
    let speaker = selected_speaker(app, &config)?;
    let request = speech_request(effective_engine(app, &config), &config, text);
    Ok((speaker, request))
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

/// 先把这些短句合成进缓存（唤醒应答“嗯？/我在”），用时立刻出声、不用现场请求在线语音。
pub fn prefetch(app: &AppHandle, texts: &[&str]) {
    let config = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone();
    let Ok(speaker) = selected_speaker(app, &config) else {
        return;
    };
    let engine = effective_engine(app, &config);
    for text in texts {
        speaker.prefetch(speech_request(engine, &config, text));
    }
}

/// 现在的语音合成“引擎 + 声音 + 语速”（填充话缓存按它区分，见 [`super::fillers`]）。
/// 系统语音不经过合成缓存，返回 None。
pub fn speech_signature(app: &AppHandle) -> Option<String> {
    let config = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone();
    let engine = effective_engine(app, &config);
    if engine == TtsEngine::System {
        return None;
    }
    let request = speech_request(engine, &config, "");
    Some(format!(
        "{engine:?}|{}|{}",
        request.voice_id.unwrap_or_default(),
        request.rate
    ))
}

/// 用当前语音把一句话合成进缓存，不播（阻塞，从普通线程调用）。之后播这句时直接出声。
/// 系统语音不需要合成，直接返回。
pub fn synthesize_cached(app: &AppHandle, text: &str) -> Result<(), String> {
    let config = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone();
    let engine = effective_engine(app, &config);
    if engine == TtsEngine::System {
        return Ok(());
    }
    let speaker = speaker_for_engine(app, engine)?;
    speaker
        .synthesize(speech_request(engine, &config, text))
        .map(|_| ())
}

/// 边生成边念（ADR 029 §六）用的合成方式与声音：DeepSeek 用流式接口，Kokoro / 在线语音逐句合成，
/// 系统语音逐句念。声音、音量、语速与整段播报相同（角色的声音优先）。
pub fn stream_engine(
    app: &AppHandle,
) -> Result<(kotone_tts::StreamEngine, kotone_tts::StreamOptions), String> {
    let config = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone();
    let engine = effective_engine(app, &config);
    let request = speech_request(engine, &config, "");
    let stream_engine = match engine {
        TtsEngine::Deepseek => kotone_tts::StreamEngine::Deepseek(
            crate::foundation::tts_online::config(app, kotone_tts::online::OnlineKind::Deepseek)?,
        ),
        TtsEngine::System => {
            kotone_tts::StreamEngine::Speak(app.state::<AssistantRuntime>().system_speaker.clone()?)
        }
        _ => kotone_tts::StreamEngine::Synthesize(speaker_for_engine(app, engine)?),
    };
    Ok((
        stream_engine,
        kotone_tts::StreamOptions {
            voice_id: request.voice_id,
            volume: request.volume,
            rate: request.rate,
            ..kotone_tts::StreamOptions::default()
        },
    ))
}

/// 先把要念的话合成好（不阻塞异步线程）。失败不要紧：播的时候还会再合成。
pub async fn prepare_speech(app: &AppHandle, text: &str) {
    let app = app.clone();
    let text = text.to_string();
    let _ = tauri::async_runtime::spawn_blocking(move || synthesize_cached(&app, &text)).await;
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
    if let Err(error) = state.cancel_speech() {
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

pub(crate) fn speech_request(
    engine: TtsEngine,
    config: &kotone_core::assistant::AssistantConfig,
    text: &str,
) -> SpeechRequest {
    // 声音编号可带提供方前缀（`system/…`、`kokoro/…`）；在线引擎的声音在模型配置里，
    // 每次播报时由合成线程解析。属于其他提供方的声音会在合成时报错，不会换声音。
    // 当前角色有自己的声音、并且属于正在用的引擎时，用角色的（换角色声音跟着换）。
    let role_voice = super::roles::cached_voice();
    let role_voice = role_voice.trim();
    let provider = kotone_tts::catalog::provider_of(engine);
    let role_voice = role_voice
        .split_once('/')
        .filter(|(p, v)| *p == provider && !v.is_empty())
        .map(|_| role_voice.to_string());
    let voice = match (engine, role_voice) {
        (TtsEngine::System, Some(v)) => v.trim_start_matches("system/").to_string(),
        (_, Some(v)) => v,
        (TtsEngine::Kokoro, None) => config.kokoro_voice_id.trim().to_string(),
        (TtsEngine::System, None) => {
            let id = config.voice_id.trim();
            id.strip_prefix("system/").unwrap_or(id).to_string()
        }
        // 在线引擎的声音在模型配置里，合成时解析
        (_, None) => String::new(),
    };
    SpeechRequest {
        text: text.to_string(),
        voice_id: (!voice.is_empty()).then_some(voice),
        volume: config.speech_volume,
        rate: config.speech_rate,
    }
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

#[tauri::command]
pub async fn list_speech_voices(app: AppHandle) -> Result<Vec<SpeechVoice>, String> {
    let config = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone();
    let engine = effective_engine(&app, &config);
    if engine == TtsEngine::Kokoro {
        return Ok(kotone_tts::kokoro_voices());
    }
    if let Some(kind) = kotone_tts::catalog::kind_of(engine) {
        // MiniMax 有 Key 时在线拉（含复刻的声音），其余是内置列表
        return Ok(crate::foundation::speech_cmd::voices_for(&app, kind).await);
    }
    let speaker = speaker_for_engine(&app, engine)?;
    let voices = tokio::task::spawn_blocking(move || speaker.voices())
        .await
        .map_err(|_| "读取系统语音失败".to_string())??;
    // 声音编号统一写成 `system/<语音 token>`；旧配置里不带前缀的值照常可用。
    Ok(voices
        .into_iter()
        .map(|voice| SpeechVoice {
            id: kotone_tts::voice::qualify(kotone_tts::voice::SYSTEM, &voice.id),
            name: voice.name,
        })
        .collect())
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
        silence(&app);
        crate::foundation::output::danmaku::clear(&app);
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
                        Offer::others("插件 · voice-chat", "我去拿龙了", 1).mergeable(true),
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
