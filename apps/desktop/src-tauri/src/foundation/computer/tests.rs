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
use kotone_core::ocr::OcrCancel;
use kotone_core::tools::WindowIdentity;
use serde_json::{json, Map, Value};

use super::fakes::{
    self, check_snapshot_except, holder, session, FakeInject, FakeWindow, Log, ADDED,
};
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
        input: None,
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
    /// “再看一眼”每一次拿到的识别取消是不是已经取消了（第三批复审：做完以后看的那一眼不能一上来就是取消的）。
    looks: Mutex<Vec<bool>>,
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
    fn look_again(&self, cancel: &OcrCancel) -> Result<Value, String> {
        self.looks.lock().unwrap().push(cancel.is_cancelled());
        self.log
            .push(format!("look again [lock: {}]", self.lock_now()));
        Ok(json!({"observationId": "look-2"}))
    }
}

/// 一次 `act_on` 的设定。
#[derive(Default, Clone)]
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
    /// 谁调的（默认是她）。
    caller: Option<Caller>,
    /// 过这么久以后有人把整把锁收回（ADR 062 的“停下”会这么做）。
    revoke_after: Option<std::time::Duration>,
    /// 一个绑了窗口的自动化程序在跑（登记在锁上）。
    program_running: bool,
    /// 那个程序这一次执行正在等自己的 `tool("game.act")` 回来（借出登记）。
    program_waiting_in_tool: bool,
}

fn her() -> Caller {
    Caller::companion()
}

fn act_real(plan: Value, setup: Setup) -> Value {
    act_real_looking(plan, setup).0
}

/// [`act_real`]，另外交回“再看一眼”每一次拿到的识别取消是不是已经取消了。
fn act_real_looking(plan: Value, setup: Setup) -> (Value, Vec<bool>) {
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
        looks: Mutex::new(Vec::new()),
    };
    let _other = setup.lock_taken.then(|| {
        lock.acquire_for(InputHolder::new(
            Caller::automation("连发", Author::Player),
            InputUse::Keys,
        ))
        .unwrap()
    });
    // 在跑的那个程序是“连发”（和占着锁的那一下同一个）
    let _program = setup.program_running.then(|| {
        lock.start_program(Caller::automation("连发", Author::Player))
            .unwrap()
    });
    let _lent = _program
        .as_ref()
        .filter(|_| setup.program_waiting_in_tool)
        .map(|p| p.lend());
    let revoker = setup.revoke_after.map(|after| {
        let lock = lock.clone();
        let log = log.clone();
        std::thread::spawn(move || {
            std::thread::sleep(after);
            log.push(format!("revoke (had holder: {})", lock.revoke()));
        })
    });
    let flag_out = Mutex::new(None);
    let who = setup.caller.clone().unwrap_or_else(her);
    let result = act_on(&desk, who, "look-1", &plan, &flag_out);
    if let Some(revoker) = revoker {
        revoker.join().unwrap();
    }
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
    let looks = desk.looks.lock().unwrap().clone();
    (
        json!({
            "result": match result {
                Ok(out) => out,
                Err(e) => json!({"error": e}),
            },
            "events": log.take(),
        }),
        looks,
    )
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

/// ADR 060 第 2 期有意的变化（其余每一条一字不差）：
///
/// - `act_on.esc`：按 Esc 改成收回这一批（`InputGuard::revoke`）——按着的 w 当场松开（还是同一个位置、同一个事件），
///   锁当场让出来，所以之后“关上 Esc”时锁已经空了（以前要等这一批收尾、放锁以后才空）。回执、气泡、停她这一轮都不变。
const CHANGED_IN_060_2: &[fakes::Change] = &[("060-1 审查后追加 · act_on.esc", |was| {
    let mut now = was.clone();
    let events = now["events"].as_array_mut().unwrap();
    let at = events
        .iter()
        .position(|e| e == "esc disarmed [lock: GameAct]")
        .unwrap();
    events[at] = json!("esc disarmed [lock: free]");
    now
})];

/// ADR 069 第 4 期审查 4：`game.focus` 删了，“游戏一直不在前台”的提示改说先用游戏库的 `game-library.focus`（别的一字不差）。
const CHANGED_IN_069_4: &[fakes::Change] =
    &[("060-1 审查后追加 · act_on.not_foreground", |was| {
        let text = serde_json::to_string(was)
            .unwrap()
            .replace("先用 game.focus。", "先用 game-library.focus。");
        serde_json::from_str(&text).unwrap()
    })];

#[test]
fn game_act_sends_the_same_events_as_before() {
    let now = record();
    let changes: Vec<fakes::Change> = CHANGED_IN_060_2
        .iter()
        .chain(CHANGED_IN_069_4)
        .copied()
        .collect();
    check_snapshot_except(&now, &changes);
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
    // ADR 067 第 1 期审查：经外壳自动化这一块转出脚本 crate 的模块（automation 下转出的 script 模块）也算地基碰了它（收紧，不许绕）
    let script_reexport = format!("{}::script", "automation");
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
            // 插件的边界测试把这些名字当字符串列出来（禁止插件直接按键），不是调用
            if rel == "crates/kotone-plugin/tests/plugin_boundaries.rs" {
                continue;
            }
            files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            if sends.iter().any(|s| text.contains(s.as_str())) {
                send_sites.insert(rel.clone());
            }
            if rel.starts_with("apps/desktop/src-tauri/src/foundation/")
                && (text.contains(&script) || text.contains(&script_reexport))
            {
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

// ---------- ADR 060 第 2 期：收回、持有上限、Esc、互斥 ----------

fn events(run: &Value) -> Vec<String> {
    run["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap().to_string())
        .collect()
}

/// 验收：她或外部 Agent 的 `game.act` 执行中按 Esc（模拟的 Esc 事件，不发真实按键）——这一批停下（后面的不按），按着的键
/// 和鼠标键当场松开，锁让出来，停掉发起方这一轮，回执照旧是“玩家让你停下了”。
/// 做完以后“再看一眼”（第三批复审）：这一眼的识别一上来不能是已取消的——f25c1d36 把它接到了这一次操作的停止标记上，
/// 而那个标记在看之前已经由收尾（`ActGuard`）置位，结果每一次都是“识别已取消”、看到的字是空的。
#[test]
fn the_look_after_acting_is_not_cancelled_from_the_start() {
    for caller in [her(), Caller::external_agent("Claude")] {
        let (run, looks) = act_real_looking(
            json!([{"action": "key", "text": "e"}]),
            Setup {
                caller: Some(caller.clone()),
                ..Setup::default()
            },
        );
        assert_eq!(
            run["result"]["look"]["observationId"], "look-2",
            "{caller:?}: {run}"
        );
        assert_eq!(
            looks,
            [false],
            "{caller:?}：再看的那一眼的识别不能一上来就是取消的"
        );
    }
}

#[test]
fn esc_during_game_act_stops_the_batch_and_releases_what_is_held() {
    for caller in [her(), Caller::external_agent("Claude")] {
        let run = act_real(
            json!([
                {"action": "key_down", "text": "w"},
                {"action": "left_mouse_down"},
                {"action": "key", "text": "F9"},
                {"action": "key", "text": "e"},
                {"action": "left_mouse_up"}
            ]),
            Setup {
                esc_on: Some("F9"),
                caller: Some(caller.clone()),
                ..Setup::default()
            },
        );
        let events = events(&run);
        let at = events
            .iter()
            .position(|e| e == "key_press F9 [lock: GameAct]")
            .unwrap_or_else(|| panic!("{caller:?}: {events:?}"));
        assert_eq!(
            events[at + 1..at + 3],
            ["key_up w [lock: GameAct]", "button left up [lock: GameAct]"],
            "{caller:?}：Esc 那一刻统一松开"
        );
        assert_eq!(events[at + 3], "esc disarmed [lock: free]", "{caller:?}");
        assert!(
            !events.iter().any(|e| e.contains("key_press e")),
            "{caller:?}：后面的不按、事后也不补：{events:?}"
        );
        assert_eq!(
            events.iter().filter(|e| e.contains("key_up w")).count(),
            1,
            "{caller:?}：只松一次"
        );
        // ADR 060：“伙伴：停这一轮；外部 Agent：这次调用失败”——外部 Agent 的这一批停下，但不停她无关的那一轮
        // （审查后修正：以前两种都停她这一轮）
        let stopped_her_turn = events.contains(&"stop her turn [lock: free]".to_string());
        assert_eq!(
            stopped_her_turn,
            matches!(caller, Caller::Companion { .. }),
            "{caller:?}: {events:?}"
        );
        assert_eq!(run["result"]["stopReason"], "cancelled", "{caller:?}");
        assert_eq!(run["result"]["sent"], 3, "{caller:?}");
        assert_eq!(
            events.last().unwrap(),
            "after: lock free, stop flag Some(true)"
        );
    }
}

/// 验收：`game.act` 拿着锁时整把锁被收回（“停下”）——按着的当场全部松开，这一批停下，后面的、没送出去的按键事后不出现。
#[test]
fn revoking_the_lock_during_game_act_releases_and_drops_the_rest() {
    let run = act_real(
        json!([
            {"action": "key_down", "text": "w"},
            {"action": "hold_key", "text": "a", "duration": 1.0},
            {"action": "key", "text": "b"}
        ]),
        Setup {
            revoke_after: Some(std::time::Duration::from_millis(300)),
            ..Setup::default()
        },
    );
    let events = events(&run);
    let at = events
        .iter()
        .position(|e| e == "key_down a [lock: GameAct]")
        .unwrap();
    assert_eq!(
        events[at + 1..at + 3],
        ["key_up w [lock: GameAct]", "key_up a [lock: GameAct]"],
        "收回那一刻统一松开：{events:?}"
    );
    assert!(events.contains(&"revoke (had holder: true)".to_string()));
    assert!(
        !events.iter().any(|e| e.contains("key_press b")),
        "{events:?}"
    );
    assert_eq!(
        events.iter().filter(|e| e.starts_with("key_up")).count(),
        2,
        "收尾不重复松：{events:?}"
    );
    assert_eq!(run["result"]["stopReason"], "cancelled");
    assert!(run["result"].get("look").is_none(), "被停下了不再看一眼");
}

/// 验收：持有上限到时自动收回——`game.act` 这一批拿得比上限久（测试里给 150 毫秒），按着的松开、后面的不按，回执写
/// “超时被收回”（`timed_out`）。真的上限照动作数算（`InputUse::hold_limit`，二十个动作 145 秒），正常碰不到。
#[test]
fn a_game_act_holding_past_its_limit_is_revoked_with_a_timeout_receipt() {
    use kotone_core::input_lock::{InputUse, RevokeReason};
    let log = Arc::new(Log::default());
    let lock = InputLock::new();
    let input = lock
        .acquire_limited(
            InputHolder::new(her(), InputUse::GameAct { actions: 3 }),
            std::time::Instant::now() + std::time::Duration::from_secs(1),
            &|| false,
            std::time::Duration::from_millis(150),
        )
        .unwrap();
    let inject = Arc::new(FakeInject {
        log: log.clone(),
        strict: true,
        lock: Some(lock.clone()),
        ..FakeInject::default()
    });
    let esc = || false;
    let host = ActOnWindow {
        session: GameSession::with(fakes::target(), Arc::new(FakeWindow::new(i32::MAX)), inject),
        client: (800, 600),
        stop: Arc::new(AtomicBool::new(false)),
        esc: &esc,
        input: Some(&input),
    };
    let plan = actions::parse_plan(&json!([
        {"action": "key_down", "text": "w"},
        {"action": "wait", "duration": 1.0},
        {"action": "key", "text": "b"}
    ]))
    .unwrap();
    let report = host.session.with_lease(input.lease(), || {
        batch::execute(&plan, &observation(), &host, &|_, _: &Action| {})
    });
    host.session
        .with_lease(input.lease(), || host.session.release_all());
    assert_eq!(input.revoked(), Some(RevokeReason::TimedOut));
    let out = kotone_core::computer::report_json(&report);
    assert_eq!(out["stopReason"], "timed_out", "{out}");
    assert!(
        out["hint"].as_str().unwrap().contains("超时被收回"),
        "{out}"
    );
    assert_eq!(
        log.take(),
        ["key_down w [lock: GameAct]", "key_up w [lock: GameAct]"],
        "到时那一刻松开，后面的不按"
    );
}

/// 保守做法（待玩家定）：`game.act` 拿锁时有绑了窗口的自动化程序在跑，照旧马上失败、说法和以前一样（以前是拿到锁以后
/// `prepare` 里另查一遍；现在锁不让她排队）。
#[test]
fn game_act_still_fails_at_once_while_a_program_runs() {
    let started = std::time::Instant::now();
    let run = act_real(
        json!([{"action": "key", "text": "a"}]),
        Setup {
            program_running: true,
            ..Setup::default()
        },
    );
    assert_eq!(
        run["result"]["error"],
        "有自动化程序正在运行，不能同时操作：先等它结束或停止它"
    );
    // 报错先后和以前一样：动手前的检查先过一遍（不留“正在操作”），再说有程序在跑
    assert_eq!(
        events(&run),
        [
            "input_lock",
            "prepare look-1 [lock: free]",
            "finished (stop flag false) [lock: free]",
            "after: lock free, stop flag None"
        ]
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

/// 审查后补：有程序在跑时，动手前的检查（observationId 不是最新、窗口关了、权限不许）没过，照以前报那一项，不报“有程序
/// 在跑”（以前这几项在 prepare 里排在它前面）。
#[test]
fn with_a_program_running_the_earlier_checks_are_reported_first() {
    let run = act_real(
        json!([{"action": "key", "text": "a"}]),
        Setup {
            program_running: true,
            refuse: Some(
                "observationId look-1 不是最近一次 game.look（最近是 look-2）：先 game.look 再操作",
            ),
            ..Setup::default()
        },
    );
    assert_eq!(
        run["result"]["error"],
        "observationId look-1 不是最近一次 game.look（最近是 look-2）：先 game.look 再操作"
    );
    assert_eq!(
        events(&run),
        [
            "input_lock",
            "prepare look-1 [lock: free]",
            "after: lock free, stop flag None"
        ]
    );
}

/// 审查后补：锁正好在“查完要不要停”和真正发出之间被收回——发不出去的那一下照收回停（`cancelled` / `timed_out`），
/// 不写成 `action_failed`（那样还会再看一眼）。
#[test]
fn a_revoke_between_the_check_and_the_send_stops_rather_than_fails() {
    use kotone_core::computer::batch::StopReason;
    use kotone_core::computer::input::Input;
    use kotone_core::input_lock::RevokeReason;
    for (reason, expected) in [
        (RevokeReason::Revoked, StopReason::Cancelled),
        (RevokeReason::TimedOut, StopReason::TimedOut),
    ] {
        let log = Arc::new(Log::default());
        let lock = InputLock::new();
        let limit = match reason {
            RevokeReason::Revoked => std::time::Duration::from_secs(60),
            RevokeReason::TimedOut => std::time::Duration::from_millis(50),
        };
        let input = lock
            .acquire_limited(
                InputHolder::new(her(), InputUse::GameAct { actions: 2 }),
                std::time::Instant::now() + std::time::Duration::from_secs(1),
                &|| false,
                limit,
            )
            .unwrap();
        let inject = Arc::new(FakeInject {
            log: log.clone(),
            strict: true,
            lock: Some(lock.clone()),
            ..FakeInject::default()
        });
        let esc = || false;
        let host = ActOnWindow {
            session: GameSession::with(
                fakes::target(),
                Arc::new(FakeWindow::new(i32::MAX)),
                inject,
            ),
            client: (800, 600),
            stop: Arc::new(AtomicBool::new(false)),
            esc: &esc,
            input: Some(&input),
        };
        host.session.with_lease(input.lease(), || {
            host.key_down("w").unwrap();
            match reason {
                RevokeReason::Revoked => lock.revoke(),
                RevokeReason::TimedOut => {
                    while input.revoked().is_none() {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    true
                }
            };
            // 这几样发之前不再查要不要停（松开、直接发），收回以后发不出去
            assert_eq!(host.key_up("w"), Err(Halt::Stop(expected)), "{reason:?}");
            assert_eq!(
                host.button(Button::Left, false),
                Err(Halt::Stop(expected)),
                "{reason:?}"
            );
            assert_eq!(
                host.input(Input::KeyPress { keys: "q".into() }),
                Err(Halt::Stop(expected)),
                "{reason:?}"
            );
        });
        // 到时收回在看上限的线程里做：先记下“收回了”，再松开、再让出锁——等到锁空出来（松开已经记下）再看
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while lock.holder().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "{reason:?}：收回以后锁一直没空出来"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            log.take(),
            ["key_down w [lock: GameAct]", "key_up w [lock: GameAct]"],
            "{reason:?}：只有收回时的统一松开"
        );
    }
}

/// ADR 060 第 3 期：程序自己 `tool("game.act")`——它在锁上登记着“在跑”，但不挡它自己（照常做完这一批）；别的程序在跑时，
/// 她、外部 Agent、别的程序的 `game.act` 照旧马上失败（`game_act_still_fails_at_once_while_a_program_runs`）。
#[test]
fn a_program_s_own_game_act_runs_while_it_is_running() {
    let own = Caller::automation("连发", Author::Player);
    // 这一次执行没在等 tool()（审查后：按这一次执行认，不按调用方认）：挡
    let run = act_real(
        json!([{"action": "key", "text": "a"}]),
        Setup {
            program_running: true,
            caller: Some(own.clone()),
            ..Setup::default()
        },
    );
    assert_eq!(
        run["result"]["error"],
        "有自动化程序正在运行，不能同时操作：先等它结束或停止它"
    );
    let run = act_real(
        json!([{"action": "key", "text": "a"}]),
        Setup {
            program_running: true,
            program_waiting_in_tool: true,
            caller: Some(own),
            ..Setup::default()
        },
    );
    assert_eq!(run["result"]["sent"], 1, "{run}");
    assert!(events(&run).contains(&"key_press a [lock: GameAct]".to_string()));
    for other in [
        her(),
        Caller::external_agent("Claude"),
        Caller::automation("连招", Author::Player),
    ] {
        let run = act_real(
            json!([{"action": "key", "text": "a"}]),
            Setup {
                program_running: true,
                // 程序在等它自己的 tool("game.act")：别人的照样挡
                program_waiting_in_tool: true,
                caller: Some(other.clone()),
                ..Setup::default()
            },
        );
        assert_eq!(
            run["result"]["error"], "有自动化程序正在运行，不能同时操作：先等它结束或停止它",
            "{other:?}"
        );
    }
}

/// ADR 074 第 2 期审查：屏幕标注的 `space = game` 和 `game.look` 同一个判断、同一块取景区域——前台是游戏窗口时是它的客户区和
/// 所在显示器的交集；前台是 Kotone 自己、没有前台窗口时不画，说原因。
#[test]
fn the_game_space_is_the_same_view_game_look_uses() {
    use kotone_core::tools::{ViewCapture, WindowInfo, WindowToolError};
    let window: Arc<dyn super::session::WindowPort> = Arc::new(FakeWindow::new(i32::MAX));
    // 游戏在前台：客户区（100, 50, 800 × 600）整个在显示器里
    assert_eq!(
        super::game_view(window.clone(), std::process::id()).unwrap(),
        fakes::CLIENT
    );
    // 前台是 Kotone 自己（假窗口的进程号当成自己）
    let own = window.foreground_window().unwrap().unwrap().identity.pid;
    let err = super::game_view(window, own).unwrap_err();
    assert!(err.contains("Kotone 自己"), "{err}");
    // 没有前台窗口
    struct Nobody;
    impl super::session::WindowPort for Nobody {
        fn foreground_window(&self) -> Result<Option<WindowInfo>, WindowToolError> {
            Ok(None)
        }
        fn inspect(&self, _: &WindowIdentity) -> Result<WindowInfo, WindowToolError> {
            Err(WindowToolError::Gone)
        }
        fn capture_view(&self, _: &WindowIdentity) -> Result<ViewCapture, String> {
            Err("没有".into())
        }
        fn process_at(&self, _: i32, _: i32) -> Option<u32> {
            None
        }
    }
    let err = super::game_view(Arc::new(Nobody), std::process::id()).unwrap_err();
    assert!(err.contains("没有前台窗口"), "{err}");
}

// ---------- 游戏库关着时按游戏的“不许”（ADR 069 第 2 期下半审查） ----------

/// 游戏库关着、崩了（状态表里没有它写的认得的游戏）时，认游戏退回游戏库关着时的数据退路（待玩家定），读游戏库的数据：权限表里这个游戏“不许”，真按之前
/// 照样拒（不会因为认不出游戏就整段跳过、放行）。游戏 id、进程名从游戏库的数据取，这里不写游戏。
#[test]
fn a_game_s_deny_holds_while_the_game_library_is_off() {
    use kotone_core::known_games::{games_or_library_in, library_running_in};
    use kotone_core::permissions::{Rule, Table};
    let dir = tempfile::tempdir().unwrap();
    let port = crate::plugins::game_library::library::DataFallback(
        kotone_plugin_game_library::library::Library::open(dir.path()),
    );
    let store = kotone_core::state::StateStore::new();
    let namespaces = vec![kotone_plugin_game_library::ID.to_string()];
    assert!(!library_running_in(&store, &namespaces), "游戏库没在跑");
    let games = games_or_library_in(&store, &namespaces, Some(&port));
    let game = games
        .iter()
        .find(|g| !g.process_names.is_empty())
        .expect("游戏库的数据里有认得出进程的游戏");
    let process = game.process_names[0].clone();
    let mut table = Table::default();
    table.set_game(&game.id, &game.name, true, Rule::Deny);
    let table = table.with_games(&[]);
    let decide = |request: &kotone_core::permissions::Request,
                  scope: &kotone_core::permissions::Scope| {
        table.decide(&Caller::companion(), request, Some(scope))
    };
    let refused = super::game_rule_refusal(&games, &process, decide);
    assert!(refused.is_some_and(|r| r.starts_with("没有操作")));
    // 对照：以前（只读状态表）游戏库关着时认不出，整段跳过
    assert!(super::game_rule_refusal(&[], &process, decide).is_none());
    // 认不出的进程没有范围
    assert!(super::game_rule_refusal(&games, "notepad.exe", decide).is_none());
}
