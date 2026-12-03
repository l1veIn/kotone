//! 第 4 步 2c（ADR 070 第 3 期“四种方式加‘自动’逐个过”能自动化的那一半）：“语音输入”的五种方式各走一遍——真的“听”
//! （`kotone_stt::hearing::Hearing`：假麦克风 10 倍速推假音频、mock-stream 引擎最后出“对面打野在下路”、脚本化的静音判停），
//! 真的脚本引擎跑真的 `talk.luau`，真的语音输入插件做屏蔽词（没有 Key），发到游戏聊天是假的（只记下来）；键是 kotone-core 的
//! `ThisKey`，测试线程直接按下 / 松开 / 再按（不发系统输入）。每种方式再拿呼叫键对应的方式在同样的“听”上走一遍，对照什么时候
//! 结束（同一套判停：松开、静音判停、按住超过 `hotkeys.holdMs`、再按一下）。按住说话、自动·按住两种量一次进程内“松开 → 进发到
//! 游戏聊天”的时间，打印出来（ADR 070 风险一节；不设门槛，真机上从松开到出现在聊天框的时间在手动验收清单里量）。

use std::sync::RwLock;
use std::time::{Duration, Instant};

use kotone_core::assistant::AssistantRequest;
use kotone_script::schedule::AutomationScheduler;
use kotone_stt::hearing::audio::{AudioBackend, AudioHandle};
use kotone_stt::hearing::orchestrator::{Emitter, Orchestrator, OrchestratorState};
use kotone_stt::hearing::stt::EngineRegistry;
use kotone_stt::hearing::{streams, Hearing};
use tokio::sync::mpsc;

use super::*;

/// 10 倍速推送假音频（每 5ms 推一个 50ms 的块），和 `kotone-stt/tests/listen_once.rs` 一样。
struct MockAudio;

impl AudioBackend for MockAudio {
    fn start(&self, _device_id: &str) -> Result<AudioHandle, String> {
        let (pcm_tx, pcm_rx) = mpsc::unbounded_channel::<Vec<f32>>();
        let (level_tx, level_rx) = mpsc::unbounded_channel::<f32>();
        tokio::spawn(async move {
            loop {
                if pcm_tx.send(vec![0.1f32; 800]).is_err() || level_tx.send(0.1f32).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        Ok(AudioHandle::detached(pcm_rx, level_rx))
    }
}

/// 记下“听”发出的事件（看有没有静音判停 `VAD_STOP`）。
#[derive(Default)]
struct Events(Mutex<Vec<String>>);

impl Events {
    fn has(&self, event: &str) -> bool {
        self.0.lock().unwrap().iter().any(|e| e == event)
    }
}

impl Emitter for Events {
    fn emit(&self, event: &str, _: Value) {
        self.0.lock().unwrap().push(event.to_string());
    }
}

/// 脚本化的静音判停：每一句前 n 帧在说，之后一直静音。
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

/// 她（呼叫键那一头）：听到的话记下来就算处理完。
struct Her(Arc<Mutex<Vec<String>>>);

impl kotone_core::assistant::AssistantHandler for Her {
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

/// 一套真的“听”（接了她，呼叫键对照用）。
struct Ears {
    hearing: Arc<Hearing>,
    orch: Arc<Orchestrator>,
    events: Arc<Events>,
    her: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

/// `vad_speech`：每一句说几帧（None = 不用脚本化的判停，松开 / 再按结束的方式用）。静音 210ms 判停、按住门槛 300ms（测试快进）。
fn new_ears(vad_speech: Option<usize>) -> Ears {
    new_ears_with(vad_speech, None)
}

/// [`new_ears`]，一直没开口多久收起（`assistant.wake.noSpeechTimeoutMs`）换成 `no_speech_ms`。
fn new_ears_with(vad_speech: Option<usize>, no_speech_ms: Option<u32>) -> Ears {
    tauri::async_runtime::block_on(async move {
        let dir = tempfile::tempdir().unwrap();
        let queue = AutomationScheduler::open(dir.path().join("automation-runs.json")).unwrap();
        let mut settings = Settings {
            stt_engine: "mock-stream".into(),
            vad_silence_ms: 210,
            ..Settings::default()
        };
        settings.hotkeys.hold_ms = 300;
        if let Some(ms) = no_speech_ms {
            settings.assistant.wake.no_speech_timeout_ms = ms;
        }
        let settings = Arc::new(RwLock::new(settings));
        let mut engines = EngineRegistry::new();
        kotone_stt::register_builtin(&mut engines);
        let engines = Arc::new(engines);
        let audio: Arc<dyn AudioBackend> = Arc::new(MockAudio);
        let events = Arc::new(Events::default());
        let her = Arc::new(Mutex::new(Vec::new()));
        let mut orch = Orchestrator::new(
            settings.clone(),
            engines.clone(),
            audio.clone(),
            events.clone(),
        )
        .with_assistant(Arc::new(Her(her.clone())), queue);
        orch.toast_dwell = Duration::from_millis(10);
        orch.finalize_timeout = Duration::from_secs(2);
        // 评测录档只往临时目录写（不碰 ~/.kotone）
        orch.eval_dir = Some(dir.path().join("eval"));
        if let Some(speech) = vad_speech {
            orch.vad_factory = Some(Arc::new(move |_| {
                Ok(Box::new(ScriptVad { speech, idx: 0 })
                    as Box<dyn kotone_stt::hearing::vad::Vad>)
            }));
        }
        let orch = orch.into_arc();
        let hearing = Arc::new(Hearing::new(settings, engines, audio));
        hearing.attach_sessions(orch.clone());
        hearing.load(&|_| {}).await.expect("mock 引擎加载");
        Ears {
            hearing,
            orch,
            events,
            her,
            _dir: dir,
        }
    })
}

impl Ears {
    fn wait(&self, what: &str, cond: impl Fn() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(start.elapsed() < Duration::from_secs(5), "等 {what} 超时");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn listening(&self) -> bool {
        self.orch.state() == OrchestratorState::Listening
    }

    fn wait_listening(&self) {
        self.wait("开始听", || self.listening());
    }

    fn stopped_on_silence(&self) -> bool {
        self.events.has(streams::VAD_STOP)
    }

    /// 呼叫键那一头：等她拿到一句。
    fn her_heard(&self) -> Vec<String> {
        self.wait("她拿到那句话", || {
            !self.her.lock().unwrap().is_empty()
        });
        self.her.lock().unwrap().clone()
    }
}

/// 一次按键触发的“语音输入”：`mode` 方式，键按 `press` 按下；程序在另一个线程里跑（和热键触发一样）。
struct Talking {
    program: Arc<TalkHost>,
    run: std::thread::JoinHandle<Outcome>,
    host: Arc<PluginHost>,
    _home: tempfile::TempDir,
}

fn talk_on(ears: &Ears, mode: &str, press: Press, answer: Option<&str>) -> Talking {
    let home = tempfile::tempdir().unwrap();
    let (host, talk) = talk(home.path());
    let mut program = TalkHost::new(host.clone(), &talk, Vec::new());
    program.key = ThisKey::pressed_now(press);
    program.hearing = Some(ears.hearing.clone());
    program.answer = answer.map(str::to_string);
    let program = Arc::new(program);
    let args = args(&talk, json!({ "mode": mode }));
    let run = {
        let program = program.clone();
        std::thread::spawn(move || program.run(&talk, &args))
    };
    Talking {
        program,
        run,
        host,
        _home: home,
    }
}

impl Talking {
    fn key(&self) -> &ThisKey {
        &self.program.key
    }

    fn finish(self) -> Arc<TalkHost> {
        assert_eq!(self.run.join().unwrap(), Outcome::Finished);
        tauri::async_runtime::block_on(self.host.shutdown());
        self.program
    }

    fn is_running(&self) -> bool {
        !self.run.is_finished()
    }
}

/// 进程内“松开 → 听完 → 进发到游戏聊天”的时间（毫秒），打印出来。
fn latency(mode: &str, released: Instant, program: &TalkHost) {
    let marks = program.marks.lock().unwrap().clone();
    let at = |what: &str| {
        marks
            .iter()
            .find(|(m, _)| *m == what)
            .map(|(_, at)| at.duration_since(released).as_secs_f64() * 1000.0)
            .unwrap()
    };
    let (listened, chat) = (at("listened"), at("chat"));
    eprintln!(
        "[语音输入·{mode}] 松开 → 听完（识别收尾）{listened:.1}ms → 进发到游戏聊天 {chat:.1}ms（其中屏蔽词 + 脚本 {:.1}ms）",
        chat - listened
    );
}

/// 按住说话：按着一直听（不判停），松开就结束、处理、发；呼叫键的按住说话一样松开就结束（都没有静音判停）。
#[test]
fn hold_to_talk_ends_on_release_like_the_call_key() {
    let ears = new_ears(None);
    let talking = talk_on(&ears, "按住说话", Press::Hold, None);
    ears.wait_listening();
    std::thread::sleep(Duration::from_millis(400));
    assert!(ears.listening() && talking.is_running(), "按着一直听");
    let released = Instant::now();
    talking.key().release();
    let program = talking.finish();
    assert_eq!(program.did()[0], Did::Listen(Until::Release, true));
    assert_eq!(program.chats(), ["对面打野在下路"]);
    assert!(!ears.stopped_on_silence());
    latency("按住说话", released, &program);

    let call = new_ears(None);
    tauri::async_runtime::block_on(call.orch.call_assistant_hold_press(None));
    call.wait_listening();
    std::thread::sleep(Duration::from_millis(400));
    assert!(call.listening());
    tauri::async_runtime::block_on(call.orch.call_assistant_release(None, None));
    assert_eq!(call.her_heard(), ["对面打野在下路"]);
    assert!(!call.stopped_on_silence(), "呼叫键也是松开就结束");
}

/// 自动·点一下：照说一句就走——松开以后接着听，说完静音判停才结束；呼叫键的自动点一下一样（同一个门槛 `hotkeys.holdMs`）。
#[test]
fn auto_tap_listens_until_silence_like_the_call_key() {
    let ears = new_ears(Some(30));
    let talking = talk_on(&ears, "自动", Press::Hold, None);
    talking.key().release(); // 点一下就松开（短于 300ms）
    let program = talking.finish();
    assert_eq!(program.did()[0], Did::Listen(Until::Auto, true));
    assert_eq!(program.chats(), ["对面打野在下路"]);
    assert!(ears.stopped_on_silence(), "松开得早：静音判停结束");

    let call = new_ears(Some(30));
    tauri::async_runtime::block_on(async {
        call.orch.call_assistant_auto_press(None, 5000).await;
        call.orch.call_assistant_release(None, Some(300)).await;
    });
    assert_eq!(call.her_heard(), ["对面打野在下路"]);
    assert!(call.stopped_on_silence(), "呼叫键也是静音判停结束");
}

/// 自动·按住：按着的时候静音判停不算数；按了 300ms 以上松开就当场结束（不等判停）；呼叫键的自动按住一样。
#[test]
fn auto_long_hold_ends_on_release_like_the_call_key() {
    // 5 帧就不说了：没按着的话很快就会判停
    let ears = new_ears(Some(5));
    let talking = talk_on(&ears, "自动", Press::Hold, None);
    ears.wait_listening();
    std::thread::sleep(Duration::from_millis(700));
    assert!(ears.listening() && talking.is_running(), "按着不判停");
    assert!(!ears.stopped_on_silence());
    let released = Instant::now();
    talking.key().release();
    let program = talking.finish();
    assert_eq!(program.chats(), ["对面打野在下路"]);
    assert!(!ears.stopped_on_silence(), "长按松开当场结束");
    latency("自动·按住", released, &program);

    let call = new_ears(Some(5));
    tauri::async_runtime::block_on(call.orch.call_assistant_auto_press(None, 5000));
    call.wait_listening();
    std::thread::sleep(Duration::from_millis(700));
    assert!(call.listening(), "呼叫键按着也不判停");
    assert!(!call.stopped_on_silence());
    tauri::async_runtime::block_on(call.orch.call_assistant_release(None, Some(300)));
    assert_eq!(call.her_heard(), ["对面打野在下路"]);
    assert!(!call.stopped_on_silence(), "呼叫键也是长按松开当场结束");
}

/// 说一句就走：键松不松都不管，说完静音判停就结束、发；呼叫键的说一句就走一样。
#[test]
fn one_shot_ends_on_silence_like_the_call_key() {
    let ears = new_ears(Some(30));
    let talking = talk_on(&ears, "说一句就走", Press::Hold, None);
    talking.key().release();
    let program = talking.finish();
    assert_eq!(program.did()[0], Did::Listen(Until::Silence, true));
    assert_eq!(program.chats(), ["对面打野在下路"]);
    assert!(ears.stopped_on_silence());

    let call = new_ears(Some(30));
    tauri::async_runtime::block_on(call.orch.call_assistant(None, 5000));
    assert_eq!(call.her_heard(), ["对面打野在下路"]);
    assert!(call.stopped_on_silence());
}

/// 录音笔：松开了也接着听（不判停），再按一下才结束；先问玩家发不发（原话），点“发”才发。呼叫键的录音笔一样再按一下结束
/// （它不问、直接交给她）。
#[test]
fn dictation_ends_on_the_next_press_like_the_call_key() {
    let ears = new_ears(None);
    let talking = talk_on(&ears, "录音笔", Press::Hold, Some("发"));
    ears.wait_listening();
    talking.key().release();
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        ears.listening() && talking.is_running(),
        "松开了也接着听，不判停"
    );
    talking.key().press_again();
    let program = talking.finish();
    assert_eq!(program.did()[0], Did::Listen(Until::Again, true));
    assert!(
        program
            .did()
            .iter()
            .any(|d| matches!(d, Did::Ask(text, choices) if text == "对面打野在下路" && choices == &["发", "不发"])),
        "{:?}",
        program.did()
    );
    assert_eq!(program.chats(), ["对面打野在下路"]);
    assert!(!ears.stopped_on_silence());

    let call = new_ears(None);
    tauri::async_runtime::block_on(call.orch.call_assistant_dictation(None));
    call.wait_listening();
    std::thread::sleep(Duration::from_millis(400));
    assert!(call.listening(), "呼叫键的录音笔也不判停");
    tauri::async_runtime::block_on(call.orch.call_assistant_dictation(None));
    assert_eq!(call.her_heard(), ["对面打野在下路"]);
    assert!(!call.stopped_on_silence());
}

/// 一直听：说一句发一句（每一句照说一句就走的静音判停），再按一下键停。呼叫键的“一直听”是接通通话、交给她，不是一句一句发：
/// 这里只对照每一句怎么结束（和呼叫键的说一句就走同一套静音判停，上面那条测试）。
#[test]
fn continuous_sends_sentence_by_sentence_until_the_next_press() {
    let ears = new_ears(Some(30));
    let talking = talk_on(&ears, "一直听", Press::Hold, None);
    talking.key().release();
    ears.wait("发了两句", || talking.program.chats().len() >= 2);
    assert!(talking.is_running(), "一句一句接着听");
    talking.key().press_again();
    let program = talking.finish();
    let chats = program.chats();
    assert!(chats.len() >= 2, "{chats:?}");
    assert!(chats.iter().all(|c| c == "对面打野在下路"), "{chats:?}");
    assert!(program
        .did()
        .iter()
        .filter(|d| matches!(d, Did::Listen(..)))
        .all(|d| *d == Did::Listen(Until::Silence, true)));
    assert!(ears.stopped_on_silence());
}

/// 照 0.1（审查 5）：“说一句就走”“一直听”一直不开口不自己收起，等到再按一下键（0.1.13 的 `silence_without_speech_never_stops`）；
/// “自动”点一下照呼叫键的自动，一直不开口提前收起、什么都不发。
#[test]
fn one_shot_and_continuous_wait_for_speech_like_0_1() {
    for mode in ["说一句就走", "一直听"] {
        let ears = new_ears_with(Some(0), Some(300));
        let talking = talk_on(&ears, mode, Press::Hold, None);
        talking.key().release();
        ears.wait_listening();
        std::thread::sleep(Duration::from_millis(1000));
        assert!(
            ears.listening() && talking.is_running(),
            "{mode}：一直不开口也接着等"
        );
        talking.key().press_again();
        let program = talking.finish();
        assert!(
            program
                .did()
                .iter()
                .filter(|d| matches!(d, Did::Listen(..)))
                .count()
                == 1,
            "{mode}：再按一下就停：{:?}",
            program.did()
        );
    }
    let ears = new_ears_with(Some(0), Some(300));
    let talking = talk_on(&ears, "自动", Press::Hold, None);
    talking.key().release();
    let program = talking.finish();
    assert!(program.chats().is_empty(), "自动：没开口提前收起、不发");
}
