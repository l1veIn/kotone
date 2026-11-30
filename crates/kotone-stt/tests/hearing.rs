//! 识别会话（编排器，地基·听）全链路状态迁移集成测试：mock audio / vec emitter / 假的“听到以后”。
//! 原来是 kotone-core 的 tests/orchestrator.rs，编排器搬进 kotone-stt 时跟着搬过来（ADR 056）。
//!
//! ADR 056 第 2 期删掉了语音输入：编排器只剩她的会话（呼叫、唤醒、追问）。这里测的都是她的会话——
//! 听到的一句交给测试里的假处理器（[`AssistantTestHandler`]，就是测试里的“听到以后”：记下听到的话，
//! 返回一条提醒），提醒由 `AutomationScheduler` 落进临时目录。
//!
//! 原来借听写当载体的通用收音 / 识别机制（取消、重复开始、引擎未就绪、空识别、VAD 判停与降级、推流失败、
//! 时长上限、会话设置快照、“听”没就绪、开麦入场、排空缓冲 PCM、松手不丢句尾……）改用她的会话
//! （录音笔 / 说一句就走 / 唤醒 / 按住说话）跑同一个机制；只测语音输入本身的（预览、自动发送、确认 / 重试发送、
//! 往游戏里打字与焦点恢复、识别记录、重发上一句、评测录档、文字处理与它的热键、说话键与交互模式、松手宽限期、
//! 独奏续录、页内试说、ADR 041 打字不交错）按 ADR 056 第 2 期删了。
//!
//! 放 tests/（集成测试）：只走 kotone-stt 的公开接口；要碰内部状态的单元测试在
//! `src/hearing/orchestrator/tests.rs`。

#![allow(clippy::field_reassign_with_default)] // 测试用例按场景逐项改写 Settings 更易读

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use kotone_core::assistant::AssistantRequest;
use kotone_core::automation::AutomationScheduler;
use kotone_core::settings::Settings;
use kotone_stt::hearing::audio::{AudioBackend, AudioHandle};
use kotone_stt::hearing::orchestrator::{Emitter, Orchestrator, OrchestratorState};
use kotone_stt::hearing::stt::EngineRegistry;
use tokio::sync::{mpsc, Notify};

/// 10 倍速推送假音频的 mock 采集后端（每 5ms 推一个 50ms chunk）
struct MockAudioBackend;

impl AudioBackend for MockAudioBackend {
    fn start(&self, _device_id: &str) -> Result<AudioHandle, String> {
        let (pcm_tx, pcm_rx) = mpsc::unbounded_channel::<Vec<f32>>();
        let (level_tx, level_rx) = mpsc::unbounded_channel::<f32>();
        tokio::spawn(async move {
            loop {
                if pcm_tx.send(vec![0.1f32; 800]).is_err() {
                    break;
                }
                if level_tx.send(0.1f32).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        Ok(AudioHandle::detached(pcm_rx, level_rx))
    }
}

/// Vec 收集事件的 mock emitter
#[derive(Default)]
struct VecEmitter {
    events: Mutex<Vec<(String, serde_json::Value)>>,
}

impl VecEmitter {
    fn state_sequence(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(e, _)| e == kotone_stt::hearing::streams::STATE)
            .filter_map(|(_, p)| p.get("state")?.as_str().map(String::from))
            .collect()
    }
    fn partials(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(e, _)| e == kotone_stt::hearing::streams::PARTIAL)
            .filter_map(|(_, p)| p.get("text")?.as_str().map(String::from))
            .collect()
    }
    fn levels(&self) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(e, _)| e == kotone_stt::hearing::streams::LEVEL)
            .count()
    }
    /// 有没有一条事件满足条件（事件名, payload）
    fn has(&self, matches: impl Fn(&str, &serde_json::Value) -> bool) -> bool {
        self.count(matches) > 0
    }
    fn count(&self, matches: impl Fn(&str, &serde_json::Value) -> bool) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(e, p)| matches(e, p))
            .count()
    }
}

impl Emitter for VecEmitter {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        self.events
            .lock()
            .unwrap()
            .push((event.to_string(), payload));
    }
}

/// finalize 返回固定文本的 stub 引擎（测空转录等边界；mock-stream 的文本是钉死的）
struct StubFinalEngine {
    final_text: &'static str,
}

impl kotone_stt::hearing::stt::SttEngine for StubFinalEngine {
    fn id(&self) -> &'static str {
        "stub-final"
    }
    fn display_name(&self) -> &str {
        "Stub 固定文本引擎"
    }
    fn capabilities(&self) -> kotone_stt::hearing::stt::EngineCapabilities {
        kotone_stt::hearing::stt::EngineCapabilities {
            streaming: true,
            hotwords: false,
            gpu: false,
            offline: true,
            languages: vec!["zh".into()],
        }
    }
    fn is_ready(&self) -> bool {
        true
    }
    fn start_session(
        &self,
        _cfg: &kotone_stt::hearing::stt::SessionConfig,
        _events: mpsc::UnboundedSender<kotone_stt::hearing::stt::SttEvent>,
    ) -> Result<Box<dyn kotone_stt::hearing::stt::SttSession>, String> {
        Ok(Box::new(StubFinalSession {
            final_text: self.final_text,
            cancelled: false,
        }))
    }
}

struct StubFinalSession {
    final_text: &'static str,
    cancelled: bool,
}

impl kotone_stt::hearing::stt::SttSession for StubFinalSession {
    fn push_audio(&mut self, _pcm: &[f32]) -> Result<(), String> {
        if self.cancelled {
            return Err("会话已取消".into());
        }
        Ok(())
    }
    fn finalize(self: Box<Self>) -> Result<kotone_stt::hearing::stt::Transcript, String> {
        if self.cancelled {
            return Err("会话已取消".into());
        }
        Ok(kotone_stt::hearing::stt::Transcript {
            text: self.final_text.into(),
            latency_ms: 1,
        })
    }
    fn cancel(&mut self) {
        self.cancelled = true;
    }
}

/// 数采样的引擎：finalize 把收到的采样总数当作识别文本交出去
/// （原来靠识别记录的 audioMs 看灌进 session 的音频有多少；识别记录删了，改由她听到的话带出来）。
struct CountingEngine;

impl kotone_stt::hearing::stt::SttEngine for CountingEngine {
    fn id(&self) -> &'static str {
        "counting"
    }
    fn display_name(&self) -> &str {
        "数采样测试引擎"
    }
    fn capabilities(&self) -> kotone_stt::hearing::stt::EngineCapabilities {
        kotone_stt::hearing::stt::EngineCapabilities {
            streaming: true,
            hotwords: false,
            gpu: false,
            offline: true,
            languages: vec!["zh".into()],
        }
    }
    fn is_ready(&self) -> bool {
        true
    }
    fn start_session(
        &self,
        _cfg: &kotone_stt::hearing::stt::SessionConfig,
        _events: mpsc::UnboundedSender<kotone_stt::hearing::stt::SttEvent>,
    ) -> Result<Box<dyn kotone_stt::hearing::stt::SttSession>, String> {
        Ok(Box::new(CountingSession { samples: 0 }))
    }
}

struct CountingSession {
    samples: usize,
}

impl kotone_stt::hearing::stt::SttSession for CountingSession {
    fn push_audio(&mut self, pcm: &[f32]) -> Result<(), String> {
        self.samples += pcm.len();
        Ok(())
    }
    fn finalize(self: Box<Self>) -> Result<kotone_stt::hearing::stt::Transcript, String> {
        Ok(kotone_stt::hearing::stt::Transcript {
            text: self.samples.to_string(),
            latency_ms: 1,
        })
    }
    fn cancel(&mut self) {}
}

/// 恒未就绪的占位引擎：模拟「引擎未就绪」路径（不能再用 sherpa 占位——
/// CLI 默认 feature 带 sherpa 后，workspace 构建下 sherpa 在真机是就绪的）
struct NeverReadyEngine;
impl kotone_stt::hearing::stt::SttEngine for NeverReadyEngine {
    fn id(&self) -> &'static str {
        "never-ready"
    }
    fn display_name(&self) -> &str {
        "恒未就绪占位引擎"
    }
    fn capabilities(&self) -> kotone_stt::hearing::stt::EngineCapabilities {
        kotone_stt::hearing::stt::EngineCapabilities {
            streaming: false,
            hotwords: false,
            gpu: false,
            offline: true,
            languages: vec![],
        }
    }
    fn is_ready(&self) -> bool {
        false
    }
    fn start_session(
        &self,
        _cfg: &kotone_stt::hearing::stt::SessionConfig,
        _events: mpsc::UnboundedSender<kotone_stt::hearing::stt::SttEvent>,
    ) -> Result<Box<dyn kotone_stt::hearing::stt::SttSession>, String> {
        unreachable!("恒未就绪引擎不会 start_session")
    }
}

/// 第一帧音频即失败的引擎：验证 pump 错误不会静默退出并把状态留在 Listening。
struct PushFailEngine;

impl kotone_stt::hearing::stt::SttEngine for PushFailEngine {
    fn id(&self) -> &'static str {
        "push-fail"
    }
    fn display_name(&self) -> &str {
        "Push 失败测试引擎"
    }
    fn capabilities(&self) -> kotone_stt::hearing::stt::EngineCapabilities {
        kotone_stt::hearing::stt::EngineCapabilities {
            streaming: true,
            hotwords: false,
            gpu: false,
            offline: true,
            languages: vec!["zh".into()],
        }
    }
    fn is_ready(&self) -> bool {
        true
    }
    fn start_session(
        &self,
        _cfg: &kotone_stt::hearing::stt::SessionConfig,
        _events: mpsc::UnboundedSender<kotone_stt::hearing::stt::SttEvent>,
    ) -> Result<Box<dyn kotone_stt::hearing::stt::SttSession>, String> {
        Ok(Box::new(PushFailSession))
    }
}

struct PushFailSession;

impl kotone_stt::hearing::stt::SttSession for PushFailSession {
    fn push_audio(&mut self, _pcm: &[f32]) -> Result<(), String> {
        Err("测试推流故障".into())
    }
    fn finalize(self: Box<Self>) -> Result<kotone_stt::hearing::stt::Transcript, String> {
        unreachable!("push_audio 失败后不应 finalize")
    }
    fn cancel(&mut self) {}
}

/// 测试里的“听到以后”：她的处理器。记下听到的话，返回一条五分钟后的喝水提醒；
/// `release` 给出时处理到一半停住，等测试放行（故意不看取消令牌，看会话所有者会不会丢掉迟到的结果）。
struct AssistantTestHandler {
    entered: Arc<Notify>,
    release: Option<Arc<Notify>>,
    requests: Arc<Mutex<Vec<AssistantRequest>>>,
}

impl kotone_core::assistant::AssistantHandler for AssistantTestHandler {
    fn handle<'a>(
        &'a self,
        request: AssistantRequest,
        _: kotone_core::cancel::CancellationToken,
    ) -> kotone_core::assistant::AssistantFuture<'a> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.entered.notify_one();
            if let Some(release) = &self.release {
                release.notified().await; // deliberately ignores token; owner must reject late results
            }
            Ok(kotone_core::assistant::AssistantPlan {
                message: "已安排喝水提醒".into(),
                reminders: vec![kotone_core::reminders::ReminderIntent {
                    delay_seconds: 300,
                    text: "喝水".into(),
                    delivery: vec![kotone_core::reminders::DeliveryKind::Voice],
                }],
            })
        })
    }
}

/// 测试默认设置：mock-stream 引擎，不依赖真实 ~/.kotone 的游戏配置。
fn test_settings() -> Settings {
    let mut settings = Settings::default();
    settings.stt_engine = "mock-stream".into();
    settings.active_profile_id = None; // 测试不依赖真实 ~/.kotone
    settings
}

fn settings_for(engine_id: &str) -> Settings {
    let mut settings = test_settings();
    settings.stt_engine = engine_id.into();
    settings
}

/// 内置引擎（mock-stream 等）+ 恒未就绪引擎
fn test_engines() -> EngineRegistry {
    let mut registry = EngineRegistry::new();
    kotone_stt::register_builtin(&mut registry);
    registry.register(Box::new(NeverReadyEngine));
    registry
}

fn engines_with(engine: impl kotone_stt::hearing::stt::SttEngine + 'static) -> EngineRegistry {
    let mut registry = EngineRegistry::new();
    registry.register(Box::new(engine));
    registry
}

/// 她的会话夹具：编排器 + 事件 + 她听到的话 + 提醒队列（临时目录）。
struct Her {
    orch: Arc<Orchestrator>,
    emitter: Arc<VecEmitter>,
    requests: Arc<Mutex<Vec<AssistantRequest>>>,
    queue: Arc<AutomationScheduler>,
    entered: Arc<Notify>,
    dir: tempfile::TempDir,
}

impl Her {
    /// 她（假处理器）听到的话，按先后
    fn heard(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.text.clone())
            .collect()
    }
}

/// 默认的她：MockAudioBackend + mock-stream；`tune` 在 into_arc 前调整字段 / 接 before/after_capture。
fn her(tune: impl FnOnce(Orchestrator) -> Orchestrator) -> Her {
    her_on(
        Arc::new(MockAudioBackend),
        test_engines(),
        test_settings(),
        None,
        tune,
    )
}

fn her_on(
    audio: Arc<dyn AudioBackend>,
    engines: EngineRegistry,
    settings: Settings,
    release: Option<Arc<Notify>>,
    tune: impl FnOnce(Orchestrator) -> Orchestrator,
) -> Her {
    let dir = tempfile::tempdir().unwrap();
    let queue = AutomationScheduler::open(dir.path().join("automation-runs.json")).unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let entered = Arc::new(Notify::new());
    let emitter = Arc::new(VecEmitter::default());
    let mut orch = Orchestrator::new(
        Arc::new(RwLock::new(settings)),
        Arc::new(engines),
        audio,
        emitter.clone(),
    )
    .with_assistant(
        Arc::new(AssistantTestHandler {
            entered: entered.clone(),
            release,
            requests: requests.clone(),
        }),
        queue.clone(),
    );
    orch.toast_dwell = Duration::from_millis(10);
    orch.finalize_timeout = Duration::from_secs(2);
    let orch = tune(orch).into_arc();
    Her {
        orch,
        emitter,
        requests,
        queue,
        entered,
        dir,
    }
}

/// 轮询等待目标状态（VAD 判停是异步的：pump → end() → finalize → 她）
async fn wait_state(orch: &Orchestrator, want: OrchestratorState, timeout: Duration) {
    let start = std::time::Instant::now();
    while orch.state() != want {
        assert!(
            start.elapsed() < timeout,
            "等待状态 {want:?} 超时（当前 {:?}）",
            orch.state()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_heard(her: &Her, timeout: Duration) {
    let start = std::time::Instant::now();
    while her.requests.lock().unwrap().is_empty() {
        assert!(start.elapsed() < timeout, "等她听到超时");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------- 她的会话：通用状态迁移 ----------

/// 录音笔全链路：Listening（partial、电平）→ 结束 → Transcribing → Processing（她拿到最终文本）→ Success → Idle
#[tokio::test]
async fn her_session_full_transitions() {
    let her = her(|o| o);

    her.orch.call_assistant_dictation(None).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);

    // 等 partial（Windows 定时器粒度约 15.6ms，留足余量：500ms ≈ 30+ chunk > 8000 采样阈值）
    tokio::time::sleep(Duration::from_millis(500)).await;
    let partials = her.emitter.partials();
    assert!(
        partials.contains(&"对面".to_string()),
        "partials: {partials:?}, all events: {:?}",
        her.emitter.events.lock().unwrap()
    );
    assert!(her.emitter.levels() > 0, "录音期间应有 RMS 电平事件");

    her.orch.end().await.unwrap();
    assert_eq!(her.orch.state(), OrchestratorState::Success);
    // 最终文本：她处理时状态里带着这句，处理器收到的也是这句
    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::STATE
            && payload["state"] == "processing"
            && payload["payload"]["text"] == "对面打野在下路"
    }));
    assert_eq!(her.heard(), ["对面打野在下路"]);

    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(her.orch.state(), OrchestratorState::Idle);

    let seq = her.emitter.state_sequence();
    for expected in ["listening", "transcribing", "processing", "success", "idle"] {
        assert!(
            seq.contains(&expected.to_string()),
            "缺状态 {expected}: {seq:?}"
        );
    }
}

#[tokio::test]
async fn cancel_during_listening_returns_to_idle() {
    let her = her(|o| o);
    her.orch.call_assistant_dictation(None).await;
    tokio::time::sleep(Duration::from_millis(30)).await;

    her.orch.cancel().await;
    assert_eq!(her.orch.state(), OrchestratorState::Idle);
    assert!(her.emitter.state_sequence().contains(&"idle".to_string()));

    // 取消后不能再 end；她也不应收到任何话
    assert!(her.orch.end().await.is_err());
    assert!(her.heard().is_empty());

    // 取消后可重新开始新会话
    her.orch.call_assistant_dictation(None).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    her.orch.cancel().await;
}

#[tokio::test]
async fn double_begin_rejected() {
    let her = her(|o| o);
    her.orch.begin_assistant_wake(5_000).await.unwrap();
    let second = her.orch.begin_assistant_wake(5_000).await;
    assert!(second.is_err(), "Listening 状态不允许再次开始");
    her.orch.cancel().await;
}

#[tokio::test]
async fn begin_with_unready_engine_keeps_error_visible_until_acknowledged() {
    // NeverReadyEngine 恒未就绪（X-ASR 真机已就绪，不能再用它模拟）
    let her = her(|o| {
        o.settings().write().unwrap().stt_engine = "never-ready".into();
        o
    });
    let r = her.orch.begin_assistant_wake(5_000).await;
    assert!(r.is_err(), "未就绪引擎应开始失败");
    // Error 已发出；即使超过 dwell 也必须保留，直到用户明确关闭。
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(her.orch.state(), OrchestratorState::Error);
    assert!(her.emitter.state_sequence().contains(&"error".to_string()));
    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::PROCESS
            && payload["activity"] == "session_failed"
            && payload["data"]["errorCode"] == "STT_ENGINE_NOT_READY"
    }));
    her.orch.cancel().await;
    assert_eq!(her.orch.state(), OrchestratorState::Idle);
}

/// 她处理中再按呼叫键 = 取消（回 Idle），处理器迟到的结果不能改写状态、不能落提醒
#[tokio::test]
async fn call_key_during_her_processing_cancels_and_late_result_is_dropped() {
    let release = Arc::new(Notify::new());
    let her = her_on(
        Arc::new(MockAudioBackend),
        test_engines(),
        test_settings(),
        Some(release.clone()),
        |o| o,
    );
    her.orch.call_assistant_dictation(None).await;
    tokio::time::sleep(Duration::from_millis(30)).await;

    // 后台结束这句，等她开始处理后按呼叫键
    let ending_orch = her.orch.clone();
    let ending = tokio::spawn(async move { ending_orch.end().await });
    tokio::time::timeout(Duration::from_secs(1), her.entered.notified())
        .await
        .unwrap();
    assert_eq!(her.orch.state(), OrchestratorState::Processing);

    her.orch.call_assistant_dictation(None).await;
    assert_eq!(
        her.orch.state(),
        OrchestratorState::Idle,
        "她处理中按呼叫键应取消"
    );
    release.notify_one();
    let _ = ending.await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        her.orch.state(),
        OrchestratorState::Idle,
        "取消后不应被过期结果改写"
    );
    assert!(her.queue.list().is_empty());
    assert!(!her
        .emitter
        .has(|event, _| event == kotone_stt::hearing::streams::ASSISTANT));
}

/// 按住说话：Success 提示还在的时候按下 = 立即开始下一句（「第一次按没反应」修复）
#[tokio::test]
async fn hold_press_during_success_starts_next_session() {
    let her = her(|mut o| {
        o.toast_dwell = Duration::from_secs(10); // 让 Success 稳定停住
        o
    });
    her.orch.call_assistant_dictation(None).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    her.orch.end().await.unwrap();
    assert_eq!(her.orch.state(), OrchestratorState::Success);

    // 驻留期内按下：不被忽略，清掉提示并开新会话
    her.orch.call_assistant_hold_press(None).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    assert_eq!(her.heard().len(), 1, "上一句只交给她一次");

    her.orch.cancel().await;
}

/// 录音笔：Success 提示还在的时候按呼叫键同样立即开始下一句（与按住说话同语义）
#[tokio::test]
async fn call_key_dictation_during_success_starts_next_session() {
    let her = her(|mut o| {
        o.toast_dwell = Duration::from_secs(10); // 让 Success 稳定停住
        o
    });
    her.orch.call_assistant_dictation(None).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    her.orch.end().await.unwrap();
    assert_eq!(her.orch.state(), OrchestratorState::Success);

    her.orch.call_assistant_dictation(None).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    assert_eq!(her.heard().len(), 1, "上一句只交给她一次");

    her.orch.cancel().await;
}

/// 空转录应明确提示用户重试：不交给她，但保留可操作的错误状态。
#[tokio::test]
async fn empty_finalize_shows_actionable_error() {
    let her = her_on(
        Arc::new(MockAudioBackend),
        engines_with(StubFinalEngine { final_text: "" }),
        settings_for("stub-final"),
        None,
        |o| o,
    );

    her.orch.call_assistant_dictation(None).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    her.orch.end().await.unwrap();

    // 不经 Processing/Success，但要以 Error 状态给出可操作的反馈。
    assert_eq!(her.orch.state(), OrchestratorState::Error);
    let seq = her.emitter.state_sequence();
    for unexpected in ["processing", "success"] {
        assert!(
            !seq.contains(&unexpected.to_string()),
            "空转录不应经过 {unexpected}: {seq:?}"
        );
    }
    assert!(
        seq.contains(&"error".to_string()),
        "应发出 error 状态事件: {seq:?}"
    );
    // 空文本不交给她
    assert!(her.heard().is_empty(), "空转录不应交给她");
    assert!(!her
        .emitter
        .has(|event, _| event == kotone_stt::hearing::streams::ASSISTANT));
    // 确认提示后可正常开始新会话。
    her.orch.cancel().await;
    assert_eq!(her.orch.state(), OrchestratorState::Idle);
    her.orch.call_assistant_dictation(None).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    her.orch.cancel().await;
}

// ---------- 说一句就走（VAD 判停，ADR-007） ----------

/// 脚本化 VAD：按预设序列逐帧返回语音判定（序列用完后恒返回尾部值）
struct ScriptVad {
    script: Vec<bool>,
    idx: usize,
}

impl ScriptVad {
    /// n_speech 帧语音后恒静音
    fn speech_then_silence(n_speech: usize) -> Self {
        Self {
            script: vec![true; n_speech],
            idx: 0,
        }
    }
    /// 恒静音（永不判停）
    fn all_silence() -> Self {
        Self {
            script: Vec::new(),
            idx: 0,
        }
    }
}

impl kotone_stt::hearing::vad::Vad for ScriptVad {
    fn push_frame(&mut self, _frame: &[f32]) -> Result<bool, String> {
        let v = self.script.get(self.idx).copied().unwrap_or(false);
        self.idx += 1;
        Ok(v)
    }
    fn reset(&mut self) {
        self.idx = 0;
    }
}

struct FailingVad;

impl kotone_stt::hearing::vad::Vad for FailingVad {
    fn push_frame(&mut self, _frame: &[f32]) -> Result<bool, String> {
        Err("native VAD inference failed".to_string())
    }

    fn reset(&mut self) {}
}

/// 脚本 VAD 只喂第一个会话；之后的会话拿到恒静音 VAD（不再判停）。
fn script_vad(vad: ScriptVad) -> kotone_stt::hearing::vad::VadFactory {
    let vad = Mutex::new(Some(vad));
    Arc::new(move |_| {
        Ok(Box::new(
            vad.lock()
                .unwrap()
                .take()
                .unwrap_or_else(ScriptVad::all_silence),
        ) as Box<dyn kotone_stt::hearing::vad::Vad>)
    })
}

/// 说一句就走的她：快阈值（210ms）+ 脚本 VAD
fn her_one_shot(vad: ScriptVad) -> Her {
    her(|mut o| {
        o.settings().write().unwrap().vad_silence_ms = 210; // 7 帧静音即判停（测试快进）
        o.vad_factory = Some(script_vad(vad));
        o
    })
}

/// 说一句就走全链路：按一下开始 → VAD 判停（无需再按）→ 直接交给她 → Success → Idle
#[tokio::test]
async fn one_shot_vad_stop_hands_over_to_her() {
    // 剧本：30 帧语音（900ms > 最短保护 500ms）后恒静音 → 210ms 阈值判停
    let her = her_one_shot(ScriptVad::speech_then_silence(30));

    her.orch.call_assistant(None, 5_000).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);

    // VAD 判停自动结束（不用任何按键）→ 她 → Success
    wait_state(
        &her.orch,
        OrchestratorState::Success,
        Duration::from_secs(5),
    )
    .await;

    // 判停事件已外发（CLI/前端可观测）
    assert!(
        her.emitter
            .has(|event, _| event == kotone_stt::hearing::streams::VAD_STOP),
        "应发出 kotone://hearing/vad-stop 事件"
    );
    // 转写完直接交给她 mock 最终文本，中间没有别的停留
    assert_eq!(her.heard(), ["对面打野在下路"]);
    // （Success 停 10ms 就回 Idle，读事件时可能已经多了一条 idle，不算在内）
    let seq: Vec<String> = her
        .emitter
        .state_sequence()
        .into_iter()
        .filter(|state| state != "idle")
        .collect();
    assert_eq!(
        seq,
        ["listening", "transcribing", "processing", "success"],
        "说一句就走只经过 听 → 识别 → 她处理 → 成功"
    );
    // toast 后自动回 Idle
    wait_state(&her.orch, OrchestratorState::Idle, Duration::from_secs(2)).await;
}

/// 呼叫键兜底：VAD 失效（恒静音不判停）时再按呼叫键强制结束仍生效
#[tokio::test]
async fn one_shot_call_key_force_end_when_vad_never_stops() {
    let her = her_one_shot(ScriptVad::all_silence());

    her.orch.call_assistant(None, 5_000).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        her.orch.state(),
        OrchestratorState::Listening,
        "恒静音剧本下 VAD 不应判停"
    );

    her.orch.call_assistant(None, 5_000).await; // 呼叫键强制结束（兜底恒在）
    wait_state(
        &her.orch,
        OrchestratorState::Success,
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(her.heard(), ["对面打野在下路"]);
}

/// 未接入 VAD 工厂：仍开始收音，提示降级并允许再按一次结束、交给她。
#[tokio::test]
async fn one_shot_without_vad_factory_falls_back_to_manual_stop() {
    let her = her(|o| o); // vad_factory 保持 None（未接入）

    her.orch.call_assistant(None, 5_000).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::STATE
            && payload["state"] == "listening"
            && payload["payload"]["warning"]
                .as_str()
                .is_some_and(|warning| warning.contains("再按一次热键"))
    }));
    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::PROCESS
            && payload["activity"] == "vad_degraded"
            && payload["data"]["errorCode"] == "VAD_NOT_CONFIGURED"
    }));

    tokio::time::sleep(Duration::from_millis(60)).await;
    her.orch.call_assistant(None, 5_000).await;
    assert_eq!(her.heard(), ["对面打野在下路"]);
}

/// VAD 原生初始化失败与未接入走同一条可恢复路径，并留下稳定诊断码。
#[tokio::test]
async fn one_shot_vad_init_failure_falls_back_and_records_code() {
    let her = her(|mut o| {
        o.vad_factory = Some(Arc::new(|_| Err("native VAD init failed".to_string())));
        o
    });

    her.orch.call_assistant(None, 5_000).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::PROCESS
            && payload["activity"] == "vad_degraded"
            && payload["data"]["errorCode"] == "VAD_INIT_FAILED"
    }));
    tokio::time::sleep(Duration::from_millis(60)).await;
    her.orch.call_assistant(None, 5_000).await;
    assert!(!her.heard().is_empty());
}

/// 首帧推理失败可能与 Listening 状态建立并发发生；降级必须只上报一次，
/// 且本轮变为“再按一次结束并交给她”。
#[tokio::test]
async fn one_shot_vad_inference_failure_falls_back_without_startup_race() {
    let her = her(|mut o| {
        o.vad_factory = Some(Arc::new(|_| {
            Ok(Box::new(FailingVad) as Box<dyn kotone_stt::hearing::vad::Vad>)
        }));
        o
    });
    let inference_failed = |event: &str, payload: &serde_json::Value| {
        event == kotone_stt::hearing::streams::PROCESS
            && payload["activity"] == "vad_degraded"
            && payload["data"]["errorCode"] == "VAD_INFERENCE_FAILED"
    };

    her.orch.call_assistant(None, 5_000).await;
    for _ in 0..50 {
        if her.emitter.has(inference_failed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    assert_eq!(her.emitter.count(inference_failed), 1);
    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::STATE
            && payload["state"] == "listening"
            && payload["payload"]["warning"].is_string()
    }));

    her.orch.call_assistant(None, 5_000).await;
    assert_eq!(her.heard(), ["对面打野在下路"]);
    assert_ne!(her.orch.state(), OrchestratorState::Listening);
}

// ---------- 会话中止：推流失败、时长上限 ----------

#[tokio::test]
async fn push_audio_failure_aborts_session_with_visible_error() {
    let her = her_on(
        Arc::new(MockAudioBackend),
        engines_with(PushFailEngine),
        settings_for("push-fail"),
        None,
        |o| o,
    );

    her.orch.call_assistant_dictation(None).await;
    wait_state(&her.orch, OrchestratorState::Error, Duration::from_secs(2)).await;

    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::STATE
            && payload["state"] == "error"
            && payload["payload"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("测试推流故障"))
    }));
    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::PROCESS
            && payload["activity"] == "session_aborted"
            && payload["data"]["errorCode"] == "STT_AUDIO_PUSH_FAILED"
    }));
}

#[tokio::test]
async fn session_duration_limit_aborts_and_reports_visible_error() {
    let her = her(|mut o| {
        o.max_session_duration = Duration::from_millis(30);
        o
    });

    her.orch.call_assistant_dictation(None).await;
    wait_state(&her.orch, OrchestratorState::Error, Duration::from_secs(2)).await;

    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::PROCESS
            && payload["activity"] == "session_aborted"
            && payload["data"]["errorCode"] == "SESSION_DURATION_LIMIT"
    }));
    assert!(her.emitter.has(|event, payload| {
        event == kotone_stt::hearing::streams::STATE
            && payload["state"] == "error"
            && payload["payload"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("10 分钟"))
    }));
}

// ---------- “听”的就绪与会话设置快照（ADR 056） ----------

/// 编排器问“听”就绪没有（ADR 056：桌面端由 `Hearing` 装上；这里用一个开关模拟本地模型加载 / 卸下）。
fn ready_switch(orch: &Orchestrator, ready: bool) -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(ready));
    let probe = flag.clone();
    orch.set_ready_probe(Some(Arc::new(move || probe.load(Ordering::SeqCst))));
    flag
}

#[tokio::test]
async fn loaded_model_keeps_its_engine_settings_until_unloaded() {
    let her = her(|o| o);
    let orch = &her.orch;
    let ready = ready_switch(orch, true);
    let started_settings = orch.settings().read().unwrap().clone();
    orch.lock_session_settings(started_settings);
    // 模拟加载以后在设置页选中了尚未就绪的新引擎。
    orch.settings().write().unwrap().stt_engine = "never-ready".into();

    orch.begin_assistant_wake(5_000)
        .await
        .expect("本地模型加载期间应继续使用加载时快照里的 mock-stream");
    assert_eq!(orch.state(), OrchestratorState::Listening);
    orch.cancel().await;

    // 卸下：不再就绪，解除快照
    ready.store(false, Ordering::SeqCst);
    orch.unlock_session_settings();
    assert!(orch
        .begin_assistant_wake(5_000)
        .await
        .unwrap_err()
        .contains("还没准备好"));
    // 模拟下一次加载，重新锁定当前设置。卸下本身不退化为 CLI 的开放入口。
    let next_settings = orch.settings().read().unwrap().clone();
    orch.lock_session_settings(next_settings);
    ready.store(true, Ordering::SeqCst);
    let error = orch
        .begin_assistant_wake(5_000)
        .await
        .expect_err("重新加载后应使用当前设置的 never-ready");
    assert!(error.contains("未就绪"));
    orch.cancel().await;
}

/// “听”没就绪（卸下的第一步）：排着队的旧呼叫键作废，新的呼叫键也开始不了；
/// 已经在听的这句，作废票据的呼叫键结束不了它，她什么也收不到。
#[tokio::test]
async fn hearing_not_ready_rejects_queued_call_key() {
    let her = her(|o| o);
    let orch = &her.orch;
    let queued = orch.hotkey_input_ticket();
    // 卸下的第一步：不再就绪、排着队的热键票据作废
    let ready = ready_switch(orch, false);
    orch.invalidate_hotkey_inputs();
    orch.call_assistant_hold_press(Some(queued)).await;
    orch.call_assistant_dictation(Some(queued)).await;
    assert_eq!(orch.state(), OrchestratorState::Idle);
    // 新票据也开始不了，也不弹错误
    let fresh = orch.hotkey_input_ticket();
    orch.call_assistant_hold_press(Some(fresh)).await;
    orch.call_assistant_dictation(Some(fresh)).await;
    orch.call_assistant(Some(fresh), 5_000).await;
    assert_eq!(orch.state(), OrchestratorState::Idle);
    assert!(orch
        .begin_assistant_wake(5_000)
        .await
        .unwrap_err()
        .contains("还没准备好"));

    let settings = orch.settings().read().unwrap().clone();
    orch.lock_session_settings(settings);
    ready.store(true, Ordering::SeqCst);
    let ticket = orch.hotkey_input_ticket();
    orch.call_assistant_dictation(Some(ticket)).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    tokio::time::sleep(Duration::from_millis(60)).await;
    ready.store(false, Ordering::SeqCst);
    orch.invalidate_hotkey_inputs();
    orch.call_assistant_dictation(Some(ticket)).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    assert!(her.heard().is_empty());
    orch.cancel().await;
}

// ---------- 她：提醒落盘、取消与迟到结果 ----------

fn assistant_orchestrator(
    handler: Arc<dyn kotone_core::assistant::AssistantHandler>,
    reminders: Arc<AutomationScheduler>,
    emitter: Arc<VecEmitter>,
) -> Arc<Orchestrator> {
    assistant_orchestrator_builder(handler, reminders, emitter).into_arc()
}

fn assistant_orchestrator_builder(
    handler: Arc<dyn kotone_core::assistant::AssistantHandler>,
    reminders: Arc<AutomationScheduler>,
    emitter: Arc<VecEmitter>,
) -> Orchestrator {
    let mut settings = test_settings();
    // 配一个跑不起来的文字处理流程：她的会话不能经过文字处理
    settings.post_processing = kotone_core::postprocess::PostProcessingConfig::with_pipeline(
        true,
        kotone_core::postprocess::PipelineConfig {
            id: "must-not-run".into(),
            display_name: "must-not-run".into(),
            steps: vec![kotone_core::postprocess::PipelineStepConfig {
                id: "missing".into(),
                processor_id: "not-registered".into(),
                enabled: true,
                config: serde_json::Value::Null,
                timeout_ms: 1_000,
                on_error: kotone_core::postprocess::StepFailurePolicy::Required,
            }],
        },
    );
    let mut engines = EngineRegistry::new();
    kotone_stt::register_builtin(&mut engines);
    let mut orch = Orchestrator::new(
        Arc::new(RwLock::new(settings)),
        Arc::new(engines),
        Arc::new(MockAudioBackend),
        emitter,
    )
    .with_assistant(handler, reminders);
    orch.toast_dwell = Duration::from_secs(10);
    orch
}

#[tokio::test]
async fn assistant_recognition_schedules_without_postprocessing_or_injecting() {
    let dir = tempfile::tempdir().unwrap();
    let queue = AutomationScheduler::open(dir.path().join("automation-runs.json")).unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(AssistantTestHandler {
        entered: Arc::new(Notify::new()),
        release: None,
        requests: requests.clone(),
    });
    let emitter = Arc::new(VecEmitter::default());
    let orch = assistant_orchestrator(handler, queue.clone(), emitter.clone());
    // 呼叫键的录音笔：按一下开始听
    orch.call_assistant_dictation(None).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    assert!(emitter
        .events
        .lock()
        .unwrap()
        .iter()
        .any(|(event, payload)| {
            event == kotone_stt::hearing::streams::STATE
                && payload["state"] == "listening"
                && payload["payload"]["purpose"] == "assistant"
        }));
    tokio::time::sleep(Duration::from_millis(60)).await;
    // 再按一下呼叫键才交给她
    orch.call_assistant_dictation(None).await;
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(2)).await;
    assert_eq!(orch.state(), OrchestratorState::Success);
    let reminders = queue.list();
    assert_eq!(reminders.len(), 1);
    let requests = requests.lock().unwrap();
    assert_eq!(reminders[0].due_at_ms, requests[0].received_at_ms + 300_000);
    assert_eq!(reminders[0].session_id, requests[0].session_id);
    assert!(emitter
        .events
        .lock()
        .unwrap()
        .iter()
        .any(|(event, _)| event == kotone_stt::hearing::streams::ASSISTANT));
    assert!(!emitter
        .state_sequence()
        .iter()
        .any(|state| state == "sending" || state == "preview"));
}

#[tokio::test]
async fn cancelled_assistant_cannot_commit_or_change_a_new_session() {
    let dir = tempfile::tempdir().unwrap();
    let queue = AutomationScheduler::open(dir.path().join("automation-runs.json")).unwrap();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let handler = Arc::new(AssistantTestHandler {
        entered: entered.clone(),
        release: Some(release.clone()),
        requests: Arc::new(Mutex::new(Vec::new())),
    });
    let emitter = Arc::new(VecEmitter::default());
    let orch = assistant_orchestrator(handler, queue.clone(), emitter.clone());
    orch.call_assistant_dictation(None).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    tokio::time::sleep(Duration::from_millis(60)).await;
    let ending_orch = orch.clone();
    let ending = tokio::spawn(async move { ending_orch.end().await });
    tokio::time::timeout(Duration::from_secs(1), entered.notified())
        .await
        .unwrap();
    assert_eq!(orch.state(), OrchestratorState::Processing);
    orch.cancel().await;
    orch.call_assistant_dictation(None).await;
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(1), ending)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(orch.state(), OrchestratorState::Listening);
    assert!(queue.list().is_empty());
    assert!(!emitter
        .events
        .lock()
        .unwrap()
        .iter()
        .any(|(event, _)| event == kotone_stt::hearing::streams::ASSISTANT));
    orch.cancel().await;
}

// ---------- 开麦入场（before_capture / after_capture） ----------

struct CountingAudio(Arc<AtomicUsize>);

impl AudioBackend for CountingAudio {
    fn start(&self, device_id: &str) -> Result<AudioHandle, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        MockAudioBackend.start(device_id)
    }
}

#[tokio::test]
async fn failed_speech_stop_prevents_microphone_capture() {
    let starts = Arc::new(AtomicUsize::new(0));
    let releases = Arc::new(AtomicUsize::new(0));
    let release_count = releases.clone();
    let her = her_on(
        Arc::new(CountingAudio(starts.clone())),
        test_engines(),
        test_settings(),
        None,
        move |o| {
            o.with_before_capture(Arc::new(|| Err("语音尚未停止".into())))
                .with_after_capture(Arc::new(move || {
                    release_count.fetch_add(1, Ordering::SeqCst);
                }))
        },
    );
    assert!(her
        .orch
        .begin_assistant_wake(5_000)
        .await
        .unwrap_err()
        .contains("语音尚未停止"));
    assert_eq!(starts.load(Ordering::SeqCst), 0);
    assert_eq!(her.orch.state(), OrchestratorState::Error);
    her.orch.cancel().await;
    assert_eq!(releases.load(Ordering::SeqCst), 1);
}

struct ControlledStopAudio {
    stopping: Arc<Notify>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl AudioBackend for ControlledStopAudio {
    fn start(&self, _: &str) -> Result<AudioHandle, String> {
        let (pcm_tx, pcm_rx) = mpsc::unbounded_channel();
        let (level_tx, level_rx) = mpsc::unbounded_channel();
        let (error_tx, error_rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        let release = self.release.lock().unwrap().take().unwrap();
        let stopping = self.stopping.clone();
        let thread = std::thread::spawn(move || {
            let _channels = (pcm_tx, level_tx, error_tx);
            let _ = stop_rx.recv_timeout(Duration::from_secs(3));
            stopping.notify_one();
            // Keep the hardware lease alive until the test acknowledges shutdown.
            let _ = release.recv_timeout(Duration::from_secs(3));
        });
        Ok(AudioHandle::with_thread(
            pcm_rx, level_rx, error_rx, stop_tx, thread,
        ))
    }
}

/// 开麦入场计数的她：听到的固定是“提醒”；提醒落进夹具自己的临时目录。
fn capture_lifecycle_orchestrator(audio: Arc<dyn AudioBackend>, captures: Arc<AtomicUsize>) -> Her {
    let admission = captures.clone();
    her_on(
        audio,
        engines_with(StubFinalEngine {
            final_text: "提醒"
        }),
        settings_for("stub-final"),
        None,
        move |o| {
            o.with_before_capture(Arc::new(move || {
                admission.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }))
            .with_after_capture(Arc::new(move || {
                assert!(captures.fetch_sub(1, Ordering::SeqCst) > 0);
            }))
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capture_admission_is_held_until_audio_thread_joins_on_end_cancel_and_drop() {
    for action in ["end", "cancel", "drop"] {
        let captures = Arc::new(AtomicUsize::new(0));
        let stopping = Arc::new(Notify::new());
        let (release, receiver) = std::sync::mpsc::channel();
        let Her {
            orch, dir: _dir, ..
        } = capture_lifecycle_orchestrator(
            Arc::new(ControlledStopAudio {
                stopping: stopping.clone(),
                release: Mutex::new(Some(receiver)),
            }),
            captures.clone(),
        );
        orch.call_assistant_dictation(None).await;
        assert_eq!(orch.state(), OrchestratorState::Listening, "{action}");
        let work = tokio::spawn(async move {
            match action {
                "end" => {
                    orch.end().await.unwrap();
                }
                "cancel" => orch.cancel().await,
                _ => drop(orch),
            }
        });
        tokio::time::timeout(Duration::from_secs(1), stopping.notified())
            .await
            .unwrap();
        assert_eq!(
            captures.load(Ordering::SeqCst),
            1,
            "{action}: stop is not complete"
        );
        release.send(()).unwrap();
        work.await.unwrap();
        assert_eq!(
            captures.load(Ordering::SeqCst),
            0,
            "{action}: lease must release once"
        );
    }
}

#[tokio::test]
async fn audio_start_failure_releases_capture_admission() {
    struct FailingAudio;
    impl AudioBackend for FailingAudio {
        fn start(&self, _: &str) -> Result<AudioHandle, String> {
            Err("开麦失败".into())
        }
    }
    let captures = Arc::new(AtomicUsize::new(0));
    let her = capture_lifecycle_orchestrator(Arc::new(FailingAudio), captures.clone());
    assert!(her
        .orch
        .begin_assistant_wake(5_000)
        .await
        .unwrap_err()
        .contains("开麦失败"));
    assert_eq!(captures.load(Ordering::SeqCst), 0);
    her.orch.cancel().await;
    assert_eq!(captures.load(Ordering::SeqCst), 0);
}

/// 上面两个测试的夹具跑完一整句，她落的提醒只进夹具自己的临时目录，不碰玩家真实的 `~/.kotone`
/// （2026-11-26 试玩讨论第九节：以前夹具每跑一次 `cargo test` 就往真实目录追加一条）。
#[tokio::test]
async fn capture_lifecycle_orchestrator_writes_nothing_under_the_real_kotone_dir() {
    let her =
        capture_lifecycle_orchestrator(Arc::new(MockAudioBackend), Arc::new(AtomicUsize::new(0)));
    her.orch.call_assistant_dictation(None).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    her.orch.end().await.unwrap();
    assert_eq!(her.heard(), ["提醒"]);
    assert_eq!(her.queue.list().len(), 1);
    assert!(her.dir.path().join("automation-runs.json").exists());
    // 兜底：就算哪个夹具又忘了给临时目录，这个测试程序的默认目录也不是玩家真实的 ~/.kotone。
    if !matches!(std::env::var_os(kotone_core::settings::HOME_ENV), Some(v) if !v.is_empty()) {
        let real = dirs::home_dir().unwrap().join(".kotone");
        assert_ne!(kotone_core::settings::kotone_dir(), real);
        assert!(!kotone_core::history::history_dir().starts_with(&real));
    }
}

// ---------- 松手丢字 P0：end() 采音侧排空 ----------

/// 一次性吐完固定数量 chunk 后关闭通道的 mock 后端（模拟松手瞬间通道里
/// 已缓冲但 pump 还没消费的 PCM；任务结束 pcm_tx 随之释放 → 通道关闭）
struct BurstAudioBackend {
    chunks: usize,
}

impl AudioBackend for BurstAudioBackend {
    fn start(&self, _device_id: &str) -> Result<AudioHandle, String> {
        let (pcm_tx, pcm_rx) = mpsc::unbounded_channel::<Vec<f32>>();
        let (level_tx, level_rx) = mpsc::unbounded_channel::<f32>();
        drop(level_tx);
        let n = self.chunks;
        tokio::spawn(async move {
            for _ in 0..n {
                if pcm_tx.send(vec![0.1f32; 800]).is_err() {
                    break;
                }
            }
        });
        Ok(AudioHandle::detached(pcm_rx, level_rx))
    }
}

/// P0 回归：结束时通道里已缓冲未消费的 PCM 必须全部灌进 session
/// 再 finalize——6 × 50ms chunk（共 300ms 音频 = 4800 采样）一个都不能丢
#[tokio::test]
async fn end_drains_buffered_pcm_before_finalize() {
    let her = her_on(
        Arc::new(BurstAudioBackend { chunks: 6 }),
        engines_with(CountingEngine),
        settings_for("counting"),
        None,
        |o| o,
    );

    her.orch.call_assistant_dictation(None).await;
    // 等突发 chunk 全部进通道（pump 可能已消费一部分——不影响总数断言），
    // 随后立即结束：剩余的必须靠排空路径灌入
    tokio::time::sleep(Duration::from_millis(30)).await;
    her.orch.end().await.unwrap();
    assert_eq!(her.orch.state(), OrchestratorState::Success);

    assert_eq!(
        her.heard(),
        ["4800"],
        "结束时通道里缓冲的 PCM 必须全部灌进 session（6 × 800 采样 = 300ms）"
    );
}

// ---------- 真机回归：按住说话「说完立刻松手」丢句尾（0.1.6 用户反馈） ----------

/// 按真实节奏（每 50ms 一个 chunk）推送 16k wav 的采集后端；
/// 推完后保持通道敞开（模拟真实设备不会主动断流）。
struct WavPacedBackend {
    pcm: Vec<f32>,
}

impl AudioBackend for WavPacedBackend {
    fn start(&self, _device_id: &str) -> Result<AudioHandle, String> {
        let (pcm_tx, pcm_rx) = mpsc::unbounded_channel::<Vec<f32>>();
        let (level_tx, level_rx) = mpsc::unbounded_channel::<f32>();
        let pcm = self.pcm.clone();
        tokio::spawn(async move {
            for chunk in pcm.chunks(kotone_stt::hearing::audio::CHUNK_SAMPLES) {
                if pcm_tx.send(chunk.to_vec()).is_err() {
                    return;
                }
                let _ = level_tx.send(0.1f32);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            // 推完保持 sender 存活：通道不断开，模拟真实采集常驻
            tokio::time::sleep(Duration::from_secs(120)).await;
        });
        Ok(AudioHandle::detached(pcm_rx, level_rx))
    }
}

/// 真 X-ASR + 异步全链路：她的按住说话，音频一推完立刻松手（= 说完立刻松手的最坏时序），
/// 断言她听到的话包含句尾。KOTONE_TEST_WAV / KOTONE_TEST_EXPECTED 指定语料与句尾。
/// 手动跑：
///   KOTONE_TEST_WAV=path.wav KOTONE_TEST_EXPECTED=句尾 \
///   cargo test -p kotone-stt --features engine-sherpa \
///     --test hearing her_hold_release_right_after_speech -- --ignored --nocapture
#[tokio::test]
#[ignore = "依赖真机 X-ASR 模型与测试 wav，手动跑"]
async fn her_hold_release_right_after_speech_keeps_sentence_tail() {
    let wav = std::env::var("KOTONE_TEST_WAV").expect("KOTONE_TEST_WAV 未设置");
    let expected = std::env::var("KOTONE_TEST_EXPECTED").expect("KOTONE_TEST_EXPECTED 未设置");
    let pcm = kotone_core::wav::read_wav(std::path::Path::new(&wav)).expect("读取测试 wav 失败");
    let audio_ms = pcm.len() as u64 * 1000 / kotone_core::wav::SAMPLE_RATE as u64;

    let mut registry = EngineRegistry::new();
    kotone_stt::register_builtin(&mut registry);
    assert!(
        registry
            .get("sherpa-onnx-x-asr-zh-en")
            .map(|e| e.is_ready())
            .unwrap_or(false),
        "X-ASR 模型未就绪（kotone-cli download x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05）"
    );

    let her = her_on(
        Arc::new(WavPacedBackend { pcm }),
        registry,
        settings_for("sherpa-onnx-x-asr-zh-en"),
        None,
        |mut o| {
            o.finalize_timeout = Duration::from_secs(10);
            o
        },
    );

    her.orch.call_assistant_hold_press(None).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    // 等音频按真实节奏全部推完，立刻松手（最坏时序：不留任何自然尾音）；
    // 结束时先停采集、把通道里缓冲的 PCM 全部灌进 session 再 finalize
    tokio::time::sleep(Duration::from_millis(audio_ms + 150)).await;
    her.orch.call_assistant_release(None, None).await;
    wait_heard(&her, Duration::from_secs(10)).await;
    assert_ne!(her.orch.state(), OrchestratorState::Listening);

    let heard = her.heard();
    assert_eq!(heard.len(), 1, "应交给她一次: {heard:?}");
    let final_text = &heard[0];
    eprintln!("全链路她听到的话：{final_text}");
    assert!(
        final_text.contains(&expected),
        "句尾「{expected}」丢失！最终文本：{final_text}"
    );
}

// ---------- 唤醒与呼叫键 ----------

type WakeFixture = (
    Arc<Orchestrator>,
    Arc<Mutex<Vec<AssistantRequest>>>,
    Arc<VecEmitter>,
    tempfile::TempDir,
);

fn wake_builder(vad: fn() -> ScriptVad) -> WakeFixture {
    let dir = tempfile::tempdir().unwrap();
    let queue = AutomationScheduler::open(dir.path().join("automation-runs.json")).unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(VecEmitter::default());
    let mut builder = assistant_orchestrator_builder(
        Arc::new(AssistantTestHandler {
            entered: Arc::new(Notify::new()),
            release: None,
            requests: requests.clone(),
        }),
        queue,
        emitter.clone(),
    );
    builder.settings().write().unwrap().vad_silence_ms = 210;
    builder.vad_factory = Some(Arc::new(move |_| Ok(Box::new(vad()))));
    (builder.into_arc(), requests, emitter, dir)
}

#[tokio::test]
async fn wake_session_submits_when_speech_ends_regardless_of_hotkey_mode() {
    let (orch, requests, _emitter, _dir) = wake_builder(|| ScriptVad::speech_then_silence(30));
    orch.begin_assistant_wake(5_000).await.unwrap();
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(3)).await;
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].session_id.starts_with("assistant-wake-"),
        "{}",
        requests[0].session_id
    );
}

#[tokio::test]
async fn call_key_dictation_listens_until_pressed_again_and_goes_straight_to_her() {
    // 呼叫键的录音笔（ADR 033 2026-11-26 修订）：说完停顿也不结束，再按一下才交给她，没有预览
    let (orch, requests, emitter, _dir) = wake_builder(|| ScriptVad::speech_then_silence(30));
    orch.call_assistant_dictation(None).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    assert!(requests.lock().unwrap().is_empty());
    orch.call_assistant_dictation(None).await;
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(3)).await;
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].session_id.starts_with("assistant-wake-"),
        "{}",
        requests[0].session_id
    );
    let events = emitter.events.lock().unwrap();
    // 在听的时候告诉界面要再按一下才结束；没进预览
    assert!(events.iter().any(|(name, event)| {
        name == kotone_stt::hearing::streams::STATE
            && event["state"] == "listening"
            && event["payload"]["manualStop"] == true
    }));
    assert!(!events
        .iter()
        .any(|(name, event)| name == kotone_stt::hearing::streams::STATE
            && event["state"] == "preview"));
}

#[tokio::test]
async fn call_key_one_shot_ends_on_silence_and_says_nothing_about_pressing_again() {
    let (orch, requests, emitter, _dir) = wake_builder(|| ScriptVad::speech_then_silence(30));
    orch.call_assistant(None, 5_000).await;
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(3)).await;
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert!(!emitter.events.lock().unwrap().iter().any(|(name, event)| {
        name == kotone_stt::hearing::streams::STATE
            && event["state"] == "listening"
            && event["payload"]["manualStop"] == true
    }));
}

#[tokio::test]
async fn wake_session_starts_over_a_finished_or_failed_session() {
    let (orch, requests, _emitter, _dir) = wake_builder(|| ScriptVad::speech_then_silence(30));
    orch.begin_assistant_wake(5_000).await.unwrap();
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(3)).await;
    // 还停在“成功”的提示上：再次唤醒照样开始
    orch.begin_assistant_wake(5_000).await.unwrap();
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(3)).await;
    assert_eq!(requests.lock().unwrap().len(), 2);
    // 停在“出错”上也一样
    orch.abort_with_message("测试错误").await;
    assert_eq!(orch.state(), OrchestratorState::Error);
    orch.begin_assistant_wake(5_000).await.unwrap();
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(3)).await;
    assert_eq!(requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn wake_session_without_speech_is_cancelled_quietly() {
    let (orch, requests, emitter, _dir) = wake_builder(ScriptVad::all_silence);
    orch.begin_assistant_wake(300).await.unwrap();
    wait_state(&orch, OrchestratorState::Idle, Duration::from_secs(3)).await;
    assert!(requests.lock().unwrap().is_empty());
    assert!(emitter
        .events
        .lock()
        .unwrap()
        .iter()
        .any(|(name, _)| name == kotone_stt::hearing::streams::VAD_NO_SPEECH));
}

// ---------- ADR 054：呼叫键的“自动”和她的按住说话 ----------

/// 自动：按着的时候说完了也不判停；按了门槛以上松开 = 按住说话，松开就交给她。
#[tokio::test]
async fn her_auto_key_holds_off_the_silence_stop_and_a_long_hold_hands_over_on_release() {
    let her = her_one_shot(ScriptVad::speech_then_silence(3));
    her.orch.call_assistant_auto_press(None, 8_000).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    // 平常 210ms 静音就判停；按着不算
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(her.orch.state(), OrchestratorState::Listening);
    assert!(her.heard().is_empty());
    her.orch.call_assistant_release(None, Some(150)).await;
    wait_heard(&her, Duration::from_secs(2)).await;
    assert_eq!(her.heard(), ["对面打野在下路"]);
}

/// 自动：点一下（短于门槛）= 说一句就走：松开不结束，说完由静音判停结束、交给她。
#[tokio::test]
async fn her_auto_key_tap_is_one_shot() {
    let her = her_one_shot(ScriptVad::speech_then_silence(3));
    her.orch.call_assistant_auto_press(None, 8_000).await;
    her.orch.call_assistant_release(None, Some(300)).await;
    assert_eq!(
        her.orch.state(),
        OrchestratorState::Listening,
        "点一下松开不结束"
    );
    wait_heard(&her, Duration::from_secs(2)).await;
    assert_eq!(her.heard(), ["对面打野在下路"]);
}

/// 她的按住说话：按下开始听（不判停），松开交给她；她的自动点一下松开不结束。
#[tokio::test]
async fn her_hold_to_talk_hands_over_on_release_and_auto_tap_keeps_listening() {
    let dir = tempfile::tempdir().unwrap();
    let queue = AutomationScheduler::open(dir.path().join("automation-runs.json")).unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(AssistantTestHandler {
        entered: Arc::new(Notify::new()),
        release: None,
        requests: requests.clone(),
    });
    let emitter = Arc::new(VecEmitter::default());
    let orch = assistant_orchestrator(handler, queue, emitter.clone());
    orch.call_assistant_hold_press(None).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    // 按住说话不写“再按呼叫键结束”
    assert!(!emitter
        .events
        .lock()
        .unwrap()
        .iter()
        .any(|(event, payload)| {
            event == kotone_stt::hearing::streams::STATE && payload["payload"]["manualStop"] == true
        }));
    tokio::time::sleep(Duration::from_millis(60)).await;
    orch.call_assistant_release(None, None).await;
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(2)).await;
    assert_eq!(requests.lock().unwrap().len(), 1);

    // 自动：点一下就松开（短于门槛）不结束，接着照说一句就走等说完
    orch.cancel().await;
    orch.call_assistant_auto_press(None, 8_000).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    orch.call_assistant_release(None, Some(300)).await;
    assert_eq!(orch.state(), OrchestratorState::Listening);
    // 再按一下 = 说完了（说一句就走）
    orch.call_assistant_auto_press(None, 8_000).await;
    wait_state(&orch, OrchestratorState::Success, Duration::from_secs(2)).await;
    assert_eq!(requests.lock().unwrap().len(), 2);
}
