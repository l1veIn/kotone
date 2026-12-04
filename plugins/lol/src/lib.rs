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
//! （[`stats::opgg_client`]）、日志（[`log`]）、日期都在插件自己的 src/ 里（第 4 步 8d-1，ADR 068）。还在旧插件表里的那一层
//! （旧契约 `kotone_plugin_api::Plugin` 的实现、包旧宿主）在 [`legacy`]，8d-2b 上插件桥时删。
//!
//! 第 4 步 8d-2a（ADR 068 英雄联盟上桥第 2 份）：0.2 清单（[`MANIFEST`]，`plugin.toml`）和插件桥入口（[`plugin`]，[`server`]）
//! 写好了，外壳 8d-2b 才接；在那之前 Kotone 照旧用旧清单（[`manifest`]，`src/legacy/plugin-0.1.toml`）和旧插件表。

use std::sync::{Arc, Mutex, OnceLock};

pub mod app;
pub mod chat;
pub mod client;
pub mod control;
#[cfg(test)]
mod event_catalog_tests;
/// 插件用到的宿主（插件自己的接口，第 4 步 8d-1）。
pub mod host;
/// 还在旧插件表里的那一层（8d-2b 删）。
mod legacy;
/// 插件的日志（第 4 步 8d-1）。
pub mod log;
/// 局内的事报给总线前过的一道（总线每个来源每秒 20 件，ADR 068 第 8a 期）。
pub mod pacer;
pub mod pages;
/// 插件桥上跑的那一份（第 4 步 8d-2a；外壳 8d-2b 才接）。
pub mod plugin;
mod pushes;
/// 测试用：对局中的提醒一份一份地看、过 [`pacer::Pacer`]（外壳的总线回放，ADR 068 第 8a 期）。
#[cfg(any(test, feature = "test-support"))]
pub mod replay;
pub mod stats;
mod stats_tools;
/// 找客户端的进程、读它的命令行（第 4 步 8d-1 从 kotone-platform-windows 搬来）。
pub mod system;
/// 测试用的宿主和本机客户端（走真实流程的测试，ADR 068 第 8a 期审查后）。
#[cfg(test)]
mod test_host;
pub mod tools;
/// 设置升级到 0.2 清单的第 1 版（第 4 步 8d-2a）。
pub mod upgrade;
mod watcher;

pub use chat::SOURCE_CHAT;
pub use control::SOURCE_CONTROL;
pub use legacy::manifest;
pub use plugin::{server, server_switched, server_with, Processes, Switch};
pub use stats_tools::{SOURCE_OPGG, SOURCE_STATS};
pub use watcher::{loading_event, SOURCE_CLIENT};

/// 插件 id（清单的 `id`；外壳那边的升级、测试照它，本体不写游戏 id）。
pub const ID: &str = "lol";

/// 0.2 清单（插件桥那一份读它；外壳 8d-2b 起照它装）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 给她的玩法说明（清单 0.1 的 `[agent]`，0.2 起是技能 `skills/lol/SKILL.md`）。
pub const SKILLS: &[(&str, &str)] = &[("lol", include_str!("../skills/lol/SKILL.md"))];

/// 清单、自带的自动化里给玩家看的字的翻译（中文原文 → 译文，照 CS2 / 原神；页面上的字在 `messages/<语言>.json`，前端用）。
pub const MESSAGES: &[(&str, &str)] = &[("en", include_str!("../messages/bridge/en.json"))];

/// 插件管的游戏（游戏配置 id）。
pub const GAMES: &[&str] = &["lol"];

/// 学过做法的项目（清单 0.1 的 `[[references]]`，0.2 清单里没有这一节：外壳 8d-2b 照它在插件页列出来）。（名字，地址）
pub const REFERENCES: &[(&str, &str)] = &[
    ("LeagueAkari", "https://github.com/LeagueAkari/LeagueAkari"),
    ("aramhex", "https://github.com/czgreat/aramhex"),
];

/// 旧插件表的页面地址 → 0.2 的（外壳 8d-2b 升级时照它改玩家存的卡片、侧栏、自动化里写的地址；照 CS2 / 原神）。旧的设置页
/// （`ui://kotone/lol/settings`）不在里面：0.2 起插件的设置照清单 `[settings]` 画，操作客户端的偏好在首页里。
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

/// 自带的自动化（`automations/*.luau`；旧插件表里经 `Plugin::automations` 交给宿主，[`legacy`]）。
pub const AUTOMATIONS: &[(&str, &str)] = &[
    (
        "game-end-cheer",
        include_str!("../automations/game-end-cheer.luau"),
    ),
    (
        "scout-on-loading",
        include_str!("../automations/scout-on-loading.luau"),
    ),
    // ADR 068 第 8b-1 期：对局中的六条推送换成的自带自动化（插件只报事实，说法在这几个文件里）
    ("enemy-ult", include_str!("../automations/enemy-ult.luau")),
    ("enemy-item", include_str!("../automations/enemy-item.luau")),
    (
        "spell-ready",
        include_str!("../automations/spell-ready.luau"),
    ),
    ("objective", include_str!("../automations/objective.luau")),
    (
        "enemies-down",
        include_str!("../automations/enemies-down.luau"),
    ),
    ("my-death", include_str!("../automations/my-death.luau")),
    // ADR 068 第 8b-2 期：五条卡片推送换成的自带自动化（卡片只带 {kind, key}，页面用 lol.card 取数据；三选一的卡片带事实）
    ("opening", include_str!("../automations/opening.luau")),
    ("summary", include_str!("../automations/summary.luau")),
    ("today", include_str!("../automations/today.luau")),
    (
        "champ-select",
        include_str!("../automations/champ-select.luau"),
    ),
    (
        "augment-pick",
        include_str!("../automations/augment-pick.luau"),
    ),
    // ADR 068 第 8b-3 期：四条一键喊话（以前清单 `[[commands]]` 的热键预设）换成的自带自动化：热键触发，lol.shout_text 拿几行、
    // chat() 发到队伍聊天。实例 id（`lol.<文件名>`）和以前命令的完整名一样，外壳升级时把绑在旧命令上的键改绑过来
    (
        "shout-enemy-flash",
        include_str!("../automations/shout-enemy-flash.luau"),
    ),
    (
        "shout-enemy-records",
        include_str!("../automations/shout-enemy-records.luau"),
    ),
    (
        "shout-ally-records",
        include_str!("../automations/shout-ally-records.luau"),
    ),
    (
        "shout-premade",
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
}

impl LolPlugin {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn manifest_and_tools_agree() {
        let m = manifest();
        assert_eq!(m.id, "lol");
        assert_eq!(m.id, ID);
        assert_eq!(m.games, ["lol"]);
        assert_eq!(m.adapter.as_deref(), Some("lol"));
        assert!(m
            .source(SOURCE_CLIENT)
            .is_some_and(|s| s.enabled_by_default && !s.risk.is_empty()));
        m.check_tools(&legacy::tool_specs()).unwrap();
        // 发到游戏（ADR 041 第 2 期）：只登记客户端，不登记游戏本身（对局里照旧是本体按键）；要“读客户端数据”和
        // “在客户端里发聊天”；后者默认开、带风险提示
        assert_eq!(m.send_to_game.len(), 1);
        let chat = &m.send_to_game[0];
        assert_eq!(chat.game, "lol");
        assert!(chat.covers(crate::client::CLIENT_PROCESS));
        assert!(!chat.covers(crate::client::GAME_PROCESS));
        assert_eq!(chat.needs, [SOURCE_CLIENT, SOURCE_CHAT]);
        assert!(m
            .source(SOURCE_CHAT)
            .is_some_and(|s| s.enabled_by_default && s.risk.contains("issues/480")));
        assert!(
            m.agent.rule.starts_with("- 英雄联盟") && m.agent.rule.ends_with("不发玩家名）。\n")
        );
        // 一键喊话（ADR 041 第 3 期的四条预设；ADR 068 第 8b-3 期起是自带的自动化，清单里没有 `[[commands]]` 了）：文件名就是以前
        // 命令的 id，名字照旧；按一下（热键触发、不听），用只读的 lol.shout_text 拿以前同样参数的几行、chat() 发队伍频道
        assert!(m.commands.is_empty(), "[[commands]] 删了（ADR 063 / 068）");
        let presets: Vec<(&str, String, String, String)> = AUTOMATIONS
            .iter()
            .filter(|(stem, _)| stem.starts_with("shout-"))
            .map(|(stem, text)| {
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
                (*stem, quoted("\nname = \""), what, side)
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
        assert!(
            !m.agent.rule.contains('\\'),
            "TOML 的续行没吃掉：{}",
            m.agent.rule
        );
    }

    /// 风险和许可（ADR 043 D8）：Riot 关于海克斯胜率的规定照原文写在“用网上的统计”的风险里；许可证要求的署名、
    /// 答应过 OP.GG 的用法、图片的出处、Riot 的声明都在 `[[notices]]` 里。
    #[test]
    fn risks_and_notices_cover_what_we_promised() {
        let m = manifest();
        let riot_rule = "“Products cannot display win rates for Augments or Arena Mode items. \
                         This applies to all websites, applications and overlays.”";
        assert!(m.source(SOURCE_STATS).unwrap().risk.contains(riot_rule));
        assert!(m
            .source(SOURCE_CONTROL)
            .unwrap()
            .risk
            .contains("LeagueAkari/issues/523"));
        assert!(m
            .source(SOURCE_OPGG)
            .unwrap()
            .risk
            .contains("opgg-mcp/issues/26"));
        let ids: Vec<&str> = m.notices.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["aramhex-data", "opgg", "images", "riot"]);
        assert!(m.notices[0].body.contains("CC BY-NC 4.0"));
        assert!(m.notices[1]
            .links
            .iter()
            .any(|l| l.ends_with("opgg-mcp/issues/26")));
        assert!(m.notices[3].body.contains("Legal Jibber Jabber"));
    }

    /// 界面上的文字（messages/<语言>.json）和清单一致：名字、说明、开关的名字和风险提示、许可和出处（中文）；英文也都有。
    #[test]
    fn messages_match_the_manifest() {
        let zh: serde_json::Map<String, Value> =
            serde_json::from_str(include_str!("../messages/zh-CN.json")).unwrap();
        let en: serde_json::Map<String, Value> =
            serde_json::from_str(include_str!("../messages/en.json")).unwrap();
        let m = manifest();
        let mut expect = vec![
            ("plugin_lol_name".to_string(), m.name.clone()),
            ("plugin_lol_description".to_string(), m.description.clone()),
        ];
        // 热键预设（`[[commands]]`）第 4 步 8b-3 删了（ADR 068：四条一键喊话成了自带的自动化，名字在 .luau 的说明里），文案也不留
        assert!(m.commands.is_empty(), "热键预设删了");
        // 内置推送（ADR 043 D4）第 4 步 8b 删光了（ADR 068“推送怎么拆”）：插件页「设置 → 推送」没有英雄联盟，文案也不留
        assert!(m.pushes.is_empty(), "推送都删了");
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
