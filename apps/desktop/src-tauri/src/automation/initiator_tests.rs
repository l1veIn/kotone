//! 收尾小修 11e（玩家 2026-12-05 定的 #3，锚点原则 7）的验收：伙伴或外部 Agent 用 `automation.run` 跑已保存的自动化时，第二档输出
//! （发到游戏聊天、说到游戏语音里、叫伙伴）同时过发起方那一行、两边取严；热键、事件、页面上点的、「自动化」页 ▶ 不受影响；第一档
//! 输出不受影响；嵌套的 `automation.run` 一路带下去。进度日志第 8b-3 期“待玩家定 1”的口子（她被禁止发游戏聊天，也能经一条喊话
//! 自动化发出去）就是这里第一条。
//!
//! 照启动时那样读英雄联盟带的一键喊话（`plugins/lol/automations/shout-*.luau`），真的脚本引擎跑真的程序；发起方照真的那条路算
//! （[`super::initiators_of`]：`schedule` 用的同一个函数），程序带着它（[`super::prepare`] 把 `Cause::initiators` 放进
//! `ProgramAction`）；假宿主的 `chat()` / `say()` / `line()` 先过和真宿主（`program::DesktopHost`）同一道判断
//! （[`super::grants::output_gate`]，照给的表），过了才记下来。不碰真的客户端、不发任何输入、不写测试进程共用的 `permissions.json`。

use std::sync::{Arc, Mutex};

use kotone_core::catalog::{output, Author, Caller};
use kotone_core::permissions::{
    ExternalAgentRow, PluginAutomations, Rule, Table, PERMISSION_DENIED,
};
use kotone_core::settings::Settings;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::runs::{ProgramAction, Run, RunAction, RunStatus};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, RunReport, Say,
    ScriptHost, TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

use super::grants::{initiator_gate, output_gate};
use super::program::program_tool;
use super::{initiators_of, ToolRules};

const LOL: &str = kotone_plugin_lol::ID;
const FLASH: &str = "shout-enemy-flash";

/// 权限表：英雄联盟那一行是 Kotone 自己带的（第二档默认开；`game_chat` 给了就照它开关“发到游戏聊天”），她那一行按名字的规则。
fn table_with(game_chat: Option<bool>, hers: &[(&str, Rule)]) -> Table {
    let lol = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
    let mut row = PluginAutomations {
        name: lol.name.clone(),
        builtin: true,
        declared_tools: super::bundled::declared_tools(&lol),
        ..PluginAutomations::default()
    };
    if let Some(on) = game_chat {
        row.outputs.insert(output::GAME_CHAT.into(), on);
    }
    let mut table = Table::default();
    table.plugin_automations.insert(LOL.into(), row);
    for (name, rule) in hers {
        table.companion.rules.insert(name.to_string(), *rule);
    }
    table
}

/// 她把“发到游戏聊天”设成禁止（8b-3 待定 1 的那一种）。
fn she_may_not_chat() -> Table {
    table_with(None, &[(output::GAME_CHAT, Rule::Deny)])
}

fn claude() -> Caller {
    Caller::external_connection("Claude", "c-claude")
}

/// 英雄联盟开着（v0.2 起默认关，由引导按需开启）。
fn lol_on() -> Settings {
    let mut settings = Settings::default();
    settings.plugins.entry(LOL.into()).or_default().enabled = Some(true);
    settings
}

/// 英雄联盟带的一条自动化（照启动时那样记成实例）。
fn shout(home: &tempfile::TempDir) -> Automation {
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let bundles = super::bundled::tests::builtin_bundles_for(&lol_on(), &table_with(None, &[]));
    library.set_bundles(bundles).unwrap();
    library.get(&format!("{LOL}.{FLASH}")).expect("记成了实例")
}

fn program_of(automation: &Automation) -> String {
    let full = super::automation_json(automation, true);
    full["action"]["source"].as_str().unwrap().to_string()
}

fn lol_program(automation: &Automation) -> Caller {
    Caller::automation(automation.id.clone(), Author::Plugin { id: LOL.into() })
}

/// 一次执行记录（`initiators_of` 看正在跑的那几次）。
fn run(id: &str, automation: Option<&str>, status: RunStatus, initiators: Vec<Caller>) -> Run {
    Run {
        id: id.into(),
        caller: Caller::Kotone,
        conversation: None,
        action: RunAction::Program(ProgramAction {
            name: "外面那条".into(),
            source: "say('x')".into(),
            automation_id: automation.map(str::to_string),
            args: Map::new(),
            target: None,
            event: None,
            when: None,
            hotkey: None,
            started: Default::default(),
            initiators,
        }),
        created_at_ms: 0,
        due_at_ms: 0,
        status,
        message: None,
        started_at_ms: None,
        finished_at_ms: None,
        report: None,
    }
}

// ---------------------------------------------------------------- 假宿主

#[derive(Debug, Clone, PartialEq)]
enum Did {
    Chat(String),
    Said(String),
    Line(String),
}

/// 和真宿主一样：每一次输出先过 [`output_gate`]（作者那一行 + 发起方那几行），过了才记下来；`lol.shout_text` 交回几行。
struct Host {
    caller: Caller,
    initiators: Vec<Caller>,
    table: Table,
    rules: ToolRules,
    called: Vec<String>,
    did: Mutex<Vec<Did>>,
}

impl Host {
    fn new(source: &str, caller: Caller, initiators: Vec<Caller>, table: Table) -> Arc<Self> {
        Arc::new(Self {
            caller,
            initiators,
            rules: ToolRules::of(lol_on()).for_plugin(LOL, table.clone()),
            table,
            called: kotone_script::library::tools_called(source).unwrap(),
            did: Mutex::default(),
        })
    }

    fn go(self: &Arc<Self>, source: &str) -> RunReport {
        kotone_script::run_with_args(
            source,
            &Map::new(),
            self.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        )
    }

    fn did(&self) -> Vec<Did> {
        self.did.lock().unwrap().clone()
    }

    fn gate(&self, what: &str) -> Result<(), String> {
        output_gate(&self.table, &self.caller, &self.initiators, what)
    }
}

impl ScriptHost for Host {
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
    fn chat(&self, text: &str, channel: Option<&str>) -> Result<(), String> {
        self.chat_receipt(text, channel).map(drop)
    }
    fn chat_receipt(&self, text: &str, _: Option<&str>) -> Result<Value, String> {
        self.gate(output::GAME_CHAT)?;
        self.did.lock().unwrap().push(Did::Chat(text.to_string()));
        Ok(json!({"ok": true, "channel": {"id": "team", "name": "队伍"}, "route": "keys"}))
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
    fn say(&self, say: &Say, _: bool) -> Result<(), String> {
        self.gate(output::SAY)?;
        self.did.lock().unwrap().push(Did::Said(say.text.clone()));
        Ok(())
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        self.gate(output::DANMAKU)
    }
    fn card(&self, card: &Card) -> Result<(), String> {
        self.gate(output::CARD)?;
        self.did
            .lock()
            .unwrap()
            .push(Did::Line(card.summary.clone()));
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        unreachable!("这里的程序不叫她")
    }
    fn tool(&self, name: &str, _: &Value) -> Result<ToolReply, String> {
        program_tool(&self.called, &self.rules, name, Some(&Default::default()))?;
        Ok(ToolReply::Value(
            json!({"status": "ok", "lines": ["对面亚索没闪"], "text": "对面亚索没闪"}),
        ))
    }
}

/// 跑一次英雄联盟的“喊对面闪现”：`started_by` 是谁调的（真的那条路算发起方），`running` 是这时正在跑的执行记录。安排前那一道
/// （[`super::grants::initiators_allow`]）的结果也交回：Err 就是不排，原因交回给调的那一个。
fn shout_as(
    started_by: &Caller,
    running: &[Run],
    table: Table,
) -> (Result<(), String>, RunReport, Vec<Did>) {
    let home = tempfile::tempdir().unwrap();
    let auto = shout(&home);
    let source = program_of(&auto);
    let initiators = initiators_of(started_by, running);
    // 安排前那一道照真的 `schedule` 用的那个函数判（第二批审查后）
    let before = super::initiators_checked(started_by, || running.to_vec(), &table, &source).map(
        |checked| {
            assert_eq!(checked, initiators);
        },
    );
    let host = Host::new(&source, lol_program(&auto), initiators, table);
    let report = host.go(&source);
    (before, report, host.did())
}

fn sent(did: &[Did]) -> bool {
    did.iter().any(|d| matches!(d, Did::Chat(_)))
}

/// 一键喊话没发出去时说的那一句（`chat(…, {raise = false})` 拿到原因，`say("「喊对面闪现」没成：" .. reason)`）。
fn said_why(report: &RunReport, did: &[Did]) -> String {
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    assert!(!sent(did), "{did:?}");
    match did {
        [Did::Said(text)] => text.clone(),
        other => panic!("应该只说一句原因：{other:?}"),
    }
}

// ---------------------------------------------------------------- 验收

/// 发起方照谁调的算：她（前台、后台的事）、外部 Agent 是它自己；玩家（热键、页面上点的、▶）、地基（事件、定时、状态条件）、旧的
/// 直接调工具的热键没有；程序里再 `automation.run` 的，接着带正在跑的那段程序的发起方（停了的、别的自动化的不算）。
#[test]
fn the_initiator_is_who_ran_it_and_nesting_carries_it() {
    let her = Caller::companion();
    let background = Caller::Companion { background: true };
    assert_eq!(initiators_of(&her, &[]), std::slice::from_ref(&her));
    assert_eq!(
        initiators_of(&background, &[]),
        std::slice::from_ref(&background)
    );
    assert_eq!(initiators_of(&claude(), &[]), [claude()]);
    for nobody in [Caller::Player, Caller::Kotone, Caller::hotkey()] {
        assert!(initiators_of(&nobody, &[]).is_empty(), "{nobody:?}");
    }
    // 她跑的一条（保存的 auto-outer）里再 automation.run：程序是 Automation { auto-outer }
    let outer = Caller::automation("auto-outer", Author::Companion);
    let running = [
        run(
            "run-1",
            Some("auto-outer"),
            RunStatus::Running,
            vec![her.clone()],
        ),
        run(
            "run-2",
            Some("auto-other"),
            RunStatus::Running,
            vec![claude()],
        ),
        run(
            "run-3",
            Some("auto-outer"),
            RunStatus::Finished,
            vec![claude()],
        ),
    ];
    assert_eq!(initiators_of(&outer, &running), std::slice::from_ref(&her));
    // 玩家按热键跑的那一次里再跑：没有发起方
    let quiet = [run("run-4", Some("auto-outer"), RunStatus::Running, vec![])];
    assert!(initiators_of(&outer, &quiet).is_empty());
    // 同一条同时跑着两次（她一次、外部 Agent 一次）：都带上，只会更严
    let both = [
        run(
            "run-5",
            Some("auto-outer"),
            RunStatus::Running,
            vec![her.clone()],
        ),
        run(
            "run-6",
            Some("auto-outer"),
            RunStatus::Running,
            vec![claude(), her.clone()],
        ),
    ];
    assert_eq!(initiators_of(&outer, &both), [her.clone(), claude()]);
    // 临时程序（她的 automation.run {source}）认执行记录 id
    let adhoc = Caller::automation("run-7", Author::Companion);
    let running = [run("run-7", None, RunStatus::Running, vec![her.clone()])];
    assert_eq!(initiators_of(&adhoc, &running), [her]);
    // 嵌套两层：中间那次带着外面的，里面再跑照样带
    let middle = Caller::automation("auto-middle", Author::Player);
    let running = [run(
        "run-8",
        Some("auto-middle"),
        RunStatus::Running,
        initiators_of(&outer, &both),
    )];
    assert_eq!(
        initiators_of(&middle, &running),
        [Caller::companion(), claude()]
    );
}

/// 安排时（`prepare`，`schedule` / 热键 / 页面 / 事件同一道）：`Cause` 里的发起方放进这一次的 `ProgramAction`；热键、页面上点的
/// 没有。
#[test]
fn the_run_carries_its_initiators() {
    let source = "say('好')";
    let prepare = |cause: super::Cause| {
        super::prepare(
            super::ProgramRequest {
                name: "说一句",
                source,
                automation_id: None,
                args: Map::new(),
            },
            None,
            cause,
            &Caller::automation("new-run", Author::Companion),
            false,
            ToolRules::of(Settings::default()),
            &Table::default(),
            || Err("这段程序不用窗口".to_string()),
        )
        .unwrap()
    };
    let action = prepare(super::Cause {
        initiators: initiators_of(&Caller::companion(), &[]),
        ..super::Cause::default()
    });
    assert_eq!(action.initiators, [Caller::companion()]);
    assert!(prepare(super::Cause::page_click()).initiators.is_empty());
    assert!(prepare(super::Cause::default()).initiators.is_empty());
}

/// 8b-3 待定 1 的口子：她那一行禁止“发到游戏聊天”，她用 `automation.run`（或 `saved.*`）跑一键喊话 → 安排前就拒、原因交回给她
/// （“你那一行不允许……是发起方的权限，不是这条自动化坏了”，工具服务照 PERMISSION_DENIED 交回）；排上以后玩家才改的，跑到
/// `chat()` 照样拒、一个字不发（喊话照它的规矩说一句原因：“权限里没允许她发到游戏聊天（她运行的自动化也照这一条），可以在「设置 → 权限」她那一节的「按工具单独设置」里改”）。同一条热键按（玩家）、事件
/// 触发（地基）、页面上点的和 ▶（玩家）照旧发。
#[test]
fn her_row_stops_a_shout_she_runs_but_not_a_press_an_event_or_a_click() {
    let (before, report, did) = shout_as(&Caller::companion(), &[], she_may_not_chat());
    let refused = before.unwrap_err();
    assert!(refused.starts_with(PERMISSION_DENIED), "{refused}");
    assert!(
        refused.contains("你那一行不允许“发到游戏聊天”（用户设置为禁止）"),
        "{refused}"
    );
    assert!(refused.contains("不是这条自动化坏了"), "{refused}");
    assert!(refused.contains("「设置 → 权限」"), "{refused}");
    match super::host_tools::automation_error(refused) {
        kotone_tools::host::HostError::PlayerOnly(reason) => {
            assert!(reason.starts_with("你那一行"), "{reason}")
        }
        other => panic!("照 PERMISSION_DENIED 交回：{other:?}"),
    }
    // 喊话念出来的那一句（第二批审查后）：给玩家听的，不带代号、不说“发起方”“请玩家”
    let why = said_why(&report, &did);
    assert!(
        why.ends_with("没成：权限里没允许她发到游戏聊天（她运行的自动化也照这一条），可以在「设置 → 权限」她那一节的「按工具单独设置」里改"),
        "{why}"
    );
    for internal in [PERMISSION_DENIED, "发起方", "请玩家"] {
        assert!(!why.contains(internal), "{why}");
    }
    // 后台的事也是她那一行
    let (before, report, did) = shout_as(
        &Caller::Companion { background: true },
        &[],
        she_may_not_chat(),
    );
    assert!(before.is_err());
    said_why(&report, &did);
    // 热键（玩家）、事件 / 定时 / 状态条件（地基）、页面上点的和 ▶（玩家）：照旧发
    for started_by in [Caller::Player, Caller::Kotone] {
        let (before, report, did) = shout_as(&started_by, &[], she_may_not_chat());
        before.unwrap();
        assert_eq!(
            report.outcome,
            Outcome::Finished,
            "{started_by:?} {report:?}"
        );
        assert_eq!(did[0], Did::Chat("对面亚索没闪".into()), "{started_by:?}");
    }
    // 她那一行没禁止（默认）：她跑照旧发
    let (before, report, did) = shout_as(&Caller::companion(), &[], table_with(None, &[]));
    before.unwrap();
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    assert!(sent(&did));
}

/// 外部 Agent 同理：它那一行发到游戏聊天默认要先问（对外）——跑到一半没法问，最保守：不发，说要在「设置 → 权限」允许；玩家把这条
/// 连接设成完全信任以后照发。
#[test]
fn an_external_agents_row_counts_the_same_way() {
    let (before, report, did) = shout_as(&claude(), &[], table_with(None, &[]));
    let refused = before.unwrap_err();
    assert!(
        refused.contains("你那一行“发到游戏聊天”要先问玩家"),
        "{refused}"
    );
    assert!(refused.contains("要在「设置 → 权限」允许"), "{refused}");
    let why = said_why(&report, &did);
    assert!(
        why.ends_with(
            "没成：权限里外部 Agent「Claude」发到游戏聊天要先问（它运行的自动化也一样），运行到一半没法问，这次没做，可以在「设置 → 权限」的「外部 Agent」那一节里把这条连接设成完全信任"
        ),
        "{why}"
    );
    let mut trusted = table_with(None, &[]);
    trusted.external_agents.insert(
        "c-claude".into(),
        ExternalAgentRow {
            name: "Claude".into(),
            full_trust: true,
        },
    );
    let (before, report, did) = shout_as(&claude(), &[], trusted);
    before.unwrap();
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    assert!(sent(&did));
}

/// 嵌套：她跑的一条自动化里 `automation.run` 一键喊话——发起方一路带下去，照样被她那一行拒（交回给外面那段程序的原因写“发起这次
/// 运行的她”，不是“你”）；玩家按热键跑的外面那条里再跑，照旧发。
#[test]
fn a_shout_run_from_inside_her_run_is_still_hers() {
    let outer = Caller::automation("auto-outer", Author::Player);
    let hers = [run(
        "run-1",
        Some("auto-outer"),
        RunStatus::Running,
        initiators_of(&Caller::companion(), &[]),
    )];
    let (before, report, did) = shout_as(&outer, &hers, she_may_not_chat());
    let refused = before.unwrap_err();
    assert!(
        refused.contains("发起这次运行的她那一行不允许"),
        "{refused}"
    );
    assert!(
        said_why(&report, &did).contains("权限里没允许她发到游戏聊天（她运行的自动化也照这一条），可以在「设置 → 权限」她那一节的「按工具单独设置」里改")
    );
    let pressed = [run(
        "run-1",
        Some("auto-outer"),
        RunStatus::Running,
        initiators_of(&Caller::Player, &[]),
    )];
    let (before, report, did) = shout_as(&outer, &pressed, she_may_not_chat());
    before.unwrap();
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    assert!(sent(&did));
}

/// 两边取严：她那一行允许、作者（英雄联盟带的自动化那一行）没打开“发到游戏聊天” → 拒（原因是作者那一行）；作者允许、她那一行
/// 先问 → 拒；两个发起方一个禁止一个先问 → 原因照禁止的那一个。
#[test]
fn the_stricter_row_wins() {
    let author_off = table_with(Some(false), &[(output::GAME_CHAT, Rule::Allow)]);
    let (before, report, did) = shout_as(&Caller::companion(), &[], author_off);
    before.unwrap();
    let why = said_why(&report, &did);
    assert!(why.contains("带的自动化没打开“发到游戏聊天”"), "{why}");
    let she_asks = table_with(Some(true), &[(output::GAME_CHAT, Rule::Ask)]);
    let (before, report, did) = shout_as(&Caller::companion(), &[], she_asks);
    assert!(before.is_err());
    let why = said_why(&report, &did);
    assert!(
        why.contains(
            "权限里她发到游戏聊天要先问（她运行的自动化也照这一条），运行到一半没法问，这次没做，可以在「设置 → 权限」她那一节的「按工具单独设置」里改成允许"
        ),
        "{why}"
    );
    // 两个发起方：她禁止（2）、外部 Agent 先问（1）→ 照禁止的说，顺序不影响
    for both in [
        [Caller::companion(), claude()],
        [claude(), Caller::companion()],
    ] {
        let reason = initiator_gate(&she_may_not_chat(), &both, output::GAME_CHAT).unwrap_err();
        assert!(
            reason.contains("权限里没允许她发到游戏聊天（她运行的自动化也照这一条），可以在「设置 → 权限」她那一节的「按工具单独设置」里改"),
            "{reason}"
        );
    }
}

/// 第一档输出（说一句、一行字、弹幕、卡片、问玩家、画标注）不受发起方影响：她那一行把它们都设成禁止，她跑的程序照样说、照样放。
#[test]
fn first_tier_outputs_are_not_checked_against_the_initiator() {
    let hers: Vec<(&str, Rule)> = kotone_core::permissions::FIRST_TIER_OUTPUTS
        .iter()
        .map(|o| (*o, Rule::Deny))
        .collect();
    let table = table_with(None, &hers);
    for output in kotone_core::permissions::FIRST_TIER_OUTPUTS {
        initiator_gate(&table, &[Caller::companion(), claude()], output)
            .unwrap_or_else(|e| panic!("{output}：{e}"));
    }
    let source = "say('对面大龙刷新了')\nline('小龙 5:00')";
    let host = Host::new(
        source,
        Caller::automation("auto-1", Author::Player),
        initiators_of(&Caller::companion(), &[]),
        table,
    );
    let report = host.go(source);
    assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
    assert_eq!(
        host.did(),
        [
            Did::Said("对面大龙刷新了".into()),
            Did::Line("小龙 5:00".into())
        ]
    );
}

/// 第二档的另外两样：说到游戏语音里照她直接调 `game_voice.say` 的样子（默认要先问 → 跑到一半不说；她那一行设成允许才说）；叫伙伴：
/// 她发起的叫的就是她自己（只认玩家按名字设的规则），外部 Agent 发起的默认先问 → 不叫。没有发起方（热键、事件）的都不管。
#[test]
fn game_voice_and_ask_follow_the_initiator_too() {
    let her = [Caller::companion()];
    let reason = initiator_gate(
        &table_with(None, &[]),
        &her,
        kotone_core::permissions::OUTPUT_GAME_VOICE,
    )
    .unwrap_err();
    assert!(
        reason.contains("权限里她说到游戏语音里要先问（她运行的自动化也照这一条），运行到一半没法问，这次没做，可以在「设置 → 权限」她那一节的「按工具单独设置」里改成允许"),
        "{reason}"
    );
    initiator_gate(
        &table_with(None, &[("game-voice.say", Rule::Allow)]),
        &her,
        kotone_core::permissions::OUTPUT_GAME_VOICE,
    )
    .unwrap();
    initiator_gate(&table_with(None, &[]), &her, output::ASK).unwrap();
    let reason = initiator_gate(
        &table_with(None, &[(output::ASK, Rule::Deny)]),
        &her,
        output::ASK,
    )
    .unwrap_err();
    assert!(
        reason.ends_with("权限里给她设了不许叫她的规则（她运行的自动化也照这条），可以在「设置 → 权限」她那一节的「按工具单独设置」里改"),
        "{reason}"
    );
    let reason = initiator_gate(&table_with(None, &[]), &[claude()], output::ASK).unwrap_err();
    assert!(
        !reason.contains("你那一行"),
        "跑的时候的原因不说“你”：{reason}"
    );
    assert!(
        reason.contains("权限里外部 Agent「Claude」叫她要先问（它运行的自动化也一样），运行到一半没法问，这次没做，可以在「设置 → 权限」的「外部 Agent」那一节里把这条连接设成完全信任"),
        "{reason}"
    );
    for output in kotone_core::permissions::SECOND_TIER_OUTPUTS {
        initiator_gate(&she_may_not_chat(), &[], output).unwrap();
    }
}

/// 安排前那一道（[`super::initiators_checked`]，真的 `schedule` 调它）：只有调的是一段程序（程序里再 `automation.run`）才去拿执行
/// 记录（第二批审查：以前每次安排都把全部执行记录复制一份）；没有发起方的不查、直接放行。
#[test]
fn checking_before_scheduling_reads_runs_only_for_nested_runs() {
    let reads = std::cell::Cell::new(0);
    let running = || {
        reads.set(reads.get() + 1);
        vec![run(
            "run-1",
            Some("auto-outer"),
            RunStatus::Running,
            vec![Caller::companion()],
        )]
    };
    let chat = "chat('gg')";
    // 她、外部 Agent、玩家、地基：不读执行记录
    for caller in [
        Caller::companion(),
        claude(),
        Caller::Player,
        Caller::Kotone,
    ] {
        let _ = super::initiators_checked(&caller, running, &table_with(None, &[]), chat);
    }
    assert_eq!(reads.get(), 0);
    // 没有发起方：她那一行禁止也放行（不关她的事）
    assert!(
        super::initiators_checked(&Caller::Player, running, &she_may_not_chat(), chat)
            .unwrap()
            .is_empty()
    );
    // 程序里再跑：读一次，带上外面那次的发起方，照她那一行拒
    let outer = Caller::automation("auto-outer", Author::Player);
    let refused =
        super::initiators_checked(&outer, running, &she_may_not_chat(), chat).unwrap_err();
    assert_eq!(reads.get(), 1);
    assert!(refused.starts_with(PERMISSION_DENIED), "{refused}");
    assert_eq!(
        super::initiators_checked(&outer, running, &table_with(None, &[]), chat).unwrap(),
        [Caller::companion()]
    );
}

/// 真宿主的每个入口都过发起方那一道（第二批审查：别的测试都用假宿主，删掉真宿主里的检查没有测试会挂）。真宿主要 AppHandle、
/// 这里起不来，所以照源码查：`DesktopHost` 的 `chat_receipt`（发到游戏聊天）、`tool`（说到游戏语音里、`game_chat.send`）、
/// `ask_checked`（叫她）带着这一次的发起方判；`schedule` 安排前调 [`super::initiators_checked`]。
#[test]
fn the_real_host_checks_the_initiators_at_every_entry() {
    fn body<'a>(source: &'a str, signature: &str) -> &'a str {
        let start = source
            .find(signature)
            .unwrap_or_else(|| panic!("找不到 {signature}"));
        let rest = &source[start + signature.len()..];
        let end = ["\n    fn ", "\nfn ", "\npub fn ", "\npub(crate) fn "]
            .iter()
            .filter_map(|next| rest.find(next))
            .min()
            .unwrap_or(rest.len());
        &rest[..end]
    }
    let program = include_str!("program.rs");
    let chat = body(program, "    fn chat_receipt(");
    assert!(
        chat.contains("output_gate_now(")
            && chat.contains("&self.action.initiators")
            && chat.contains("output::GAME_CHAT"),
        "chat_receipt 不过发起方那一道了"
    );
    let tool = body(program, "    fn tool(");
    for output in ["OUTPUT_GAME_VOICE", "output::GAME_CHAT"] {
        assert!(
            tool.contains("output_gate_now(")
                && tool.contains("&self.action.initiators")
                && tool.contains(output),
            "tool 不过发起方那一道了：{output}"
        );
    }
    let ask = body(program, "    fn ask_checked(");
    assert!(
        ask.contains("initiator_gate(")
            && ask.contains("&self.action.initiators")
            && ask.contains("output::ASK"),
        "ask_checked 不过发起方那一道了"
    );
    let schedule = body(include_str!("dispatch.rs"), "\nfn schedule(");
    assert!(
        schedule.contains("initiators_checked("),
        "schedule 安排前不查发起方了"
    );
}

/// 她现在是只读模式挡下来的（第三批复审）：说法指到她那一节的「权限模式」，不是「按工具单独设置」。
#[test]
fn a_read_only_refusal_points_at_her_permission_mode() {
    let mut table = table_with(None, &[]);
    table.companion.mode = kotone_core::permissions::Mode::ReadOnly;
    let reason = initiator_gate(&table, &[Caller::companion()], output::GAME_CHAT).unwrap_err();
    assert!(
        reason.ends_with(
            "权限里她现在是只读模式，不能发到游戏聊天（她运行的自动化也一样），可以在「设置 → 权限」她那一节的「权限模式」里改"
        ),
        "{reason}"
    );
}
