//! 连续监听的共用管线（供 [`super::app_audio`] 与 [`super::plugin_listen`] 共用）：
//! - 模型选择与在线连接填充（[`listen_model`]、[`resolve_listen_model`]）
//! - 本地语音识别按需预热与加载（[`ensure_local_running`]）
//! - Silero VAD 切句线程 + STT 识别线程（[`spawn_vad_and_stt_workers`]），统一处理有界队列、
//!   按调用方计费（`kotone_core::usage::with_source`）、错误节流日志与失败回调。

#[cfg(feature = "vad-silero")]
use std::sync::mpsc;

use tauri::{AppHandle, Manager};

/// 按当前设置挑选监听使用的识别模型，并在在线识别时填入连接地址、模型与凭据。
pub(super) fn resolve_listen_model(
    settings: &kotone_core::settings::Settings,
    engines: &kotone_stt::hearing::stt::EngineRegistry,
    secrets: Option<&dyn kotone_core::connection::SecretStore>,
) -> Result<kotone_stt::listen::ListenModel, String> {
    let mut model = kotone_stt::listen::listen_model(settings, engines)?;
    if !model.local {
        kotone_stt::hearing::stt::add_remote_connection(
            settings,
            &model.engine_id,
            &mut model.config,
            secrets,
        );
    }
    Ok(model)
}

/// 从桌面端全局状态解析监听使用的识别模型。
pub(super) fn listen_model(app: &AppHandle) -> Result<kotone_stt::listen::ListenModel, String> {
    let shared = app.state::<crate::SharedState>();
    let settings = shared.settings.read().unwrap().clone();
    resolve_listen_model(&settings, &shared.engines, Some(shared.secrets.as_ref()))
}

/// 若配置为本地识别且尚未加载，则先触发加载并等待就绪（在工作线程内阻塞等待）。
#[cfg(feature = "vad-silero")]
pub(super) fn ensure_local_running(app: &AppHandle) -> Result<(), String> {
    use kotone_stt::hearing::local_model::LocalModelPhase;
    if super::phase(app) == LocalModelPhase::Unloaded && !super::ready(app) {
        kotone_core::log::log("listen: 本地模型没加载，先加载");
        tauri::async_runtime::block_on(super::load(app))?;
    }
    for _ in 0..150 {
        if super::ready(app) {
            return Ok(());
        }
        if super::phase(app) == LocalModelPhase::Unloaded {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err("本地语音识别没启动起来".into())
}

/// 切句线程对单块音频的门控动作。
#[cfg(feature = "vad-silero")]
pub(super) enum ChunkAction {
    /// 送入切句器。
    Push,
    /// 丢弃本块（如麦克风避让中）。
    Skip,
    /// 重建该路切句器后再送入本块（避免避让前后的残余片段拼接成同一句）。
    Restart,
}

/// 切句与识别工作线程的启动配置。
#[cfg(feature = "vad-silero")]
pub(super) struct ListenWorkersConfig<H, F> {
    pub vad_thread_name: &'static str,
    pub stt_thread_name: &'static str,
    /// 切句日志标识（例如会话 owner 或 `"{plugin} {session}"`）。
    pub vad_label: String,
    /// 识别日志标识（例如会话 owner 或 `"plugin {plugin} {session}"`）。
    pub stt_label: String,
    /// 可选音频来源说明（例如进程名），仅用于日志。
    pub audio_from: Option<String>,
    /// 并行切句路数（单路程序或麦克风为 1；多程序时与目标列表长度一致）。
    pub source_count: usize,
    pub model: kotone_stt::listen::ListenModel,
    /// 用量归属调用方（ADR 067）。
    pub caller: kotone_core::catalog::Caller,
    /// 可选的每块音频门控回调。
    pub gate: Option<Box<dyn FnMut() -> ChunkAction + Send>>,
    /// 每识别出一句时触发：`(source_index, utterance)`。
    pub on_heard: H,
    /// 模型加载、引擎查找或预热失败时触发。
    pub on_fail: F,
}

/// 已启动的切句 + 识别工作线程句柄；调用 [`Workers::release`] 放行识别线程。
#[cfg(feature = "vad-silero")]
pub(super) struct Workers {
    handles: Vec<std::thread::JoinHandle<()>>,
    start: mpsc::Sender<()>,
}

#[cfg(feature = "vad-silero")]
impl Workers {
    /// 通知识别线程开始工作（应在会话已插入全局表之后调用，确保失败回调能清理会话），并交出线程句柄。
    pub(super) fn release(self) -> Vec<std::thread::JoinHandle<()>> {
        let _ = self.start.send(());
        self.handles
    }
}

/// 错误日志节流策略：第 1 次与每满 10 次记录一次。
#[cfg_attr(not(feature = "vad-silero"), allow(dead_code))]
pub(super) fn should_log_error(errors: usize) -> bool {
    errors == 1 || errors % 10 == 0
}

/// 从切句队列读取语音段并调用引擎识别，按 `caller` 归属用量，返回 `(成功句数, 失败次数)`。
#[cfg_attr(not(feature = "vad-silero"), allow(dead_code))]
pub(super) fn run_recognition_loop(
    engine: &dyn kotone_stt::hearing::stt::SttEngine,
    config: &kotone_stt::hearing::stt::SessionConfig,
    caller: &kotone_core::catalog::Caller,
    log_label: &str,
    model_id: &str,
    segments_rx: std::sync::mpsc::Receiver<(usize, Vec<f32>)>,
    mut on_heard: impl FnMut(usize, kotone_stt::transcriber::Utterance),
) -> (usize, usize) {
    let (mut sentences, mut errors) = (0usize, 0usize);
    while let Ok((index, segment)) = segments_rx.recv() {
        let heard = kotone_core::usage::with_source(caller, || {
            kotone_stt::listen::recognize(engine, config, &segment)
        });
        match heard {
            Ok(Some(utterance)) => {
                sentences += 1;
                on_heard(index, utterance);
            }
            Ok(None) => {}
            Err(e) => {
                errors += 1;
                if should_log_error(errors) {
                    kotone_core::log::log(&format!(
                        "listen: {log_label} recognition failed ({errors}): {e}"
                    ));
                }
            }
        }
    }
    kotone_core::log::log(&format!(
        "listen: {log_label} {sentences} sentences with {model_id}{}",
        if errors > 0 {
            format!(", {errors} failed")
        } else {
            String::new()
        }
    ));
    (sentences, errors)
}

/// 启动 Silero VAD 切句线程与 STT 识别线程。
#[cfg(feature = "vad-silero")]
pub(super) fn spawn_vad_and_stt_workers<H, F>(
    app: &AppHandle,
    rx: mpsc::Receiver<(usize, Vec<f32>)>,
    config: ListenWorkersConfig<H, F>,
) -> Result<Workers, String>
where
    H: FnMut(usize, kotone_stt::transcriber::Utterance) + Send + 'static,
    F: FnOnce(String) + Send + 'static,
{
    let count = config.source_count.max(1);
    let mut segmenters = Vec::with_capacity(count);
    for _ in 0..count {
        segmenters.push(kotone_stt::transcriber::Segmenter::new()?);
    }

    // 识别跟不上（如在线识别耗时）时最多缓存 8 句，避免阻塞采集线程。
    let (segments_tx, segments_rx) = mpsc::sync_channel::<(usize, Vec<f32>)>(8);
    let (go_tx, go_rx) = mpsc::channel::<()>();

    let vad_label = config.vad_label;
    let audio_from = config.audio_from;
    let mut gate = config.gate;
    let segment_worker = std::thread::Builder::new()
        .name(config.vad_thread_name.into())
        .spawn(move || {
            let (mut samples, mut peak, mut dropped, mut yielded) = (0usize, 0f32, 0usize, 0usize);
            let mut send = |index: usize, segment: Vec<f32>| {
                if segments_tx.try_send((index, segment)).is_err() {
                    dropped += 1;
                }
            };
            while let Ok((index, chunk)) = rx.recv() {
                if let Some(gate_fn) = gate.as_mut() {
                    match gate_fn() {
                        ChunkAction::Skip => continue,
                        ChunkAction::Restart => {
                            yielded += 1;
                            match kotone_stt::transcriber::Segmenter::new() {
                                Ok(fresh) => {
                                    if let Some(slot) = segmenters.get_mut(index) {
                                        *slot = fresh;
                                    }
                                }
                                Err(e) => {
                                    kotone_core::log::log(&format!("listen: {vad_label}: {e}"));
                                    break;
                                }
                            }
                        }
                        ChunkAction::Push => {}
                    }
                }
                samples += chunk.len();
                peak = chunk.iter().fold(peak, |m, x| m.max(x.abs()));
                let Some(segmenter) = segmenters.get_mut(index) else {
                    continue;
                };
                for segment in segmenter.push(&chunk) {
                    send(index, segment);
                }
            }
            for (index, segmenter) in segmenters.iter_mut().enumerate() {
                for segment in segmenter.flush() {
                    send(index, segment);
                }
            }
            let from = audio_from
                .as_deref()
                .map(|s| format!(" from {s}"))
                .unwrap_or_default();
            let yielded_note = if yielded > 0 {
                format!(", yielded the microphone {yielded} times")
            } else {
                String::new()
            };
            let dropped_note = if dropped > 0 {
                format!(", {dropped} sentences dropped (recognition too slow)")
            } else {
                String::new()
            };
            kotone_core::log::log(&format!(
                "listen: {vad_label} heard {:.1}s of audio{from} (peak {peak:.2}){yielded_note}{dropped_note}",
                samples as f32 / 16_000.0,
            ));
        })
        .map_err(|e| format!("无法启动切句线程：{e}"))?;

    let worker_app = app.clone();
    let stt_label = config.stt_label;
    let model = config.model;
    let caller = config.caller;
    let on_heard = config.on_heard;
    let on_fail = config.on_fail;
    let recognize_worker = std::thread::Builder::new()
        .name(config.stt_thread_name.into())
        .spawn(move || {
            if go_rx.recv().is_err() {
                return;
            }
            let fail = |why: String| {
                kotone_core::log::log(&format!("listen: {stt_label} can't recognize: {why}"));
                on_fail(why);
            };
            if model.local && model.follows_selected {
                if let Err(e) = ensure_local_running(&worker_app) {
                    return fail(e);
                }
            }
            let engines = worker_app.state::<crate::SharedState>().engines.clone();
            let Some(engine) = engines.get(&model.engine_id) else {
                return fail(format!("这个版本没有 {} 这个识别", model.engine_id));
            };
            if model.local {
                if let Err(e) = engine.warmup(&model.config) {
                    return fail(e);
                }
            }
            run_recognition_loop(
                engine,
                &model.config,
                &caller,
                &stt_label,
                &model.model_id,
                segments_rx,
                on_heard,
            );
        })
        .map_err(|e| format!("无法启动识别线程：{e}"))?;

    Ok(Workers {
        handles: vec![segment_worker, recognize_worker],
        start: go_tx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{mpsc, Mutex};

    use kotone_core::catalog::Caller;
    use kotone_core::connection::{Connection, ConnectionKind, SecretStore};
    use kotone_core::settings::Settings;
    use kotone_stt::hearing::stt::{
        EngineCapabilities, EngineRegistry, SessionConfig, SttEngine, SttEvent, SttSession,
        Transcript,
    };
    use tokio::sync::mpsc as tokio_mpsc;

    struct ScriptedEngine {
        outcomes: Mutex<VecDeque<Result<String, String>>>,
    }

    impl ScriptedEngine {
        fn new(outcomes: Vec<Result<String, String>>) -> Self {
            Self {
                outcomes: Mutex::new(VecDeque::from(outcomes)),
            }
        }
    }

    struct ScriptedSession(Result<String, String>);

    impl SttSession for ScriptedSession {
        fn push_audio(&mut self, _pcm: &[f32]) -> Result<(), String> {
            Ok(())
        }

        fn finalize(self: Box<Self>) -> Result<Transcript, String> {
            self.0.map(|text| Transcript {
                text,
                latency_ms: 0,
            })
        }

        fn cancel(&mut self) {}
    }

    impl SttEngine for ScriptedEngine {
        fn id(&self) -> &'static str {
            "deepseek-asr"
        }

        fn display_name(&self) -> &str {
            "DeepSeek ASR"
        }

        fn capabilities(&self) -> EngineCapabilities {
            EngineCapabilities {
                streaming: false,
                hotwords: false,
                gpu: false,
                offline: false,
                languages: vec!["auto".into()],
            }
        }

        fn is_ready(&self) -> bool {
            true
        }

        fn start_session(
            &self,
            _config: &SessionConfig,
            _events: tokio_mpsc::UnboundedSender<SttEvent>,
        ) -> Result<Box<dyn SttSession>, String> {
            let outcome = self
                .outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(String::new()));
            Ok(Box::new(ScriptedSession(outcome)))
        }
    }

    struct MemorySecrets(Mutex<std::collections::HashMap<String, String>>);

    impl SecretStore for MemorySecrets {
        fn get(&self, id: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(id).cloned())
        }

        fn set(&self, id: &str, value: &str) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert(id.to_string(), value.to_string());
            Ok(())
        }

        fn delete(&self, id: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(id);
            Ok(())
        }
    }

    #[test]
    fn error_log_throttles_after_first_until_every_tenth() {
        assert!(should_log_error(1));
        for n in 2..=9 {
            assert!(!should_log_error(n), "unexpected log at error {n}");
        }
        assert!(should_log_error(10));
        assert!(!should_log_error(11));
        assert!(should_log_error(20));
    }

    #[test]
    fn recognition_loop_routes_multi_source_segments_ignores_noise_and_counts_errors() {
        let engine = ScriptedEngine::new(vec![
            Ok("Hello team".into()),
            Ok("嗯".into()),
            Err("timeout".into()),
            Ok("敌人来了".into()),
        ]);
        let (tx, rx) = mpsc::channel();
        tx.send((0, vec![0.0; 16_000])).unwrap();
        tx.send((1, vec![0.0; 8_000])).unwrap();
        tx.send((1, vec![0.0; 8_000])).unwrap();
        tx.send((2, vec![0.0; 32_000])).unwrap();
        drop(tx);

        let caller = Caller::plugin("interpreter");
        let mut delivered = Vec::new();
        let (sentences, errors) = run_recognition_loop(
            &engine,
            &SessionConfig::default(),
            &caller,
            "plugin interpreter test",
            "deepseek-asr",
            rx,
            |idx, u| delivered.push((idx, u.text, u.language, u.duration_ms)),
        );

        assert_eq!((sentences, errors), (2, 1));
        assert_eq!(
            delivered,
            vec![
                (0, "Hello team".into(), "en", 1000),
                (2, "敌人来了".into(), "zh", 2000),
            ]
        );
    }

    #[test]
    fn resolve_listen_model_populates_remote_connection_secrets() {
        let mut settings = Settings::default();
        kotone_stt::model::set_active_in(&mut settings, "deepseek-asr", "deepseek-asr").unwrap();
        settings.connections.push(Connection {
            id: "conn-ds".into(),
            display_name: "DeepSeek".into(),
            kind: ConnectionKind::default(),
            provider: "deepseek".into(),
            base_url: "https://api.example.com/v1".into(),
            model: "deepseek-asr-v1".into(),
        });
        settings.assistant.connection_id = "conn-ds".into();

        let secrets = MemorySecrets(Mutex::new(std::collections::HashMap::from([(
            "conn-ds".to_string(),
            "sk-secret-test".to_string(),
        )])));

        let mut registry = EngineRegistry::new();
        registry.register(Box::new(ScriptedEngine::new(vec![])));

        let model = resolve_listen_model(&settings, &registry, Some(&secrets)).unwrap();
        assert!(!model.local);
        assert_eq!(model.engine_id, "deepseek-asr");
        assert_eq!(
            model.config.options["baseUrl"],
            "https://api.example.com/v1"
        );
        assert_eq!(model.config.options["remoteModel"], "deepseek-asr-v1");
        assert_eq!(model.config.options["apiKey"], "sk-secret-test");
    }
}
