//! ADR 067 第 3 期的验收（Rust 这一半）：`hello` 作为第三方插件——没在弹窗里点“好”它带的自动化不跑；点了以后自动化里
//! `chat("…")` 没打开第二档时被拒（`PERMISSION_DENIED`）、打开以后能发（假的发聊天，不往游戏发键）；`ask()` 第 21 次返回
//! `LIMIT_REACHED`；弹窗和「设置 → 权限」那一行是同一份数据；卡片带插件页面进聊天（端到端：真的 hello 的自动化文件、真的
//! 脚本引擎、真的卡片样子和对话存储）。第三方的 elicitation 走“问玩家”在 `kotone-plugin` 的 `tests/bridge.rs`。
//!
//! 权限表用**给定的表**判（`gate` / `ask_gate` / `bundles_with` / `ToolRules::for_plugin`），不写测试进程共用的
//! `permissions.json`：别的测试同时在看“第三方 hello 没点过好”。

use std::sync::{Arc, Mutex};

use kotone_core::catalog::{output, Author, Caller};
use kotone_core::permissions::{PluginAutomations, Table, LIMIT_REACHED, PERMISSION_DENIED};
use kotone_core::settings::Settings;
use kotone_script::daily_asks::DailyAsks;
use kotone_script::library::AutomationLibrary;
use kotone_script::{Asked, Cancel, Card, KeyAction, Limits, MouseAction, Outcome, ScriptHost};
use kotone_script::{Pixels, Region, Say, TextLine};
use serde_json::{json, Map, Value};

use super::{apply, ask_gate, gate, page_run_target, view, GrantChange, Package, PAGE_RUN};
use crate::automation::bundled::tests::{events, hello_dir, host_with_hello};

const TODAY: &str = "2026-12-02";

fn hello_program(automation: &str) -> Caller {
    Caller::automation(
        format!("hello.{automation}"),
        Author::Plugin { id: "hello".into() },
    )
}

/// hello 是第三方插件（独立进程装的那一行），`accepted`：玩家点没点过“好”；`opened`：打开了第二档的哪几样。
fn third_party(accepted: bool, opened: &[&str]) -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        "hello".into(),
        PluginAutomations {
            name: "你好".into(),
            builtin: false,
            accepted,
            outputs: opened.iter().map(|o| (o.to_string(), true)).collect(),
            ..PluginAutomations::default()
        },
    );
    table
}

/// hello 包里那条自带自动化的程序（说明后面那段，和实例运行时一样）。
fn hello_body(automation: &str) -> String {
    let text = std::fs::read_to_string(hello_dir().join(format!("automations/{automation}.luau")))
        .unwrap();
    kotone_script::bundled::parse("hello", automation, &text, false)
        .unwrap()
        .body
}

/// 假宿主：说话、卡片、发聊天、叫她和真宿主（`program::DesktopHost`）一样先过同一道检查（[`gate`] / [`ask_gate`]，真宿主照
/// 这一刻存着的表，这里照给的表），过了才记下来；发聊天是假的（只记下要发的话），卡片照真的那条路记进对话存储。
struct GateHost {
    caller: Caller,
    table: Table,
    asks: Arc<DailyAsks>,
    chatted: Mutex<Vec<String>>,
    asked: Mutex<Vec<Asked>>,
    store: Option<kotone_ai::agent::store::ConversationStore>,
    posted: Mutex<Vec<String>>,
}

impl GateHost {
    fn new(automation: &str, table: Table, asks: Arc<DailyAsks>) -> Self {
        Self {
            caller: hello_program(automation),
            table,
            asks,
            chatted: Mutex::default(),
            asked: Mutex::default(),
            store: None,
            posted: Mutex::default(),
        }
    }
}

impl ScriptHost for GateHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _: u64, cancel: &Cancel) -> bool {
        !cancel.is_cancelled()
    }
    fn game_focused(&self) -> bool {
        true
    }
    fn key(&self, _: KeyAction, _: &str) -> Result<(), String> {
        Err("测试不按键".into())
    }
    fn type_text(&self, _: &str) -> Result<(), String> {
        Err("测试不打字".into())
    }
    fn chat(&self, text: &str, _: Option<&str>) -> Result<(), String> {
        gate(&self.table, &self.caller, output::GAME_CHAT)?;
        self.chatted.lock().unwrap().push(text.to_string());
        Ok(())
    }
    fn brightness(&self, _: Region) -> Result<f64, String> {
        Err("没有屏幕".into())
    }
    fn color_at(&self, _: f64, _: f64) -> Result<[u8; 3], String> {
        Err("没有屏幕".into())
    }
    fn pixels(&self, _: Region) -> Result<Pixels, String> {
        Err("没有屏幕".into())
    }
    fn ocr(&self, _: Region) -> Result<Vec<TextLine>, String> {
        Err("没有屏幕".into())
    }
    fn image(&self, _: &str) -> Result<Pixels, String> {
        Err("没有图片".into())
    }
    fn mouse(&self, _: MouseAction) -> Result<(), String> {
        Err("测试不点鼠标".into())
    }
    fn say(&self, _: &Say, _: bool) -> Result<(), String> {
        gate(&self.table, &self.caller, output::SAY)
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        gate(&self.table, &self.caller, output::DANMAKU)
    }
    fn card(&self, card: &Card) -> Result<(), String> {
        gate(&self.table, &self.caller, output::CARD)?;
        let from = crate::automation::program::card_from(
            &self.caller,
            Some("hello.greet-card".into()),
            "打完招呼放一张卡片",
            "run-1",
            1,
            card,
        )?;
        let store = self.store.as_ref().expect("这个测试不放卡片");
        let conversation = crate::companion::agent::post_card_in(store, &from, card)?;
        self.posted.lock().unwrap().push(conversation);
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        unreachable!("程序里的 ask() 走 ask_checked")
    }
    fn ask_checked(&self, _: &str) -> Result<Asked, String> {
        let asked = match ask_gate(&self.table, &self.caller, &self.asks, TODAY, || true) {
            Ok(true) => Asked::Sent,
            Ok(false) => Asked::NotSent,
            Err(code) => Asked::Refused(code),
        };
        self.asked.lock().unwrap().push(asked.clone());
        Ok(asked)
    }
}

fn run(host: &Arc<GateHost>, source: &str, args: Map<String, Value>) -> kotone_script::RunReport {
    kotone_script::run_with_args(
        source,
        &args,
        host.clone() as Arc<dyn ScriptHost>,
        Limits::default(),
        Cancel::default(),
    )
}

fn greeted() -> Map<String, Value> {
    json!({"name": "小明", "count": 2})
        .as_object()
        .unwrap()
        .clone()
}

/// 验收：hello 作为第三方插件——没点过“好”，它带的每条自动化都挡着（`needsPermission`）；点了以后放开（ADR 067 第 3 期接上
/// `blocked()`）。
#[test]
fn a_third_party_plugins_automations_wait_for_the_players_ok() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), false);
    let settings = Settings::default();
    let catalog = events(&host, &settings);
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    for (accepted, want) in [(false, Some("needsPermission")), (true, None)] {
        let bundles = super::super::bundled::bundles_with(
            &host,
            &settings,
            &catalog,
            &third_party(accepted, &[]),
        );
        assert_eq!(bundles.len(), 1);
        assert_eq!(bundles[0].blocked.as_deref(), want, "accepted={accepted}");
        let ids: Vec<&str> = bundles[0]
            .automations
            .iter()
            .map(|a| a.id.as_str())
            .collect();
        for id in ["greet-aloud", "greet-ask", "greet-card", "greet-chat"] {
            assert!(ids.contains(&id), "{id}: {ids:?}");
        }
        library.set_bundles(bundles).unwrap();
        let instance = library.get("hello.greet-chat").unwrap().instance.unwrap();
        assert_eq!(instance.blocked.as_deref(), want);
        assert!(!instance.default_enabled, "第二档的演示默认关");
    }
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：hello 的自动化里 `chat("…")`——第三方点过“好”、没打开“发到游戏聊天”时被拒（程序出错结束，原因带 PERMISSION_DENIED
/// 和去哪打开，一句都没发）；打开以后能发（假的发聊天）。只打开别的第二档不算。
#[test]
fn chat_is_refused_until_the_player_opens_the_second_tier() {
    let asks = Arc::new(DailyAsks::load(tempfile::tempdir().unwrap().path()));
    let source = hello_body("greet-chat");
    for (opened, sent) in [
        (&[][..], false),
        (&[output::ASK][..], false),
        (&[output::GAME_CHAT][..], true),
    ] {
        let host = Arc::new(GateHost::new(
            "greet-chat",
            third_party(true, opened),
            asks.clone(),
        ));
        let report = run(&host, &source, greeted());
        let chatted = host.chatted.lock().unwrap().clone();
        if sent {
            assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
            assert_eq!(chatted, ["hello 打了个招呼"]);
        } else {
            let Outcome::Error(why) = &report.outcome else {
                panic!("{opened:?}: {report:?}")
            };
            assert!(why.contains(PERMISSION_DENIED), "{why}");
            assert!(why.contains("发到游戏聊天"), "{why}");
            assert!(chatted.is_empty(), "一句都没发");
        }
    }
    // 没点过“好”：第一档也不行
    let host = Arc::new(GateHost::new(
        "greet-chat",
        third_party(false, &[output::GAME_CHAT]),
        asks,
    ));
    assert!(matches!(
        run(&host, &source, greeted()).outcome,
        Outcome::Error(_)
    ));
}

/// 验收：`ask()`——没打开“叫她”是 `PERMISSION_DENIED`（不记次数）；打开以后每天 20 次，**第 21 次返回 `LIMIT_REACHED`**，
/// 程序接着跑（不算出错）；每局 3 次照旧，两个都要满足（每局叫满了不交、不记今天的次数）；换了一天重新数。
#[test]
fn the_21st_ask_of_the_day_is_limit_reached() {
    let dir = tempfile::tempdir().unwrap();
    let asks = Arc::new(DailyAsks::load(dir.path()));
    let source = hello_body("greet-ask");
    let host = Arc::new(GateHost::new(
        "greet-ask",
        third_party(true, &[]),
        asks.clone(),
    ));
    assert_eq!(run(&host, &source, greeted()).outcome, Outcome::Finished);
    assert_eq!(
        host.asked.lock().unwrap().clone(),
        [Asked::Refused(PERMISSION_DENIED.into())]
    );
    assert_eq!(asks.count("hello", TODAY), 0, "没打开不记次数");

    let host = Arc::new(GateHost::new(
        "greet-ask",
        third_party(true, &[output::ASK]),
        asks.clone(),
    ));
    for _ in 0..21 {
        let report = run(&host, &source, greeted());
        assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    }
    let asked = host.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 21);
    assert!(asked[..20].iter().all(|a| *a == Asked::Sent), "{asked:?}");
    assert_eq!(asked[20], Asked::Refused(LIMIT_REACHED.into()), "第 21 次");
    assert_eq!(asks.count("hello", TODAY), 20);

    // 程序里拿到的就是 false, "LIMIT_REACHED"
    let probe = Arc::new(GateHost::new(
        "greet-ask",
        third_party(true, &[output::ASK]),
        asks.clone(),
    ));
    let report = run(
        &probe,
        r#"local ok, why = ask("再叫一次") log(tostring(ok) .. " " .. tostring(why))"#,
        Map::new(),
    );
    assert_eq!(report.log, ["false LIMIT_REACHED"]);

    // 每局 3 次：这局叫满了就不交，也不记今天的次数
    let fresh = DailyAsks::load(tempfile::tempdir().unwrap().path());
    let table = third_party(true, &[output::ASK]);
    let caller = hello_program("greet-ask");
    assert_eq!(
        ask_gate(&table, &caller, &fresh, TODAY, || false),
        Ok(false)
    );
    assert_eq!(fresh.count("hello", TODAY), 0);
    // 换了一天
    assert_eq!(
        ask_gate(&table, &caller, &asks, "2026-12-03", || true),
        Ok(true)
    );
    // 玩家把上限调成 5：今天（12-03）叫过 1 次，再 4 次就满
    let mut lower = table.clone();
    lower
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .asks_per_day = Some(5);
    for _ in 0..4 {
        assert_eq!(
            ask_gate(&lower, &caller, &asks, "2026-12-03", || true),
            Ok(true)
        );
    }
    assert_eq!(
        ask_gate(&lower, &caller, &asks, "2026-12-03", || true),
        Err(LIMIT_REACHED.into())
    );
    // 第 4 步 6b 审查：页面上点的、会叫她的那一条，今天叫满了就不安排，回 LIMIT_REACHED 开头的原因（页面单独说“今天的次数用完
    // 了”）；没叫满的、不叫她的照常
    let full = super::page_asks_left(&lower, "hello", true, &asks, "2026-12-03").unwrap_err();
    assert!(full.starts_with(LIMIT_REACHED), "{full}");
    assert!(full.contains("每天最多 5 次"), "{full}");
    assert!(super::page_asks_left(&lower, "hello", false, &asks, "2026-12-03").is_ok());
    assert!(super::page_asks_left(&lower, "hello", true, &asks, "2026-12-04").is_ok());
    // 别的作者的自动化不走这里（只看每局 3 次）
    let player = Caller::automation("p", Author::Player);
    assert_eq!(
        ask_gate(&Table::default(), &player, &fresh, TODAY, || true),
        Ok(true)
    );
}

/// 验收：弹窗和「设置 → 权限」那一行是同一份数据（两个命令都是 [`view`] 画的）：hello 带 4 条，会用到说一句、卡片（第一档），
/// 发到游戏聊天、叫她（第二档，第三方默认关）；叫她每天 20 次、今天叫了几次；不调要确认的工具。玩家改了（点“好”、打开一样、调
/// 上限）同一份跟着变。
#[test]
fn the_dialog_and_the_permissions_row_are_the_same_view() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), false);
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let table = third_party(false, &[]);
    library
        .set_bundles(super::super::bundled::bundles_with(
            &host,
            &settings,
            &events(&host, &settings),
            &table,
        ))
        .unwrap();
    let automations: Vec<_> = library
        .list()
        .into_iter()
        .filter(|a| a.instance.is_some())
        .collect();
    let package = Package {
        skills: vec![("hello-guide".into(), "教她怎么用 hello".into())],
        network: vec!["example.com".into()],
        methods: vec![("game_chat.send".into(), vec!["hello-game".into()])],
    };
    let mut row = table.plugin_automations["hello"].clone();
    let shown = view("hello", &row, &automations, &|_| None, 3, &package);
    assert_eq!(shown["automations"].as_array().unwrap().len(), 4);
    let outputs = |tier: &str| -> Vec<String> {
        shown[tier]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["output"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(outputs("firstTier"), ["say", "card"]);
    assert_eq!(outputs("secondTier"), [output::GAME_CHAT, output::ASK]);
    for item in shown["secondTier"].as_array().unwrap() {
        assert_eq!(
            (item["on"].clone(), item["default"].clone()),
            (json!(false), json!(false))
        );
    }
    assert_eq!(shown["accepted"], false);
    assert_eq!(
        shown["asks"],
        json!({"used": true, "limit": 20, "unlimited": false, "default": 20, "max": 500, "today": 3, "broken": false})
    );
    // 接管入口方法：单独一行，默认关
    assert_eq!(
        shown["methods"],
        json!({"on": false, "entries": [{"entry": "game_chat.send", "games": ["hello-game"]}]})
    );
    assert_eq!(shown["tools"], json!([]));
    assert_eq!(shown["skills"][0]["name"], "hello-guide");
    assert_eq!(shown["network"], json!(["example.com"]));

    for change in [
        GrantChange {
            accept: true,
            ..GrantChange::default()
        },
        GrantChange {
            output: Some(output::ASK.into()),
            on: Some(true),
            ..GrantChange::default()
        },
        GrantChange {
            asks_per_day: Some(5),
            ..GrantChange::default()
        },
    ] {
        apply(&mut row, &change, None).unwrap();
    }
    let changed = view("hello", &row, &automations, &|_| None, 3, &package);
    assert_eq!(changed["accepted"], true);
    assert_eq!(changed["secondTier"][1]["on"], true);
    assert_eq!(changed["secondTier"][0]["on"], false);
    assert_eq!(changed["asks"]["limit"], 5);
    // 改不了的
    assert!(apply(
        &mut row,
        &GrantChange {
            output: Some("say".into()),
            on: Some(true),
            ..GrantChange::default()
        },
        None
    )
    .is_err());
    assert!(apply(
        &mut row,
        &GrantChange {
            asks_per_day: Some(100_000),
            ..GrantChange::default()
        },
        None
    )
    .is_err());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收（补 ADR 066 验收第一条的缺口）：真的 hello 带的 `greet-card` 发一张卡片——经真的脚本引擎、真宿主同一个检查和
/// `card_from`、真的卡片样子（`card_push` / 推送记录）记进对话存储：卡片在 hello 名下（聊天里的插件页面按插件读）、带
/// `ui://hello/cards/greeting`（聊天里 inline，悬浮窗只显示摘要）、数据是招呼的那几样、来源“你好 · 打完招呼放一张卡片”。
#[test]
fn hellos_card_reaches_the_chat() {
    let dir = tempfile::tempdir().unwrap();
    let store = kotone_ai::agent::store::ConversationStore::open(dir.path()).unwrap();
    let mut host = GateHost::new(
        "greet-card",
        third_party(true, &[]),
        Arc::new(DailyAsks::load(dir.path())),
    );
    host.store = Some(store);
    let host = Arc::new(host);
    let report = run(&host, &hello_body("greet-card"), greeted());
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    let conversation = host.posted.lock().unwrap()[0].clone();
    let saved = host
        .store
        .as_ref()
        .unwrap()
        .load(&conversation)
        .unwrap()
        .expect("记进了对话");
    let record = saved
        .messages
        .iter()
        .find_map(|m| kotone_agent::card_record::record_of(m).cloned())
        .unwrap_or_else(|| panic!("对话里有这张卡片：{:?}", saved.messages));
    assert_eq!(record["plugin"], "hello");
    assert_eq!(record["card"]["ui"]["uri"], "ui://hello/cards/greeting");
    assert_eq!(record["card"]["structuredContent"]["name"], "小明");
    assert_eq!(record["card"]["structuredContent"]["count"], 2);
    assert_eq!(record["summary"], "hello 打了个招呼");
    assert!(record["pluginName"]
        .as_str()
        .unwrap()
        .contains("打完招呼放一张卡片"));
    assert!(record.get("line").is_none(), "带页面的卡片不另写一行");

    // 没点过“好”：卡片也放不了
    let mut host = GateHost::new(
        "greet-card",
        third_party(false, &[]),
        Arc::new(DailyAsks::load(dir.path())),
    );
    host.store = Some(kotone_ai::agent::store::ConversationStore::open(dir.path()).unwrap());
    let host = Arc::new(host);
    assert!(matches!(
        run(&host, &hello_body("greet-card"), greeted()).outcome,
        Outcome::Error(_)
    ));
}

/// 卡片带界面：只有插件带的自动化能带、只能是它自己插件的页面。
#[test]
fn only_a_plugins_own_automation_can_show_its_page() {
    let card = |uri: &str| Card {
        summary: "x".into(),
        key: None,
        tell_her: false,
        ui: Some(kotone_core::output::args::card_ui(uri, Value::Null, Value::Null).unwrap()),
        append: None,
        hide_floating: false,
        tone: None,
    };
    let from = |caller: &Caller, card: &Card| {
        crate::automation::program::card_from(caller, None, "名字", "run", 1, card)
    };
    assert!(from(&hello_program("x"), &card("ui://hello/cards/greeting")).is_ok());
    assert!(
        from(&hello_program("x"), &card("ui://lol/match")).is_err(),
        "别的插件的页面"
    );
    let player = Caller::automation("p", Author::Player);
    assert!(
        from(&player, &card("ui://hello/cards/greeting")).is_err(),
        "玩家写的不能带页面"
    );
    let line = Card {
        ui: None,
        ..card("ui://hello/x")
    };
    assert!(matches!(
        from(&player, &line).unwrap(),
        crate::companion::agent::CardFrom::Automation { .. }
    ));
}

/// 页面上点的（ADR 066 的 `Caller::Player`）：页面只能跑它自己插件带的自动化（写短 id，不能带插件名指到别的插件）。两档、上限照
/// 插件那一行（这一次的调用方是玩家，但程序本身还是插件带的：`program::caller_of` 照实例认作者）。
#[test]
fn a_page_can_only_run_its_own_plugins_automation() {
    assert_eq!(PAGE_RUN, "kotone.automation.run");
    assert_eq!(
        page_run_target("hello", &json!({"automation": "greet-card"})),
        Ok("hello.greet-card".to_string())
    );
    for bad in [
        json!({}),
        json!({"automation": ""}),
        json!({"automation": "lol.game-end-cheer"}),
        json!({"automation": "../x"}),
        json!({"automation": 3}),
    ] {
        assert!(page_run_target("hello", &bad).is_err(), "{bad}");
    }
    // 页面发起的这一次算玩家，程序里的检查照插件那一行：没打开“叫她”照样不能叫
    let table = third_party(true, &[]);
    let fresh = DailyAsks::load(tempfile::tempdir().unwrap().path());
    assert_eq!(
        ask_gate(&table, &hello_program("greet-ask"), &fresh, TODAY, || true),
        Err(PERMISSION_DENIED.into())
    );
}

/// 输出以外的工具：插件带的自动化照那个插件的一行——第三方动本机的要确认（确认了才调，原因写去插件页 / 权限里），内置的照清单
/// 直接调；玩家写的自动化照旧借她那一行（保存时在「自动化」页允许）。
#[test]
fn plugin_automation_tools_follow_the_plugins_row() {
    let rules = || crate::automation::ToolRules::of(Settings::default());
    let tool = "settings.update";
    let state = rules()
        .for_plugin("hello", third_party(true, &[]))
        .state(tool, None);
    let crate::automation::ToolState::PluginConfirm(reason) = &state else {
        panic!("{state:?}")
    };
    assert!(reason.contains("「设置 → 权限」"), "{reason}");
    let side_effects = rules().catalog_entry(tool).unwrap().side_effects.clone();
    let mut confirmed = third_party(true, &[]);
    apply(
        confirmed.plugin_automations.get_mut("hello").unwrap(),
        &GrantChange {
            confirm_tool: Some(tool.into()),
            ..GrantChange::default()
        },
        Some(side_effects),
    )
    .unwrap();
    assert_eq!(
        rules().for_plugin("hello", confirmed).state(tool, None),
        crate::automation::ToolState::Ready
    );
    // 内置：照清单里声明的（ADR 067）——没声明的照第三方的规矩要确认，声明了的直接调
    let mut builtin = third_party(false, &[]);
    builtin.plugin_automations.get_mut("hello").unwrap().builtin = true;
    assert!(matches!(
        rules()
            .for_plugin("hello", builtin.clone())
            .state(tool, None),
        crate::automation::ToolState::PluginConfirm(_)
    ));
    builtin
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .declared_tools = vec![tool.into()];
    assert_eq!(
        rules().for_plugin("hello", builtin).state(tool, None),
        crate::automation::ToolState::Ready
    );
    assert!(matches!(
        rules()
            .for_plugin("hello", third_party(false, &[]))
            .state(tool, None),
        crate::automation::ToolState::Blocked(_)
    ));
}

/// 界面测试（`e2e/plugin-grants.spec.ts`）用的样本 `examples/hello/automation-grants.json` 就是后端给的样子：hello 作为第三方插件、
/// 装上还没点“好”、今天没叫过她时 `plugin_automation_grants` 的结果（没有技能、没声明网站；登记了一个发聊天的入口方法）。不手抄：
/// 过时了照提示更新。
#[test]
fn hellos_grants_match_the_ui_sample() {
    let home = tempfile::tempdir().unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), false);
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let table = third_party(false, &[]);
    library
        .set_bundles(super::super::bundled::bundles_with(
            &host,
            &settings,
            &events(&host, &settings),
            &table,
        ))
        .unwrap();
    let automations: Vec<_> = library
        .list()
        .into_iter()
        .filter(|a| a.instance.is_some())
        .collect();
    let got = view(
        "hello",
        &table.plugin_automations["hello"],
        &automations,
        &|_| None,
        0,
        &super::package_in(&host, "hello"),
    );
    let path = hello_dir().join("automation-grants.json");
    let sample: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(
        got,
        sample,
        "样本过时了：照下面这份更新 {}\n{}",
        path.display(),
        serde_json::to_string_pretty(&got).unwrap()
    );
    tauri::async_runtime::block_on(host.shutdown());
}

/// 审查后 1：程序里 `tool("game.act")` 的第二道检查（带游戏范围）——插件带的自动化照插件那一行的确认，确认过就过，没确认的说去
/// 插件页或「设置 → 权限」。
#[test]
fn game_act_for_a_plugin_automation_follows_the_plugins_confirmation() {
    let rules = crate::automation::ToolRules::of(Settings::default());
    let entry = rules
        .catalog_entry(kotone_core::permissions::GAME_ACT)
        .expect("程序能调 game.act")
        .clone();
    let caller = hello_program("act");
    let scoped = |table: Table| table.with_games(&[]);
    let why = crate::automation::program::game_act_in_scope_with(
        &scoped(third_party(true, &[])),
        &caller,
        &entry,
        None,
        None,
    )
    .unwrap_err();
    assert!(why.contains("插件页"), "{why}");
    let mut confirmed = third_party(true, &[]);
    confirmed
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .tools
        .insert(
            kotone_core::permissions::GAME_ACT.into(),
            entry.side_effects.clone(),
        );
    assert_eq!(
        crate::automation::program::game_act_in_scope_with(
            &scoped(confirmed),
            &caller,
            &entry,
            None,
            None
        ),
        Ok(())
    );
}

/// 审查后 2：卸载第三方插件时权限表里它那一行一起去掉——同名再装回来，它带的自动化又是 `needsPermission`（要重新点“好”）。
#[test]
fn reinstalling_a_third_party_plugin_needs_the_ok_again() {
    use kotone_core::permissions::store;
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("kotone-home");
    store::note_plugin_in(&dir, "hello", "你好", false, Vec::new(), &[]);
    store::set_plugin_automations_in(
        &dir,
        "hello",
        |row| {
            row.accepted = true;
            Ok(())
        },
        &[],
    )
    .unwrap();
    let host = host_with_hello(home.path(), &hello_dir(), false);
    let settings = Settings::default();
    let catalog = events(&host, &settings);
    let blocked = |table: &Table| {
        super::super::bundled::bundles_with(&host, &settings, &catalog, table)[0]
            .blocked
            .clone()
    };
    assert_eq!(blocked(&store::load_in(&dir, None, &[])), None);
    // 卸载（mcp_server_remove 那条路调 store::forget_plugin），再装（宿主刷新时 note_plugin）
    store::forget_plugin_in(&dir, "hello", &[]);
    store::note_plugin_in(&dir, "hello", "你好", false, Vec::new(), &[]);
    assert_eq!(
        blocked(&store::load_in(&dir, None, &[])).as_deref(),
        Some("needsPermission")
    );
    tauri::async_runtime::block_on(host.shutdown());
}

/// 审查后 4：插件带的自动化（实例）的热键状态和 ▶ 之前那一道，照那个插件的一行判：要确认的工具是“去插件页确认”（不是去「自动化」
/// 页允许），确认了就能跑。
#[test]
fn an_instances_hotkey_and_run_check_follow_the_plugins_row() {
    let home = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    std::fs::copy(
        hello_dir().join("plugin.toml"),
        folder.path().join("plugin.toml"),
    )
    .unwrap();
    std::fs::create_dir_all(folder.path().join("automations")).unwrap();
    std::fs::write(
        folder.path().join("automations/use-tool.luau"),
        "--[[kotone\nid = \"use-tool\"\nname = \"改一下设置\"\ndefault_enabled = true\n]]\ntool(\"settings.update\", { patch = {} })\n",
    )
    .unwrap();
    let host = host_with_hello(home.path(), folder.path(), false);
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let accepted = third_party(true, &[]);
    library
        .set_bundles(super::super::bundled::bundles_with(
            &host,
            &settings,
            &events(&host, &settings),
            &accepted,
        ))
        .unwrap();
    let automation = library.get("hello.use-tool").expect("实例");
    let rules = |table: Table| {
        crate::automation::ToolRules::of(settings.clone()).for_plugin("hello", table)
    };
    let state = super::super::hotkeys::automation_state_in(&rules(accepted.clone()), &automation);
    let kotone_core::hotkey_custom::CustomState::NeedsAllow(why) = &state else {
        panic!("{state:?}")
    };
    assert!(why.contains("插件页"), "{why}");
    let refused = rules(accepted.clone())
        .check(automation.action.source(), Some(&automation.confirmed))
        .unwrap_err();
    assert!(refused.contains("插件页"), "{refused}");
    let mut confirmed = accepted;
    let side_effects = rules(Table::default())
        .catalog_entry("settings.update")
        .unwrap()
        .side_effects
        .clone();
    confirmed
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .tools
        .insert("settings.update".into(), side_effects);
    assert_eq!(
        super::super::hotkeys::automation_state_in(&rules(confirmed.clone()), &automation),
        kotone_core::hotkey_custom::CustomState::Ready
    );
    assert!(rules(confirmed)
        .check(automation.action.source(), Some(&automation.confirmed))
        .is_ok());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 审查后 7、9：不带自动化的第三方插件也有一行（只有第一档里的“问你”，点了“好”它就能问玩家）；次数记录坏了的那天写
/// “次数记录坏了”，不写叫了几次。审查后 5：入口方法是单独一个开关，能开能关（内置没有这个开关）。
#[test]
fn a_plugin_without_automations_gets_a_first_tier_row() {
    let mut row = third_party(false, &[]).plugin_automations["hello"].clone();
    let shown = view("hello", &row, &[], &|_| None, 0, &Package::default());
    assert_eq!(shown["automations"], json!([]));
    assert_eq!(
        shown["firstTier"],
        json!([{"output": output::ASK_PLAYER, "automations": []}])
    );
    assert_eq!(shown["secondTier"], json!([]));
    assert!(!row.first_tier_on());
    apply(
        &mut row,
        &GrantChange {
            accept: true,
            ..GrantChange::default()
        },
        None,
    )
    .unwrap();
    assert!(row.first_tier_on(), "点了“好”就能问玩家（elicitation）");

    let broken = view("hello", &row, &[], &|_| None, u32::MAX, &Package::default());
    assert_eq!(broken["asks"]["broken"], true);
    assert_eq!(broken["asks"]["today"], 500);

    apply(
        &mut row,
        &GrantChange {
            methods: Some(true),
            ..GrantChange::default()
        },
        None,
    )
    .unwrap();
    assert!(row.methods);
    let mut builtin = row.clone();
    builtin.builtin = true;
    assert!(apply(
        &mut builtin,
        &GrantChange {
            methods: Some(true),
            ..GrantChange::default()
        },
        None
    )
    .is_err());
}

/// 2a 待定 6（第 2b 期做）：授权对话框给工具分级和工具的外发标记一致——语音输入的润色、翻译、试一试、处理一句会把玩家的话发给
/// 伙伴那条连接的服务商，显示“对外”（和工具服务的 `dataEgress`、插件清单的档位一样）；只在本机的屏蔽词还是只读，记下发没发出去
/// 还是动本机。
#[test]
fn the_grant_dialog_grades_tools_that_send_to_the_provider_as_external() {
    use kotone_core::catalog::Effect;
    let mut settings = Settings::default();
    settings
        .plugins
        .entry("voice-input".into())
        .or_default()
        .enabled = Some(true);
    let rules = crate::automation::ToolRules::of(settings);
    let effect = |name: &str| super::tool_info(&rules, name).expect(name).effect;
    for name in [
        "voice-input.polish",
        "voice-input.translate",
        "voice-input.try",
        "voice-input.process",
    ] {
        assert_eq!(effect(name), Effect::External, "{name}");
    }
    assert_eq!(effect("voice-input.filter"), Effect::Read);
    assert_eq!(effect("voice-input.mark"), Effect::Local);
}

#[test]
fn builtin_unlimited_bypasses_per_match_and_daily_while_capped_or_third_party_enforce_them() {
    let dir = tempfile::tempdir().unwrap();
    let asks = DailyAsks::load(dir.path());
    let builtin_caller = Caller::automation("lol.recap", Author::Plugin { id: "lol".into() });
    let mut table = Table::default();
    table.plugin_automations.insert(
        "lol".into(),
        PluginAutomations {
            name: "英雄联盟".into(),
            builtin: true,
            ..PluginAutomations::default()
        },
    );

    // 内置默认不限：绕过每局 3 次（per_match 返回 false 也不拦）且超过 20 次照样放行
    for _ in 0..25 {
        assert_eq!(
            super::ask_gate_in(&table, &builtin_caller, &asks, TODAY, false, || false),
            Ok(true)
        );
    }
    assert_eq!(asks.count("lol", TODAY), 25);

    // 显式设限（即使设成 20）：必须走 per_match 且按上限挡住
    let mut capped = table.clone();
    apply(
        capped.plugin_automations.get_mut("lol").unwrap(),
        &GrantChange {
            asks_per_day: Some(20),
            ..GrantChange::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        capped.plugin_automations["lol"].ask_limit(),
        Some(20),
        "内置设成 20 必须保留为 Some(20)"
    );
    assert_eq!(
        super::ask_gate_in(&capped, &builtin_caller, &asks, TODAY, false, || true),
        Err(LIMIT_REACHED.into())
    );
    let fresh_asks = DailyAsks::load(tempfile::tempdir().unwrap().path());
    assert_eq!(
        super::ask_gate_in(&capped, &builtin_caller, &fresh_asks, TODAY, false, || {
            false
        }),
        Ok(false),
        "手动设限的内置插件恢复每局/每小时保护"
    );

    // 改回不限（0）：又恢复不限
    apply(
        capped.plugin_automations.get_mut("lol").unwrap(),
        &GrantChange {
            asks_per_day: Some(0),
            ..GrantChange::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(capped.plugin_automations["lol"].ask_limit(), None);

    // 第三方设为不限（0）：每日不限，但仍保留 per_match / per_hour 保护
    let mut third_party_unlimited = third_party(true, &[output::ASK]);
    apply(
        third_party_unlimited
            .plugin_automations
            .get_mut("hello")
            .unwrap(),
        &GrantChange {
            asks_per_day: Some(0),
            ..GrantChange::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        third_party_unlimited.plugin_automations["hello"].ask_limit(),
        None
    );
    let hello_caller = hello_program("greet-ask");
    assert_eq!(
        super::ask_gate_in(
            &third_party_unlimited,
            &hello_caller,
            &fresh_asks,
            TODAY,
            false,
            || false
        ),
        Ok(false),
        "第三方设为每日不限仍受 per_match / per_hour 保护"
    );
    assert_eq!(
        super::ask_gate_in(
            &third_party_unlimited,
            &hello_caller,
            &fresh_asks,
            TODAY,
            false,
            || true
        ),
        Ok(true)
    );
}

#[test]
fn ask_quota_state_deduplicates_and_handles_decisions() {
    let mut state = super::AskQuotaState::default();
    let mk_blocked = |auto_id: &str, text: &str, kind| super::BlockedAsk {
        automation_id: auto_id.into(),
        automation_name: "打完招呼叫她说一句".into(),
        plugin_id: Some("hello".into()),
        plugin_name: Some("你好".into()),
        limit_kind: kind,
        reason: "已达到每日调用上限（20 次）".into(),
        text: text.into(),
        caller: hello_program("greet-ask"),
        event: None,
        for_player: false,
        created_at_ms: 1000,
    };

    // 同一 automation_id 的 pending 请求去重并更新为最新内容
    let first = state.record_blocked(mk_blocked(
        "hello.greet-ask",
        "第一句内容",
        super::AskQuotaLimitKind::Daily,
    ));
    let second = state.record_blocked(mk_blocked(
        "hello.greet-ask",
        "第二句更新后的内容",
        super::AskQuotaLimitKind::PerMatch,
    ));
    assert_eq!(first.id, second.id);
    assert_eq!(state.list().len(), 1);
    assert_eq!(state.list()[0].prompt_preview, "第二句更新后的内容");
    assert_eq!(
        state.list()[0].limit_kind,
        super::AskQuotaLimitKind::PerMatch
    );

    // allow_once：标记 allowed_once 并返回待发送请求，不写入 lifted_today
    let req = state
        .decide(&first.id, "allow_once", TODAY)
        .unwrap()
        .expect("allow_once should dispatch");
    assert_eq!(req.text, "第二句更新后的内容");
    assert_eq!(state.list()[0].status, super::AskQuotaStatus::AllowedOnce);
    assert!(!state.is_lifted(Some("hello"), Some("hello.greet-ask"), TODAY));

    // keep：标记 kept 且不发送
    let kept_req = state.record_blocked(mk_blocked(
        "hello.greet-ask",
        "第三句",
        super::AskQuotaLimitKind::Daily,
    ));
    assert_ne!(kept_req.id, first.id, "已处理后新请求生成新 id");
    assert!(state.decide(&kept_req.id, "keep", TODAY).unwrap().is_none());
    assert_eq!(state.list()[1].status, super::AskQuotaStatus::Kept);

    // lift_today：写入 lifted_today 并标记 lifted_today
    let lift_req = state.record_blocked(mk_blocked(
        "hello.greet-ask",
        "第四句",
        super::AskQuotaLimitKind::Daily,
    ));
    let dispatched = state
        .decide(&lift_req.id, "lift_today", TODAY)
        .unwrap()
        .expect("lift_today should dispatch");
    assert_eq!(dispatched.text, "第四句");
    assert!(state.is_lifted(Some("hello"), Some("hello.greet-ask"), TODAY));
    assert!(!state.is_lifted(Some("hello"), Some("hello.greet-ask"), "2026-12-03"));

    // lifted_today 生效时绕过每日与每局上限，但仍尊重显式关闭第二档（PERMISSION_DENIED）
    let dir = tempfile::tempdir().unwrap();
    let asks = DailyAsks::load(dir.path());
    let mut table = third_party(true, &[output::ASK]);
    table
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .asks_per_day = Some(1);
    let caller = hello_program("greet-ask");
    assert_eq!(
        super::ask_gate_in(&table, &caller, &asks, TODAY, false, || true),
        Ok(true)
    );
    assert_eq!(
        super::ask_gate_in(&table, &caller, &asks, TODAY, false, || true),
        Err(LIMIT_REACHED.into())
    );
    assert_eq!(
        super::ask_gate_in(&table, &caller, &asks, TODAY, true, || false),
        Ok(true),
        "lifted_today 放行每日与 per_match 限制"
    );
    table
        .plugin_automations
        .get_mut("hello")
        .unwrap()
        .outputs
        .insert(output::ASK.into(), false);
    assert_eq!(
        super::ask_gate_in(&table, &caller, &asks, TODAY, true, || true),
        Err(PERMISSION_DENIED.into()),
        "用户显式关闭第二档时 lifted_today 不越权"
    );
}
