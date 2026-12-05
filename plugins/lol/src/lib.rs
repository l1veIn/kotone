//! 英雄联盟插件（ADR 035、036、038）：像 LeagueAkari 那样查这局 10 个人的战绩、记对面的召唤师技能；
//! 把选英雄、进加载、对局里的事报成 `lol.*` 事件（游戏中心 ADR 069 第 4 期删了，事件直接上总线，插件自带的自动化用）。
//! 插件只说“是什么”（数字、出处），谁是突破口这类评价归她（ADR 043 D2）。
//!
//! - [`client`]：数据开关“读客户端数据”（`client`）背后的东西：本机的客户端接口（LCU）和局内接口，
//!   战绩、技能计时，都是纯函数加一个只连 127.0.0.1 的 HTTP 客户端；
//! - [`tools`]：给她和页面的工具（名字、说明、参数）；
//! - [`pages`]：页面的数据（这局、战绩、单局详情，照 MCP Apps 的 `structuredContent`）；
//! - [`stats`]：数据开关“用网上的统计”（`stats`）背后的东西：腾讯 101、aramhex-data、外号和名字表，
//!   以及 OP.GG（`opgg`，默认开，按需请求、最多 2 个并发）；工具在 `stats_tools.rs`，页面上每块数据一个来源标签
//!   （ADR 043 D8，`lol.source` 记住玩家换的来源）；
//! - [`watcher`]：后台每 2 秒看一次客户端（进加载界面就查战绩、报 `lol.loading` 和局内的事），以及工具的实现；
//! - [`pushes`]：选英雄、海克斯三选一、对局中的提醒报的事（ADR 043 D7，原来的两个覆盖层；第 4 步 8b 起推送都删了，卡片、说的话在
//!   自带的自动化 `automations/*.luau` 里；开局战绩、这局总结、今天的状态的事实在 `watcher/auto_cards.rs`）；
//! - [`app`]：做成 MCP App 的页面（`app/` 里独立的 HTML，ADR 039 D5），Kotone 和外部宿主显示同一份；
//! - [`chat`]：发到游戏（ADR 041 D3，数据开关“在客户端里发聊天” `chat`）：客户端在前台时（选英雄、房间里）经客户端的
//!   聊天接口发，不按键；
//! - 一键喊话（ADR 041 第 3 期，`watcher/shout.rs`）：`lol.shout` 现生成几行（对面闪现、战绩、开黑），经宿主交给本体唯一的
//!   发话入口（`Host::send_to_game`），她用它；第 4 步 8b-3 起四条热键预设是自带的自动化（`automations/shout-*.luau`，热键触发），
//!   用只读的 `lol.shout_text` 拿几行、程序自己 `chat()` 发（同一个入口）。清单里没有 `[[commands]]` 了。
//!
//! 插件的代码只经自己的宿主接口（[`host::Host`]）用宿主；进程和命令行（[`system`]）、OP.GG 的 MCP 客户端
//! （[`stats::opgg_client`]）、日志（[`log`]）、日期都在插件自己的 src/ 里（第 4 步 8d-1，ADR 068）。
//!
//! 第 4 步 8d-2b（ADR 068 英雄联盟上桥第 3 份）：只走插件桥——0.2 清单（[`MANIFEST`]，`plugin.toml`）和插件桥入口（[`plugin`]，
//! 外壳用 [`server_switched`] 交进玩家现在的数据开关）；旧插件表那一层（旧清单、旧契约的实现）删了，插件只依赖 `kotone-plugin`。

use std::sync::{Arc, Mutex, OnceLock};

pub mod app;
pub mod card_summary;
pub mod chat;
pub mod client;
pub mod control;
#[cfg(test)]
mod event_catalog_tests;
/// 插件用到的宿主（插件自己的接口，第 4 步 8d-1）。
pub mod host;
/// 插件的日志（第 4 步 8d-1）。
pub mod log;
/// 局内的事报给总线前过的一道（总线每个来源每秒 20 件，ADR 068 第 8a 期）。
pub mod pacer;
pub mod pages;
/// 插件桥上跑的那一份（第 4 步 8d-2a 写好，8d-2b 外壳接上）。
pub mod plugin;
mod pushes;
/// 测试用：对局中的提醒一份一份地看、过 [`pacer::Pacer`]（外壳的总线回放，ADR 068 第 8a 期）。
#[cfg(any(test, feature = "test-support"))]
pub mod replay;
/// 测试用：插件自己算的本地日期（外壳的测试拿它和 Kotone 给 DeepSeek 的日期对拍，第 4 步 8d-2b 从插件搬过去）。
#[cfg(feature = "test-support")]
pub fn local_date_for_test(ms: i64) -> String {
    watcher::auto_cards::today::local_date(ms)
}
pub mod stats;
mod stats_tools;
/// 找客户端的进程、读它的命令行（第 4 步 8d-1 从 kotone-platform-windows 搬来）。
pub mod system;
/// 测试用的宿主和本机客户端（走真实流程的测试，ADR 068 第 8a 期审查后）。
#[cfg(test)]
mod test_host;
/// 测试用（第 4 步 8d-3）：本机的假接口、连着它的插件（插件自己的测试、外壳的状态表端到端）。
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod tools;
/// 设置升级到 0.2 清单的第 1 版（第 4 步 8d-2a）。
pub mod upgrade;
mod watcher;

pub use chat::SOURCE_CHAT;
pub use control::SOURCE_CONTROL;
pub use plugin::{server, server_switched, server_with, Processes, Switch};
pub use stats_tools::{SOURCE_OPGG, SOURCE_STATS};
pub use watcher::{loading_event, SOURCE_CLIENT};

/// 插件 id（清单的 `id`；外壳那边的升级、测试照它，本体不写游戏 id）。
pub const ID: &str = "lol";

/// 0.2 清单（插件桥那一份读它；外壳照它装）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 给她的玩法说明（清单 0.1 的 `[agent]`，0.2 起是技能 `skills/lol/SKILL.md`）。
pub const SKILLS: &[(&str, &str)] = &[("lol", include_str!("../skills/lol/SKILL.md"))];

/// 清单、自带的自动化里给玩家看的字的翻译（中文原文 → 译文，照 CS2 / 原神；第 4 步 8e 起就在标准的 `messages/en.json`，以前在
/// `messages/bridge/en.json`）。页面上的字是 App 自己的（`app/messages/<语言>.json`，`plugin_lol_*` 键，打进 App；外壳不再编它）。
pub const MESSAGES: &[(&str, &str)] = &[("en", include_str!("../messages/en.json"))];

/// 插件管的游戏（游戏库的游戏 id）：和清单的 `games` 一样（第 4 步 9e-1，测试对着）。9e-1 审查：产品代码里已经没人用它（宿主照
/// 清单认），只留给插件和外壳的测试对齐游戏 id。
pub const GAMES: &[&str] = &["lol"];

/// 聊天页最上面的「准备好了吗」（ADR 051，LoL happy path）里给这个插件一行：插件开着、读客户端（[`SOURCE_CLIENT`]）开着才算好。
/// 外壳的内置插件表照引用（`ready_source`，第 4 步 9e-1 审查：以前外壳的表里写死）；要不要进清单待玩家定。
pub const READY_SOURCE: Option<&str> = Some(SOURCE_CLIENT);

/// 她的工具清单里这个插件的工具归哪一组（kotone-agent 的组 id，`tools.find` 按组找）：“游戏”。外壳的内置插件表照引用
/// （`tool_group`，第 4 步 9e-1 以前 kotone-agent 按插件 id 认）；要不要进清单待玩家定。
pub const TOOL_GROUP: Option<&str> = Some("game");

/// 学过做法的项目（清单 0.1 的 `[[references]]`，0.2 清单里没有这一节：外壳照它在插件信息里列出来）。（名字，地址）
pub const REFERENCES: &[(&str, &str)] = &[
    ("LeagueAkari", "https://github.com/LeagueAkari/LeagueAkari"),
    ("aramhex", "https://github.com/czgreat/aramhex"),
];

/// 旧插件表的页面地址 → 0.2 的（外壳照它改她 `ui.open` 的、热键里记着的、以前对话里卡片记着的地址；照 CS2 / 原神）。旧的设置页
/// （`ui://kotone/lol/settings`，[`pages::PAGE_SETTINGS`]）不在这里：它不是 App，0.2 起插件的设置照清单 `[settings]` 画在插件页的
/// “设置”里。App 里“去设置”的链接、她 `ui.open` 它、热键打开它都是同一个地址，宿主认得（`ui://kotone/<插件>/settings`）、
/// 打开插件页的设置（第 4 步 8d-2b 审查：以前落到首页）。
pub const OLD_PAGES: &[(&str, &str)] = &[
    ("ui://kotone/lol/home", "ui://lol/home"),
    ("ui://kotone/lol/match", "ui://lol/match"),
    ("ui://kotone/lol/player", "ui://lol/player"),
    ("ui://kotone/lol/game", "ui://lol/game"),
    ("ui://kotone/lol/champion", "ui://lol/champion"),
    ("ui://kotone/lol/tier", "ui://lol/tier"),
    (
        "ui://kotone/lol/champ-select",
        "ui://lol/cards/champ-select",
    ),
    (
        "ui://kotone/lol/augment-pick",
        "ui://lol/cards/augment-pick",
    ),
    ("ui://kotone/lol/augment-ocr", "ui://lol/cards/augment-ocr"),
    ("ui://kotone/lol/today", "ui://lol/cards/today"),
    ("ui://kotone/lol/enemy-build", "ui://lol/cards/enemy-build"),
];

/// 自带的自动化（`automations/*.luau`；外壳的内置插件表交给插件桥的宿主，文件名带后缀，和别的内置插件一样——宿主只认
/// `.luau` 的文件；第 4 步 8d-2b 以前旧插件表交的是不带后缀的文件名）。
pub const AUTOMATIONS: &[(&str, &str)] = &[
    (
        "game-end-cheer.luau",
        include_str!("../automations/game-end-cheer.luau"),
    ),
    (
        "scout-on-loading.luau",
        include_str!("../automations/scout-on-loading.luau"),
    ),
    // ADR 068 第 8b-1 期：对局中的六条推送换成的自带自动化（插件只报事实，说法在这几个文件里）
    (
        "enemy-ult.luau",
        include_str!("../automations/enemy-ult.luau"),
    ),
    (
        "enemy-item.luau",
        include_str!("../automations/enemy-item.luau"),
    ),
    (
        "spell-ready.luau",
        include_str!("../automations/spell-ready.luau"),
    ),
    (
        "objective.luau",
        include_str!("../automations/objective.luau"),
    ),
    (
        "enemies-down.luau",
        include_str!("../automations/enemies-down.luau"),
    ),
    (
        "my-death.luau",
        include_str!("../automations/my-death.luau"),
    ),
    // ADR 068 第 8b-2 期：五条卡片推送换成的自带自动化（卡片只带 {kind, key}，页面用 lol.card 取数据；三选一的卡片带事实）
    ("opening.luau", include_str!("../automations/opening.luau")),
    ("summary.luau", include_str!("../automations/summary.luau")),
    ("today.luau", include_str!("../automations/today.luau")),
    (
        "champ-select.luau",
        include_str!("../automations/champ-select.luau"),
    ),
    (
        "augment-pick.luau",
        include_str!("../automations/augment-pick.luau"),
    ),
    // ADR 068 第 8b-3 期：四条一键喊话（以前清单 `[[commands]]` 的热键预设）换成的自带自动化：热键触发，lol.shout_text 拿几行、
    // chat() 发到队伍聊天。实例 id（`lol.<文件名>`）和以前命令的完整名一样，外壳升级时把绑在旧命令上的键改绑过来
    (
        "shout-enemy-flash.luau",
        include_str!("../automations/shout-enemy-flash.luau"),
    ),
    (
        "shout-enemy-records.luau",
        include_str!("../automations/shout-enemy-records.luau"),
    ),
    (
        "shout-ally-records.luau",
        include_str!("../automations/shout-ally-records.luau"),
    ),
    (
        "shout-premade.luau",
        include_str!("../automations/shout-premade.luau"),
    ),
];

/// 8a 起报得更多的两种事件（ADR 068 第 8a 期）。第 4 步 8b-1 升级时给订阅它们的玩家自动化记一笔（外壳的
/// `automation::upgrade_library`，ADR 072）：触发条件只能写“这几个字段等于这些值”，写不出“自己，或者对面且到了 6 / 11 / 16 级”，
/// 所以不改触发、把照以前范围的做法写进那一笔。
///
/// 玩家自己写的自动化的程序只拿得到**声明过的参数**（事件里同名的字段填进去，`kotone_script::library::event_args`），拿不到
/// 事件的别的字段（8b-1 审查）：所以那一笔先说加哪几个参数，再说程序开头加的那一句。
pub struct Widened {
    /// 事件。
    pub event: &'static str,
    /// 多了什么。
    pub more: &'static str,
    /// 要先加的参数：（名字，类型——自动化编辑里的“开关”是 `boolean`、“文字”是 `text`）。名字和事件的字段同名（snake_case）。
    pub params: &'static [(&'static str, &'static str)],
    /// 照以前的范围在程序开头加的那一句。
    pub guard: &'static str,
}

pub const WIDENED_EVENTS: &[Widened] = &[
    Widened {
        event: "lol.level",
        more: "以前只报你自己升级、对面到 6 / 11 / 16 级，现在对面每升一级、队友到关键等级也报",
        params: &[("me", "boolean"), ("team", "text"), ("level_mark", "boolean")],
        guard: "if not (args.me == true or (args.team == \"enemy\" and args.level_mark == true)) then return end",
    },
    Widened {
        event: "lol.item",
        more: "以前只报你自己和对面的成装，现在队友的成装、关键装备（复活甲、中娅、水银……）、第一次有重伤也报",
        params: &[("completed", "boolean"), ("me", "boolean"), ("team", "text")],
        guard: "if not (args.completed == true and (args.me == true or args.team == \"enemy\")) then return end",
    },
];

/// 英雄联盟插件。状态（连着的客户端、这局的人和战绩、技能记录）都在内存里，这局结束清掉技能记录。
#[derive(Default)]
pub struct LolPlugin {
    state: Arc<Mutex<watcher::State>>,
    /// 网上的统计（第一次用时按宿主给的目录建）。
    stats: OnceLock<stats::Stats>,
    /// 四张大卡片的快照（第一次用时按宿主给的目录建，`watcher/card_store.rs`）。
    cards: OnceLock<Arc<watcher::card_store::CardStore>>,
    /// 选英雄、海克斯三选一现在的样子（ADR 043 D7；第 4 步 8b-2 起只报事件，ADR 068）。
    pushes: Arc<Mutex<pushes::PushState>>,
    /// 操作客户端（自动接受、自动选 / 禁）做过什么。
    control: Mutex<control::ControlState>,
    /// 局内接口换成这个（测试用本机的假接口，[`plugin::server_for_test`]）；None = 照常（`KOTONE_LOL_LIVE` 或游戏的 2999 端口）。
    live: Option<client::Live>,
    /// 状态表里现在有一份快照（写过、还没清空；第 4 步 8d-3 审查）：拿着状态的锁改（[`watcher::state_table`]）。数据开关关了、
    /// 客户端放掉了而宿主没清空时，状态表那个循环照它补写一份空的，不留旧的对局。
    table_written: std::sync::atomic::AtomicBool,
    /// 测试用：状态表手动一拍一拍地走（[`testing::StateTicks`]），不按真的 1 秒。
    #[cfg(any(test, feature = "test-support"))]
    manual_ticks: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
}

impl LolPlugin {
    pub fn new() -> Self {
        Self::default()
    }

    /// 测试用：局内接口连 `live`（本机的假接口）。
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_live(live: client::Live) -> Self {
        Self {
            live: Some(live),
            ..Self::default()
        }
    }

    /// 测试用：状态表不按真的 1 秒走，测试每调一次 [`testing::StateTicks::tick`] 走一拍（要在插件起来以前调）。
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn manual_state_ticks(&self) -> testing::StateTicks {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        *self.manual_ticks.lock().unwrap() = Some(rx);
        testing::StateTicks(tx)
    }
}

/// 测试用：0.2 清单里登记的一种事（字段是 JSON Schema 的 `properties`、要的数据开关）。以前各处测试查旧清单的 `events`
/// （`data`、`needs`），第 4 步 8d-2b 旧清单删了，改查这个（同样两样）。
#[cfg(test)]
pub(crate) struct EventSpec {
    pub data: serde_json::Map<String, serde_json::Value>,
    pub needs: Vec<String>,
}

/// 测试用：0.2 清单里登记的 `kind`（没登记是 None）。
#[cfg(test)]
pub(crate) fn event_spec(kind: &str) -> Option<EventSpec> {
    let m = plugin::manifest();
    let e = m.events.iter().find(|e| e.name == kind)?;
    Some(EventSpec {
        data: e.schema["properties"]
            .as_object()
            .cloned()
            .unwrap_or_default(),
        needs: e.needs.clone(),
    })
}

/// 测试用：旧地址（`ui://kotone/lol/<页面>`）在 0.2 清单里是哪个页面或卡片的地址（照 [`OLD_PAGES`]；清单里有才给）。
#[cfg(test)]
pub(crate) fn moved_page(old: &str) -> Option<&'static str> {
    let new = OLD_PAGES.iter().find(|(o, _)| *o == old)?.1;
    plugin::manifest().ui_uris().contains(&new).then_some(new)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// 0.2 清单（第 4 步 8d-2b 起唯一的一份；以前这里查旧清单 `src/legacy/plugin-0.1.toml`，随旧插件表那一层删了，同样几样改查
    /// 0.2 清单）：id、“读客户端数据”默认开带风险、“在客户端里发聊天”默认开带风险（选人阶段经客户端发的方法在
    /// `plugin/tests.rs` 查）；四条一键喊话是自带的自动化（ADR 068 第 8b-3 期，以前清单 `[[commands]]` 的热键预设，0.2 清单没有
    /// 这一节）。
    #[test]
    fn manifest_and_tools_agree() {
        let m = plugin::manifest();
        assert_eq!(m.id, "lol");
        assert_eq!(m.id, ID);
        assert_eq!(GAMES, ["lol"]);
        // 第 4 步 9e-1：清单的 `games` 和它一样（外壳照清单认）
        assert_eq!(m.all_games(), GAMES);
        let source = |id: &str| m.sources.iter().find(|s| s.id == id);
        assert!(source(SOURCE_CLIENT).is_some_and(|s| s.enabled_by_default && !s.risk.is_empty()));
        assert!(source(SOURCE_CHAT)
            .is_some_and(|s| s.enabled_by_default && s.risk.contains("issues/480")));
        // 一键喊话（ADR 041 第 3 期的四条预设；ADR 068 第 8b-3 期起是自带的自动化）：文件名就是以前命令的 id，名字照旧；按一下
        // （热键触发、不听），用只读的 lol.shout_text 拿以前同样参数的几行、chat() 发队伍频道
        let presets: Vec<(&str, String, String, String)> = AUTOMATIONS
            .iter()
            .filter(|(file, _)| file.starts_with("shout-"))
            .map(|(file, text)| {
                let stem = file.strip_suffix(".luau").unwrap();
                let quoted = |prefix: &str| -> String {
                    let at = text
                        .find(prefix)
                        .unwrap_or_else(|| panic!("{stem}: {prefix}"));
                    let rest = &text[at + prefix.len()..];
                    rest[..rest.find('"').unwrap()].to_string()
                };
                assert!(text.contains("\nhotkey = { press = \"tap\" }\n"), "{stem}");
                assert!(text.contains("\ndefault_enabled = true\n"), "{stem}");
                assert!(text.contains("{ channel = \"team\""), "{stem}");
                assert!(
                    !text.contains("lol.shout\""),
                    "{stem} 不调会打字的 lol.shout"
                );
                let (what, side) = (quoted("what = \""), quoted("side = \""));
                assert!(
                    watcher::shout_args_ok(&serde_json::json!({"what": what, "side": side})),
                    "{stem} 的参数 lol.shout_text 认不得"
                );
                assert!(text.contains(&format!(
                    "tool(\"{}\", {{ what = \"{what}\", side = \"{side}\" }})",
                    tools::TOOL_SHOUT_TEXT
                )));
                (stem, quoted("\nname = \""), what, side)
            })
            .collect();
        let s = |v: &str| v.to_string();
        assert_eq!(
            presets,
            [
                ("shout-enemy-flash", s("喊对面闪现"), s("flash"), s("enemy")),
                (
                    "shout-enemy-records",
                    s("喊对面战绩"),
                    s("records"),
                    s("enemy")
                ),
                (
                    "shout-ally-records",
                    s("喊我方战绩"),
                    s("records"),
                    s("ally")
                ),
                ("shout-premade", s("喊开黑情况"), s("premade"), s("all")),
            ]
        );
    }

    /// 风险和许可（ADR 043 D8）：Riot 关于海克斯胜率的规定照原文写在“用网上的统计”的风险里；许可证要求的署名、
    /// 答应过 OP.GG 的用法、图片的出处、Riot 的声明都在 `[[notices]]` 里。
    /// 第 4 步 9e-1 审查：本体 `ui.open` 的说明不再举英雄联盟的页面（游戏的东西不进本体），她靠这个插件的 SKILL.md 的“页面”
    /// 一节知道有哪几页、参数怎么写。清单里每一页都要写在那里（加了页面忘了写，她就打不开）。
    #[test]
    fn every_page_is_in_the_skill() {
        let m = plugin::manifest();
        let (_, skill) = SKILLS.iter().find(|(name, _)| *name == "lol").unwrap();
        let pages = skill
            .split("\n## 页面")
            .nth(1)
            .expect("SKILL.md 要有“页面”一节");
        assert!(!m.pages.is_empty());
        for page in &m.pages {
            assert!(
                pages.contains(&format!("`{}`", page.uri)),
                "SKILL.md 的“页面”里没有 {}",
                page.uri
            );
        }
    }

    #[test]
    fn risks_and_notices_cover_what_we_promised() {
        let m = plugin::manifest();
        let risk = |id: &str| m.sources.iter().find(|s| s.id == id).unwrap().risk.clone();
        let riot_rule = "“Products cannot display win rates for Augments or Arena Mode items. \
                         This applies to all websites, applications and overlays.”";
        assert!(risk(SOURCE_STATS).contains(riot_rule));
        assert!(risk(SOURCE_CONTROL).contains("LeagueAkari/issues/523"));
        assert!(risk(SOURCE_OPGG).contains("opgg-mcp/issues/26"));
        let ids: Vec<&str> = m.notices.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["aramhex-data", "opgg", "images", "riot"]);
        assert!(m.notices[0].body.contains("CC BY-NC 4.0"));
        assert!(m.notices[1]
            .links
            .iter()
            .any(|l| l.ends_with("opgg-mcp/issues/26")));
        assert!(m.notices[3].body.contains("Legal Jibber Jabber"));
    }

    /// App 的文字（app/messages/<语言>.json）和清单一致：名字、说明、开关的名字和风险提示、许可和出处（中文）；英文也都有。
    #[test]
    fn messages_match_the_manifest() {
        let zh: serde_json::Map<String, Value> =
            serde_json::from_str(include_str!("../app/messages/zh-CN.json")).unwrap();
        let en: serde_json::Map<String, Value> =
            serde_json::from_str(include_str!("../app/messages/en.json")).unwrap();
        let m = plugin::manifest();
        let mut expect = vec![
            ("plugin_lol_name".to_string(), m.name.clone()),
            ("plugin_lol_description".to_string(), m.description.clone()),
        ];
        for s in &m.sources {
            expect.push((format!("plugin_lol_source_{}_name", s.id), s.name.clone()));
            expect.push((
                format!("plugin_lol_source_{}_desc", s.id),
                s.description.clone(),
            ));
            expect.push((format!("plugin_lol_source_{}_risk", s.id), s.risk.clone()));
        }
        // 许可和出处（ADR 043 D8）：“风险和许可”弹窗照这几条画
        for n in &m.notices {
            let id = n.id.replace('-', "_");
            expect.push((format!("plugin_lol_notice_{id}_title"), n.title.clone()));
            expect.push((format!("plugin_lol_notice_{id}_body"), n.body.clone()));
        }
        for (key, text) in expect {
            assert_eq!(
                zh.get(&key).and_then(Value::as_str),
                Some(text.as_str()),
                "{key}"
            );
            assert!(
                en.get(&key)
                    .and_then(Value::as_str)
                    .is_some_and(|t| !t.is_empty()),
                "en {key}"
            );
        }
        for key in zh.keys() {
            assert!(
                key.starts_with("plugin_lol_"),
                "插件的文案要以 plugin_lol_ 开头：{key}"
            );
            assert!(
                !key.starts_with("plugin_lol_push_"),
                "推送的文案删了：{key}"
            );
            assert!(
                !key.starts_with("plugin_lol_command_"),
                "热键预设的文案删了：{key}"
            );
            assert!(en.contains_key(key), "en 缺 {key}");
        }
    }
}
