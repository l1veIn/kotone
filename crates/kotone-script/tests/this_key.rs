//! ADR 063 第 1 期“怎么验收”：一条 `press = "hold"` 的自动化 `log("按下"); wait_release(); log("松开")`，按住两秒松开，
//! 两行日志隔约两秒。不发真实按键：热键表那一条照登记计划（kotone-core `registration_plan`）落到钩子的匹配器
//! （`HookMatcher`，和低层钩子里跑的是同一份），喂模拟的按下 / 松开；匹配器报的 `NamedHold` 交给“同一个键同一时间只跑一次”
//! （`KeyRuns`，桌面 `hotkey_run` 用的就是它），这一次带的“这个键”交给脚本引擎跑程序。宿主只有时钟是真的（真的等两秒）。
//! 桌面那一段接线（钩子回调 → `hotkey_run::press` / `release` → `automation::run_saved_by_hotkey` → `DesktopHost::this_key`）要
//! `AppHandle`，进手动验收清单。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::hotkey::{parse_hotkey, HookEvent, HookMatcher, HotkeyMode, KeyAction as Edge};
use kotone_core::hotkey_bindings::Binding;
use kotone_core::hotkey_hold::{KeyRuns, Press};
use kotone_core::hotkey_table::{registration_plan, Sources};
use kotone_core::settings::Settings;
use kotone_script::{
    run, Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, RunReport, Say,
    ScriptHost, TextLine, ThisKey,
};
use serde_json::json;

/// 只有真时钟的宿主：程序里只用 `log` / `wait_release` / `held` / `pressed`（不碰游戏窗口）。
struct RealTime {
    started: Instant,
    key: Option<ThisKey>,
}

impl ScriptHost for RealTime {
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
}

/// 热键表里一条按住的运行自动化（F8），照登记计划落到匹配器上；返回登记 id 和匹配器。
fn hold_hotkey_on_the_hook() -> (String, HookMatcher, u32) {
    let mut settings = Settings::default();
    settings.hotkeys.bindings.push(Binding(json!({
        "key": "F8",
        "tool": "automation.run",
        "args": {"id": "hold-demo"},
        "press": "hold",
        "id": "hold-1",
        "label": "按住试试",
    })));
    // 快捷指令的旧字段是表的镜像（ADR 040）：照保存时那样写回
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
        .find(|p| p.id == "custom.hold-1")
        .unwrap_or_else(|| panic!("登记计划里有这一条：{plan:?}"));
    assert!(planned.hold, "按住的要报松开");
    assert!(planned.always, "运行自动化不用听，“听”没就绪也照样按");
    assert_eq!(planned.error, None);
    let spec = parse_hotkey(&planned.combo).unwrap();
    // 宿主登记时：`hold` → `HotkeyMode::Hold`（foundation/hotkey.rs 的 `entry`）
    let mut matcher = HookMatcher::new(parse_hotkey("F12").unwrap(), HotkeyMode::Toggle);
    matcher.set_enabled(false);
    matcher.set_named_spec_mode(&planned.id, Some(spec), HotkeyMode::Hold);
    (planned.id.clone(), matcher, spec.vk)
}

/// 匹配器报的事件交给 `KeyRuns`（照 `hotkey_run`：按下 → 开始一次或记“又按了一次”，松开 → 给那一次发“松开”）。
fn feed(
    matcher: &mut HookMatcher,
    vk: u32,
    edge: Edge,
    runs: &KeyRuns,
    open: &dyn Fn(&str) -> bool,
) -> Option<ThisKey> {
    let outcome = matcher.on_key(vk, edge);
    assert!(outcome.swallow, "热键的键被吞掉，不给游戏");
    match outcome.event {
        Some(HookEvent::NamedHold { id, pressed: true }) => runs.press(&id, Press::Hold, open),
        Some(HookEvent::NamedHold { id, pressed: false }) => {
            runs.release(&id);
            None
        }
        None => None,
        other => panic!("按住的热键只该报 NamedHold：{other:?}"),
    }
}

fn start(source: &'static str, key: ThisKey, cancel: Cancel) -> std::thread::JoinHandle<RunReport> {
    let host = Arc::new(RealTime {
        started: Instant::now(),
        key: Some(key),
    });
    std::thread::spawn(move || run(source, host, Limits::default(), cancel))
}

#[test]
fn holding_a_hold_hotkey_for_two_seconds_logs_two_lines_two_seconds_apart() {
    let (row, mut matcher, vk) = hold_hotkey_on_the_hook();
    let runs = KeyRuns::default();
    let open = |_: &str| true;
    let pressed_at = Instant::now();
    let key = feed(&mut matcher, vk, Edge::Down, &runs, &open).expect("第一次按下开始跑");
    runs.started(&row, &key, "run-1");
    let program = start(
        r#"log("按下"); wait_release(); log("松开")"#,
        key.clone(),
        Cancel::default(),
    );
    // 按着不放：连发的按下吞掉、不另跑
    std::thread::sleep(Duration::from_millis(300));
    assert!(feed(&mut matcher, vk, Edge::Down, &runs, &open).is_none());
    assert!(!key.pressed_again(), "按着不放的连发不算再按一次");
    std::thread::sleep(Duration::from_millis(1_600));
    assert!(!program.is_finished(), "1.9 秒时还按着，程序还在等松开");
    std::thread::sleep(Duration::from_millis(100));
    assert!(feed(&mut matcher, vk, Edge::Up, &runs, &open).is_none());
    let released_at = pressed_at.elapsed();
    let report = program.join().unwrap();
    let ended_at = pressed_at.elapsed();
    assert_eq!(report.outcome, Outcome::Finished);
    assert_eq!(report.log, ["按下", "松开"]);
    assert!(
        (1_950..2_500).contains(&report.duration_ms),
        "两行之间约两秒：{} ms",
        report.duration_ms
    );
    assert!(
        ended_at.saturating_sub(released_at) < Duration::from_millis(300),
        "松开以后马上接着跑：{released_at:?} → {ended_at:?}"
    );
}

/// 同一个键同一时间只跑一次：没跑完又按下，这一下不跑，程序里 `pressed()` 看得到；`held()` 跟着按下 / 松开。
#[test]
fn a_second_press_while_running_is_seen_by_pressed_not_run_again() {
    let (row, mut matcher, vk) = hold_hotkey_on_the_hook();
    let runs = KeyRuns::default();
    let running = Arc::new(AtomicBool::new(true));
    let still = running.clone();
    let open = move |_: &str| still.load(Ordering::SeqCst);
    let key = feed(&mut matcher, vk, Edge::Down, &runs, &open).unwrap();
    runs.started(&row, &key, "run-1");
    let program = start(
        r#"
        log(tostring(held()) .. " " .. tostring(pressed()))
        wait_release()
        log(tostring(held()))
        wait_until(function() return pressed() end, {poll_ms = 20, timeout_ms = 5000})
        log(tostring(held()) .. " " .. tostring(pressed()))
        wait_release()
        log("完")
        "#,
        key.clone(),
        Cancel::default(),
    );
    std::thread::sleep(Duration::from_millis(200));
    feed(&mut matcher, vk, Edge::Up, &runs, &open);
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        feed(&mut matcher, vk, Edge::Down, &runs, &open).is_none(),
        "上一次没跑完：这一下不跑"
    );
    std::thread::sleep(Duration::from_millis(200));
    feed(&mut matcher, vk, Edge::Up, &runs, &open);
    let report = program.join().unwrap();
    assert_eq!(report.outcome, Outcome::Finished, "{:?}", report.log);
    assert_eq!(report.log, ["true false", "false", "true true", "完"]);
    // 跑完了：再按是新的一次
    running.store(false, Ordering::SeqCst);
    let next = feed(&mut matcher, vk, Edge::Down, &runs, &open).expect("跑完了再按就跑");
    assert!(next != key && next.held() && !next.pressed_again());
}

/// 按住期间程序被停（停下）：`wait_release()` 跟着停，记成已取消；之后的松开信号直接丢掉，不报错。
#[test]
fn a_program_stopped_while_held_drops_the_release() {
    let (row, mut matcher, vk) = hold_hotkey_on_the_hook();
    let runs = KeyRuns::default();
    let stopped = Arc::new(Mutex::new(false));
    let flag = stopped.clone();
    let open = move |_: &str| !*flag.lock().unwrap();
    let key = feed(&mut matcher, vk, Edge::Down, &runs, &open).unwrap();
    runs.started(&row, &key, "run-1");
    let cancel = Cancel::default();
    let program = start(
        r#"log("按下"); wait_release(); log("松开")"#,
        key,
        cancel.clone(),
    );
    std::thread::sleep(Duration::from_millis(200));
    cancel.cancel();
    let report = program.join().unwrap();
    *stopped.lock().unwrap() = true;
    assert_eq!(report.outcome, Outcome::Cancelled);
    assert_eq!(report.log, ["按下"]);
    // 松开：没人等，什么都不发生
    assert!(feed(&mut matcher, vk, Edge::Up, &runs, &open).is_none());
}

/// 不是热键触发的（▶、定时、游戏事件……）和按一下的：`held()` 是 false、`wait_release()` 马上返回、`pressed()` 是 false。
#[test]
fn without_a_held_key_wait_release_returns_at_once() {
    let source =
        r#"log(tostring(held()) .. " " .. tostring(pressed())); wait_release(); log("过了")"#;
    for key in [None, Some(ThisKey::pressed_now(Press::Tap))] {
        let host = Arc::new(RealTime {
            started: Instant::now(),
            key,
        });
        let report = run(source, host, Limits::default(), Cancel::default());
        assert_eq!(report.outcome, Outcome::Finished);
        assert_eq!(report.log, ["false false", "过了"]);
        assert!(report.duration_ms < 200, "{}", report.duration_ms);
    }
}

/// `wait_release{timeout_ms = n}`（审查后加的）：最多等 n 毫秒，到点还按着返回 false、松开了返回 true（和 `wait_until` 一样）；
/// 不带参数照旧一直等到松开；没有键的马上返回 true。
#[test]
fn wait_release_can_time_out() {
    let key = ThisKey::pressed_now(Press::Hold);
    let program = start(
        r#"
        log(tostring(wait_release{timeout_ms = 300}))
        log(tostring(wait_release{timeout_ms = 5000}))
        log(tostring(wait_release()))
        "#,
        key.clone(),
        Cancel::default(),
    );
    std::thread::sleep(Duration::from_millis(600));
    assert!(!program.is_finished(), "第二次还在等");
    key.release();
    let report = program.join().unwrap();
    assert_eq!(report.outcome, Outcome::Finished, "{:?}", report.log);
    assert_eq!(report.log, ["false", "true", "true"]);
    assert!(
        (550..1_200).contains(&report.duration_ms),
        "{}",
        report.duration_ms
    );
    let host = Arc::new(RealTime {
        started: Instant::now(),
        key: None,
    });
    let report = run(
        r#"log(tostring(wait_release{timeout_ms = 2000}))"#,
        host,
        Limits::default(),
        Cancel::default(),
    );
    assert_eq!(report.log, ["true"]);
    assert!(report.duration_ms < 200);
}
