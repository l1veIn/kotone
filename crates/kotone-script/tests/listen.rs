//! ADR 056 第 4 期“怎么验收”：一条热键触发的自动化 `local t = listen("release"); log(t.text)`（ADR 原文写
//! `listen{until="release"}`，`until` 是 Lua 的关键字，表里要写 `["until"]`；第一个参数直接写方式最省事），按住说话、松开后日志
//! 里有原话；在听的时候状态事件写明是谁在听（外壳照它在悬浮窗上画“自动化：……在听”）。
//!
//! 不发真实按键、不开真的麦克风：热键表那一条照登记计划（`registration_plan`）落到钩子的匹配器（`HookMatcher`），喂模拟的
//! 按下 / 松开，`KeyRuns` 交出这一次的“这个键”（和 tests/this_key.rs 同一条路）；宿主的 `listen` 调真的地基·听
//! （`kotone_stt::hearing::Hearing::listen_once`），麦克风是假的（10 倍速推假音频），识别是 mock-stream 引擎（最后一句
//! “对面打野在下路”）。桌面那一段接线（`DesktopHost::listen`、悬浮窗）要 `AppHandle`，悬浮窗那一行在外壳的 bubble 测试里。

use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use kotone_core::hotkey::{parse_hotkey, HookEvent, HookMatcher, HotkeyMode, KeyAction as Edge};
use kotone_core::hotkey_bindings::Binding;
use kotone_core::hotkey_hold::{KeyRuns, Press};
use kotone_core::hotkey_table::{registration_plan, Sources};
use kotone_core::settings::Settings;
use kotone_script::{
    run, Cancel, Card, Heard, KeyAction, Limits, ListenArgs, MouseAction, Outcome, Pixels, Region,
    RunReport, Say, ScriptHost, TextLine, ThisKey,
};
use kotone_stt::hearing::audio::{AudioBackend, AudioHandle};
use kotone_stt::hearing::orchestrator::{Emitter, ListenRequest, Orchestrator};
use kotone_stt::hearing::stt::EngineRegistry;
use kotone_stt::hearing::Hearing;
use serde_json::json;
use tokio::sync::mpsc;

const WHO: &str = "自动化：听一句试试";

struct MockAudioBackend;

impl AudioBackend for MockAudioBackend {
    fn start(&self, _device_id: &str) -> Result<AudioHandle, String> {
        let (pcm_tx, pcm_rx) = mpsc::unbounded_channel::<Vec<f32>>();
        let (level_tx, level_rx) = mpsc::unbounded_channel::<f32>();
        tokio::spawn(async move {
            loop {
                if pcm_tx.send(vec![0.1f32; 800]).is_err() || level_tx.send(0.1).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        Ok(AudioHandle::detached(pcm_rx, level_rx))
    }
}

#[derive(Default)]
struct States(Mutex<Vec<serde_json::Value>>);

impl Emitter for States {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        if event == kotone_stt::hearing::streams::STATE {
            self.0.lock().unwrap().push(payload);
        }
    }
}

/// 地基·听（mock-stream，加载好）和它的运行时。
struct Ear {
    rt: tokio::runtime::Runtime,
    hearing: Arc<Hearing>,
    orch: Arc<Orchestrator>,
    states: Arc<States>,
}

fn ear() -> Ear {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let settings = Arc::new(RwLock::new(Settings {
        stt_engine: "mock-stream".into(),
        active_profile_id: None,
        ..Settings::default()
    }));
    let mut engines = EngineRegistry::new();
    kotone_stt::register_builtin(&mut engines);
    let engines = Arc::new(engines);
    let audio: Arc<dyn AudioBackend> = Arc::new(MockAudioBackend);
    let states = Arc::new(States::default());
    let orch = {
        let _guard = rt.enter();
        let mut orch = Orchestrator::new(
            settings.clone(),
            engines.clone(),
            audio.clone(),
            states.clone(),
        );
        orch.finalize_timeout = Duration::from_secs(2);
        orch.into_arc()
    };
    let hearing = Arc::new(Hearing::new(settings, engines, audio));
    hearing.attach_sessions(orch.clone());
    rt.block_on(hearing.load(&|_| {})).expect("mock 引擎加载");
    Ear {
        rt,
        hearing,
        orch,
        states,
    }
}

/// 宿主：只有真时钟、这个键和地基·听（程序里只用 `listen` / `log`）。
struct Host {
    started: Instant,
    key: Option<ThisKey>,
    hearing: Arc<Hearing>,
    rt: tokio::runtime::Handle,
}

impl ScriptHost for Host {
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
    fn sleep(&self, ms: u64, cancel: &Cancel) -> bool {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            if cancel.is_cancelled() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        !cancel.is_cancelled()
    }
    fn game_focused(&self) -> bool {
        false
    }
    fn key(&self, _: KeyAction, _: &str) -> Result<(), String> {
        Err("没有窗口".into())
    }
    fn type_text(&self, _: &str) -> Result<(), String> {
        Err("没有窗口".into())
    }
    fn chat(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Err("没有窗口".into())
    }
    fn brightness(&self, _: Region) -> Result<f64, String> {
        Err("没有窗口".into())
    }
    fn color_at(&self, _: f64, _: f64) -> Result<[u8; 3], String> {
        Err("没有窗口".into())
    }
    fn pixels(&self, _: Region) -> Result<Pixels, String> {
        Err("没有窗口".into())
    }
    fn ocr(&self, _: Region) -> Result<Vec<TextLine>, String> {
        Err("没有窗口".into())
    }
    fn image(&self, _: &str) -> Result<Pixels, String> {
        Err("没有图".into())
    }
    fn mouse(&self, _: MouseAction) -> Result<(), String> {
        Err("没有窗口".into())
    }
    fn say(&self, _: &Say, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn card(&self, _: &Card) -> Result<(), String> {
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn require_window(&self) -> Result<(), String> {
        Err("没有绑窗口".into())
    }
    fn this_key(&self) -> Option<ThisKey> {
        self.key.clone()
    }
    /// 和桌面端的 `DesktopHost::listen` 一样：照参数组一次请求，带上这个键和程序的停下，交给地基·听。
    fn listen(&self, args: &ListenArgs, cancel: &Cancel) -> Result<Heard, String> {
        let cancel = cancel.clone();
        let request = ListenRequest::new(args, WHO)
            .with_key(self.key.clone())
            .with_stopped(Arc::new(move || cancel.is_cancelled()));
        self.rt.block_on(self.hearing.listen_once(request))
    }
}

/// 热键表里一条按住的运行自动化（F8），照登记计划落到匹配器上（同 tests/this_key.rs）。
fn hold_hotkey_on_the_hook() -> (String, HookMatcher, u32) {
    let mut settings = Settings::default();
    settings.hotkeys.bindings.push(Binding(json!({
        "key": "F8",
        "automation": "listen-demo",
        "press": "hold",
        "id": "listen-1",
        "label": "听一句试试",
    })));
    settings.sync_hotkey_mirrors();
    settings
        .hotkeys
        .validate_custom()
        .expect("press = hold 写得对");
    let plan = registration_plan(&Sources {
        settings: &settings,
        profiles: &[],
        plugins: &[],
        custom: None,
    });
    let planned = plan
        .iter()
        .find(|p| p.id == "custom.listen-1")
        .unwrap_or_else(|| panic!("登记计划里有这一条：{plan:?}"));
    assert!(planned.hold && planned.always);
    let spec = parse_hotkey(&planned.combo).unwrap();
    let mut matcher = HookMatcher::new(parse_hotkey("F12").unwrap(), HotkeyMode::Toggle);
    matcher.set_enabled(false);
    matcher.set_named_spec_mode(&planned.id, Some(spec), HotkeyMode::Hold);
    (planned.id.clone(), matcher, spec.vk)
}

fn feed(matcher: &mut HookMatcher, vk: u32, edge: Edge, runs: &KeyRuns) -> Option<ThisKey> {
    let outcome = matcher.on_key(vk, edge);
    assert!(outcome.swallow, "热键的键被吞掉，不给游戏");
    match outcome.event {
        Some(HookEvent::NamedHold { id, pressed: true }) => runs.press(&id, Press::Hold, |_| true),
        Some(HookEvent::NamedHold { id, pressed: false }) => {
            runs.release(&id);
            None
        }
        None => None,
        other => panic!("按住的热键只该报 NamedHold：{other:?}"),
    }
}

fn start(
    ear: &Ear,
    source: &'static str,
    key: Option<ThisKey>,
    cancel: Cancel,
) -> std::thread::JoinHandle<RunReport> {
    let host = Arc::new(Host {
        started: Instant::now(),
        key,
        hearing: ear.hearing.clone(),
        rt: ear.rt.handle().clone(),
    });
    std::thread::spawn(move || run(source, host, Limits::default(), cancel))
}

fn wait_listening(ear: &Ear) {
    let start = Instant::now();
    while ear.orch.listener().is_none() {
        assert!(start.elapsed() < Duration::from_secs(3), "等开始听超时");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// 验收那一条：热键按住期间一直听，松开后日志里有原话；在听时状态事件写明“自动化：……”在听。
#[test]
fn a_hotkey_automation_listens_until_release_and_logs_what_was_said() {
    let ear = ear();
    let (row, mut matcher, vk) = hold_hotkey_on_the_hook();
    let runs = KeyRuns::default();
    let key = feed(&mut matcher, vk, Edge::Down, &runs).expect("按下开始跑");
    runs.started(&row, &key, "run-1");
    let program = start(
        &ear,
        r#"local t = listen("release"); log(t.text); log(tostring(t.cancelled))"#,
        Some(key),
        Cancel::default(),
    );
    wait_listening(&ear);
    assert_eq!(ear.orch.listener().as_deref(), Some(WHO));
    std::thread::sleep(Duration::from_millis(600));
    assert!(!program.is_finished(), "按着就一直听");
    assert!(feed(&mut matcher, vk, Edge::Up, &runs).is_none());
    let report = program.join().unwrap();
    assert_eq!(report.outcome, Outcome::Finished, "{:?}", report.log);
    assert_eq!(report.log, ["对面打野在下路", "false"]);
    let states = ear.states.0.lock().unwrap();
    let listening = states
        .iter()
        .find(|s| s["state"] == "listening")
        .expect("有在听");
    assert_eq!(listening["payload"]["purpose"], "automation");
    assert_eq!(listening["payload"]["who"], WHO);
}

/// 表的写法（ADR 的 `until` 名字，写成 `["until"]`）和结果里的几个字段：再按一次结束。
#[test]
fn the_table_form_and_the_result_fields() {
    let ear = ear();
    let key = ThisKey::pressed_now(Press::Tap);
    let program = start(
        &ear,
        r#"local t = listen{["until"] = "again", timeout = 5, hotwords = {"大龙"}}
           log(t.text); log(tostring(t.cancelled)); log(tostring(t.durationMs > 0)); log(tostring(t.reason))"#,
        Some(key.clone()),
        Cancel::default(),
    );
    wait_listening(&ear);
    std::thread::sleep(Duration::from_millis(300));
    key.press_again();
    let report = program.join().unwrap();
    assert_eq!(report.outcome, Outcome::Finished, "{:?}", report.log);
    assert_eq!(report.log, ["对面打野在下路", "false", "true", "nil"]);
}

/// 不是热键触发的（▶、定时……）用要键的方式：程序出错，原因说明要热键触发；没开麦。
#[test]
fn without_a_hotkey_release_is_an_error() {
    let ear = ear();
    let report = run(
        r#"local t = listen("release"); log("不该到这")"#,
        Arc::new(Host {
            started: Instant::now(),
            key: None,
            hearing: ear.hearing.clone(),
            rt: ear.rt.handle().clone(),
        }),
        Limits::default(),
        Cancel::default(),
    );
    let Outcome::Error(message) = &report.outcome else {
        panic!("{report:?}");
    };
    assert!(message.contains("热键触发"), "{message}");
    assert!(report.log.is_empty());
    assert!(ear.orch.listener().is_none());
    // 写错方式：程序出错
    let report = run(
        r#"listen("hold")"#,
        Arc::new(Host {
            started: Instant::now(),
            key: None,
            hearing: ear.hearing.clone(),
            rt: ear.rt.handle().clone(),
        }),
        Limits::default(),
        Cancel::default(),
    );
    let Outcome::Error(message) = &report.outcome else {
        panic!("{report:?}");
    };
    assert!(message.contains("until"), "{message}");
}

/// 停下：正在听的 `listen` 返回 cancelled，程序记成已取消，麦克风放开。
#[test]
fn stopping_the_program_while_it_listens() {
    let ear = ear();
    let cancel = Cancel::default();
    let program = start(
        &ear,
        r#"local t = listen("again"); log("听完了")"#,
        Some(ThisKey::pressed_now(Press::Tap)),
        cancel.clone(),
    );
    wait_listening(&ear);
    cancel.cancel();
    let report = program.join().unwrap();
    assert_eq!(report.outcome, Outcome::Cancelled, "{report:?}");
    let start = Instant::now();
    while ear.orch.listener().is_some() {
        assert!(start.elapsed() < Duration::from_secs(2), "麦克风没放开");
        std::thread::sleep(Duration::from_millis(5));
    }
}
