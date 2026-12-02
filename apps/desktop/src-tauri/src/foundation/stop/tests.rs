//! 停下的接线（ADR 062 第 1 期）：真的说话队列、真的输入锁、真的“运行中的程序”，要 `AppHandle` 的那几样换成假的。

use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use kotone_core::catalog::Caller;
use kotone_core::input_lock::{InputHolder, InputUse, RevokeReason};
use kotone_core::output::{Offer, SpeechQueueConfig};
use kotone_core::speech::{SpeechOutput, SpeechRequest};

use super::*;
use crate::automation::live::{Live, RunEnd, LAUNCH_WHILE_STOPPING};
use crate::foundation::computer::fakes::{self, FakeInject, FakeWindow, Log};
use crate::foundation::computer::session::GameSession;
use crate::foundation::output::speech::fakes::PlayingSpeaker;
use crate::foundation::output::speech::Unspoken;

/// 假的“要 AppHandle 的那几样”：记下调了哪一件；停她这一轮时试着说一句、拿锁、开一段要按键的程序，记下结果（停下还没做完，
/// 门都该关着）。
struct FakeApp {
    calls: Mutex<Vec<&'static str>>,
    speech: Arc<SpeechRuntime>,
    lock: Arc<InputLock>,
    programs: Arc<Programs>,
    log: Arc<Log>,
    during: Mutex<Vec<String>>,
}

impl FakeApp {
    fn note(&self, name: &'static str) {
        self.calls.lock().unwrap().push(name);
    }
}

impl AppSide for FakeApp {
    fn silence(&self) {
        self.note("silence");
    }
    fn clear_transient(&self) -> usize {
        self.note("clear_transient");
        0
    }
    fn stop_acting(&self) -> bool {
        self.note("stop_acting");
        false
    }
    fn stop_scheduled(&self) -> usize {
        self.note("stop_scheduled");
        0
    }
    fn background(&self) -> usize {
        self.note("background");
        0
    }
    fn companion_turn(&self) -> bool {
        self.note("companion_turn");
        let mut during = self.during.lock().unwrap();
        // 她这一轮被停下以前又念一句
        during.push(format!(
            "说：{:?}",
            self.speech
                .take_now(Offer::cut_in("我再说一句"), || Ok(()))
                .unwrap_err()
        ));
        // 又去拿锁
        during.push(format!(
            "拿锁：{}",
            self.lock
                .acquire(
                    InputHolder::new(Caller::companion(), InputUse::GameAct { actions: 1 }),
                    Instant::now() + Duration::from_secs(2),
                    &|| false,
                )
                .err()
                .map_or("拿到了".to_string(), |e| e.to_string())
        ));
        // 又开一段要按键的程序
        during.push(format!(
            "开程序：{}",
            self.programs
                .start(
                    "new".into(),
                    program(Some(session(&self.log)), &Arc::default())
                )
                .err()
                .unwrap_or_default()
        ));
        true
    }
    fn plugin_methods(&self) -> usize {
        self.note("plugin_methods");
        0
    }
    fn external_agents(&self, reason: &str) -> usize {
        assert_eq!(reason, "停下热键");
        self.note("external_agents");
        0
    }
    fn game_chat(&self) -> usize {
        self.note("game_chat");
        0
    }
}

fn session(log: &Arc<Log>) -> Arc<GameSession> {
    Arc::new(GameSession::with(
        fakes::target(),
        Arc::new(FakeWindow::new(i32::MAX)),
        Arc::new(FakeInject::new(log)),
    ))
}

fn program(session: Option<Arc<GameSession>>, released: &Arc<AtomicBool>) -> Live {
    Live::for_test(session, released)
}

fn request(text: &str) -> SpeechRequest {
    SpeechRequest {
        text: text.into(),
        voice_id: None,
        volume: 80,
        rate: 0,
    }
}

/// 七件事接到真的东西上：排着的一句不说了、拿着锁的一批被收回、跑着的程序（`key_down` 按着 W）停下并松开、她这一轮停下；
/// 停下还没做完时，她新念的一句、新来拿锁的、新开的要按键的程序都进不来；做完以后门都开了。
#[tokio::test(flavor = "multi_thread")]
async fn stop_everything_is_wired_to_the_real_queue_lock_and_programs() {
    let speech = SpeechRuntime::new(SpeechQueueConfig::default());
    let lock = InputLock::new();
    let programs = Arc::new(Programs::default());
    let log = Arc::new(Log::default());
    let speaker = Arc::new(PlayingSpeaker::default());

    // 她在说话，后面排着一句插件的话
    let her = speech.hold(Offer::her("先出无尽")).await.unwrap();
    let queued = {
        let (speech, speaker) = (speech.clone(), speaker.clone());
        tokio::spawn(async move {
            let speaker: Arc<dyn SpeechOutput> = speaker;
            speech
                .say(
                    Offer::others(Caller::plugin("lol"), "插件 · lol", "大龙刷新了", 1),
                    speaker,
                    request("大龙刷新了"),
                    |_| {},
                )
                .await
                .result
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    // 她正在操作游戏的一批拿着锁
    let acting = lock
        .acquire(
            InputHolder::new(Caller::companion(), InputUse::GameAct { actions: 3 }),
            Instant::now() + Duration::from_secs(1),
            &|| false,
        )
        .unwrap();
    // 一段程序按着 W，被停下以后过一会儿才结束（结束时松开）
    let held = session(&log);
    held.key_down("W").unwrap();
    let released = Arc::new(AtomicBool::new(false));
    let live = program(Some(held.clone()), &released);
    let cancel = live.cancel.clone();
    programs.start("run".into(), live).unwrap();
    let end = RunEnd {
        programs: programs.clone(),
        id: "run".into(),
        session: Some(held),
        released,
        on_panic: None,
    };
    let running = std::thread::spawn(move || {
        while !cancel.is_cancelled() {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(30));
        drop(end);
    });

    let app = FakeApp {
        calls: Mutex::default(),
        speech: speech.clone(),
        lock: lock.clone(),
        programs: programs.clone(),
        log: log.clone(),
        during: Mutex::default(),
    };
    let stopped = {
        let (speech, lock, programs) = (speech.clone(), lock.clone(), programs.clone());
        tokio::task::spawn_blocking(move || {
            let stopped = {
                let wiring = Wiring {
                    speech: Some(speech),
                    lock,
                    programs: Some(programs),
                    app: &app,
                    reason: "停下热键",
                    settle_wait: Duration::from_secs(5),
                    doors: Doors::default(),
                };
                kotone_core::stop::stop(&wiring)
            };
            (stopped, app)
        })
        .await
        .unwrap()
    };
    let (stopped, app) = stopped;
    running.join().unwrap();

    assert_eq!(
        *app.calls.lock().unwrap(),
        [
            "silence",
            "clear_transient",
            "stop_acting",
            "stop_scheduled",
            "background",
            "companion_turn",
            "plugin_methods",
            "external_agents",
            "game_chat"
        ]
    );
    assert_eq!(
        *app.during.lock().unwrap(),
        [
            format!("说：{:?}", Unspoken::WhileStopping),
            "拿锁：被收回".to_string(),
            format!("开程序：{LAUNCH_WHILE_STOPPING}"),
        ],
        "停下还没做完：门都关着"
    );
    assert_eq!(stopped.queued_lines, 1);
    assert!(stopped.input_held);
    assert_eq!(stopped.automations, 1);
    assert!(stopped.any());
    // 排着的一句不说了，她正在说的那句被停下
    assert_eq!(queued.await.unwrap(), Err(Unspoken::Stopped));
    assert!(her.stop_token().is_cancelled());
    assert_eq!(speaker.started(), 0);
    // 拿着锁的一批被收回
    assert_eq!(acting.revoked(), Some(RevokeReason::Revoked));
    drop(acting);
    // 程序停下、松开了 W，从运行中拿掉
    assert_eq!(log.take(), ["key_down W", "key_up W"]);
    assert_eq!(programs.len(), 0);
    assert_eq!(programs.end_reason("run"), None);
    // 门都开了
    drop(her);
    assert!(speech.take_now(Offer::cut_in("在呢"), || Ok(())).is_ok());
    assert!(lock
        .acquire(
            InputHolder::new(Caller::companion(), InputUse::GameAct { actions: 1 }),
            Instant::now() + Duration::from_secs(1),
            &|| false,
        )
        .is_ok());
    assert!(programs
        .start(
            "after".into(),
            program(Some(session(&log)), &Arc::default())
        )
        .is_ok());
}
