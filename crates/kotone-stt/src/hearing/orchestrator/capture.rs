use super::*;

mod pump;

use self::pump::{spawn_level_forwarder, CapturePump, VadDegradeSignal, VadStop};

pub(super) struct SessionBeginError {
    pub(super) code: &'static str,
    pub(super) message: String,
}

impl SessionBeginError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// 会话从哪里开始：决定呼叫专用的收音策略。会话都是她的，ID 以 `assistant-wake-` 开头，宿主据此认作呼叫来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionOrigin {
    /// 语音唤醒（ADR 017），也是呼叫键 / 呼叫按钮的说一句就走：说完即提交。
    Wake { no_speech_timeout_ms: u32 },
    /// 呼叫键的录音笔（ADR 033 2026-11-26 修订）：按一下开始听，再按一下结束、直接交给她
    /// （不判停、没有预览）。
    CallDictation,
    /// 呼叫键的按住说话（ADR 054）：按下开始听，松开交给她（不判停、没有预览）。界面上不写“再按呼叫键结束”。
    CallHold,
}

fn kotone_core_assistant_one_shot() -> crate::hearing::interaction::InteractionMode {
    kotone_core::assistant::AssistantInteractionMode::OneShot.into()
}

/// 进行中的会话句柄
pub(super) struct ActiveSession {
    pub(super) stop_tx: Option<oneshot::Sender<()>>,
    pub(super) session_rx: Option<oneshot::Receiver<Box<dyn SttSession>>>,
    /// pump 线程据此决定收尾时 session.cancel() 还是交还 session
    pub(super) cancelled_flag: Arc<AtomicBool>,
    /// 录音采集 guard：drop 即停止采集线程
    pub(super) guard: Option<CaptureGuard>,
    pub(super) pump: tokio::task::JoinHandle<()>,
    pub(super) level_task: tokio::task::JoinHandle<()>,
}

impl ActiveSession {
    /// 取消 / 中止（调用方已经把它从 inner 里取出来）：标记取消、停采集、停 pump。
    pub(super) fn stop(&mut self) {
        self.cancelled_flag.store(true, Ordering::SeqCst);
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        drop(self.guard.take());
        self.pump.abort();
        self.level_task.abort();
    }
}

/// The release callback belongs to the actual microphone handle, not a UI state.
/// AudioHandle::drop joins the capture thread before admission is released.
pub(super) struct CaptureGuard {
    audio: Option<AudioHandle>,
    _completion: CaptureCompletion,
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        drop(self.audio.take());
    }
}

struct CaptureCompletion(Option<Arc<dyn Fn() + Send + Sync>>);

impl Drop for CaptureCompletion {
    fn drop(&mut self) {
        if let Some(finished) = &self.0 {
            finished();
        }
    }
}

impl Orchestrator {
    // ---------- 状态机操作 ----------

    /// 调用方持有 op；所有来源共享录音入场和失败收尾。
    pub(super) fn begin_admitted_with(
        &self,
        expected_gen: Option<u64>,
        origin: SessionOrigin,
    ) -> Result<(), String> {
        if !self.hearing_ready() {
            return Err(NOT_READY_BEGIN.into());
        }
        let settings = self.settings.read().unwrap().clone();
        // 上一次“还按着”没等到松开（钩子丢了松开那一下）：新会话不带着它，静音判停照常
        self.key_held.store(false, Ordering::SeqCst);
        let (policy, no_speech_timeout_ms) = match origin {
            SessionOrigin::Wake {
                no_speech_timeout_ms,
            } => (
                // 唤醒后：说完即提交（与助手“一句话”预设相同），不等热键。
                InteractionPolicy::from_preset(kotone_core_assistant_one_shot()),
                Some(no_speech_timeout_ms),
            ),
            // 录音笔：再按一下才结束；按住说话：松开结束。结束后直接交给她，没有预览。
            SessionOrigin::CallDictation | SessionOrigin::CallHold => (
                InteractionPolicy::from_preset(
                    crate::hearing::interaction::InteractionMode::Dictation,
                ),
                None,
            ),
        };
        // 要玩家再按一下才结束（录音笔）：告诉界面（气泡上写“再按呼叫键结束”）。
        let manual_stop = origin == SessionOrigin::CallDictation;
        {
            let mut inner = self.inner.lock().unwrap();
            if expected_gen.is_some_and(|gen| inner.gen != gen) {
                return Ok(());
            }
            if inner.state != OrchestratorState::Idle {
                return Err(format!("当前状态 {:?} 不能开始新会话", inner.state));
            }
            inner.process_case_id = Some(format!(
                "assistant-wake-{}-{}",
                crate::hearing::eval::new_session_id(),
                NEXT_PROCESS_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            ));
        }
        match self.begin_locked(settings, policy, no_speech_timeout_ms, manual_stop, None) {
            Ok(()) => Ok(()),
            Err(e) => {
                // 开始失败（如引擎/麦克风未就绪）：Error 保持到用户关闭或重试
                self.emit_process(
                    "session_failed",
                    json!({ "outcome": "error", "errorCode": e.code }),
                );
                self.toast_error(&e.message);
                Err(e.message)
            }
        }
    }

    /// 副作用顺序固定：建 STT session → before_capture → 开录音 → 发布会话（代际 +1）。`listen` 是自动化的“听一句”
    /// （ADR 056 第 4 期）：听到的一句交回给它，不要求接了她；它带的热词接在这一句的会话配置里。
    pub(super) fn begin_locked(
        &self,
        settings: Settings,
        policy: InteractionPolicy,
        no_speech_timeout_ms: Option<u32>,
        manual_stop: bool,
        listen: Option<ListenSlot>,
    ) -> Result<(), SessionBeginError> {
        if self.assistant.is_none() && listen.is_none() {
            return Err(SessionBeginError::new(
                "ASSISTANT_NOT_CONFIGURED",
                "助手尚未配置，请先设置助手连接",
            ));
        }
        let extra_hotwords = listen
            .as_ref()
            .map(|slot| slot.hotwords.as_slice())
            .unwrap_or_default();
        let SttStart { session, stt_rx } = self.start_stt_session(&settings, extra_hotwords)?;
        let (session, capture_completion, mut handle) = self.open_microphone(&settings, session)?;
        let pcm_rx = handle.pcm_rx.take().expect("audio handle pcm channel");
        let level_rx = handle.level_rx.take().expect("audio handle level channel");
        let audio_err_rx = handle.error_rx.take();

        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let (session_tx, session_rx) = oneshot::channel::<Box<dyn SttSession>>();
        let cancelled_flag = Arc::new(AtomicBool::new(false));

        let process_case_id = self
            .inner
            .lock()
            .unwrap()
            .process_case_id
            .clone()
            .unwrap_or_else(|| format!("session-{}", crate::hearing::eval::new_session_id()));
        let (vad, vad_warning_code) = self.prepare_vad(&settings, policy, no_speech_timeout_ms);
        let vad_degrade = Arc::new(VadDegradeSignal::default());

        let me = self.me.read().unwrap().clone();
        // begin 持有 op；所有异步结束回调必须携带本次即将发布的会话代际。
        let capture_gen = self.inner.lock().unwrap().gen + 1;
        let pump = CapturePump {
            session,
            stop_rx,
            session_tx,
            pcm_rx,
            stt_rx,
            audio_err_rx,
            vad,
            key_held: self.key_held.clone(),
            cancelled: cancelled_flag.clone(),
            emitter: self.emitter.clone(),
            case_id: process_case_id,
            vad_degrade: vad_degrade.clone(),
            max_session_duration: self.max_session_duration,
            first_partial_seen: false,
            me,
            capture_gen,
        }
        .spawn();
        let level_task = spawn_level_forwarder(self.emitter.clone(), level_rx);

        self.publish_listening(PreparedCapture {
            active: ActiveSession {
                stop_tx: Some(stop_tx),
                session_rx: Some(session_rx),
                cancelled_flag,
                guard: Some(CaptureGuard {
                    audio: Some(handle),
                    _completion: capture_completion,
                }),
                pump,
                level_task,
            },
            vad_degrade,
            vad_warning_code,
            manual_stop,
            listen,
        });
        Ok(())
    }

    /// 查引擎、组会话配置（热词、远程连接）、建 STT session。`extra_hotwords`（“听一句”带的）接在游戏配置的热词后面。
    fn start_stt_session(
        &self,
        settings: &Settings,
        extra_hotwords: &[String],
    ) -> Result<SttStart, SessionBeginError> {
        let stt_settings = self
            .session_settings
            .read()
            .unwrap()
            .clone()
            .unwrap_or_else(|| settings.clone());
        let engine_id = stt_settings.stt_engine.clone();
        let engine = self.engines.get(&engine_id).ok_or_else(|| {
            SessionBeginError::new(
                "STT_ENGINE_NOT_REGISTERED",
                format!("未注册的 STT 引擎: {engine_id}"),
            )
        })?;
        // 照会话用的那份设置查（不读 config.json，ADR 056）
        if !engine.ready_with(&stt_settings) {
            return Err(SessionBeginError::new(
                "STT_ENGINE_NOT_READY",
                format!(
                    "引擎「{}」未就绪（模型未下载），请到「设置 → 模型 → 语音识别」下载模型",
                    engine.display_name()
                ),
            ));
        }

        let active_profile = settings
            .active_profile_id
            .as_deref()
            .and_then(profile::get)
            .unwrap_or_else(GameProfile::builtin_generic);
        let mut cfg = build_session_config(&stt_settings, &engine_id, &active_profile);
        for word in extra_hotwords {
            if !cfg.hotwords.contains(word) {
                cfg.hotwords.push(word.clone());
            }
        }
        crate::hearing::stt::add_remote_connection(
            &stt_settings,
            &engine_id,
            &mut cfg,
            self.secrets.as_deref(),
        );

        let (stt_tx, stt_rx) = mpsc::unbounded_channel::<SttEvent>();
        let session = engine
            .start_session(&cfg, stt_tx)
            .map_err(|error| SessionBeginError::new("STT_SESSION_START_FAILED", error))?;
        Ok(SttStart { session, stt_rx })
    }

    /// before_capture（壳先停本机播报）→ 开录音。失败时取消已建的 session；
    /// CaptureCompletion 先于 before_capture 建好，失败返回时随之 drop（after_capture 恰好一次）。
    fn open_microphone(
        &self,
        settings: &Settings,
        session: Box<dyn SttSession>,
    ) -> Result<(Box<dyn SttSession>, CaptureCompletion, AudioHandle), SessionBeginError> {
        let capture_completion = CaptureCompletion(self.after_capture.clone());
        if let Some(before_capture) = &self.before_capture {
            if let Err(error) = before_capture() {
                let mut session = session;
                session.cancel();
                return Err(SessionBeginError::new(
                    "AUDIO_CAPTURE_PREPARATION_FAILED",
                    error,
                ));
            }
        }

        // 开录音失败要有清晰错误；已建的 session 取消掉
        let handle = match self.audio.start(&settings.audio_device_id) {
            Ok(h) => h,
            Err(e) => {
                let mut session = session;
                session.cancel();
                return Err(SessionBeginError::new("AUDIO_CAPTURE_START_FAILED", e));
            }
        };
        Ok((session, capture_completion, handle))
    }

    /// B3（VAD 静音判停，ADR-007）：初始化失败不能让整个输入模式失效。
    /// 降级后本轮按普通 toggle 会话运行：再次按热键即可结束并发送；solo
    /// 暂停自动续段，避免第二次热键按原语义把在途音频直接丢弃。
    fn prepare_vad(
        &self,
        settings: &Settings,
        policy: InteractionPolicy,
        no_speech_timeout_ms: Option<u32>,
    ) -> (Option<VadStop>, Option<&'static str>) {
        let use_vad = policy.end == EndTrigger::VadSilence;
        if use_vad {
            match self.vad_factory.as_ref() {
                Some(factory) => match factory(&settings.vad) {
                    Ok(vad) => {
                        let silence_ms = settings.vad_silence_ms.clamp(
                            *crate::hearing::vad::SILENCE_MS_RANGE.start(),
                            *crate::hearing::vad::SILENCE_MS_RANGE.end(),
                        );
                        (
                            Some(VadStop {
                                vad,
                                splitter: crate::hearing::vad::FrameSplitter::new(),
                                tracker: crate::hearing::vad::SilenceStopTracker::new(
                                    silence_ms,
                                    crate::hearing::vad::MIN_SESSION_MS,
                                )
                                .with_no_speech_timeout(no_speech_timeout_ms),
                            }),
                            None,
                        )
                    }
                    Err(error) => {
                        kotone_core::log::log(&format!(
                            "VAD 初始化失败，本次会话降级为热键结束: {error}"
                        ));
                        (None, Some("VAD_INIT_FAILED"))
                    }
                },
                None => {
                    kotone_core::log::log("VAD 工厂未接入，本次会话降级为热键结束");
                    (None, Some("VAD_NOT_CONFIGURED"))
                }
            }
        } else {
            (None, None)
        }
    }

    /// 发布会话：代际 +1、进入 Listening，再发 Listening 与诊断事件。
    fn publish_listening(&self, capture: PreparedCapture) {
        let PreparedCapture {
            active,
            vad_degrade,
            vad_warning_code,
            manual_stop,
            listen,
        } = capture;
        let mut inner = self.inner.lock().unwrap();
        inner.gen += 1;
        inner.state = OrchestratorState::Listening;
        inner.processing_cancel = None;
        inner.active = Some(active);
        inner.listen = listen;
        drop(inner);
        let listening_payload = match vad_warning_code {
            Some(_) => Some(json!({
                "warning": VAD_FALLBACK_WARNING,
                "manualStop": true
            })),
            None => manual_stop.then(|| json!({ "manualStop": true })),
        };
        self.emit_state(OrchestratorState::Listening, listening_payload);
        vad_degrade
            .listening_state_emitted
            .store(true, Ordering::SeqCst);
        if let Some(error_code) = vad_warning_code {
            self.emit_process(
                "vad_degraded",
                json!({
                    "outcome": "warning",
                    "errorCode": error_code,
                    "fallback": "hotkey_stop"
                }),
            );
        }
        if vad_degrade
            .inference_status
            .compare_exchange(1, 2, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.report_vad_inference_failure();
        }
        self.emit_process("capture_started", json!({ "resumed": false }));
    }

    /// VAD 推理失败（pump 或 begin 恰好一次）：仍在 Listening 时提示改用热键结束。
    /// 即使用户恰好已结束录音，也保留稳定错误码，但不把状态倒退回 Listening。
    fn report_vad_inference_failure(&self) {
        let listening = self.inner.lock().unwrap().state == OrchestratorState::Listening;
        if listening {
            self.emit_state(
                OrchestratorState::Listening,
                Some(json!({
                    "warning": VAD_FALLBACK_WARNING,
                    "manualStop": true,
                    "preserveText": true
                })),
            );
        }
        self.emit_process(
            "vad_degraded",
            json!({
                "outcome": "warning",
                "errorCode": "VAD_INFERENCE_FAILED",
                "fallback": "hotkey_stop"
            }),
        );
    }
}

/// start_stt_session 的产物：STT session 和它的事件通道。
struct SttStart {
    session: Box<dyn SttSession>,
    stt_rx: mpsc::UnboundedReceiver<SttEvent>,
}

/// 准备好、等着发布进 Inner 的一次收音。
struct PreparedCapture {
    active: ActiveSession,
    vad_degrade: Arc<VadDegradeSignal>,
    vad_warning_code: Option<&'static str>,
    /// 要玩家再按一下才结束（呼叫键的录音笔）：Listening 事件带 `manualStop`。
    manual_stop: bool,
    /// 自动化的“听一句”（ADR 056 第 4 期）。
    listen: Option<ListenSlot>,
}

/// 会话配置组装（纯函数，可单测）：profile 热词 → SessionConfig.hotwords，
/// 引擎专有配置取 engineOptions[engine_id]（缺省 Null）
pub(super) fn build_session_config(
    settings: &Settings,
    engine_id: &str,
    active_profile: &GameProfile,
) -> SessionConfig {
    SessionConfig {
        language: settings.language.clone(),
        hotwords: active_profile.hotwords.clone(),
        hotwords_score: settings.hotwords_score,
        options: settings.session_options(engine_id),
    }
}
