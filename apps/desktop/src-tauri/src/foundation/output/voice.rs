//! 用谁的声音念（ADR 061 第 5 期从 `companion/assistant.rs` 挪到地基）：选语音引擎（“自动”时跟着她用的模型走，ADR 048）、
//! 各引擎的扬声器（系统语音、Kokoro、在线语音）、拼合成请求（声音用**当前会话的角色**的，[`crate::foundation::session`]；
//! 没有、或者不属于正在用的引擎时用 `assistant.*` 里的声音；音量、语速照 `assistant.*`）、预先合成、停掉所有语音引擎、
//! 换模型目录前关掉本地语音。说话队列在 [`super::speech`]，投递在 [`super::deliver`]。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kotone_core::assistant::{AssistantConfig, TtsEngine};
use kotone_core::speech::{SpeechOutput, SpeechRequest, SpeechVoice};
use tauri::{AppHandle, Manager};

/// 各语音引擎的扬声器（全进程一份，在 [`super::Output`] 里）。
pub struct Speakers {
    system: Result<Arc<dyn SpeechOutput>, String>,
    local: Mutex<Option<(PathBuf, Arc<kotone_tts::LocalSpeechOutput>)>>,
    /// 在线语音（OpenAI 兼容 / 火山 / DeepSeek …）：每种一个输出线程，配置在每次播报时重新解析。
    online: Mutex<Vec<(TtsEngine, Arc<kotone_tts::LocalSpeechOutput>)>>,
}

impl Speakers {
    /// 系统语音现在就建好（不可用时记下原因）；本地、在线的第一次用时才建。
    pub fn new() -> Self {
        Self::with_system(
            kotone_platform_windows::speech::WindowsSpeechOutput::new()
                .map(|speaker| Arc::new(speaker) as Arc<dyn SpeechOutput>),
        )
    }

    pub fn with_system(system: Result<Arc<dyn SpeechOutput>, String>) -> Self {
        Self {
            system,
            local: Mutex::new(None),
            online: Mutex::new(Vec::new()),
        }
    }

    /// 停掉所有语音引擎（正在念的、排在引擎里的）。阻塞（停播最多等语音服务 2 秒）。
    fn cancel_all(&self) -> Result<(), String> {
        let local = self
            .local
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, speaker)| speaker.clone());
        // Always cancel both engines, including a voice that was queued before a
        // settings change. Do not hold the cache lock while waiting for playback.
        let system_result = self.system.as_ref().map(|s| s.cancel()).unwrap_or(Ok(()));
        let local_result = local.map(|s| s.cancel()).unwrap_or(Ok(()));
        let online: Vec<_> = self
            .online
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

impl Default for Speakers {
    fn default() -> Self {
        Self::new()
    }
}

fn speakers(app: &AppHandle) -> Option<&Speakers> {
    app.try_state::<super::Output>()
        .map(|output| &output.inner().speakers)
}

fn config(app: &AppHandle) -> AssistantConfig {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .assistant
        .clone()
}

/// 系统语音不可用时的原因（统一模型清单 TTS 条目的就绪状态）。
pub fn system_speech_error(app: &AppHandle) -> Option<String> {
    speakers(app).and_then(|s| s.system.as_ref().err().cloned())
}

/// 停掉所有语音引擎（正在念的、排在引擎里的）。阻塞（停播最多等语音服务 2 秒）。
pub fn cancel_all(app: &AppHandle) -> Result<(), String> {
    speakers(app).map_or(Ok(()), Speakers::cancel_all)
}

/// 停掉所有语音引擎，出错不管。
pub fn silence(app: &AppHandle) {
    let _ = cancel_all(app);
}

/// 实际用哪个语音引擎：“自动”（默认）时跟着她用的模型走（ADR 048）——她的 API 连接那一家有声音、有 Key
/// （DeepSeek / MiniMax / 阿里云百炼）就用那家，否则系统语音。
pub fn effective_engine(app: &AppHandle, config: &AssistantConfig) -> TtsEngine {
    config.tts_engine_auto(|| {
        app.try_state::<crate::SharedState>()?;
        crate::foundation::tts_online::her_voice(app)
    })
}

/// 现在用的语音引擎。
pub fn engine(app: &AppHandle) -> TtsEngine {
    effective_engine(app, &config(app))
}

/// 这个引擎的扬声器（换模型目录时可能要等旧的关掉：阻塞）。
pub fn speaker_for_engine(
    app: &AppHandle,
    engine: TtsEngine,
) -> Result<Arc<dyn SpeechOutput>, String> {
    let speakers = speakers(app).ok_or_else(|| "说话队列不可用".to_string())?;
    if engine == TtsEngine::System {
        return speakers.system.clone();
    }
    if let Some(kind) = kotone_tts::catalog::kind_of(engine) {
        let mut online = speakers.online.lock().unwrap();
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
    let path = {
        let state = app.state::<crate::SharedState>();
        let settings = state.settings.read().unwrap();
        kotone_stt::model::models_dir_from(&settings)
            .join("speech")
            .join(kotone_tts::KOKORO_MODEL_DIR)
    };
    let mut local = speakers.local.lock().unwrap();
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

/// 用 `engine` 念一句的请求：声音用当前会话的角色的（[`speech_request`]），音量、语速照设置。
pub fn request(app: &AppHandle, engine: TtsEngine, text: &str) -> SpeechRequest {
    speech_request(
        engine,
        &config(app),
        &crate::foundation::session::role(app).voice,
        text,
    )
}

/// 现在的扬声器和念 `text` 的请求（阻塞）。
pub fn speaker_and_request(
    app: &AppHandle,
    text: &str,
) -> Result<(Arc<dyn SpeechOutput>, SpeechRequest), String> {
    let engine = engine(app);
    let speaker = speaker_for_engine(app, engine)?;
    Ok((speaker, request(app, engine, text)))
}

/// 一句话的合成请求。`role_voice` 是当前会话的角色的声音（`提供方/声音`，空 = 角色没有自己的声音）：属于正在用的引擎时
/// 用它（换角色声音跟着换）；否则用设置里这个引擎的声音（系统语音、Kokoro；在线引擎的声音在模型配置里，合成时解析）。
/// 属于其他提供方的声音会在合成时报错，不会换声音。
pub fn speech_request(
    engine: TtsEngine,
    config: &AssistantConfig,
    role_voice: &str,
    text: &str,
) -> SpeechRequest {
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

/// 先把这些短句合成进缓存（唤醒应答“嗯？/我在”），用时立刻出声、不用现场请求在线语音。都是她的话：合成费用记成她的
/// （ADR 067）。
pub fn prefetch(app: &AppHandle, texts: &[&str]) {
    let engine = engine(app);
    let Ok(speaker) = speaker_for_engine(app, engine) else {
        return;
    };
    for text in texts {
        kotone_core::usage::claim_speech_by(text, kotone_core::catalog::Caller::companion());
        speaker.prefetch(request(app, engine, text));
    }
}

/// 现在的语音合成“引擎 + 声音 + 语速”（填充话缓存按它区分）。系统语音不经过合成缓存，返回 None。
pub fn speech_signature(app: &AppHandle) -> Option<String> {
    let engine = engine(app);
    if engine == TtsEngine::System {
        return None;
    }
    let request = request(app, engine, "");
    Some(format!(
        "{engine:?}|{}|{}",
        request.voice_id.unwrap_or_default(),
        request.rate
    ))
}

/// 用当前语音把一句话合成进缓存，不播（阻塞，从普通线程调用）。之后播这句时直接出声。合成费用算 `by` 的（ADR 067；
/// 同一方已经带着对话登记过这一句的，记到那段对话）。系统语音不需要合成，直接返回。
pub fn synthesize_cached(
    app: &AppHandle,
    text: &str,
    by: kotone_core::catalog::Caller,
) -> Result<(), String> {
    let engine = engine(app);
    if engine == TtsEngine::System {
        return Ok(());
    }
    let speaker = speaker_for_engine(app, engine)?;
    kotone_core::usage::claim_speech_by(text, by);
    speaker.synthesize(request(app, engine, text)).map(|_| ())
}

/// 先把要念的话合成好（不阻塞异步线程），合成费用算 `by` 的。失败不要紧：播的时候还会再合成。
pub async fn prepare_speech(app: &AppHandle, text: &str, by: kotone_core::catalog::Caller) {
    let app = app.clone();
    let text = text.to_string();
    let _ = tauri::async_runtime::spawn_blocking(move || synthesize_cached(&app, &text, by)).await;
}

/// 边生成边念（ADR 029 §六）用的合成方式与声音：DeepSeek 用流式接口，Kokoro / 在线语音逐句合成，
/// 系统语音逐句念。声音、音量、语速与整段播报相同（角色的声音优先）。
pub fn stream_engine(
    app: &AppHandle,
) -> Result<(kotone_tts::StreamEngine, kotone_tts::StreamOptions), String> {
    let engine = engine(app);
    let request = request(app, engine, "");
    let stream_engine = match engine {
        TtsEngine::Deepseek => kotone_tts::StreamEngine::Deepseek(
            crate::foundation::tts_online::config(app, kotone_tts::online::OnlineKind::Deepseek)?,
        ),
        TtsEngine::System => kotone_tts::StreamEngine::Speak(speaker_for_engine(app, engine)?),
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

/// 现在这个引擎能选的声音（声音设置页）。
#[tauri::command]
pub async fn list_speech_voices(app: AppHandle) -> Result<Vec<SpeechVoice>, String> {
    let engine = engine(&app);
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

/// Prevent new output while the shared model directory is being moved. Close
/// the inference worker too: cancelling audio alone does not release weights.
/// 换模型目录期间独占说话队列（别的话等着，唤醒应答不播）；正在播报或显示提醒时不换。
pub fn prepare_model_migration(app: &AppHandle) -> Result<super::speech::Turn, String> {
    const BUSY: &str = "正在播报或显示提醒，请稍后迁移模型目录";
    if super::busy(app) {
        return Err(BUSY.into());
    }
    let guard = super::speech_runtime(app)
        .ok_or(BUSY)?
        .take_now(
            kotone_core::output::Offer::exclusive("换模型目录"),
            || Ok(()),
        )
        .map_err(|_| BUSY.to_string())?;
    if let Some(speakers) = speakers(app) {
        let mut local = speakers.local.lock().unwrap();
        if let Some((_, speaker)) = local.as_ref() {
            speaker.close()?;
        }
        // Keep a timed-out worker in the cache so retrying migration must still
        // cross its shutdown barrier, rather than moving files under live inference.
        local.take();
    }
    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(voice_id: &str, kokoro: &str) -> AssistantConfig {
        AssistantConfig {
            voice_id: voice_id.into(),
            kokoro_voice_id: kokoro.into(),
            speech_volume: 65,
            speech_rate: 2,
            ..AssistantConfig::default()
        }
    }

    /// ADR 061 第 5 期：声音从当前会话的角色取（以前从全局的当前角色取，现在一段会话只属于一个角色，结果一样）——锁住以前的
    /// 规矩：角色的声音属于正在用的引擎才用它；不属于、或者角色没有自己的声音时用设置里的；音量、语速照设置。
    #[test]
    fn the_voice_comes_from_the_session_role_like_before() {
        let settings = config("system/HUIHUI", "kokoro:zf_001");
        let voice = |engine, role: &str| speech_request(engine, &settings, role, "x").voice_id;
        // 角色有系统语音的声音、正在用系统语音：用角色的（去掉提供方前缀）
        assert_eq!(
            voice(TtsEngine::System, "system/YAOYAO").as_deref(),
            Some("YAOYAO")
        );
        // 角色的声音属于别家：用设置里这个引擎的
        assert_eq!(
            voice(TtsEngine::System, "kokoro/zf_017").as_deref(),
            Some("HUIHUI")
        );
        assert_eq!(
            voice(TtsEngine::Kokoro, "system/YAOYAO").as_deref(),
            Some("kokoro:zf_001")
        );
        assert_eq!(
            voice(TtsEngine::Kokoro, "kokoro/zf_017").as_deref(),
            Some("kokoro/zf_017")
        );
        // 角色没有自己的声音（空 = 跟着全局）
        assert_eq!(
            voice(TtsEngine::Kokoro, "").as_deref(),
            Some("kokoro:zf_001")
        );
        assert_eq!(voice(TtsEngine::System, "  ").as_deref(), Some("HUIHUI"));
        // 在线引擎：角色的声音属于这家就用；否则空着，合成时按模型配置解析
        let deepseek = kotone_tts::catalog::provider_of(TtsEngine::Deepseek);
        let own = format!("{deepseek}/alloy");
        assert_eq!(
            voice(TtsEngine::Deepseek, &own).as_deref(),
            Some(own.as_str())
        );
        assert_eq!(voice(TtsEngine::Deepseek, "system/YAOYAO"), None);
        assert_eq!(voice(TtsEngine::Deepseek, ""), None);
        // 只写了提供方没写声音的不算
        assert_eq!(
            voice(TtsEngine::System, "system/").as_deref(),
            Some("HUIHUI")
        );
        let request = speech_request(TtsEngine::System, &settings, "", "打野有闪了。");
        assert_eq!(
            (request.text.as_str(), request.volume, request.rate),
            ("打野有闪了。", 65, 2)
        );
    }
}
