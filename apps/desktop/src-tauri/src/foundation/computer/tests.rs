//! 电脑操作的录制快照（ADR 060 第 1 期的必须测试）：同一批 `game.act` 动作发给 inject 的事件序列（键名、按下 / 松开、坐标
//! 换算后的屏幕位置、每一次等待的毫秒数）和结果。合并实现之前先存成快照（`snapshots/060-computer-before.json`），合并以后照同一份
//! 比——行为不变。Lua 那一半（按键 / 鼠标 / 看屏幕、上限）在 `automation/computer_record.rs`（地基不引用脚本引擎）。
//!
//! 060 第 1 期审查后追加（条目名以 [`ADDED`] 开头，当第 2 期的基线）：走真的 [`act_on`]——拿锁、`prepare`、Esc、
//! `release_all`、放锁、收气泡、结尾再看一眼的先后（每个事件后面带着输入锁这时谁拿着），不在前台、窗口关了、
//! inject 失败、锁被占着、检查没过。窗口和 inject 都是假的，不发任何系统输入。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kotone_core::catalog::{Author, Caller};
use kotone_core::computer::actions::{self, Action, ScrollDirection};
use kotone_core::computer::batch::{self, ActHost, Halt};
use kotone_core::computer::input::Button;
use kotone_core::computer::observe::{Element, Observation};
use kotone_core::input_lock::{InputHolder, InputLock, InputUse};
use kotone_core::tools::WindowIdentity;
use serde_json::{json, Map, Value};

use super::fakes::{self, check_snapshot, holder, session, FakeInject, FakeWindow, Log, ADDED};
use super::session::GameSession;
use super::{act_on, ActDesk, ActOnWindow, Prepared};

// ---------- game.act ----------

/// 记下每一次等待，再交给真的那一份（[`ActOnWindow`]）。
struct Timed<'a> {
    inner: &'a ActOnWindow<'a>,
    log: Arc<Log>,
}

impl ActHost for Timed<'_> {
    fn key_known(&self, keys: &str) -> bool {
        self.inner.key_known(keys)
    }
    fn checkpoint(&self) -> Result<(), Halt> {
        self.inner.checkpoint()
    }
    fn move_to(&self, x: f64, y: f64) -> Result<(), Halt> {
        self.inner.move_to(x, y)
    }
    fn button(&self, button: Button, down: bool) -> Result<(), Halt> {
        self.inner.button(button, down)
    }
    fn click(&self, button: Button, count: u8) -> Result<(), Halt> {
        self.inner.click(button, count)
    }
    fn wheel(&self, direction: ScrollDirection, amount: u32) -> Result<(), Halt> {
        self.inner.wheel(direction, amount)
    }
    fn type_text(&self, text: &str) -> Result<(), Halt> {
        self.inner.type_text(text)
    }
    fn key_press(&self, keys: &str) -> Result<(), Halt> {
        self.inner.key_press(keys)
    }
    fn key_down(&self, keys: &str) -> Result<(), Halt> {
        self.inner.key_down(keys)
    }
    fn key_up(&self, keys: &str) -> Result<(), Halt> {
        self.inner.key_up(keys)
    }
    fn move_by(&self, dx: i32, dy: i32) -> Result<(), Halt> {
        self.inner.move_by(dx, dy)
    }
    fn sleep(&self, ms: u64) -> Result<(), Halt> {
        self.log.push(format!("sleep {ms}"));
        self.inner.sleep(ms)
    }
}

/// 最近一次 look：截图 1280×720（对应 800×600 的取景区域），一个编号元素。
fn observation() -> Observation {
    Observation {
        id: "look-1".into(),
        client_width: 800,
        client_height: 600,
        image_width: 1280,
        image_height: 720,
        elements: vec![Element {
            id: 1,
            text: "开始".into(),
            bbox: [600, 300, 680, 340],
        }],
    }
}

/// 照 `act()` 的顺序：解析、校验整份、执行、松开按着的。`client` 是 look 时的取景尺寸；`stopped` 先按下停止。
fn act(plan: Value, covered_from: i32, client: (u32, u32), stopped: bool) -> Value {
    let log = Arc::new(Log::default());
    let plan: Vec<Action> = match actions::parse_plan(&plan) {
        Ok(plan) => plan,
        Err(e) => return json!({"error": e}),
    };
    let host = ActOnWindow {
        session: session(&log, covered_from),
        client,
        stop: Arc::new(AtomicBool::new(stopped)),
        esc: &kotone_platform_windows::hotkey_ll::esc_stop_pressed,
    };
    let timed = Timed {
        inner: &host,
        log: log.clone(),
    };
    let obs = observation();
    if let Err(e) = batch::validate(&plan, &obs, &timed) {
        return json!({"error": e, "events": log.take()});
    }
    let steps = std::cell::RefCell::new(Vec::new());
    let report = batch::execute(&plan, &obs, &timed, &|i, a: &Action| {
        steps
            .borrow_mut()
            .push(format!("{}（{}/{}）", a.describe(), i + 1, plan.len()));
    });
    host.session.release_all();
    json!({
        "report": kotone_core::computer::report_json(&report),
        "bubble": steps.into_inner(),
        "events": log.take(),
    })
}

fn act_everything() -> Value {
    let long: String = "abcdefghij".repeat(6);
    json!([
        {"action": "left_click", "coordinate": [640, 360]},
        {"action": "double_click", "element": 1},
        {"action": "right_click", "coordinate": [100, 100], "text": "shift"},
        {"action": "left_click_drag", "start_coordinate": [10, 10], "coordinate": [200, 100]},
        {"action": "mouse_move", "coordinate": [1279, 719]},
        {"action": "left_mouse_down"},
        {"action": "left_mouse_up"},
        {"action": "scroll", "scroll_direction": "down", "scroll_amount": 2, "coordinate": [640, 360]},
        {"action": "scroll", "scroll_direction": "left", "scroll_amount": 1, "text": "ctrl"},
        {"action": "type", "text": long},
        {"action": "key", "text": "ctrl+s", "repeat": 3},
        {"action": "hold_key", "text": "w", "duration": 0.05},
        {"action": "wait", "duration": 0.02},
        {"action": "key_down", "text": "Shift"},
        {"action": "mouse_move_by", "dx": 30, "dy": -10},
        {"action": "middle_click"},
        {"action": "triple_click", "coordinate": [5, 5]},
        {"action": "scroll", "scroll_direction": "up"},
        {"action": "scroll", "scroll_direction": "right", "scroll_amount": 4},
        {"action": "key_down", "text": "e"}
    ])
}

/// 第 1 期合并之前录的 `game.act` 那几条（直接跑批量规则 + [`ActOnWindow`]）。
fn record_before() -> Value {
    let mut out = Map::new();
    out.insert(
        "act.everything".into(),
        act(act_everything(), i32::MAX, (800, 600), false),
    );
    // 屏幕 x ≥ 500 被别的窗口盖住：第二步点不下去，后面的不做
    out.insert(
        "act.covered".into(),
        act(
            json!([
                {"action": "key_down", "text": "a"},
                {"action": "left_click", "coordinate": [1000, 100]},
                {"action": "key", "text": "b"}
            ]),
            500,
            (800, 600),
            false,
        ),
    );
    out.insert(
        "act.unknown_key".into(),
        act(
            json!([{"action": "key", "text": "a"}, {"action": "key", "text": "NotAKey"}]),
            i32::MAX,
            (800, 600),
            false,
        ),
    );
    out.insert(
        "act.out_of_image".into(),
        act(
            json!([{"action": "left_click", "coordinate": [1280, 10]}]),
            i32::MAX,
            (800, 600),
            false,
        ),
    );
    out.insert(
        "act.stopped".into(),
        act(
            json!([{"action": "key", "text": "a"}, {"action": "key", "text": "b"}]),
            i32::MAX,
            (800, 600),
            true,
        ),
    );
    out.insert(
        "act.window_changed".into(),
        act(
            json!([{"action": "key", "text": "a"}]),
            i32::MAX,
            (640, 480),
            false,
        ),
    );
    out.insert(
        "act.too_many".into(),
        act(
            Value::Array(vec![json!({"action": "key", "text": "a"}); 21]),
            i32::MAX,
            (800, 600),
            false,
        ),
    );
    Value::Object(out)
}

// ---------- 060-1 审查后追加：走真的 act_on ----------

/// 假的桌面：动手前的检查直接给最近一次 look（真的要 `AppHandle`：权限表、游戏配置、有没有程序在跑——第 2 / 3 期各有
/// 测试）；其余每一步都记下来，带着输入锁这时谁拿着。
struct FakeDesk {
    log: Arc<Log>,
    lock: Arc<InputLock>,
    window: Arc<FakeWindow>,
    inject: Arc<FakeInject>,
    esc: Arc<AtomicBool>,
    hooks: bool,
    refuse: Option<String>,
}

impl FakeDesk {
    fn lock_now(&self) -> String {
        holder(&self.lock)
    }
}

impl ActDesk for FakeDesk {
    fn input_lock(&self) -> Arc<InputLock> {
        self.log.push("input_lock".into());
        self.lock.clone()
    }
    fn prepare(&self, _: &Caller, observation_id: &str) -> Result<Prepared, String> {
        self.log.push(format!(
            "prepare {observation_id} [lock: {}]",
            self.lock_now()
        ));
        if let Some(reason) = &self.refuse {
            return Err(reason.clone());
        }
        Ok((
            observation(),
            fakes::target(),
            (800, 600),
            Arc::new(AtomicBool::new(false)),
        ))
    }
    fn session(&self, target: WindowIdentity) -> GameSession {
        GameSession::with(target, self.window.clone(), self.inject.clone())
    }
    fn arm_esc(&self, armed: bool) {
        // 和真的钩子一样：打开 / 关上都把“按过”清掉
        self.esc.store(false, Ordering::SeqCst);
        self.log.push(format!(
            "esc {} [lock: {}]",
            if armed { "armed" } else { "disarmed" },
            self.lock_now()
        ));
    }
    fn esc_pressed(&self) -> bool {
        self.esc.load(Ordering::SeqCst)
    }
    fn hooks_running(&self) -> bool {
        self.hooks
    }
    fn acting(&self, text: &str) {
        self.log.push(format!("bubble {text}"));
    }
    fn acting_done(&self) {
        self.log
            .push(format!("bubble done [lock: {}]", self.lock_now()));
    }
    fn finished(&self, flag: &Arc<AtomicBool>) {
        self.log.push(format!(
            "finished (stop flag {}) [lock: {}]",
            flag.load(Ordering::SeqCst),
            self.lock_now()
        ));
    }
    fn stop_turn(&self) {
        self.log
            .push(format!("stop her turn [lock: {}]", self.lock_now()));
    }
    fn look_again(&self) -> Result<Value, String> {
        self.log
            .push(format!("look again [lock: {}]", self.lock_now()));
        Ok(json!({"observationId": "look-2"}))
    }
}

/// 一次 `act_on` 的设定。
#[derive(Default)]
struct Setup {
    /// 前几次问“谁在前台”时不是游戏（-1 = 一直不是）。
    unfocused_for: i64,
    /// 按一下这个键以后窗口关了。
    closes_on: Option<&'static str>,
    /// 按一下这个键以后玩家按了 Esc（模拟的 Esc 事件）。
    esc_on: Option<&'static str>,
    /// 发这个键时被系统拦下。
    fail_on: Option<&'static str>,
    /// 键鼠钩子没在跑。
    no_hooks: bool,
    /// 输入锁先被自动化程序的一下按键占着。
    lock_taken: bool,
    /// 动手前的检查不让做。
    refuse: Option<&'static str>,
}

fn her() -> Caller {
    Caller::companion()
}

fn act_real(plan: Value, setup: Setup) -> Value {
    let log = Arc::new(Log::default());
    let lock = InputLock::new();
    let window = Arc::new(FakeWindow::new(i32::MAX));
    window
        .unfocused_for
        .store(setup.unfocused_for, Ordering::SeqCst);
    let esc = Arc::new(AtomicBool::new(false));
    let mut on_key = Vec::new();
    if let Some(key) = setup.closes_on {
        on_key.push((key.to_string(), window.closed.clone()));
    }
    if let Some(key) = setup.esc_on {
        on_key.push((key.to_string(), esc.clone()));
    }
    let inject = Arc::new(FakeInject {
        log: log.clone(),
        strict: true,
        fail_on: setup.fail_on.map(str::to_string),
        on_key,
        lock: Some(lock.clone()),
    });
    let desk = FakeDesk {
        log: log.clone(),
        lock: lock.clone(),
        window,
        inject,
        esc,
        hooks: !setup.no_hooks,
        refuse: setup.refuse.map(str::to_string),
    };
    let _other = setup.lock_taken.then(|| {
        lock.acquire_for(InputHolder::new(
            Caller::automation("连发", Author::Player),
            InputUse::Keys,
        ))
        .unwrap()
    });
    let flag_out = Mutex::new(None);
    let result = act_on(&desk, her(), "look-1", &plan, &flag_out);
    drop(_other);
    log.push(format!(
        "after: lock {}, stop flag {:?}",
        holder(&lock),
        flag_out
            .lock()
            .unwrap()
            .as_ref()
            .map(|f| f.load(Ordering::SeqCst))
    ));
    json!({
        "result": match result {
            Ok(out) => out,
            Err(e) => json!({"error": e}),
        },
        "events": log.take(),
    })
}

fn record_real() -> Map<String, Value> {
    let mut out = Map::new();
    let mut add = |name: &str, value: Value| {
        out.insert(format!("{ADDED}{name}"), value);
    };
    add(
        "act_on.ok",
        act_real(
            json!([
                {"action": "key_down", "text": "w"},
                {"action": "left_click", "coordinate": [640, 360]},
                {"action": "key", "text": "q"}
            ]),
            Setup::default(),
        ),
    );
    add(
        "act_on.esc",
        act_real(
            json!([
                {"action": "key_down", "text": "w"},
                {"action": "key", "text": "F9"},
                {"action": "key", "text": "e"},
                {"action": "key", "text": "r"}
            ]),
            Setup {
                esc_on: Some("F9"),
                ..Setup::default()
            },
        ),
    );
    add(
        "act_on.focus_returns_and_no_hooks",
        act_real(
            json!([{"action": "key", "text": "a"}, {"action": "key", "text": "b"}]),
            Setup {
                unfocused_for: 3,
                no_hooks: true,
                ..Setup::default()
            },
        ),
    );
    add(
        "act_on.not_foreground",
        act_real(
            json!([{"action": "key_down", "text": "a"}, {"action": "key", "text": "b"}]),
            Setup {
                unfocused_for: -1,
                ..Setup::default()
            },
        ),
    );
    // 按住 F4 的 0.6 秒里窗口关了：下一步之前真查到窗口没了，按“窗口关了”停下，不再看一眼。（刚按完一下就关、离上次真查
    // 不到 500 ms 的，照“不在前台”等满 5 秒——`GameSession::check_alive` 节流；那条要看机器快慢，不录。）
    add(
        "act_on.window_closed",
        act_real(
            json!([
                {"action": "key_down", "text": "a"},
                {"action": "hold_key", "text": "F4", "duration": 0.6},
                {"action": "key", "text": "b"}
            ]),
            Setup {
                closes_on: Some("F4"),
                ..Setup::default()
            },
        ),
    );
    add(
        "act_on.inject_fails",
        act_real(
            json!([
                {"action": "key_down", "text": "a"},
                {"action": "key", "text": "F8"},
                {"action": "key", "text": "b"}
            ]),
            Setup {
                fail_on: Some("F8"),
                ..Setup::default()
            },
        ),
    );
    add(
        "act_on.lock_taken",
        act_real(
            json!([{"action": "key", "text": "a"}]),
            Setup {
                lock_taken: true,
                ..Setup::default()
            },
        ),
    );
    add(
        "act_on.refused",
        act_real(
            json!([{"action": "key", "text": "a"}]),
            Setup {
                refuse: Some("有自动化程序正在运行，不能同时操作：先等它结束或停止它"),
                ..Setup::default()
            },
        ),
    );
    add(
        "act_on.invalid_plan",
        act_real(
            json!([{"action": "key", "text": "a"}, {"action": "key", "text": "NotAKey"}]),
            Setup::default(),
        ),
    );
    add(
        "act_on.bad_actions",
        act_real(json!([{"action": "fly"}]), Setup::default()),
    );
    out
}

fn record() -> Map<String, Value> {
    let Value::Object(mut out) = record_before() else {
        unreachable!()
    };
    out.extend(record_real());
    out
}

#[test]
fn game_act_sends_the_same_events_as_before() {
    let now = record();
    check_snapshot(&now);
    // 快照里的每一条都有人比：这里的 game.act，加上自动化那边的 Lua 和上限
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(fakes::SNAPSHOT);
    let file: Map<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for name in file.keys() {
        let plain = name.strip_prefix(ADDED).unwrap_or(name);
        assert!(
            now.contains_key(name) || plain.starts_with("lua.") || plain.starts_with("limits"),
            "{name} 没有人比"
        );
    }
}

#[test]
fn the_primitives_are_not_opened_to_her_external_agents_or_tool_calls() {
    use kotone_core::catalog::Route;
    use std::collections::BTreeMap;
    let settings = kotone_core::settings::Settings::default();
    let catalog = crate::foundation::catalog::catalog();
    let her = crate::companion::agent::her_catalog(
        &settings,
        catalog,
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&settings),
    );
    let ready = kotone_tools::catalog::Readiness {
        windows_ready: true,
        capture_ready: true,
        reason: None,
        ocr_ready: true,
        ocr_reason: None,
        host_tools_ready: true,
    };
    let external = kotone_tools::catalog::tool_specs(catalog, &ready);
    let rules = crate::automation::ToolRules::with_catalog(settings.clone(), catalog);
    let saved: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut checked = 0;
    for cap in catalog
        .entries()
        .iter()
        .filter(|c| c.route == Route::Computer)
    {
        let name = cap.name.as_str();
        assert!(her.get(name).is_none(), "{name} 不在她的清单里");
        assert!(
            !external.iter().any(|s| s["name"] == name),
            "{name} 不给外部 Agent"
        );
        let state = format!("{:?}", rules.state(name, Some(&saved)));
        assert!(state.contains("找不到工具"), "{name}：{state}");
        checked += 1;
    }
    assert_eq!(checked, 8);
}

/// ADR 060 验收：全仓库只有 `kotone-core::computer` 一处解析动作、`foundation/computer/session.rs` 一处调 inject 发按键鼠标
/// （grep 不到第二个 `DesktopHost` 的按键实现）。平台那一层（`kotone-platform-windows`）自己不算。地基（`foundation/`）不引用
/// 自动化的脚本引擎（kotone-script 那个 crate）：Lua 的类型 → `input.*` 的翻译在自动化那边，地基只收 `kotone_core::computer` 的类型。
#[test]
fn only_one_place_parses_actions_and_one_place_sends_keys_and_mouse() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let sends: Vec<String> = [
        "key_down_up(",
        "key_down(",
        "key_up(",
        "send_unicode(",
        "mouse_",
    ]
    .iter()
    .map(|f| format!("{}::{f}", "inject"))
    .collect();
    let parses = [
        format!("fn {}(", "parse_plan"),
        format!("fn {}(", "parse_action"),
    ];
    let script = format!("{}_script", "kotone");
    let mut script_in_foundation = std::collections::BTreeSet::new();
    let mut send_sites = std::collections::BTreeSet::new();
    let mut parse_sites = std::collections::BTreeSet::new();
    let mut files = 0;
    let mut stack = vec![
        root.join("apps/desktop/src-tauri/src"),
        root.join("crates"),
        root.join("plugins"),
    ];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                let skip = ["target", "node_modules", "kotone-platform-windows"]
                    .iter()
                    .any(|s| rel.ends_with(s));
                if !skip {
                    stack.push(path);
                }
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            // 插件契约的边界测试把这些名字当字符串列出来（禁止插件直接按键），不是调用
            if rel == "crates/kotone-plugin-api/tests/boundaries.rs" {
                continue;
            }
            files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            if sends.iter().any(|s| text.contains(s.as_str())) {
                send_sites.insert(rel.clone());
            }
            if rel.starts_with("apps/desktop/src-tauri/src/foundation/") && text.contains(&script) {
                script_in_foundation.insert(rel.clone());
            }
            if parses.iter().any(|s| text.contains(s.as_str())) {
                parse_sites.insert(rel);
            }
        }
    }
    assert!(files > 200, "{files}");
    assert!(
        script_in_foundation.is_empty(),
        "地基引用了脚本引擎：{script_in_foundation:?}"
    );
    assert_eq!(
        send_sites.into_iter().collect::<Vec<_>>(),
        ["apps/desktop/src-tauri/src/foundation/computer/session.rs"]
    );
    assert_eq!(
        parse_sites.into_iter().collect::<Vec<_>>(),
        ["crates/kotone-core/src/computer/actions.rs"]
    );
}
