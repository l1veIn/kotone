//! 自动化的“听一句”（ADR 056 第 4 期，`Hearing::listen_once` / `Orchestrator::listen_once`）：四种结束方式、和呼叫抢麦克风、
//! 玩家按着呼叫键、停下、Esc、“听”没就绪、要热键的方式没有键、悬浮窗要的“谁在听”、额外的热词。
//!
//! 假的麦克风（10 倍速推假音频）+ mock-stream 引擎（边说边出字三句，最后“对面打野在下路”）+ 脚本化的静音判停；热键的
//! “这个键”是 kotone-core 的 `ThisKey`（ADR 063），测试里直接按下 / 松开 / 再按。

#![allow(clippy::field_reassign_with_default)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use kotone_core::assistant::AssistantRequest;
use kotone_core::hotkey_hold::{Press, ThisKey};
use kotone_core::listen_once::{
    Heard, ListenArgs, Until, REASON_CALL_KEY_HELD, REASON_CALL_KEY_PRESSED, REASON_CANCELLED,
    REASON_STOPPED,
};
use kotone_core::settings::Settings;
use kotone_script::schedule::AutomationScheduler;
use kotone_stt::hearing::audio::{AudioBackend, AudioHandle};
use kotone_stt::hearing::orchestrator::{
    Emitter, ListenRequest, Orchestrator, OrchestratorState, LISTEN_IN_PROGRESS,
};
use kotone_stt::hearing::stt::{
    EngineCapabilities, EngineRegistry, SessionConfig, SttEngine, SttEvent, SttSession, Transcript,
};
use kotone_stt::hearing::Hearing;
use tokio::sync::mpsc;

/// 10 倍速推送假音频（每 5ms 推一个 50ms 的块）。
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

#[derive(Default)]
struct VecEmitter {
    events: Mutex<Vec<(String, serde_json::Value)>>,
}

impl VecEmitter {
    fn states(&self) -> Vec<serde_json::Value> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(e, _)| e == kotone_stt::hearing::streams::STATE)
            .map(|(_, p)| p.clone())
            .collect()
    }
    fn has(&self, event: &str) -> bool {
        self.events.lock().unwrap().iter().any(|(e, _)| e == event)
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

/// 脚本化的静音判停：前 n 帧在说，之后一直静音。
struct ScriptVad {
    speech: usize,
    idx: usize,
}

impl kotone_stt::hearing::vad::Vad for ScriptVad {
    fn push_frame(&mut self, _frame: &[f32]) -> Result<bool, String> {
        self.idx += 1;
        Ok(self.idx <= self.speech)
    }
    fn reset(&mut self) {
        self.idx = 0;
    }
}

/// 把会话配置里的热词当识别结果交出去的引擎（看“听一句”带的热词进没进这一句）。
struct HotwordEcho;

impl SttEngine for HotwordEcho {
    fn id(&self) -> &'static str {
        "hotword-echo"
    }
    fn display_name(&self) -> &str {
        "热词回声"
    }
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            streaming: true,
            hotwords: true,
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
        cfg: &SessionConfig,
        _events: mpsc::UnboundedSender<SttEvent>,
    ) -> Result<Box<dyn SttSession>, String> {
        Ok(Box::new(Echo(cfg.hotwords.join("/"))))
    }
}

struct Echo(String);

impl SttSession for Echo {
    fn push_audio(&mut self, _pcm: &[f32]) -> Result<(), String> {
        Ok(())
    }
    fn finalize(self: Box<Self>) -> Result<Transcript, String> {
        Ok(Transcript {
            text: self.0,
            latency_ms: 1,
        })
    }
    fn cancel(&mut self) {}
}

/// 她（记下听到的话就算处理完）：和“听一句”抢麦克风的那一方。
struct HerHandler(Arc<Mutex<Vec<String>>>);

impl kotone_core::assistant::AssistantHandler for HerHandler {
    fn handle<'a>(
        &'a self,
        request: AssistantRequest,
        _: kotone_core::cancel::CancellationToken,
    ) -> kotone_core::assistant::AssistantFuture<'a> {
        Box::pin(async move {
            self.0.lock().unwrap().push(request.text);
            Ok(kotone_core::assistant::AssistantPlan {
                message: "好的".into(),
                reminders: vec![],
            })
        })
    }
}

struct Fixture {
    hearing: Arc<Hearing>,
    orch: Arc<Orchestrator>,
    emitter: Arc<VecEmitter>,
    her: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

const WHO: &str = "自动化：测试";

fn settings_for(engine: &str) -> Settings {
    let mut settings = Settings::default();
    settings.stt_engine = engine.into();
    settings.vad_silence_ms = 210; // 7 帧静音即判停（测试快进）
    settings.hotkeys.hold_ms = 300;
    settings
}

/// “听”+ 编排器（接了她），`vad` 给出每一句的静音判停；`load` 决定本地模型加没加载（mock 引擎是本地的）。
async fn fixture_with(
    engines: EngineRegistry,
    settings: Settings,
    vad_speech: Option<usize>,
    load: bool,
) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let queue = AutomationScheduler::open(dir.path().join("automation-runs.json")).unwrap();
    let settings = Arc::new(RwLock::new(settings));
    let engines = Arc::new(engines);
    let audio: Arc<dyn AudioBackend> = Arc::new(MockAudioBackend);
    let emitter = Arc::new(VecEmitter::default());
    let her = Arc::new(Mutex::new(Vec::new()));
    let mut orch = Orchestrator::new(
        settings.clone(),
        engines.clone(),
        audio.clone(),
        emitter.clone(),
    )
    .with_assistant(Arc::new(HerHandler(her.clone())), queue);
    orch.toast_dwell = Duration::from_millis(10);
    orch.finalize_timeout = Duration::from_secs(2);
    // 评测录档只往临时目录写（不碰 ~/.kotone）
    orch.eval_dir = Some(dir.path().join("eval"));
    if let Some(speech) = vad_speech {
        orch.vad_factory = Some(Arc::new(move |_| {
            Ok(Box::new(ScriptVad { speech, idx: 0 }) as Box<dyn kotone_stt::hearing::vad::Vad>)
        }));
    }
    let orch = orch.into_arc();
    let hearing = Arc::new(Hearing::new(settings, engines, audio));
    hearing.attach_sessions(orch.clone());
    if load {
        hearing.load(&|_| {}).await.expect("mock 引擎加载");
    }
    Fixture {
        hearing,
        orch,
        emitter,
        her,
        _dir: dir,
    }
}

async fn fixture(vad_speech: Option<usize>) -> Fixture {
    let mut engines = EngineRegistry::new();
    kotone_stt::register_builtin(&mut engines);
    fixture_with(engines, settings_for("mock-stream"), vad_speech, true).await
}

fn request(until: Until, key: Option<ThisKey>) -> ListenRequest {
    let args = ListenArgs::check(Some(until.as_str()), Some(5.0), Vec::new()).unwrap();
    ListenRequest::new(&args, WHO).with_key(key)
}

/// 另起任务听一句。
fn spawn_listen(f: &Fixture, req: ListenRequest) -> tokio::task::JoinHandle<Result<Heard, String>> {
    let hearing = f.hearing.clone();
    tokio::spawn(async move { hearing.listen_once(req).await })
}

async fn wait_until(what: &str, timeout: Duration, cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < timeout, "等 {what} 超时");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// 等到“听一句”开始收音（悬浮窗那一头看得到是谁在听）。
async fn wait_listening(f: &Fixture) {
    let orch = f.orch.clone();
    wait_until("开始听", Duration::from_secs(3), move || {
        orch.listener().is_some() && orch.state() == OrchestratorState::Listening
    })
    .await;
}

/// 验收：按住说话、松开后拿到原话；状态事件写明是自动化在听（悬浮窗照它画“自动化：……在听”）；不交给她。
#[tokio::test]
async fn release_listens_while_held_and_returns_what_was_said() {
    let f = fixture(None).await;
    let key = ThisKey::pressed_now(Press::Hold);
    let listen = spawn_listen(&f, request(Until::Release, Some(key.clone())));
    wait_listening(&f).await;
    assert_eq!(f.orch.listener().as_deref(), Some(WHO));
    // 按着的时候一直在听（没有静音判停）
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(f.orch.state(), OrchestratorState::Listening);
    assert!(!listen.is_finished());
    key.release();
    let heard = listen.await.unwrap().unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "对面打野在下路");
    assert!(heard.duration_ms >= 550, "听了多久：{}", heard.duration_ms);
    wait_until("回空闲", Duration::from_secs(2), || {
        f.orch.state() == OrchestratorState::Idle && f.orch.listener().is_none()
    })
    .await;
    // 状态事件：在听 / 识别时 purpose = automation、who = 谁在听；不经过“她在处理 / 成功”
    let states = f.emitter.states();
    let listening = states
        .iter()
        .find(|s| s["state"] == "listening")
        .expect("有在听");
    assert_eq!(listening["payload"]["purpose"], "automation");
    assert_eq!(listening["payload"]["who"], WHO);
    let seq: Vec<&str> = states.iter().filter_map(|s| s["state"].as_str()).collect();
    assert_eq!(seq, ["listening", "transcribing", "idle"]);
    assert!(
        states
            .iter()
            .filter(|s| s["state"] != "idle")
            .all(|s| s["payload"]["purpose"] == "automation"),
        "{states:?}"
    );
    // 边说边出字照常发（地基直接画）
    assert!(f.emitter.has(kotone_stt::hearing::streams::PARTIAL));
    assert!(f.emitter.has(kotone_stt::hearing::streams::LEVEL));
    assert!(f.her.lock().unwrap().is_empty(), "不交给她");
}

/// 说完自动停：静音判停结束，不用键。
#[tokio::test]
async fn silence_stops_when_done_speaking() {
    let f = fixture(Some(30)).await;
    let heard = f
        .hearing
        .listen_once(request(Until::Silence, None))
        .await
        .unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "对面打野在下路");
    assert!(f.emitter.has(kotone_stt::hearing::streams::VAD_STOP));
    assert!(f.her.lock().unwrap().is_empty());
}

/// 录音笔：再按一次同一个键结束（按一下的热键也行）。
#[tokio::test]
async fn again_stops_on_the_next_press() {
    let f = fixture(None).await;
    let key = ThisKey::pressed_now(Press::Tap);
    let listen = spawn_listen(&f, request(Until::Again, Some(key.clone())));
    wait_listening(&f).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!listen.is_finished(), "不判停，一直听");
    key.press_again();
    let heard = listen.await.unwrap().unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "对面打野在下路");
}

/// 自动·点一下：照说一句就走——松开以后接着听，说完静音判停才结束。
#[tokio::test]
async fn auto_tap_listens_until_silence() {
    let f = fixture(Some(30)).await;
    let key = ThisKey::pressed_now(Press::Hold);
    key.release(); // 点一下就松开（短于 300ms）
    let heard = f
        .hearing
        .listen_once(request(Until::Auto, Some(key)))
        .await
        .unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "对面打野在下路");
    assert!(
        f.emitter.has(kotone_stt::hearing::streams::VAD_STOP),
        "松开得早：照说一句就走，静音判停结束"
    );
}

/// 自动·按住：按着的时候静音判停不算数；按了 300ms 以上松开就当场结束。
#[tokio::test]
async fn auto_hold_ignores_silence_while_held_and_ends_on_a_long_release() {
    // 5 帧就不说了：没按着的话 ~360ms 就会判停
    let f = fixture(Some(5)).await;
    let key = ThisKey::pressed_now(Press::Hold);
    let listen = spawn_listen(&f, request(Until::Auto, Some(key.clone())));
    wait_listening(&f).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(f.orch.state(), OrchestratorState::Listening, "按着不判停");
    assert!(!f.emitter.has(kotone_stt::hearing::streams::VAD_STOP));
    key.release();
    let heard = listen.await.unwrap().unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "对面打野在下路");
    assert!(
        !f.emitter.has(kotone_stt::hearing::streams::VAD_STOP),
        "长按松开当场结束，不是静音判停"
    );
}

/// 要热键的方式没有键：报错说明要热键触发；`release` 碰上按一下的热键也报错。
#[tokio::test]
async fn ways_that_need_the_key_refuse_without_one() {
    let f = fixture(None).await;
    for until in [Until::Release, Until::Again, Until::Auto] {
        let error = f
            .hearing
            .listen_once(request(until, None))
            .await
            .unwrap_err();
        assert!(error.contains("热键触发"), "{until:?}: {error}");
    }
    let error = f
        .hearing
        .listen_once(request(
            Until::Release,
            Some(ThisKey::pressed_now(Press::Tap)),
        ))
        .await
        .unwrap_err();
    assert!(error.contains("press = \"hold\""), "{error}");
    assert_eq!(f.orch.state(), OrchestratorState::Idle, "没开麦");
}

/// “听”没就绪（本地模型没加载）：和呼叫键一样不开始，cancelled 并带原因。
#[tokio::test]
async fn not_ready_is_cancelled_with_a_reason() {
    let mut engines = EngineRegistry::new();
    kotone_stt::register_builtin(&mut engines);
    let f = fixture_with(engines, settings_for("mock-stream"), None, false).await;
    assert!(!f.hearing.ready());
    let heard = f
        .hearing
        .listen_once(request(Until::Silence, None))
        .await
        .unwrap();
    assert!(heard.cancelled);
    assert!(
        heard.reason.as_deref().is_some_and(|r| !r.is_empty()),
        "{heard:?}"
    );
    assert_eq!(f.orch.state(), OrchestratorState::Idle);
}

/// 玩家按着呼叫键（按住说话按下开始了她的那一句、还没松开）：“听一句”直接返回 cancelled。
#[tokio::test]
async fn holding_the_call_key_cancels_the_listen() {
    let f = fixture(None).await;
    f.orch.call_assistant_hold_press(None).await;
    assert_eq!(f.orch.state(), OrchestratorState::Listening);
    assert!(f.orch.call_key_held());
    let started = Instant::now();
    let heard = f
        .hearing
        .listen_once(request(Until::Silence, None))
        .await
        .unwrap();
    assert!(heard.cancelled);
    assert_eq!(heard.reason.as_deref(), Some(REASON_CALL_KEY_HELD));
    assert!(started.elapsed() < Duration::from_millis(500), "直接返回");
    assert!(f.orch.her_listening(), "她那一句照旧");
    // 松开：她那一句照常交给她
    f.orch.call_assistant_release(None, None).await;
    let her = f.her.clone();
    wait_until("她听到", Duration::from_secs(3), move || {
        !her.lock().unwrap().is_empty()
    })
    .await;
}

/// 停下（程序被停）：正在听的返回 cancelled，麦克风放开。
#[tokio::test]
async fn stopping_cancels_a_listen_in_progress() {
    let f = fixture(None).await;
    let stopped = Arc::new(AtomicBool::new(false));
    let flag = stopped.clone();
    let req = request(Until::Again, Some(ThisKey::pressed_now(Press::Tap)))
        .with_stopped(Arc::new(move || flag.load(Ordering::SeqCst)));
    let listen = spawn_listen(&f, req);
    wait_listening(&f).await;
    stopped.store(true, Ordering::SeqCst);
    let heard = listen.await.unwrap().unwrap();
    assert!(heard.cancelled);
    assert_eq!(heard.reason.as_deref(), Some(REASON_STOPPED));
    assert_eq!(f.orch.state(), OrchestratorState::Idle);
    assert!(f.orch.listener().is_none());
}

/// Esc（编排器取消）：正在听的返回 cancelled。
#[tokio::test]
async fn esc_cancels_a_listen_in_progress() {
    let f = fixture(None).await;
    let listen = spawn_listen(
        &f,
        request(Until::Again, Some(ThisKey::pressed_now(Press::Tap))),
    );
    wait_listening(&f).await;
    f.orch.cancel().await;
    let heard = listen.await.unwrap().unwrap();
    assert!(heard.cancelled);
    assert_eq!(heard.reason.as_deref(), Some(REASON_CANCELLED));
}

/// 她的会话在听：“听一句”等她那一句结束再开始（后来的等前一个结束）。
#[tokio::test]
async fn a_listen_waits_for_her_session() {
    let f = fixture(None).await;
    f.orch.call_assistant_dictation(None).await;
    assert!(f.orch.her_listening());
    let key = ThisKey::pressed_now(Press::Tap);
    let listen = spawn_listen(&f, request(Until::Again, Some(key.clone())));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(f.orch.listener().is_none(), "她在听，等着");
    assert!(f.orch.her_listening());
    // 她那一句结束（录音笔再按一次）→ 交给她 → “听一句”开始
    f.orch.call_assistant_dictation(None).await;
    wait_listening(&f).await;
    assert_eq!(*f.her.lock().unwrap(), ["对面打野在下路"]);
    key.press_again();
    let heard = listen.await.unwrap().unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "对面打野在下路");
    assert_eq!(f.her.lock().unwrap().len(), 1, "“听一句”听到的不交给她");
}

/// 呼叫优先（审查后）：“听一句”在听时按呼叫键（录音笔）——“听一句”马上返回 cancelled（“玩家按了呼叫键”），她的会话照常
/// 开始，不用等；“听一句”那一句不交给她。
#[tokio::test]
async fn the_call_key_cancels_the_listen_and_calls_as_usual() {
    let f = fixture(None).await;
    let key = ThisKey::pressed_now(Press::Tap);
    let listen = spawn_listen(&f, request(Until::Again, Some(key.clone())));
    wait_listening(&f).await;
    let started = Instant::now();
    f.orch.call_assistant_dictation(None).await;
    assert!(started.elapsed() < Duration::from_millis(500), "不用等");
    assert!(f.orch.her_listening(), "她的会话照常开始");
    let heard = listen.await.unwrap().unwrap();
    assert!(heard.cancelled);
    assert_eq!(heard.reason.as_deref(), Some(REASON_CALL_KEY_PRESSED));
    // 录音笔再按一次：她那一句交给她
    f.orch.call_assistant_dictation(None).await;
    let her = f.her.clone();
    wait_until("她听到", Duration::from_secs(3), move || {
        her.lock().unwrap().len() == 1
    })
    .await;
}

/// 呼叫键按住说话按下时“听一句”（自动）在听：取消它，她的那一句照常按住开始、松开交给她（按下记的是她那一句，松开认得出来）。
#[tokio::test]
async fn a_held_call_key_takes_over_from_an_auto_listen() {
    let f = fixture(Some(30)).await;
    let key = ThisKey::pressed_now(Press::Hold);
    let listen = spawn_listen(&f, request(Until::Auto, Some(key.clone())));
    wait_listening(&f).await;
    f.orch.call_assistant_hold_press(None).await;
    let heard = listen.await.unwrap().unwrap();
    assert_eq!(heard.reason.as_deref(), Some(REASON_CALL_KEY_PRESSED));
    assert!(f.orch.her_listening());
    assert!(f.orch.call_key_held(), "按着的是她那一句");
    tokio::time::sleep(Duration::from_millis(200)).await;
    f.orch.call_assistant_release(None, None).await;
    let her = f.her.clone();
    wait_until("她听到", Duration::from_secs(3), move || {
        her.lock().unwrap().len() == 1
    })
    .await;
    key.release();
}

/// 唤醒：“听一句”在听时不接（直接 Err，唤醒线程收回交接的音频、进冷却），“听一句”照常听完。
#[tokio::test]
async fn wake_is_refused_while_a_listen_is_on() {
    let f = fixture(None).await;
    let key = ThisKey::pressed_now(Press::Tap);
    let listen = spawn_listen(&f, request(Until::Again, Some(key.clone())));
    wait_listening(&f).await;
    let started = Instant::now();
    let error = f.orch.begin_assistant_wake(5_000).await.unwrap_err();
    assert_eq!(error, LISTEN_IN_PROGRESS);
    assert!(started.elapsed() < Duration::from_millis(500), "不等");
    assert_eq!(f.orch.listener().as_deref(), Some(WHO), "“听一句”照旧");
    key.press_again();
    let heard = listen.await.unwrap().unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "对面打野在下路");
}

/// 唤醒线程从命中到会话开始占着“呼叫要开始”的位置：这期间“听一句”不开麦（不会拿走交接给会话的音频）；唤醒的会话照常开始，
/// 她那一句结束、位置放开以后“听一句”才开始。
#[tokio::test]
async fn a_reserved_call_keeps_the_listen_off_the_microphone() {
    let f = fixture(None).await;
    let reservation = f.orch.reserve_call();
    let key = ThisKey::pressed_now(Press::Tap);
    let listen = spawn_listen(&f, request(Until::Again, Some(key.clone())));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(f.orch.listener().is_none(), "占着位置：“听一句”不开麦");
    assert_eq!(f.orch.state(), OrchestratorState::Idle);
    f.orch.begin_assistant_wake(5_000).await.unwrap();
    drop(reservation);
    assert!(f.orch.her_listening(), "唤醒的会话开始了");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(f.orch.listener().is_none(), "她在听，“听一句”等着");
    f.orch.cancel().await;
    wait_listening(&f).await;
    key.press_again();
    let heard = listen.await.unwrap().unwrap();
    assert_eq!(heard.text, "对面打野在下路");
}

/// 追问、语音提问（她问了一句等回答）：“听一句”在听时等它结束再听，等着的时候新的“听一句”不开麦。
#[tokio::test]
async fn an_answer_waits_for_the_listen() {
    let f = fixture(None).await;
    let key = ThisKey::pressed_now(Press::Tap);
    let listen = spawn_listen(&f, request(Until::Again, Some(key.clone())));
    wait_listening(&f).await;
    let orch = f.orch.clone();
    let answer = tokio::spawn(async move { orch.begin_assistant_answer(5_000).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!answer.is_finished(), "等“听一句”");
    assert_eq!(f.orch.listener().as_deref(), Some(WHO));
    key.press_again();
    let heard = listen.await.unwrap().unwrap();
    assert_eq!(heard.text, "对面打野在下路");
    answer.await.unwrap().unwrap();
    assert!(f.orch.her_listening(), "等完以后听她要的回答");
    f.orch.cancel().await;
}

/// 没有键的“听一句”等说话队列空了再开麦（等的时间算进 timeout）；有键的不等（照呼叫键）。
#[tokio::test]
async fn a_keyless_listen_waits_for_quiet_and_a_keyed_one_does_not() {
    let f = fixture(Some(30)).await;
    let quiet = Arc::new(AtomicBool::new(false));
    let q = quiet.clone();
    let req = request(Until::Silence, None).with_quiet(Arc::new(move || q.load(Ordering::SeqCst)));
    let listen = spawn_listen(&f, req);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(f.orch.listener().is_none(), "她还在说：不开麦");
    quiet.store(true, Ordering::SeqCst);
    wait_listening(&f).await;
    let heard = listen.await.unwrap().unwrap();
    assert_eq!(heard.text, "对面打野在下路");
    // 一直不安静：到 timeout 返回 cancelled（没开麦）
    let args = ListenArgs::check(Some("silence"), Some(1.0), Vec::new()).unwrap();
    let heard = f
        .hearing
        .listen_once(ListenRequest::new(&args, WHO).with_quiet(Arc::new(|| false)))
        .await
        .unwrap();
    assert!(heard.cancelled, "{heard:?}");
    // 有键的不看它
    let key = ThisKey::pressed_now(Press::Tap);
    let req = request(Until::Again, Some(key.clone())).with_quiet(Arc::new(|| false));
    let listen = spawn_listen(&f, req);
    wait_listening(&f).await;
    key.press_again();
    assert_eq!(listen.await.unwrap().unwrap().text, "对面打野在下路");
}

/// 说完自动停 / 自动：一直没开口照 `assistant.wake.noSpeechTimeoutMs` 提前收起，交回空的话（没取消）。
#[tokio::test]
async fn nothing_said_ends_a_silence_listen_early() {
    let mut engines = EngineRegistry::new();
    kotone_stt::register_builtin(&mut engines);
    let mut settings = settings_for("mock-stream");
    settings.assistant.wake.no_speech_timeout_ms = 400;
    let f = fixture_with(engines, settings, Some(0), true).await;
    let started = Instant::now();
    let heard = f
        .hearing
        .listen_once(request(Until::Silence, None))
        .await
        .unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert!(f.emitter.has(kotone_stt::hearing::streams::VAD_NO_SPEECH));
    assert_eq!(f.orch.state(), OrchestratorState::Idle);
}

/// 调用方说了一直等（`keep_waiting`，语音输入的“说一句就走”“一直听”照 0.1 写它，第 4 步 2c）：一直没开口不提前收起，等到再按一下
/// 这个键（或 timeout）；没写的照旧提前收起（上一条，呼叫键也一样）。
#[tokio::test]
async fn keep_waiting_does_not_end_without_speech() {
    let mut engines = EngineRegistry::new();
    kotone_stt::register_builtin(&mut engines);
    let mut settings = settings_for("mock-stream");
    settings.assistant.wake.no_speech_timeout_ms = 400;
    let f = fixture_with(engines, settings, Some(0), true).await;
    let mut args = ListenArgs::check(Some("silence"), Some(30.0), Vec::new()).unwrap();
    args.keep_waiting = true;
    let key = ThisKey::pressed_now(Press::Hold);
    key.release();
    let listen = spawn_listen(
        &f,
        ListenRequest::new(&args, WHO).with_key(Some(key.clone())),
    );
    wait_listening(&f).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(
        f.orch.state(),
        OrchestratorState::Listening,
        "一直没开口也接着等"
    );
    assert!(!f.emitter.has(kotone_stt::hearing::streams::VAD_NO_SPEECH));
    assert!(!listen.is_finished());
    key.press_again();
    let heard = listen.await.unwrap().unwrap();
    assert!(!heard.cancelled, "{heard:?}");
}

/// 自动：按了多久从开始听算（键在程序开始前就按下了也一样）——开始听以后很快松开就是点一下，照说一句就走等说完。
#[tokio::test]
async fn auto_counts_from_when_listening_starts() {
    let f = fixture(Some(30)).await;
    let key = ThisKey::pressed_now(Press::Hold);
    tokio::time::sleep(Duration::from_millis(500)).await; // 程序开始以前就按了一会儿
    let listen = spawn_listen(&f, request(Until::Auto, Some(key.clone())));
    wait_listening(&f).await;
    key.release(); // 开始听以后马上松开：点一下
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        f.orch.state(),
        OrchestratorState::Listening,
        "接着听，等说完"
    );
    let heard = listen.await.unwrap().unwrap();
    assert_eq!(heard.text, "对面打野在下路");
    assert!(f.emitter.has(kotone_stt::hearing::streams::VAD_STOP));
}

/// 额外的热词接在这一句的会话配置里（引擎支持热词时才有用）。
#[tokio::test]
async fn extra_hotwords_go_into_this_sentence() {
    let mut engines = EngineRegistry::new();
    engines.register(Box::new(HotwordEcho));
    let f = fixture_with(engines, settings_for("hotword-echo"), None, true).await;
    let args =
        ListenArgs::check(Some("again"), Some(5.0), vec!["闪现".into(), "大龙".into()]).unwrap();
    let key = ThisKey::pressed_now(Press::Tap);
    let listen = spawn_listen(
        &f,
        ListenRequest::new(&args, WHO).with_key(Some(key.clone())),
    );
    wait_listening(&f).await;
    key.press_again();
    let heard = listen.await.unwrap().unwrap();
    assert!(heard.text.ends_with("闪现/大龙"), "{heard:?}");
}

/// 到点（timeout）：照听到的返回。
#[tokio::test]
async fn timeout_returns_what_was_heard() {
    let f = fixture(None).await;
    let args = ListenArgs::check(Some("again"), Some(1.0), Vec::new()).unwrap();
    let started = Instant::now();
    let heard = f
        .hearing
        .listen_once(
            ListenRequest::new(&args, WHO).with_key(Some(ThisKey::pressed_now(Press::Tap))),
        )
        .await
        .unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "对面打野在下路");
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(950) && took < Duration::from_secs(3),
        "{took:?}"
    );
}

/// 评测录档（ADR 070 第 2 期）：调用方要录（`eval`，语音输入的自动化写 `{eval = true}`）、设置 evalRecording 开着，听到的这一句
/// 才照 0.1 的格式录进去（wav + 边说边出字的时间线 + 最后的字）；别的“听一句”、设置关着都不录。地基不认是谁在听。
#[tokio::test]
async fn a_listen_asked_to_records_an_eval_case_only_when_eval_recording_is_on() {
    for (asked, on, expected) in [(true, true, 1), (false, true, 0), (true, false, 0)] {
        let mut settings = settings_for("mock-stream");
        settings.eval_recording = on;
        let mut engines = EngineRegistry::new();
        kotone_stt::register_builtin(&mut engines);
        let f = fixture_with(engines, settings, Some(30), true).await;
        let mut args = ListenArgs::check(Some("silence"), Some(5.0), Vec::new()).unwrap();
        args.eval = asked;
        let heard = f
            .hearing
            .listen_once(ListenRequest::new(&args, WHO))
            .await
            .unwrap();
        assert_eq!(heard.text, "对面打野在下路", "{asked} {on}");
        let dir = f._dir.path().join("eval");
        let sessions = if dir.exists() {
            kotone_stt::hearing::eval::list_sessions_at(&dir).unwrap()
        } else {
            Vec::new()
        };
        assert_eq!(
            sessions.len(),
            expected,
            "asked {asked}, evalRecording {on}"
        );
        if let Some(s) = sessions.first() {
            assert_eq!(s.engine_id, "mock-stream");
            assert_eq!(s.final_text, "对面打野在下路");
            assert!(!s.partials.is_empty(), "边说边出的字也录了：{s:?}");
            assert!(s.audio_ms > 0, "{s:?}");
            assert!(dir.join(format!("{}.wav", s.session_id)).exists());
        }
    }
}
