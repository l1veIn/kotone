//! 第 4 步 8b-3（ADR 068“推送怎么拆”，英雄联盟第 2 小期的第三份）的验收（Rust 这一半）：英雄联盟的四条一键喊话（ADR 041 第 3 期，
//! 以前是清单 `[[commands]]` 的热键预设，调 `lol.shout`）成了插件自带的四条自动化（`plugins/lol/automations/shout-*.luau`）：
//! 热键触发（按一下），程序里用只读的 `lol.shout_text` 拿几行、`chat()` 发到队伍聊天。这里照启动时那样读它带的自动化、记成实例
//! （8d-2b 以前从旧插件表读；8d-2b 英雄联盟搬上插件桥，从插件桥的宿主读，[`super::bundled::tests::builtin_bundles_for`]）；真的脚本引擎跑真的程序；`tool()`
//! 先过和真宿主同一道判断（[`program_tool`]，真的权限规矩），交回的几行是假的（`lol.shout_text` 本身由插件的测试查：和
//! `lol.shout` 同一套几行、不写玩家名、一个字都不发）；`chat()`、她说的话、弹幕是假的（只记下来）。不碰真的客户端、不发任何输入。
//!
//! 绑在旧命令上的键改绑过来（只一次）在 `plugins::lol` 的测试里查（[`crate::plugins::lol::move_shout_hotkeys_in`]）。

use std::sync::{Arc, Mutex};

use kotone_core::catalog::{Author, Caller};
use kotone_core::hotkey_custom::CustomState;
use kotone_core::hotkey_hold::{Press, ThisKey};
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_script::library::{Automation, AutomationLibrary, ProgramUses};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

use super::program::program_tool;
use super::ToolRules;

const LOL: &str = kotone_plugin_lol::ID;

/// 四条一键喊话：（文件名，名字，what，side）。文件名就是以前命令的 id，实例 id（`lol.<文件名>`）就是以前命令的完整名。
const SHOUTS: [(&str, &str, &str, &str); 4] = [
    ("shout-enemy-flash", "喊对面闪现", "flash", "enemy"),
    ("shout-enemy-records", "喊对面战绩", "records", "enemy"),
    ("shout-ally-records", "喊我方战绩", "records", "ally"),
    ("shout-premade", "喊开黑情况", "premade", "all"),
];

fn instance(name: &str) -> String {
    format!("{LOL}.{name}")
}

/// 权限表里英雄联盟那一行：Kotone 自己带的（第二档默认开），工具是插件的。`game_chat`：第二档里“发到游戏聊天”这一项
/// （None = 没动过，照默认）。
fn table_with(game_chat: Option<bool>) -> Table {
    let lol = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
    let mut row = PluginAutomations {
        name: lol.name.clone(),
        builtin: true,
        declared_tools: super::bundled::declared_tools(&lol),
        ..PluginAutomations::default()
    };
    if let Some(on) = game_chat {
        row.outputs
            .insert(kotone_core::catalog::output::GAME_CHAT.into(), on);
    }
    let mut table = Table::default();
    table.plugin_automations.insert(LOL.into(), row);
    table
}

fn table() -> Table {
    table_with(None)
}

/// 照启动时那样：英雄联盟带的自动化记成实例（8d-2b 起从插件桥的宿主读）。
fn synced(library: &AutomationLibrary, settings: &Settings) {
    let bundles = super::bundled::tests::builtin_bundles_for(settings, &table());
    library.set_bundles(bundles).unwrap();
}

fn program(automation: &Automation) -> String {
    let full = super::automation_json(automation, true);
    full["action"]["source"].as_str().unwrap().to_string()
}

struct Rig {
    _home: tempfile::TempDir,
    library: AutomationLibrary,
}

/// 英雄联盟开着（v0.2 起默认关，由引导按需开启）。
fn lol_on() -> Settings {
    let mut settings = Settings::default();
    settings.plugins.entry(LOL.into()).or_default().enabled = Some(true);
    settings
}

fn rig() -> Rig {
    let home = tempfile::tempdir().unwrap();
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    synced(&library, &lol_on());
    Rig {
        _home: home,
        library,
    }
}

impl Rig {
    fn auto(&self, name: &str) -> Automation {
        self.library.get(&instance(name)).expect("记成了实例")
    }
}

// ---------------------------------------------------------------- 假宿主：交回几行、记下发了什么

/// 记下来的一样。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Did {
    Tool(String, Value),
    /// 发到游戏聊天：（字，频道）。
    Chat(String, Option<String>),
    Said(String),
    Danmaku(String),
}

pub(super) struct ShoutHost {
    rules: ToolRules,
    called: Vec<String>,
    /// `lol.shout_text` 交回的（Err = 插件说没成）。
    reply: Result<Value, String>,
    /// `chat()` 的回执（Err = 没发出去）。
    sent: Result<(), String>,
    did: Mutex<Vec<Did>>,
}

impl ShoutHost {
    pub(super) fn new(automation: &Automation, reply: Result<Value, String>) -> Arc<Self> {
        Self::with(automation, reply, Ok(()), lol_on())
    }

    fn with(
        automation: &Automation,
        reply: Result<Value, String>,
        sent: Result<(), String>,
        settings: Settings,
    ) -> Arc<Self> {
        let source = program(automation);
        Arc::new(Self {
            rules: ToolRules::of(settings).for_plugin(LOL, table()),
            called: kotone_script::library::tools_called(&source).unwrap(),
            reply,
            sent,
            did: Mutex::default(),
        })
    }

    /// 照热键触发那样跑一次（参数 = 实例现在的值）。
    pub(super) fn press(self: &Arc<Self>, automation: &Automation) -> Vec<Did> {
        let args: Map<String, Value> = automation
            .instance
            .as_ref()
            .map(|i| i.values.clone())
            .unwrap_or_default();
        let report = kotone_script::run_with_args(
            &program(automation),
            &args,
            self.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        );
        assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
        self.did.lock().unwrap().clone()
    }
}

impl ScriptHost for ShoutHost {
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
    fn chat_receipt(&self, text: &str, channel: Option<&str>) -> Result<Value, String> {
        self.did
            .lock()
            .unwrap()
            .push(Did::Chat(text.to_string(), channel.map(str::to_string)));
        // 和真宿主一样：没发出去是 Err（程序里 `raise = false` 时变成 {ok = false, reason}）
        self.sent.clone().map(|()| {
            json!({"ok": true, "game": {"id": "lol", "name": "英雄联盟"},
                   "channel": {"id": "team", "name": "队伍"}, "route": "keys"})
        })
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
        self.did.lock().unwrap().push(Did::Said(say.text.clone()));
        Ok(())
    }
    fn danmaku(&self, text: &str) -> Result<(), String> {
        self.did
            .lock()
            .unwrap()
            .push(Did::Danmaku(text.to_string()));
        Ok(())
    }
    fn card(&self, _: &Card) -> Result<(), String> {
        Err("一键喊话不放卡片".into())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        unreachable!("一键喊话不叫她")
    }
    fn this_key(&self) -> Option<ThisKey> {
        Some(ThisKey::pressed_now(Press::Tap))
    }
    fn tool(&self, name: &str, args: &Value) -> Result<ToolReply, String> {
        // 存下的自动化：没有要玩家确认过的工具（`Some(空)`）；真的权限规矩
        program_tool(&self.called, &self.rules, name, Some(&Default::default()))?;
        self.did
            .lock()
            .unwrap()
            .push(Did::Tool(name.to_string(), args.clone()));
        Ok(match &self.reply {
            Ok(value) => ToolReply::Value(value.clone()),
            Err(why) => ToolReply::Failed(why.clone()),
        })
    }
}

fn lines_reply(lines: &[&str]) -> Result<Value, String> {
    Ok(json!({"status": "ok", "lines": lines, "text": lines.join(" / ")}))
}

// ---------------------------------------------------------------- 验收

/// 四条都是英雄联盟带的、默认开、热键触发（按一下，没有新装默认键：以前的预设也没有默认键）；名字照以前的命令；程序只调
/// `lol.shout_text`（不调会打字的 `lol.shout`）、用到游戏窗口（`chat()`）。
#[test]
fn the_four_shouts_are_bundled_hotkey_automations_on_by_default() {
    let rig = rig();
    for (stem, name, _, _) in SHOUTS {
        let auto = rig.auto(stem);
        assert_eq!(auto.id, format!("lol.{stem}"));
        assert_eq!(auto.name, name);
        let view = auto.instance.as_ref().unwrap();
        assert!(view.enabled && view.default_enabled, "{stem} 默认开");
        assert!(view.blocked.is_none(), "{stem}");
        let hotkey = view.hotkey.as_ref().expect("热键触发");
        assert_eq!(hotkey.press, kotone_script::bundled::Press::Tap, "{stem}");
        assert_eq!(hotkey.default_key, None, "{stem} 没有默认键");
        assert!(
            auto.on.is_none() && auto.schedule.is_none(),
            "{stem} 只由热键触发"
        );
        let source = program(&auto);
        let called = kotone_script::library::tools_called(&source).unwrap();
        assert_eq!(called, ["lol.shout_text"], "{stem}");
        assert!(ProgramUses::of(&source).window, "{stem} 发聊天用到游戏窗口");
    }
}

/// 按一下：用以前那条命令的参数调 `lol.shout_text`，把几行（一行一条）发到队伍聊天；发出去了弹幕一行“「名字」：发了：……”
/// （和以前的预设弹的那一行一样：工具回的结果第一行，最多 60 个字）。不说话、不放卡片。
#[test]
fn a_press_sends_the_lines_to_team_chat() {
    let rig = rig();
    for (stem, name, what, side) in SHOUTS {
        let auto = rig.auto(stem);
        let host = ShoutHost::new(&auto, lines_reply(&["岩雀 闪现 12:30 好", "卡牌 没带闪"]));
        let did = host.press(&auto);
        assert_eq!(
            did,
            [
                Did::Tool("lol.shout_text".into(), json!({"what": what, "side": side})),
                Did::Chat(
                    "岩雀 闪现 12:30 好\n卡牌 没带闪".into(),
                    Some("team".into())
                ),
                Did::Danmaku(format!(
                    "「{name}」：发了：岩雀 闪现 12:30 好 / 卡牌 没带闪"
                )),
            ],
            "{stem}"
        );
    }
    // 弹幕那一行最多 60 个字，多出来的换成“…”
    let auto = rig.auto("shout-enemy-records");
    let long: Vec<String> = (0..5)
        .map(|i| format!("第{i}个 钻石二 近 20 局 12 胜 8 负 KDA 3.1"))
        .collect();
    let refs: Vec<&str> = long.iter().map(String::as_str).collect();
    let did = ShoutHost::new(&auto, lines_reply(&refs)).press(&auto);
    let Some(Did::Danmaku(line)) = did.last() else {
        panic!("{did:?}")
    };
    let shown = line.strip_prefix("「喊对面战绩」：").unwrap();
    assert_eq!(shown.chars().count(), 61, "{shown}");
    assert!(
        shown.starts_with("发了：第0个") && shown.ends_with('…'),
        "{shown}"
    );
}

/// 没成：插件说没东西可喊（不在对局里、读客户端数据关着……）就不发，说一句原因；发不出去（游戏不在前台、聊天关着）说一句
/// 原因。以前预设没成也是她说一句“「名字」没成：原因”。
#[test]
fn failures_say_why_and_send_nothing_more() {
    let rig = rig();
    let auto = rig.auto("shout-enemy-flash");
    let asked = Did::Tool(
        "lol.shout_text".into(),
        json!({"what": "flash", "side": "enemy"}),
    );
    let did = ShoutHost::new(&auto, Err("英雄联盟没开：这次没发".into())).press(&auto);
    assert_eq!(
        did,
        [
            asked.clone(),
            Did::Said("「喊对面闪现」没成：英雄联盟没开：这次没发".into())
        ]
    );
    let did = ShoutHost::new(&auto, lines_reply(&[])).press(&auto);
    assert_eq!(
        did,
        [
            asked,
            Did::Said("「喊对面闪现」没成：这次没有能喊的".into())
        ]
    );
    let did = ShoutHost::with(
        &auto,
        lines_reply(&["岩雀 闪现 12:30 好"]),
        Err("游戏不在前台".into()),
        lol_on(),
    )
    .press(&auto);
    assert_eq!(did.len(), 3, "{did:?}");
    assert!(matches!(&did[1], Did::Chat(_, Some(c)) if c == "team"));
    assert_eq!(did[2], Did::Said("「喊对面闪现」没成：游戏不在前台".into()));
}

/// 热键能不能按（`hotkeys::automation_state_in`，和「设置 → 热键」那一行同一份）：默认能按；这一条在「自动化」页关了、插件关着
/// 都不登记、不占键（键照常给游戏）；“读客户端数据”关着也不登记，热键页那一行写要打开它（`lol.shout_text` 要它；和以前的预设
/// 一样写原因，8b-3 审查）。
#[test]
fn the_key_works_only_while_the_instance_and_plugin_are_on() {
    let rig = rig();
    let state = |settings: &Settings, automation: &Automation| {
        let rules = ToolRules::of(settings.clone()).for_plugin(LOL, table());
        super::hotkeys::automation_state_in(&rules, automation)
    };
    let on = lol_on();
    for (stem, ..) in SHOUTS {
        let auto = rig.auto(stem);
        assert_eq!(state(&on, &auto), CustomState::Ready, "{stem}");
        let disabled = rig
            .library
            .set_instance(&auto.id, Some(false), None)
            .unwrap();
        assert_eq!(state(&on, &disabled), CustomState::Off, "{stem} 关了");
        rig.library
            .set_instance(&auto.id, Some(true), None)
            .unwrap();
    }
    let mut client_off = lol_on();
    client_off
        .plugins
        .entry(LOL.into())
        .or_default()
        .sources
        .insert("client".into(), false);
    let CustomState::Blocked(why) = state(&client_off, &rig.auto("shout-premade")) else {
        panic!("“读客户端数据”关着：按不了、写原因")
    };
    assert!(
        why.contains("「喊开黑情况」")
            && why.contains("lol.shout_text")
            && why.contains("“读客户端数据”"),
        "{why}"
    );
    let mut denied = lol_on();
    denied
        .agent
        .permissions
        .rules
        .insert("lol.shout_text".into(), kotone_core::agent::Rule::Deny);
    // 插件带的自动化调插件自己声明的工具照插件那一行（ADR 067），不看伙伴那边对这个工具的规则：设成禁止也照样能按。以前
    // `lol.shout` 设成每次问 / 禁止、喊话键按不了的，升级时搬过来的几条先关着（`plugins::lol::move_shout_hotkeys_in`）
    assert_eq!(
        state(&denied, &rig.auto("shout-premade")),
        CustomState::Ready
    );
    // 插件关着：实例标“插件关着”，热键不登记
    let mut plugin_off = Settings::default();
    plugin_off.plugins.entry(LOL.into()).or_default().enabled = Some(false);
    synced(&rig.library, &plugin_off);
    let off = rig.auto("shout-enemy-flash");
    let listed = super::automation_json(&off, false);
    assert_eq!(listed["instance"]["blocked"], "pluginOff", "{listed}");
    assert_eq!(state(&plugin_off, &off), CustomState::Off);
}

/// 第二档“发到游戏聊天”（ADR 067）：英雄联盟是 Kotone 自己带的，默认开——绑过键的升级以后照旧发；玩家在「设置 → 权限」里把
/// 英雄联盟的“发到游戏聊天”关了，`chat()` 拒（程序拿到 `{ok = false}`，说一句原因）。
#[test]
fn game_chat_follows_the_plugins_second_tier() {
    let rig = rig();
    for (stem, ..) in SHOUTS {
        let auto = rig.auto(stem);
        let caller = Caller::automation(auto.id.clone(), Author::Plugin { id: LOL.into() });
        for output in [
            kotone_core::catalog::output::GAME_CHAT,
            kotone_core::catalog::output::SAY,
            kotone_core::catalog::output::DANMAKU,
        ] {
            super::grants::gate(&table(), &caller, output)
                .unwrap_or_else(|e| panic!("{stem} {output}：{e}"));
        }
        let refused = super::grants::gate(
            &table_with(Some(false)),
            &caller,
            kotone_core::catalog::output::GAME_CHAT,
        )
        .unwrap_err();
        assert!(!refused.is_empty(), "{stem}");
        super::grants::gate(
            &table_with(Some(true)),
            &caller,
            kotone_core::catalog::output::GAME_CHAT,
        )
        .unwrap();
    }
}

/// 热键按下时安排（`prepare`，和真的热键触发同一道）：不算“玩家自己的语音输入”，`chat()` 照“替你发”绑前台的游戏窗口——前台是
/// Kotone 自己就不安排（以前的预设经发到游戏聊天的入口，前台不是游戏 / 客户端也不发）。绑窗口还要这个游戏允许自动化输入
/// （`computer::input_allowed`）：这一道是新的——以前的预设走 `lol.shout`，不看这个开关；升级时搬了键的、英雄联盟设成不允许的记一笔
/// （`plugins::lol::move_shout_hotkeys_in`）。
///
/// 第 4 步 8d-2b（8b-3 交接的“上插件桥以后要重看”）：英雄联盟搬上插件桥，成了插件宿主里进程内的插件（以前在旧插件表里，所以不算
/// 玩家自己的语音输入）。照最保守的“替你发”不变：玩家自己的语音输入只认内置插件表登记的（`PLAYERS_VOICE`，语音输入），这里锁住
/// （待玩家定：要不要让一键喊话也照语音输入的规矩发）。
#[test]
fn a_press_binds_the_game_window_in_front() {
    let rig = rig();
    // 照启动时那样给权限表记英雄联盟那一行（Kotone 自己带的、它的工具）：安排时照存着的表判（8d-2b 起读插件桥宿主里的插件时记，
    // 上面 `rig.auto` 读过了）
    let auto = rig.auto("shout-enemy-flash");
    let caller = Caller::automation(auto.id.clone(), Author::Plugin { id: LOL.into() });
    assert!(
        super::grants::kotone_own_in(Some(super::bundled::tests::builtin_host()), &caller),
        "搬上插件桥以后是进程内的插件"
    );
    assert!(
        !super::grants::speaks_as_player(&caller),
        "一键喊话不算玩家自己的语音输入"
    );
    let source = program(&auto);
    let prepare = |foreground: &dyn Fn() -> Result<
        (
            kotone_script::runs::RunTarget,
            kotone_core::tools::WindowInfo,
        ),
        String,
    >| {
        super::prepare(
            super::ProgramRequest {
                name: &auto.name,
                source: &source,
                automation_id: Some(auto.id.clone()),
                args: Map::new(),
            },
            Some(&auto.confirmed),
            super::Cause::hotkey(ThisKey::pressed_now(Press::Tap)),
            &caller,
            true,
            ToolRules::of(lol_on()).for_plugin(LOL, table()),
            &table(),
            foreground,
        )
    };
    let refused =
        prepare(&|| Err("前台是 Kotone 自己的窗口：请先切到游戏再启动自动化".to_string()))
            .unwrap_err();
    assert!(refused.contains("先切到游戏"), "{refused}");
    assert!(
        !super::program::players_voice(
            super::grants::kotone_own_in(Some(super::bundled::tests::builtin_host()), &caller)
                && super::grants::speaks_as_player(&caller),
            true
        ),
        "进程内的英雄联盟按热键：照旧不照玩家自己的语音输入发"
    );
}

// ---------------------------------------------------------------- 升级：rc.17 的配置照启动的顺序走一遍（8b-3 审查）

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const RC17: &str = "config-0.2.0-rc.17-full.json";

fn rc17() -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(std::path::Path::new(FIXTURES).join(RC17)).unwrap(),
    )
    .unwrap()
}

/// 启动一次以后的样子。
struct Upgraded {
    repo: kotone_core::settings::SettingsRepository,
    library: AutomationLibrary,
    notes: Vec<String>,
}

impl Upgraded {
    fn bindings(&self) -> Vec<Value> {
        self.repo
            .snapshot()
            .hotkeys
            .bindings
            .into_iter()
            .map(|b| b.0)
            .collect()
    }

    fn enabled(&self, stem: &str) -> bool {
        self.library
            .get(&instance(stem))
            .unwrap()
            .instance
            .unwrap()
            .enabled
    }
}

/// 照 `lib.rs` 启动的顺序走一遍（不起窗口、不登记热键；配置、自动化库都在 `home` 里）：读配置 + 英雄联盟的设置升级 → 热键只剩
/// 两种（`two_kinds_of_hotkeys`，地基的 `hotkey_bind::upgrade_on_start`）→ 以前内置的自动化处理一次（`retire_builtins`）→ 插件带的
/// 自动化记成实例（`bundled::refresh_keyed`，插件桥的宿主）→ 实例记下以后的钩子搬喊话键（`plugins::lol::move_shout_hotkeys_in`）。
///
/// ADR 072 的升级入口（权限恢复默认、备份）还没做：做的时候把它照真的顺序放进这里——[`a_refused_shout_tool_in_an_rc_17_config_turns_the_shouts_off`]
/// 过不了就是恢复默认跑到了搬键前面（交接给 8d / 072）。
fn upgrade_from(home: &std::path::Path, config: Option<&Value>) -> Upgraded {
    let path = home.join("config.json");
    if let Some(config) = config {
        std::fs::write(&path, config.to_string()).unwrap();
    }
    let loaded = kotone_core::settings::load_from_with_diagnostic(&path);
    assert_eq!(loaded.warning, None, "夹具读得懂");
    let mut settings = loaded.settings;
    let mut notes: Vec<String> = crate::plugins::lol::upgrade(&mut settings)
        .1
        .into_iter()
        .map(String::from)
        .collect();
    // 8d-2b：搬上插件桥的那一段（设置换成清单第 1 版、偏好写进插件数据目录，都在 `home` 里）
    notes.extend(
        crate::plugins::lol::upgrade_to_bridge(&mut settings, home)
            .1
            .into_iter()
            .map(String::from),
    );
    let repo = kotone_core::settings::SettingsRepository::new_at(
        Arc::new(std::sync::RwLock::new(settings)),
        path,
    );
    repo.update(|_| Ok(())).unwrap();
    let library = AutomationLibrary::open(home.join("automations.json")).unwrap();
    // 热键只剩两种
    let settings = repo.snapshot();
    let catalog = crate::foundation::hotkey_bind::catalog(&settings);
    let program =
        |tool: &str| crate::foundation::hotkey_bind::program_kind(&settings, &catalog, tool);
    if let Some(up) = kotone_script::upgrade::two_kinds_of_hotkeys(
        &settings.hotkeys,
        &program,
        &|id| library.get(id).is_some(),
        1,
    ) {
        library.adopt_upgraded(up.automations).unwrap();
        repo.update(|next| {
            next.hotkeys.bindings = up.bindings.clone();
            next.sync_hotkey_mirrors();
            Ok(())
        })
        .unwrap();
        notes.extend(up.notes.into_iter().map(String::from));
    }
    // 以前内置的自动化
    let settings = repo.snapshot();
    let bundles = super::bundled::builtin_bridge_bundles(&settings);
    let on_a_hotkey = |id: &str| super::bound_to_a_hotkey(&settings, id);
    let plugins: Vec<&str> = bundles.iter().map(|b| b.plugin.as_str()).collect();
    let context = kotone_script::upgrade::RetireContext {
        bundles: &bundles,
        plugins: &plugins,
        on_a_hotkey: &on_a_hotkey,
    };
    if let Some(done) = library
        .retire_builtins(&|id, before| kotone_script::upgrade::retire_builtin(id, before, &context))
        .unwrap()
    {
        notes.extend(
            kotone_script::upgrade::retire_notes(&done, &bundles)
                .into_iter()
                .map(String::from),
        );
    }
    // 插件带的自动化记成实例（8d-2b 起英雄联盟在插件桥的宿主里）
    let host = super::bundled::tests::builtin_host();
    super::bundled::refresh_keyed(
        Some(host),
        &library,
        &|| repo.snapshot(),
        &|s| super::bundled::tests::events(host, s),
        &|| {},
    )
    .unwrap();
    // 搬喊话键
    let moved = crate::plugins::lol::move_shout_hotkeys_in(&repo, &library, &Table::default());
    notes.extend(moved.notes.into_iter().map(String::from));
    Upgraded {
        repo,
        library,
        notes,
    }
}

/// 验收（ADR 072 搬迁表“英雄联盟一键喊话的键”，rc.17 什么都用的配置）：绑在“喊对面闪现”上的 F7（只在英雄联盟里）走完整条
/// 启动链以后是运行同名自动化、按一下，键和 `when` 照旧、补了 id；别的热键一条不动；记一笔；这条能按（热键页那一行没有原因）。
/// 再启动一次什么都不改。
#[test]
fn an_rc_17_config_moves_its_shout_key_through_the_startup_chain() {
    let home = tempfile::tempdir().unwrap();
    let fixture = rc17();
    let before: Vec<Value> = fixture["hotkeys"]["bindings"].as_array().unwrap().clone();
    let at = before
        .iter()
        .position(|b| b["command"] == instance("shout-enemy-flash"))
        .expect("夹具里绑着喊对面闪现");
    let up = upgrade_from(home.path(), Some(&fixture));
    let after = up.bindings();
    assert_eq!(after.len(), before.len(), "{after:?}");
    let moved = &after[at];
    assert_eq!(moved["key"], "F7");
    assert_eq!(moved["automation"], instance("shout-enemy-flash"));
    assert_eq!(moved["press"], "tap");
    assert_eq!(moved["when"], "game:lol");
    assert!(moved.get("command").is_none());
    assert!(moved["id"].as_str().is_some_and(|id| !id.is_empty()));
    for (i, (old, new)) in before.iter().zip(&after).enumerate() {
        if i != at {
            assert_eq!(old, new, "别的热键不动");
        }
    }
    let notes = up.notes.join("\n");
    assert!(
        notes.contains("“喊对面闪现”") && notes.contains("键 F7 照旧能按"),
        "{notes}"
    );
    assert!(up.enabled("shout-enemy-flash"));
    let settings = up.repo.snapshot();
    settings.hotkeys.validate_custom().unwrap();
    let rules = ToolRules::of(settings).for_plugin(LOL, table());
    assert_eq!(
        super::hotkeys::automation_state_in(
            &rules,
            &up.library.get(&instance("shout-enemy-flash")).unwrap()
        ),
        CustomState::Ready
    );
    // 再启动一次
    drop(up);
    let again = upgrade_from(home.path(), None);
    assert!(again.notes.is_empty(), "{:?}", again.notes);
    assert_eq!(again.bindings(), after);
}

/// rc.17 里直接绑在 `lol.shout` 上的“调一个工具”热键（带 `side` / `channel` 参数；一条在热键上确认过，一条没有）：走完启动链照旧
/// 是调 `lol.shout` 的热键、照旧能按（8d-2b 搬上插件桥以后清单不给自动化，照旧留在热键的目录里，审查后改的：
/// `plugins::host::builtin::KEPT_FOR_OLD_HOTKEYS`）；ADR 072“程序里调不了的工具照旧留着能按”：确认过的那条去掉确认、记一笔，
/// 没确认的原样；不变成自动化；再启动一次什么都不改。
#[test]
fn an_rc_17_hotkey_bound_straight_to_lol_shout_still_works() {
    let home = tempfile::tempdir().unwrap();
    let mut fixture = rc17();
    let bindings = fixture["hotkeys"]["bindings"].as_array_mut().unwrap();
    bindings.push(json!({
        "key": "F8", "id": "s1", "label": "喊我方战绩到全部", "when": "game:lol",
        "tool": "lol.shout", "args": {"what": "records", "side": "ally", "channel": "all"},
        "confirmed": true
    }));
    bindings.push(json!({
        "key": "F10", "id": "s2", "when": "game:lol",
        "tool": "lol.shout", "args": {"what": "flash", "side": "enemy", "channel": "team"}
    }));
    let up = upgrade_from(home.path(), Some(&fixture));
    let after = up.bindings();
    let find = |id: &str| {
        after
            .iter()
            .find(|b| b["id"] == id)
            .unwrap_or_else(|| panic!("{id} 还在：{after:?}"))
            .clone()
    };
    let confirmed = find("s1");
    assert_eq!(confirmed["tool"], "lol.shout");
    assert_eq!(
        confirmed["args"],
        json!({"what": "records", "side": "ally", "channel": "all"})
    );
    assert_eq!(confirmed["key"], "F8");
    assert_eq!(confirmed["when"], "game:lol");
    assert!(confirmed.get("confirmed").is_none(), "热键上的确认去掉");
    assert!(confirmed.get("automation").is_none(), "不变成自动化");
    let plain = find("s2");
    assert_eq!(
        plain,
        json!({
            "key": "F10", "id": "s2", "when": "game:lol",
            "tool": "lol.shout", "args": {"what": "flash", "side": "enemy", "channel": "team"}
        }),
        "没确认的原样"
    );
    assert!(up.library.get("hotkey-s1").is_none());
    assert!(up.library.get("hotkey-s2").is_none());
    let notes = up.notes.join("\n");
    assert!(
        notes.contains("热键「F8」调用 lol.shout：程序里调不了，照旧能按"),
        "{notes}"
    );
    // 能按：热键页那一行没有原因（不说“没有 lol.shout 这个工具”）
    let settings = up.repo.snapshot();
    settings.hotkeys.validate_custom().unwrap();
    let catalog = crate::foundation::hotkey_bind::catalog(&settings);
    for id in ["s1", "s2"] {
        let binding = settings
            .hotkeys
            .bindings
            .iter()
            .find(|b| b.id() == Some(id))
            .unwrap();
        assert_eq!(
            crate::foundation::hotkey_bind::state(&settings, &catalog, binding),
            CustomState::Ready,
            "{id}"
        );
    }
    // 程序里照旧调不了，原因照旧
    assert!(matches!(
        ToolRules::of(settings.clone()).state("lol.shout", None),
        super::ToolState::Blocked(reason) if reason.contains("会往游戏里打字或按键，程序里不能调")
    ));
    // 再启动一次
    drop(up);
    let again = upgrade_from(home.path(), None);
    assert!(again.notes.is_empty(), "{:?}", again.notes);
    assert_eq!(again.bindings(), after);
}

/// rc.17 里把 `lol.shout` 设成了禁止：走完启动链四条都关着（她喊不了的照旧喊不了）、记一笔。这是“搬键在权限恢复默认之前”的那道
/// 锁：ADR 072 的升级入口放进 [`upgrade_from`] 以后它还得过。
#[test]
fn a_refused_shout_tool_in_an_rc_17_config_turns_the_shouts_off() {
    let home = tempfile::tempdir().unwrap();
    let mut fixture = rc17();
    fixture["agent"]["permissions"]["rules"]["lol.shout"] = json!("deny");
    let up = upgrade_from(home.path(), Some(&fixture));
    for (stem, ..) in SHOUTS {
        assert!(!up.enabled(stem), "{stem}");
    }
    let notes = up.notes.join("\n");
    assert!(notes.contains("lol.shout 设成了每次问或禁止"), "{notes}");
    assert!(up
        .bindings()
        .iter()
        .any(|b| b["automation"] == instance("shout-enemy-flash")));
}

/// 旧喊话键和别的热键撞了（rc.17 的设置页存不下这样的表，手改过的配置才有：这里让“喊开黑情况”也绑 Ctrl+1，和快捷指令“看小地图”
/// 一样）：照搬（以前就是这个键），搬完热键页照样标红（和之前比多出来的冲突就是它）；自己加的热键的规矩过得了，不会每次启动搬不成。
#[test]
fn a_taken_shout_key_still_moves_and_shows_as_a_conflict() {
    let home = tempfile::tempdir().unwrap();
    let mut fixture = rc17();
    fixture["hotkeys"]["bindings"]
        .as_array_mut()
        .unwrap()
        .push(json!({"command": instance("shout-premade"), "key": "Ctrl+1"}));
    let up = upgrade_from(home.path(), Some(&fixture));
    let after = up.repo.snapshot();
    after.hotkeys.validate_custom().unwrap();
    let premade = after
        .hotkeys
        .bindings
        .iter()
        .position(|b| b.0["automation"] == instance("shout-premade"))
        .expect("照搬");
    assert_eq!(after.hotkeys.bindings[premade].0["key"], "Ctrl+1");
    let mut without = after.clone();
    without.hotkeys.bindings.remove(premade);
    without.sync_hotkey_mirrors();
    assert!(
        crate::foundation::hotkey_table_cmd::new_conflict(&without, &after, &[]).is_some(),
        "热键页标红"
    );
    assert!(up.notes.join("\n").contains("“喊开黑情况”"));
}
