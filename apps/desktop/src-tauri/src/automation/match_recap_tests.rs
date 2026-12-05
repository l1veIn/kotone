//! ADR 069 第 3 期（第 1d 期）的验收（Rust 这一半）：对局复盘是游戏库自带的自动化（`plugins/game-library/automations/
//! match-recap.luau`，编进 Kotone，外壳启动时交给宿主）。这里照启动时那样装上游戏库（`plugins::host::builtin` 的清单和自带的
//! 自动化）、照真的读法记成实例，用假时间造“游戏关了”那件事（事件名照清单里声明成“游戏关了”的信号，游戏 id 照游戏库认得的），
//! 真的脚本引擎跑真的程序；`tool()` 和 `ask()` 走和真宿主同一道判断（[`program_tool`] / [`tool_reply`]、`check_ask`、
//! [`ask_gate`]），`companion.activity` 照真的数法数一份假的对话存储，叫她是假的（只记下来）。
//!
//! 她那一半（照事件里的游戏和时间段调 `memory.match_log`、用 `memory` 改 `memory/games/<id>.md`）在 `kotone-agent` 的
//! `a_recap_turn_reads_the_match_log_then_writes_the_game_memory`；交给她的话附着事件、钱记在游戏库名下在
//! `companion::agent::relay` 的 `a_match_recap_ask_carries_the_stopped_event_and_bills_the_game_library`。

use std::path::Path;
use std::sync::{Arc, Mutex};

use kotone_ai::agent::store::ConversationStore;
use kotone_ai::agent::Message;
use kotone_core::bus::{Bus, Event};
use kotone_core::catalog::{Author, Caller};
use kotone_core::permissions::{PluginAutomations, Table, LIMIT_REACHED};
use kotone_core::settings::Settings;
use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
use kotone_plugin_game_library as library;
use kotone_plugin_game_library::watch::KnownGame;
use kotone_script::daily_asks::DailyAsks;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::runs::ProgramAction;
use kotone_script::triggers::{Armed, Triggers};
use kotone_script::{
    Asked, Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

use super::grants::ask_gate;
use super::program::{program_tool, tool_reply, Waited};
use super::ToolRules;

/// 对局复盘那条实例的 id（插件 id + 文件名）。
const ID: &str = "game-library.match-recap";
const TODAY: &str = "2026-12-03";
/// 这一局开始的时刻（假时间；早于现在：对话存储按真的“最后改动时间”先筛掉早就没动过的对话）。
const STARTED: u64 = 1_700_000_000_000;

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(library::MANIFEST).unwrap()
}

/// 游戏库在清单里声明成“游戏关了”的那件事（外壳的测试不写插件的事件名）。
fn stopped_kind() -> String {
    manifest()
        .events
        .into_iter()
        .find(|e| e.signal == Some(kotone_plugin::Signal::GameStopped))
        .expect("游戏库声明了“游戏关了”")
        .name
}

/// 游戏库认得的第一个游戏。
fn game() -> KnownGame {
    library::watch::known_games().remove(0)
}

/// 照启动时那样装上内置插件（清单 + 进程内）和它们自带的自动化（`plugins/host/mod.rs` 的启动那一段）。
fn host(home: &Path) -> PluginHost {
    let host = PluginHost::with_runtime(
        HostConfig::new(home, "0.2.0-test"),
        Arc::new(NoServices),
        Arc::new(Bus::default()),
        tauri::async_runtime::handle().inner().clone(),
    );
    for (manifest, launch) in crate::plugins::host::builtin::launches() {
        host.add(manifest, launch).unwrap();
    }
    for (id, files) in crate::plugins::host::builtin::automations() {
        host.embed_automations(&id, files).unwrap();
    }
    host
}

/// 权限表里游戏库那一行：Kotone 自己带的（第二档默认开），`asks_per_day` 是玩家调的每天上限（None = 默认）。
fn table(asks_per_day: Option<u32>) -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        library::ID.into(),
        PluginAutomations {
            name: manifest().name,
            builtin: true,
            declared_tools: super::bundled::declared_tools(&manifest()),
            asks_per_day,
            ..PluginAutomations::default()
        },
    );
    table
}

/// 读成实例（和启动、插件变化时同一套：`bundled::bundles_with`），返回对局复盘那一条。
fn synced(library: &AutomationLibrary, host: &PluginHost, settings: &Settings) -> Automation {
    let events = super::bundled::tests::events(host, settings);
    let bundles = super::bundled::bundles_with(host, settings, &events, &table(None));
    library.set_bundles(bundles).unwrap();
    library.get(ID).expect("对局复盘记成了实例")
}

/// 玩了 `seconds` 秒、在 `STARTED + seconds` 关掉的那件事（游戏库发的样子：事件挂在游戏上，`data` 带 `startedAt`）。
fn stopped(game: &KnownGame, seconds: u64) -> Event {
    let mut event = Event::new(stopped_kind(), Caller::plugin(library::ID))
        .in_game(&game.id)
        .at(STARTED + seconds * 1000)
        .with_data(
            json!({"game": game.id, "name": game.name, "playedSeconds": seconds, "startedAt": STARTED})
                .as_object()
                .unwrap()
                .clone(),
        );
    // 总线发的时候填的编号
    event.id = format!("evt_test_{seconds}");
    event
}

/// 一条执行记录：这条自动化 `automation` 被 `event` 触发、在 `at` 开始，还在跑。
fn running(id: &str, automation: &str, event: Option<&Event>, at: u64) -> kotone_script::runs::Run {
    let mut run: kotone_script::runs::Run = serde_json::from_value(json!({
        "id": id, "caller": Caller::automation(automation, Author::Player), "createdAtMs": at, "dueAtMs": at,
        "status": "running",
        "action": {"kind": "program", "name": automation, "source": "return", "automationId": automation, "args": {}},
    }))
    .unwrap();
    let kotone_script::runs::RunAction::Program(action) = &mut run.action;
    action.event = event.cloned();
    run
}

/// 配置目录里的键。
const MIN_MINUTES: &str = "automation.game-library.match-recap.min_minutes";

/// `config.set` 存到哪：这里只改自动化的参数（和「自动化」页同一条路，`AutomationLibrary::set_instance`）。
struct ParamsStore<'a> {
    library: &'a AutomationLibrary,
    host: &'a PluginHost,
}

impl kotone_core::config::ops::Store for ParamsStore<'_> {
    fn settings(&self) -> Value {
        crate::foundation::config_cmd::snapshot_of(
            &Settings::default(),
            Some(self.host),
            self.library.changed_params(),
        )
    }
    fn preview(&self, _: &Value) -> Result<Value, String> {
        Err("这里只改自动化的参数".into())
    }
    fn apply(&self, _: &Value, _: &[(String, Value)]) -> Result<Value, String> {
        Err("这里只改自动化的参数".into())
    }
    fn apply_params(&self, automation: &str, params: &Map<String, Value>) -> Result<(), String> {
        self.library
            .set_instance(automation, None, Some(params))
            .map(|_| ())
    }
}

/// 她（或外部 Agent）用 `config.set` 改“至少打了几分钟”。
fn config_set_min_minutes(
    library: &AutomationLibrary,
    host: &PluginHost,
    home: &Path,
    minutes: u64,
) -> Result<(), String> {
    use kotone_core::config::ops::{self, SetChange};
    let registry = crate::foundation::config_cmd::catalog_of(Some(host), library.config_entries());
    let history = kotone_core::config::history::History::at(home.join("config-history.jsonl"))
        .with_registry(Arc::new(crate::foundation::config_cmd::catalog_of(
            Some(host),
            library.config_entries(),
        )));
    ops::set(
        &registry,
        &ParamsStore { library, host },
        &history,
        &Caller::companion(),
        &[SetChange {
            key: MIN_MINUTES.into(),
            value: json!(minutes),
        }],
        "玩家说短局不用整理",
    )
    .map(|_| ())
    .map_err(|e| format!("{e:?}"))
}

/// 这件事来了，它触发不触发（和 `automation::on_event` 同一个判断）。
fn fires(automation: &Automation, event: &Event) -> bool {
    let armed: Vec<Armed> = automation
        .on
        .iter()
        .filter_map(|trigger| trigger.as_event())
        .map(|trigger| Armed {
            id: &automation.id,
            trigger,
        })
        .collect();
    !Triggers::default().on_event(&armed, event, 1).is_empty()
}

/// 对话存储里放一句玩家在 `at` 说的话。
fn said(store: &ConversationStore, at: u64, text: &str) {
    let mut conversation = store.create();
    let mut message = Message::user(text);
    if let Message::User { source, at_ms, .. } = &mut message {
        *source = "voice".into();
        *at_ms = at;
    }
    conversation.messages.push(message);
    store.save(&mut conversation).unwrap();
}

/// 假宿主：`tool()` 走和真宿主同一个判断和整理，`companion.activity` 照真的数法（`kotone_agent::match_log`）数 `store`；
/// `ask()` 先过 `check_ask`（话里不能带事件填进来的值）再过 [`ask_gate`]（第二档、每天上限），过了只记下来。
struct RecapHost {
    rules: ToolRules,
    called: Vec<String>,
    action: ProgramAction,
    caller: Caller,
    table: Table,
    asks: Arc<DailyAsks>,
    store: ConversationStore,
    /// 执行记录（数这局记录时一起数）。
    runs: Vec<kotone_script::runs::Run>,
    tools: Mutex<Vec<(String, Value)>>,
    asked: Mutex<Vec<(String, Asked)>>,
}

impl RecapHost {
    fn new(
        automation: &Automation,
        event: &Event,
        table: Table,
        asks: Arc<DailyAsks>,
        store: ConversationStore,
    ) -> Self {
        let source = program(automation);
        let args = kotone_script::library::instance_event_args(&automation.params, event).unwrap();
        let caller = Caller::automation(
            ID,
            Author::Plugin {
                id: library::ID.into(),
            },
        );
        Self {
            rules: ToolRules::of(Settings::default()).for_plugin(library::ID, table.clone()),
            called: kotone_script::library::tools_called(&source).unwrap(),
            action: ProgramAction {
                name: automation.name.clone(),
                source,
                automation_id: Some(ID.into()),
                args,
                target: None,
                event: Some(event.clone()),
                when: None,
                hotkey: None,
                started: Default::default(),
                initiators: Vec::new(),
            },
            caller,
            table,
            asks,
            store,
            runs: Vec::new(),
            tools: Mutex::default(),
            asked: Mutex::default(),
        }
    }

    fn run(self: &Arc<Self>) -> kotone_script::RunReport {
        kotone_script::run_with_args(
            &self.action.source,
            &self.action.args,
            self.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        )
    }

    fn asked(&self) -> Vec<(String, Asked)> {
        self.asked.lock().unwrap().clone()
    }
}

/// 实例的程序（说明后面那段，和实例运行时一样）。
fn program(automation: &Automation) -> String {
    let full = super::automation_json(automation, true);
    full["action"]["source"].as_str().unwrap().to_string()
}

impl ScriptHost for RecapHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _: u64, cancel: &Cancel) -> bool {
        !cancel.is_cancelled()
    }
    fn game_focused(&self) -> bool {
        false
    }
    fn key(&self, _: KeyAction, _: &str) -> Result<(), String> {
        Err("测试不按键".into())
    }
    fn type_text(&self, _: &str) -> Result<(), String> {
        Err("测试不打字".into())
    }
    fn chat(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Err("复盘不发聊天".into())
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
        Err("复盘不说话".into())
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        Err("复盘不弹幕".into())
    }
    fn card(&self, _: &Card) -> Result<(), String> {
        Err("复盘不放卡片".into())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        unreachable!("程序里的 ask() 走 ask_checked")
    }
    fn ask_checked(&self, text: &str) -> Result<Asked, String> {
        self.action.check_ask(text)?;
        let asked = match ask_gate(&self.table, &self.caller, &self.asks, TODAY, || true) {
            Ok(true) => Asked::Sent,
            Ok(false) => Asked::NotSent,
            Err(code) => Asked::Refused(code),
        };
        self.asked
            .lock()
            .unwrap()
            .push((text.to_string(), asked.clone()));
        Ok(asked)
    }
    fn tool(&self, name: &str, args: &Value) -> Result<ToolReply, String> {
        // 存下的自动化：没有要玩家确认过的工具（`Some(空)`）
        let entry = program_tool(&self.called, &self.rules, name, Some(&Default::default()))?;
        self.tools
            .lock()
            .unwrap()
            .push((name.to_string(), args.clone()));
        let span = kotone_agent::match_log::Span::new(
            args["since"].as_u64().unwrap(),
            args["until"].as_u64().unwrap(),
        );
        // 和 `companion.activity` 同一个数法：调用方是这条自动化
        let Caller::Automation { id, .. } = &self.caller else {
            unreachable!("复盘的调用方是它这条自动化")
        };
        let reply = crate::foundation::catalog::Reply {
            content: crate::companion::match_log::count(
                Some(&self.store),
                &self.runs,
                "琴音",
                span,
                Some(id),
            ),
            structured: None,
        };
        tool_reply(name, entry.untrusted, Waited::Done(Ok(reply)), |_| {})
    }
}

/// 验收：游戏库开着、实例默认开，一局 4 分钟、这局里和她说过话，游戏关了——触发、先数这局的记录、再叫她一次（第二档，记今天
/// 一次）；交给她的话没带事件里别人起的名字（游戏和时间段在附上的事件里）。她照事件里的时间段读到的记录就是这一局的。
#[test]
fn a_four_minute_game_with_records_asks_her_to_recap() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let recap = synced(&library, &host, &settings);
    // 实例：默认开、Kotone 自己带的照跑（不等玩家点“好”）、参数默认 3 分钟
    let listed = super::automation_json(&recap, false);
    assert_eq!(listed["instance"]["plugin"], library::ID);
    assert_eq!(listed["instance"]["enabled"], true);
    assert!(listed["instance"].get("blocked").is_none(), "{listed}");
    assert_eq!(listed["instance"]["values"]["min_minutes"], 3);
    assert!(super::instance_runs(&recap).is_ok());

    let game = game();
    let event = stopped(&game, 240);
    assert!(fires(&recap, &event), "游戏关了就触发");
    // 宿主认得它是“游戏关了”：这个游戏每局叫她的次数在这里清零（`on_event` 照它调 `Triggers::match_over`）
    assert_eq!(
        host.game_signal(&event.kind),
        Some(kotone_plugin::Signal::GameStopped)
    );
    let dir = tempfile::tempdir().unwrap();
    let store = ConversationStore::open(dir.path()).unwrap();
    said(&store, STARTED - 60_000, "开局以前说的不算");
    said(&store, STARTED + 120_000, "四分钟提醒我买真眼");
    let asks = Arc::new(DailyAsks::load(dir.path()));
    let program = Arc::new(RecapHost::new(
        &recap,
        &event,
        table(None),
        asks.clone(),
        store,
    ));
    let report = program.run();
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    // 先数这一局（从游戏进程开始到关掉）的记录
    let tools = program.tools.lock().unwrap().clone();
    assert_eq!(
        tools,
        [(
            "companion.activity".to_string(),
            json!({"since": STARTED, "until": STARTED + 240_000})
        )]
    );
    // 再叫她一次
    let asked = program.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].1, Asked::Sent);
    let text = &asked[0].0;
    assert!(
        text.contains("memory.match_log") && text.contains("startedAt") && text.contains("timeMs"),
        "{text}"
    );
    assert!(text.contains("target = game"), "{text}");
    assert!(
        !text.contains(&game.name),
        "游戏的名字在附上的事件里，不在话里"
    );
    assert_eq!(asks.count(library::ID, TODAY), 1, "记今天叫了一次");
    // 她照附上的事件（startedAt、timeMs）读到的就是这一局的那一句
    let span = kotone_agent::match_log::Span::from_args(
        &json!({"game": game.id, "since": STARTED, "until": event.time_ms}),
        STARTED + 600_000,
    )
    .unwrap();
    let store = ConversationStore::open(dir.path()).unwrap();
    let lines = kotone_agent::match_log::lines(Some(&store), &[], "琴音", span);
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["玩家（语音）：四分钟提醒我买真眼"]);
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：玩家把“至少打了几分钟”调到 5（`config.set` 改的就是这个实例参数）——4 分钟的一局不叫她，也不去数记录；7 分钟的照叫。
#[test]
fn raising_min_minutes_skips_shorter_games() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    synced(&library, &host, &settings);
    config_set_min_minutes(&library, &host, home.path(), 5).unwrap();
    let five = library.get(ID).unwrap();
    assert_eq!(library.changed_params()[ID]["min_minutes"], 5);
    let game = game();
    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join("conversations");
    let store = || ConversationStore::open(&store_dir).unwrap();
    said(&store(), STARTED + 60_000, "这局有话");
    let asks = Arc::new(DailyAsks::load(dir.path()));
    let short = stopped(&game, 240);
    assert!(fires(&five, &short), "照样触发，程序里判");
    let program = Arc::new(RecapHost::new(
        &five,
        &short,
        table(None),
        asks.clone(),
        store(),
    ));
    assert_eq!(program.run().outcome, Outcome::Finished);
    assert!(program.asked().is_empty(), "4 分钟不到 5 分钟：不叫她");
    assert!(program.tools.lock().unwrap().is_empty(), "也不去数记录");
    let long = stopped(&game, 7 * 60);
    let program = Arc::new(RecapHost::new(
        &five,
        &long,
        table(None),
        asks.clone(),
        store(),
    ));
    assert_eq!(program.run().outcome, Outcome::Finished);
    assert_eq!(program.asked().len(), 1);
    assert_eq!(asks.count(library::ID, TODAY), 1);
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：这一局里没有记录（没和她说过话、没有提醒、没跑过自动化）——不叫她、不花钱、不记次数。
#[test]
fn no_records_means_no_ask() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let recap = synced(&library, &host, &settings);
    let dir = tempfile::tempdir().unwrap();
    let store = ConversationStore::open(dir.path()).unwrap();
    // 只有这局以前、以后的
    said(&store, STARTED - 1, "开局前一刻");
    said(&store, STARTED + 10 * 60_000, "关了以后很久");
    let asks = Arc::new(DailyAsks::load(dir.path()));
    let event = stopped(&game(), 240);
    let program = Arc::new(RecapHost::new(
        &recap,
        &event,
        table(None),
        asks.clone(),
        store,
    ));
    assert_eq!(program.run().outcome, Outcome::Finished);
    assert_eq!(program.tools.lock().unwrap().len(), 1, "数过记录");
    assert!(program.asked().is_empty(), "没有记录：不叫她");
    assert_eq!(asks.count(library::ID, TODAY), 0);
    tauri::async_runtime::block_on(host.shutdown());
}

/// 审查：这一局里没有记录，只有“关了”以后的执行记录——复盘自己这一次（事件后 50 毫秒开始，还在跑）、同一件“关了”触发的另一条
/// 自动化——都不算这一局的：不叫她。这一局里别的事触发的自动化照算：叫她。
#[test]
fn runs_from_the_stop_itself_are_not_part_of_the_match() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let recap = synced(&library, &host, &settings);
    let event = stopped(&game(), 240);
    let after_stop = vec![
        running("run-recap", ID, Some(&event), event.time_ms + 50),
        running(
            "run-cheer",
            "lol.game-end-cheer",
            Some(&event),
            event.time_ms + 60,
        ),
    ];
    // 只有“关了”以后的：不叫她
    let dir = tempfile::tempdir().unwrap();
    let asks = Arc::new(DailyAsks::load(dir.path()));
    let mut quiet = RecapHost::new(
        &recap,
        &event,
        table(None),
        asks.clone(),
        ConversationStore::open(dir.path()).unwrap(),
    );
    quiet.runs = after_stop.clone();
    let quiet = Arc::new(quiet);
    assert_eq!(quiet.run().outcome, Outcome::Finished);
    assert_eq!(quiet.tools.lock().unwrap().len(), 1, "数过记录");
    assert!(quiet.asked().is_empty(), "关了以后的执行记录不算这一局");
    // 同一件事触发的另一条自动化，哪怕开始时间落在这局里（时间对不上时）也不算
    let mut early = after_stop.clone();
    early[1].created_at_ms = STARTED + 239_000;
    let dir = tempfile::tempdir().unwrap();
    let mut sibling = RecapHost::new(
        &recap,
        &event,
        table(None),
        Arc::new(DailyAsks::load(dir.path())),
        ConversationStore::open(dir.path()).unwrap(),
    );
    sibling.runs = early;
    let sibling = Arc::new(sibling);
    assert_eq!(sibling.run().outcome, Outcome::Finished);
    assert!(sibling.asked().is_empty(), "同一件事触发的不算");
    // 这一局里另一件事触发的自动化：算
    let earlier = stopped(&game(), 100);
    let mut counted = after_stop;
    counted.push(running(
        "run-scout",
        "lol.scout",
        Some(&earlier),
        STARTED + 100_500,
    ));
    let dir = tempfile::tempdir().unwrap();
    let mut busy = RecapHost::new(
        &recap,
        &event,
        table(None),
        Arc::new(DailyAsks::load(dir.path())),
        ConversationStore::open(dir.path()).unwrap(),
    );
    busy.runs = counted;
    let busy = Arc::new(busy);
    assert_eq!(busy.run().outcome, Outcome::Finished);
    assert_eq!(busy.asked().len(), 1, "这一局里跑过别的自动化：叫她");
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：游戏库关着——它带的实例标“插件关着”、不跑（触发了也拦在 `instance_runs`）；实例关掉——不触发。
#[test]
fn no_recap_when_the_library_or_the_automation_is_off() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let mut off = Settings::default();
    off.plugins.entry(library::ID.into()).or_default().enabled = Some(false);
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let recap = synced(&library, &host, &off);
    let listed = super::automation_json(&recap, false);
    assert_eq!(listed["instance"]["blocked"], "pluginOff", "{listed}");
    let refused = super::instance_runs(&recap).unwrap_err();
    assert!(refused.contains("关着"), "{refused}");

    let on = Settings::default();
    let recap = synced(&library, &host, &on);
    assert!(super::instance_runs(&recap).is_ok());
    let disabled = library.set_instance(ID, Some(false), None).unwrap();
    assert!(
        !fires(&disabled, &stopped(&game(), 240)),
        "实例关掉就不触发"
    );
    assert!(super::instance_runs(&disabled)
        .unwrap_err()
        .contains("关着"));
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：每天上限照记——游戏库每天叫她的次数到了（玩家调成 2），第 3 局 `ask()` 拿到 `LIMIT_REACHED`，不交给她。
#[test]
fn the_daily_limit_counts_recaps() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let recap = synced(&library, &host, &settings);
    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join("conversations");
    said(
        &ConversationStore::open(&store_dir).unwrap(),
        STARTED + 60_000,
        "这局有话",
    );
    let asks = Arc::new(DailyAsks::load(dir.path()));
    let event = stopped(&game(), 240);
    let mut results = Vec::new();
    for _ in 0..3 {
        let program = Arc::new(RecapHost::new(
            &recap,
            &event,
            table(Some(2)),
            asks.clone(),
            ConversationStore::open(&store_dir).unwrap(),
        ));
        assert_eq!(program.run().outcome, Outcome::Finished);
        results.extend(program.asked().into_iter().map(|(_, a)| a));
    }
    assert_eq!(
        results,
        [
            Asked::Sent,
            Asked::Sent,
            Asked::Refused(LIMIT_REACHED.into())
        ]
    );
    assert_eq!(asks.count(library::ID, TODAY), 2);
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：“至少打了几分钟”在配置目录里——`config.search` 搜“复盘”搜得到、有说明、能改；`config.set` 放不进的值（0 分钟）不收。
#[test]
fn min_minutes_is_in_the_config_catalog() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let settings = Settings::default();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    synced(&library, &host, &settings);
    let registry = crate::foundation::config_cmd::catalog_of(Some(&host), library.config_entries());
    let snapshot = kotone_core::config::ops::Store::settings(&ParamsStore {
        library: &library,
        host: &host,
    });
    for query in ["复盘", "分钟", "match-recap"] {
        let found = kotone_core::config::ops::search(&registry, &snapshot, query, None, false);
        let field = found
            .fields
            .iter()
            .find(|f| f["key"] == MIN_MINUTES)
            .unwrap_or_else(|| panic!("搜“{query}”搜得到：{:?}", found.fields));
        assert!(
            field["description"]
                .as_str()
                .is_some_and(|d| d.contains("不整理")),
            "{field}"
        );
        assert_eq!(field["value"], 3);
        assert_eq!(field["settable"], true);
    }
    assert!(config_set_min_minutes(&library, &host, home.path(), 0).is_err());
    config_set_min_minutes(&library, &host, home.path(), 10).unwrap();
    let args = kotone_script::library::validate_args(&library.get(ID).unwrap().params, &Map::new())
        .unwrap();
    assert_eq!(args["min_minutes"], 10, "下一局就用新的");
    tauri::async_runtime::block_on(host.shutdown());
}
