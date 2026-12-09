use std::collections::BTreeMap;

use kotone_core::input_lock::InputLock;
use kotone_core::settings::Settings;
use kotone_core::tools::WindowInfo;
use kotone_script::library::{self, Automation, AutomationDraft, AutomationLibrary, CreatedBy};
use kotone_script::runs::{Run, RunTarget};
use serde_json::{json, Value};

use super::dispatch::{mode_applies, needs_countdown, window_target};
use super::saved::{describe, preview};
use super::tool_rules::Confirmed;
use super::*;

/// 照一个样子（`kotone-script/templates/*.luau` 和代码里的几个）存下来的自动化。以前本体装进玩家库里的提醒、按键连点类
/// （ADR 067 第 5 期起是样子）就是这样。
fn from_template(id: &str) -> Automation {
    let t = library::templates()
        .into_iter()
        .find(|t| t.id == id)
        .unwrap_or_else(|| panic!("没有样子 {id}"));
    serde_json::from_value(json!({
        "id": format!("auto-{id}"), "name": t.name, "description": t.description, "params": t.params,
        "action": {"kind": "program", "source": t.source},
        "createdBy": "user", "createdAtMs": 0, "updatedAtMs": 0,
    }))
    .unwrap()
}

/// 按键连点类的七个样子（以前本体装的那七条按键程序）。
const KEY_TEMPLATES: &[&str] = &[
    "key-repeat",
    "auto-click",
    "hold-key",
    "key-sequence",
    "chat-repeat",
    "text-then-key",
    "color-then-key",
];

/// 执行记录对外只露触发事件的 `type` 和 `game`（ADR 045 D8）：事件里别人起的名字只在 `ask()` 交给她时附上；
/// 不绑窗口的 `target` 是 null。
#[test]
fn run_json_shows_only_the_type_and_game_of_the_event() {
    let run: Run = serde_json::from_value(json!({
        "id": "run-7", "sessionId": "event", "createdAtMs": 1, "dueAtMs": 1, "status": "running",
        "action": {
            "kind": "program", "name": "拿龙", "source": "say(\"拿龙了\")",
            "automationId": "a-1", "args": {"killer": "某人"},
            "event": {"id": "e-1", "type": "lol.dragon", "game": "lol", "match": "m-1", "time": 5,
                      "source": "lol/live-client", "data": {"killer": "某人"}},
        },
    }))
    .unwrap();
    let value = run_json(&run, false);
    let action = &value["action"];
    assert_eq!(
        action["event"],
        json!({"type": "lol.dragon", "game": "lol"})
    );
    assert!(action.get("source").is_none());
    assert_eq!(action["target"], Value::Null);
    assert_eq!(action["automationId"], "a-1");
    assert!(run_json(&run, true)["action"]["source"].is_string());
    // 没有事件的（手动、热键、定时、提醒）不多出一项
    let mut manual = run.clone();
    let kotone_script::runs::RunAction::Program(program) = &mut manual.action;
    program.event = None;
    assert!(run_json(&manual, true)["action"].get("event").is_none());
    assert!(run_json(&manual, true)["action"].get("when").is_none());
}

/// ADR 075 第 3 期：状态条件触发的执行记录里看得出是哪个条件触发的（`when {state, when, forSecs}`，存盘读回一样）。
#[test]
fn run_json_shows_which_state_condition_triggered_it() {
    let run: Run = serde_json::from_value(json!({
        "id": "run-9", "sessionId": "when", "createdAtMs": 1, "dueAtMs": 1, "status": "running",
        "action": {
            "kind": "program", "name": "钱够了", "source": "say(\"钱够了\")", "automationId": "a-2",
            "when": {"state": "farm", "when": "me.gold >= 3000", "forSecs": 3},
        },
    }))
    .unwrap();
    let kotone_script::runs::RunAction::Program(program) = &run.action;
    assert_eq!(
        program.when,
        Some(kotone_script::triggers::WhenCause {
            state: "farm".into(),
            when: "me.gold >= 3000".into(),
            for_secs: 3
        })
    );
    assert_eq!(
        run_json(&run, false)["action"]["when"],
        json!({"state": "farm", "when": "me.gold >= 3000", "forSecs": 3})
    );
    assert!(run_json(&run, false)["action"].get("event").is_none());
    let back: Run = serde_json::from_value(serde_json::to_value(&run).unwrap()).unwrap();
    assert_eq!(back, run);
}

/// ADR 057：跑完时发的 `automation.finished` 就是这条记录（`run_json`，省略源码），每个字段都在事件目录里登记了
/// （开发模式下总线照目录查）：她发起的带 `conversation`，事件触发的带 `event`，有摘要的带 `report`。
#[test]
fn a_finished_run_fits_the_automation_finished_schema() {
    let run: Run = serde_json::from_value(json!({
        "id": "run-8", "caller": {"kind": "companion", "background": false},
        "conversation": "agent:c-1", "createdAtMs": 1, "dueAtMs": 1, "status": "finished",
        "message": "好了", "startedAtMs": 1, "finishedAtMs": 2,
        "report": {"outcome": "finished", "keys": 0, "durationMs": 1, "log": []},
        "action": {
            "kind": "program", "name": "拿龙", "source": "say(\"拿龙了\")",
            "automationId": "a-1", "args": {},
            "event": {"type": "game.started", "source": {"kind": "plugin", "id": "game-library"},
                      "timeMs": 5, "game": "lol"},
        },
    }))
    .unwrap();
    assert_eq!(run.conversation.as_deref(), Some("agent:c-1"));
    let data = run_json(&run, false);
    assert!(data.get("conversation").is_some());
    let info = kotone_core::catalog::EventCatalog::generic()
        .info("automation.finished")
        .unwrap();
    info.check_data("automation.finished", &data).unwrap();
    let bus = kotone_core::bus::Bus::default().checking_schema(true);
    let event = kotone_core::bus::Event::new("automation.finished", Caller::Kotone);
    assert!(bus
        .publish(kotone_core::bus::Event { data, ..event })
        .is_ok());
}

/// 界面要的 `usesWindow` / `asks` 由后端按源码算好（ADR 045 D9）；模板（样子）界面按 id 取文案。以前用本体装的提醒、突破口、
/// 连发看，ADR 067 第 5 期起用同样程序的样子（突破口和“让她做”一样是一句 `ask(…)`）。
#[test]
fn automations_say_whether_they_use_the_game_window_and_ask_her() {
    let remind = automation_json(&from_template("remind-later"), false);
    assert_eq!(
        (remind["usesWindow"].clone(), remind["asks"].clone()),
        (json!(false), json!(false))
    );
    assert!(remind["action"].get("source").is_none(), "列表不带源码");
    let scout = automation_json(&from_template("ask"), true);
    assert_eq!(
        (scout["usesWindow"].clone(), scout["asks"].clone()),
        (json!(false), json!(true))
    );
    assert!(scout["action"]["source"]
        .as_str()
        .unwrap()
        .starts_with("ask("));
    let keys = automation_json(&from_template("key-repeat"), false);
    assert_eq!(
        (keys["usesWindow"].clone(), keys["asks"].clone()),
        (json!(true), json!(false))
    );

    let templates = json!(library::templates());
    let ids: Vec<&str> = templates
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "say",
            "push",
            "ask",
            "blank",
            "remind-later",
            "key-repeat",
            "auto-click",
            "hold-key",
            "key-sequence",
            "chat-repeat",
            "text-then-key",
            "color-then-key",
            "onedragon-push"
        ]
    );
    for t in templates.as_array().unwrap() {
        for key in ["name", "description", "params", "source"] {
            assert!(t.get(key).is_some(), "{key}");
        }
    }
}

/// ADR 067 第 5 期升级：有热键指向以前内置的那一条，就算玩家在用（留下来变成玩家的）。
#[test]
fn an_automation_on_a_hotkey_counts_as_in_use() {
    let mut settings = Settings::default();
    assert!(!bound_to_a_hotkey(&settings, "builtin-key-repeat"));
    settings
        .hotkeys
        .bindings
        .push(kotone_core::hotkey_bindings::Binding(json!({
            "key": "F8",
            (kotone_core::hotkey_custom::AUTOMATION_FIELD): "builtin-key-repeat"
        })));
    assert!(bound_to_a_hotkey(&settings, "builtin-key-repeat"));
    assert!(!bound_to_a_hotkey(&settings, "builtin-auto-click"));
    // 以前调工具的两种写法（自定义热键的表单认不出来、原样留着的）也算
    settings
        .hotkeys
        .bindings
        .push(kotone_core::hotkey_bindings::Binding(
            json!({"key": "F9", "tool": "saved.builtin-auto-click"}),
        ));
    assert!(bound_to_a_hotkey(&settings, "builtin-auto-click"));
    settings
        .hotkeys
        .bindings
        .push(kotone_core::hotkey_bindings::Binding(json!({
            "key": "F10", "tool": "automation.run", "args": {"id": "builtin-lol-scout-on-loading"}
        })));
    assert!(bound_to_a_hotkey(&settings, "builtin-lol-scout-on-loading"));
    // 调别的工具、args.id 不是它的不算
    settings
        .hotkeys
        .bindings
        .push(kotone_core::hotkey_bindings::Binding(json!({
            "key": "F11", "tool": "automation.run", "args": {"id": "auto-7"}
        })));
    settings
        .hotkeys
        .bindings
        .push(kotone_core::hotkey_bindings::Binding(
            json!({"key": "F12", "tool": "lol.scout", "args": {"id": "builtin-hold-key"}}),
        ));
    assert!(!bound_to_a_hotkey(&settings, "builtin-hold-key"));
    assert!(!bound_to_a_hotkey(&settings, "auto"));
}

/// 测试清单 22、23：▶ 只对用到游戏窗口的先倒数；游戏事件触发的 `mode` 只管用到游戏窗口的，不用窗口的
/// （提醒、只说话的、叫她的）每次触发都跑。
#[test]
fn only_programs_that_use_the_game_window_count_down_and_follow_the_mode() {
    for id in KEY_TEMPLATES {
        let a = from_template(id);
        assert!(needs_countdown(&a) && mode_applies(&a), "{id}");
    }
    for id in ["remind-later", "ask"] {
        let a = from_template(id);
        assert!(!needs_countdown(&a) && !mode_applies(&a), "{id}");
    }
}

/// 测试清单 17：正在跑的提醒、在等 `ask` 的程序不挡她操作游戏（`game.act`）；绑了窗口的才挡。ADR 060 第 2 期起由输入锁
/// 保证（[`occupy`]）：不绑窗口的不在锁上登记，绑了的登记着时她拿锁马上失败，程序结束（登记放掉）后照常。
#[test]
fn only_programs_bound_to_the_game_window_block_her_from_acting() {
    use kotone_core::input_lock::{InputHolder, InputUse, LockError};
    let lock = InputLock::new();
    let her = || InputHolder::new(Caller::companion(), InputUse::GameAct { actions: 1 });
    let owner = || Caller::automation("连发", kotone_core::catalog::Author::Player);
    let reminder = occupy(&lock, false, owner()).unwrap();
    let asking = occupy(&lock, false, owner()).unwrap();
    assert!(
        reminder.is_none() && asking.is_none(),
        "提醒、在等 ask 的不挡"
    );
    assert!(lock.acquire_for(her()).is_ok());
    let bound = occupy(&lock, true, owner()).unwrap();
    assert!(bound.is_some());
    assert_eq!(
        lock.acquire_for(her()).unwrap_err(),
        LockError::ProgramRunning
    );
    drop(bound);
    let acting = lock.acquire_for(her()).unwrap();
    let other = lock.clone();
    let refused = std::thread::spawn(move || occupy(&other, true, owner()).err())
        .join()
        .unwrap();
    assert_eq!(
        refused.as_deref(),
        Some("正在替你操作游戏，自动化没有启动（不能同时按键）")
    );
    drop(acting);
}

/// ADR 060 第 3 期审查后：只用 `tool("game.act")` 的程序安排时也绑前台窗口——前台要是允许自动化输入的游戏（不允许就不安排，
/// 原因照实交回）；只调别的工具的不看前台。
#[test]
fn a_program_that_only_calls_game_act_needs_an_allowed_game_in_front() {
    let source = "tool('game.act', { observationId = 'look-1', actions = {} })";
    let target = || RunTarget {
        handle: 42,
        pid: 7,
        process_started_at: None,
        label: "英雄联盟 (League of Legends.exe)".into(),
    };
    let window = || WindowInfo {
        identity: WindowIdentity {
            handle: 42,
            pid: 7,
            process_started_at: None,
        },
        title: "League of Legends".into(),
        class_name: String::new(),
        process_name: Some("League of Legends.exe".into()),
        visible: true,
        minimized: false,
        cloaked: false,
        foreground: true,
        client_rect: None,
        monitor_rect: None,
        dpi: None,
    };
    let asked = std::cell::RefCell::new(Vec::new());
    let bound = window_target(
        source,
        || Ok((target(), window())),
        |process| {
            asked.borrow_mut().push(process.map(str::to_string));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(bound, Some(target()));
    assert_eq!(
        *asked.borrow(),
        [Some("League of Legends.exe".to_string())],
        "查了这个游戏允不允许自动化输入"
    );
    let refused = window_target(
        source,
        || Ok((target(), window())),
        |_| {
            Err(
                "「英雄联盟」设置为不允许自动化输入，自动化没有启动（去「设置 → 权限」里改）"
                    .into(),
            )
        },
    )
    .unwrap_err();
    assert!(refused.contains("不允许自动化输入"), "{refused}");
    let no_game = window_target(
        source,
        || Err("前台是 Kotone 自己的窗口：请先切到游戏再启动自动化".into()),
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(no_game.contains("先切到游戏"), "{no_game}");
    // ADR 061 第 4 期审查后：只读游戏聊天的程序一样绑前台的游戏窗口、前台不是游戏就不安排
    let read = "local r = tool('game_chat.read') if r:has('gg') then log('有人说 gg') end";
    assert_eq!(
        window_target(read, || Ok((target(), window())), |_| Ok(())).unwrap(),
        Some(target())
    );
    assert!(window_target(
        read,
        || Err("前台是 Kotone 自己的窗口：请先切到游戏再启动自动化".into()),
        |_| Ok(()),
    )
    .unwrap_err()
    .contains("先切到游戏"));
    // 只调别的工具：不看前台
    assert_eq!(
        window_target(
            "tool('game.state')",
            || panic!("不该看前台"),
            |_| panic!("不该查")
        )
        .unwrap(),
        None
    );
}

// ---------- ADR 046：程序里调工具 ----------

/// 存进一个临时的库（事件目录照默认设置合并）。本体的代码里不写插件登记的事件名（kotone-core 的
/// tests/event_boundaries.rs），要事件触发的测试用假想的 demo 游戏：目录里多登记一种 `demo.death`。
pub(super) fn saved(draft: Value) -> (tempfile::TempDir, AutomationLibrary, Automation) {
    let dir = tempfile::tempdir().unwrap();
    let library = AutomationLibrary::open(dir.path().join("automations.json")).unwrap();
    let mut events = crate::foundation::bus::event_catalog(&Settings::default());
    events
        .add(kotone_core::catalog::CatalogEntry {
            spec: kotone_core::catalog::EventSpec {
                kind: "demo.death".into(),
                label: "有英雄阵亡".into(),
                data: BTreeMap::new(),
                needs: Vec::new(),
                untrusted: false,
                external: true,
                starts_match: false,
            },
            adapter: "demo".into(),
            plugin: Some(("demo".into(), "示例".into())),
            games: vec!["demo".into()],
            off: None,
            version: kotone_core::catalog::FIRST_VERSION,
            external: true,
            triggers: true,
        })
        .unwrap();
    let draft: AutomationDraft = serde_json::from_value(draft).unwrap();
    let automation = library.save(draft, CreatedBy::Companion, &events).unwrap();
    (dir, library, automation)
}

fn program(source: &str) -> Value {
    json!({"name": "调工具", "action": {"kind": "program", "source": source}})
}

fn states(rules: &ToolRules, automation: &Automation) -> Vec<(String, &'static str)> {
    rules
        .lines(automation)
        .into_iter()
        .map(|l| (l.name, l.state.word()))
        .collect()
}

/// 测试清单 10、13、D9：界面上“会调用：…”每个工具现在怎么样——放歌默认能调；改设置要确认（`needsConfirm`）；
/// 结果不可信又只读的、往游戏里打字的、找不到的调不了（读游戏聊天例外，ADR 061 第 4 期）。对外的形状不带确认的原文。
#[test]
fn each_tool_a_program_calls_shows_whether_it_is_ready() {
    let (_dir, library, automation) = saved(program(
        "tool('music.player', { action = 'play' }) tool('settings.update', { patch = {} })\n\
         tool('lol.scout') tool('game_chat.send', { text = 'gg' }) tool('nobody.thing')\n\
         tool('ocr.recognize') tool('game_chat.read')",
    ));
    let mut settings = Settings::default();
    for id in ["music", "lol"] {
        settings.plugins.entry(id.into()).or_default().enabled = Some(true);
    }
    let rules = ToolRules::of(settings);
    assert_eq!(
        states(&rules, &automation),
        [
            ("music.player".to_string(), "ready"),
            ("settings.update".to_string(), "confirm"),
            ("lol.scout".to_string(), "blocked"),
            ("game_chat.send".to_string(), "blocked"),
            ("nobody.thing".to_string(), "blocked"),
            ("ocr.recognize".to_string(), "blocked"),
            // ADR 061 第 4 期：读游戏聊天程序里能调（影响只读，拿到的是不透明的句柄）
            ("game_chat.read".to_string(), "ready"),
        ]
    );
    let value = describe(&automation, true, &rules);
    assert_eq!(value["needsConfirm"], true);
    let tools = value["tools"].as_array().unwrap();
    assert!(tools[0]["title"].as_str().unwrap().starts_with("放歌"));
    assert_eq!(tools[0]["reason"], "");
    assert_eq!(tools[1]["reason"], "会修改设置");
    assert!(tools[2]["reason"].as_str().unwrap().contains("别人写的字"));
    assert!(tools[3]["reason"].as_str().unwrap().contains("chat()"));
    assert!(tools[4]["reason"].as_str().unwrap().contains("找不到"));
    assert_eq!(tools[4]["title"], "nobody.thing", "没有显示名就用名字");
    for key in ["name", "title", "state", "reason"] {
        assert!(tools[0].get(key).is_some(), "{key}");
    }

    // 玩家点“允许”：只记要确认的那个，记的是它这时的副作用；之后就能调了，对外也看不到 confirmed
    let map = rules.to_confirm(automation.action.source());
    assert_eq!(
        map.keys().collect::<Vec<_>>(),
        ["settings.update"],
        "不用确认的、调不了的不记"
    );
    let confirmed = library
        .confirm(&automation.id, automation.action.source(), map)
        .unwrap();
    assert_eq!(states(&rules, &confirmed)[1].1, "ready");
    let value = describe(&confirmed, false, &rules);
    assert_eq!(value["needsConfirm"], false);
    assert!(value.get("confirmed").is_none(), "确认的原文不往外给");
    assert!(value["action"].get("source").is_none());
    assert!(automation_json(&confirmed, true).get("confirmed").is_none());
}

/// D3：插件关着、数据开关关着是 `off`（说要打开哪个）；只读模式、权限里禁止是 `blocked`（说去「权限」里改）。
#[test]
fn switched_off_plugins_and_permissions_say_what_to_change() {
    let (_dir, _library, automation) = saved(program(
        "tool('lol.match') tool('music.player', { action = 'play' })",
    ));
    let line = |settings: Settings, index: usize| {
        ToolRules::of(settings).lines(&automation)[index].clone()
    };
    let mut settings = Settings::default();
    settings.plugins.entry("lol".into()).or_default().enabled = Some(true);
    assert_eq!(
        line(settings.clone(), 0).state,
        ToolState::Ready,
        "这一局的数据是可信的"
    );
    settings
        .plugins
        .entry("lol".into())
        .or_default()
        .sources
        .insert("client".into(), false);
    assert!(matches!(
        line(settings.clone(), 0).state,
        ToolState::Off(r) if r.contains("“读客户端数据”")
    ));
    settings.plugins.get_mut("lol").unwrap().enabled = Some(false);
    let off = line(settings.clone(), 0);
    assert!(matches!(&off.state, ToolState::Off(r) if r.contains("插件关着")));
    assert_eq!(off.state.word(), "off");
    assert_ne!(off.title, "lol.match", "插件关着也有显示名");

    let mut settings = Settings::default();
    settings.plugins.entry("music".into()).or_default().enabled = Some(true);
    settings.agent.permissions.mode = kotone_core::agent::Mode::ReadOnly;
    assert!(matches!(
        line(settings.clone(), 1).state,
        ToolState::Blocked(r) if r.contains("只读模式") && r.contains("「设置 → 权限」")
    ));
    let mut settings = Settings::default();
    settings.plugins.entry("music".into()).or_default().enabled = Some(true);
    settings
        .agent
        .permissions
        .rules
        .insert("music.player".into(), kotone_core::agent::Rule::Deny);
    assert!(matches!(
        line(settings, 1).state,
        ToolState::Blocked(r) if r.contains("禁止")
    ));
}

/// 测试清单 11、13：安排之前查一遍——等你确认的不运行（说去「自动化」页点允许）；临时程序只能调允许的；工具名
/// 不是直接写的、调不了的不运行，原因里带着是哪个工具。
#[test]
fn nothing_runs_while_a_tool_waits_for_confirmation_or_cannot_be_called() {
    let mut settings = Settings::default();
    settings.plugins.entry("music".into()).or_default().enabled = Some(true);
    let rules = ToolRules::of(settings);
    let none = Confirmed::new();
    let asks = "tool('settings.update', { patch = {} })";
    let error = rules.check(asks, Some(&none)).unwrap_err();
    assert!(
        error.contains("「自动化」页") && error.contains("settings.update"),
        "{error}"
    );
    let confirmed: Confirmed = rules.to_confirm(asks);
    assert!(rules.check(asks, Some(&confirmed)).is_ok());
    // 临时程序（她和外部 Agent 的 automation.run {source}）：要确认的就是不能调，确认了也不算
    let temp = rules.check(asks, None).unwrap_err();
    assert!(temp.contains("临时程序"), "{temp}");
    assert!(rules
        .check("tool('music.player', { action = 'play' })", None)
        .is_ok());
    assert!(rules
        .check("tool(args.name)", None)
        .unwrap_err()
        .contains("直接写工具名"));
    assert!(rules
        .check(
            "say('好') tool('game_chat.send', { text = 'gg' })",
            Some(&none)
        )
        .unwrap_err()
        .contains("game_chat.send"));
    // 工具后来多了副作用：要重新确认
    let mut stale = confirmed.clone();
    stale.insert("settings.update".into(), Vec::new());
    assert!(rules.check(asks, Some(&stale)).is_err());
    assert!(rules.check("say('只说一句')", None).is_ok());
}

/// D3、D9：编辑器照还没存的程序算“会调用：…”——程序没改，存着的确认算数（直接“保存”）；改了程序，要再点一次
/// “允许并保存”；新建的、工具名不是直接写的说清楚。只给插件页面用的工具调不了。
#[test]
fn the_editor_previews_the_program_being_written() {
    let source = "tool('settings.update', { patch = {} })";
    let (_dir, library, automation) = saved(program(source));
    let rules = ToolRules::of(Settings::default());
    let confirmed = library
        .confirm(&automation.id, source, rules.to_confirm(source))
        .unwrap();
    let same = preview(&format!("{source}\n"), Some(&confirmed), &rules);
    assert_eq!(
        (same["needsConfirm"].clone(), same["error"].clone()),
        (json!(false), Value::Null)
    );
    assert_eq!(same["tools"][0]["state"], "ready");
    let edited = preview(&format!("{source}\nsay('好')"), Some(&confirmed), &rules);
    assert_eq!(edited["needsConfirm"], true, "改了程序要重新允许");
    assert_eq!(preview(source, None, &rules)["needsConfirm"], true);
    let bad = preview("tool(args.name)", None, &rules);
    assert!(bad["error"].as_str().unwrap().contains("直接写工具名"));
    assert_eq!(bad["tools"], json!([]));
    let page = preview("tool('music.state')", None, &rules);
    assert_eq!(page["tools"][0]["state"], "blocked");
    assert!(page["tools"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("页面"));
}
