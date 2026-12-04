//! 英雄联盟插件的工具（ADR 035 D2）：名字，和清单里放不下的几样标记。名字、说明、参数、谁看得到、影响、结果卡片在 0.2 清单
//! `plugin.toml` 的 `[[tools]]` 里（第 4 步 8d-2a 起；以前在这里的 `specs()`，旧插件表那一层照清单和下面几张表拼回旧契约的
//! 样子，[`crate::legacy`]）。实现在 [`crate::watcher`]。
//! 给她的工具都马上返回（主会话也有，ADR 029）；结果里有别人起的名字的（战绩、技能记录、网上的统计……）按不可信数据
//! 交给她。`lol.match` 只写英雄、不写玩家名，是可信的，还带一份给自动化程序的结构化数据（ADR 046 D8）。
//! 带结果卡片的（照 MCP Apps）：`lol.scout` → 这局，`lol.player` → 战绩，`lol.game`（只给页面）→ 单局详情，`lol.champion`、`lol.tier`。

pub const TOOL_MATCH: &str = "lol.match";
pub const TOOL_SPELL: &str = "lol.spell";
pub const TOOL_SCOUT: &str = "lol.scout";
pub const TOOL_PLAYER: &str = "lol.player";
/// 只给页面用：一局的详情。
pub const TOOL_GAME: &str = "lol.game";
/// 只给页面用：按客户端历史偏移翻页。
pub const TOOL_HISTORY: &str = "lol.history";
/// 网上的统计（数据开关 `stats`）：一个英雄、强度榜。
pub const TOOL_CHAMPION: &str = "lol.champion";
pub const TOOL_TIER: &str = "lol.tier";
/// 操作客户端（数据开关 `control`，默认关）。
pub const TOOL_CLIENT: &str = "lol.client";
/// 只给页面用：全部英雄的名字（设置里排自动选 / 禁的顺序）。
pub const TOOL_CHAMPIONS: &str = "lol.champions";
/// 一键喊话（ADR 041 第 3 期）：现生成几行、经本体的发话入口发到游戏聊天。给她，不给页面、不给程序（会往游戏里打字）。
pub const TOOL_SHOUT: &str = "lol.shout";
/// 一键喊话要喊的那几行（只读，不发；第 4 步 8b-3，ADR 068）：自带的四条“一键喊话”自动化先用它拿到几行，再用程序自己的
/// `chat()` 发到队伍聊天。给她和程序，不给页面。
pub const TOOL_SHOUT_TEXT: &str = "lol.shout_text";
/// 只给页面用：记下玩家给一块数据选的来源（点来源标签换的，ADR 043 D8），存在插件设置里。
pub const TOOL_SOURCE: &str = "lol.source";
/// 只给页面用：海克斯三选一要的本地文字识别模型，卡片上的“下载 / 不用”（ADR 043 D7）。
pub const TOOL_AUGMENT_OCR: &str = "lol.augment_ocr";
/// 只给页面用：选人卡片上的“一键导入”（符文页、出装方案、召唤师技能；要“操作客户端”开着，ADR 043 B 轮）。
pub const TOOL_IMPORT: &str = "lol.import";
/// 四张大卡片的数据（只读，只给自动化和页面，ADR 068 第 8a 期）。
pub const TOOL_CARD: &str = "lol.card";
/// 选人阶段经客户端发聊天（插件桥的方法工具，清单 `[[methods]] lol.chat_client`；谁都看不到，第 4 步 8d-2a）。
pub const TOOL_CHAT_SEND: &str = "lol.chat_send";
/// 只给页面：“操作客户端”的偏好（存插件数据目录的 `control.json`，第 4 步 8d-2a）。
pub const TOOL_CONTROL_GET: &str = "lol.control_get";
pub const TOOL_CONTROL_SET: &str = "lol.control_set";

/// 旧插件表里的工具（第 4 步 8d-2a 以前就有的，照这个顺序；旧那一层只列这些，[`crate::legacy`]，8d-2b 删）。
pub const OLD_TOOLS: &[&str] = &[
    TOOL_MATCH,
    TOOL_SPELL,
    TOOL_SCOUT,
    TOOL_PLAYER,
    TOOL_GAME,
    TOOL_HISTORY,
    TOOL_CHAMPION,
    TOOL_TIER,
    TOOL_CLIENT,
    TOOL_SHOUT,
    TOOL_SHOUT_TEXT,
    TOOL_CHAMPIONS,
    TOOL_SOURCE,
    TOOL_AUGMENT_OCR,
    TOOL_IMPORT,
    TOOL_CARD,
];

/// 结果里有别人写的字（玩家名、网上的统计）：按不可信数据交给她（清单 0.2 没有这一项，外壳的内置插件表照这里标）。
/// `lol.match`、`lol.shout_text` 不写玩家名，是可信的（自动化的程序拿得到字）。
pub const UNTRUSTED_TOOLS: &[&str] = &[
    TOOL_SPELL,
    TOOL_SCOUT,
    TOOL_PLAYER,
    TOOL_GAME,
    TOOL_HISTORY,
    TOOL_CHAMPION,
    TOOL_TIER,
    TOOL_CARD,
];

/// 要哪些数据开关开着（有一个关着，这个工具就不出现；清单 0.2 没有这一项）。没写的不要。
pub const TOOL_NEEDS: &[(&str, &[&str])] = &[
    (TOOL_MATCH, &["client"]),
    (TOOL_SPELL, &["client"]),
    (TOOL_SCOUT, &["client"]),
    (TOOL_PLAYER, &["client"]),
    (TOOL_GAME, &["client"]),
    (TOOL_HISTORY, &["client"]),
    (TOOL_CHAMPION, &["stats"]),
    (TOOL_TIER, &["stats"]),
    (TOOL_CLIENT, &["client", "control"]),
    (TOOL_SHOUT, &["client"]),
    (TOOL_SHOUT_TEXT, &["client"]),
    (TOOL_AUGMENT_OCR, &["stats"]),
    (TOOL_IMPORT, &["client", "control"]),
    (TOOL_CARD, &["client"]),
];

/// 副作用标记（权限界面、工具服务用；清单 0.2 只有影响分级）：动游戏客户端的默认先问玩家；一键喊话和 `game_chat.send` 一样
/// 标 `input`（默认允许，绑热键时不问）。
pub const SIDE_EFFECTS: &[(&str, &[&str])] = &[
    (TOOL_CLIENT, &["controls-game-client"]),
    (TOOL_SHOUT, &["input"]),
    (TOOL_IMPORT, &["controls-game-client"]),
    // 第 4 步 8d-2a 审查后：0.2 清单的 effect 要等于照这些标记算出来的档位（外壳内置插件表查）。
    // 下载本地文字识别模型（动本机；旧插件表里没标，算只读）
    (TOOL_AUGMENT_OCR, &["downloads-model"]),
    // 选人阶段经客户端发聊天：说给队友听（对外），照游戏语音 game-voice.say 的先例
    (TOOL_CHAT_SEND, &["speaks-to-teammates"]),
    // 改操作客户端的偏好（动本机：玩家的偏好）
    (TOOL_CONTROL_SET, &["writes-settings"]),
];

/// 不马上返回的：只给后台（ADR 029；给她的都马上返回，主会话也有）。
pub const BACKGROUND_ONLY: &[&str] = &[
    TOOL_GAME,
    TOOL_HISTORY,
    TOOL_CHAMPIONS,
    TOOL_SOURCE,
    TOOL_AUGMENT_OCR,
    TOOL_IMPORT,
    TOOL_CARD,
    TOOL_CHAT_SEND,
    TOOL_CONTROL_GET,
    TOOL_CONTROL_SET,
];

/// 这个工具要的数据开关（[`TOOL_NEEDS`]）。
pub fn needs(tool: &str) -> &'static [&'static str] {
    TOOL_NEEDS
        .iter()
        .find(|(name, _)| *name == tool)
        .map_or(&[], |(_, needs)| needs)
}

/// 这个工具的副作用标记（[`SIDE_EFFECTS`]）。
pub fn side_effects(tool: &str) -> &'static [&'static str] {
    SIDE_EFFECTS
        .iter()
        .find(|(name, _)| *name == tool)
        .map_or(&[], |(_, effects)| effects)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_for_her_and_the_pages() {
        // 旧插件表看到的工具（第 4 步 8d-2a 起由旧那一层照 0.2 清单和上面几张表拼出来）
        let specs = crate::legacy::tool_specs();
        let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                TOOL_MATCH,
                TOOL_SPELL,
                TOOL_SCOUT,
                TOOL_PLAYER,
                TOOL_GAME,
                TOOL_HISTORY,
                TOOL_CHAMPION,
                TOOL_TIER,
                TOOL_CLIENT,
                TOOL_SHOUT,
                TOOL_SHOUT_TEXT,
                TOOL_CHAMPIONS,
                TOOL_SOURCE,
                TOOL_AUGMENT_OCR,
                TOOL_IMPORT,
                TOOL_CARD
            ]
        );
        for s in &specs {
            assert_eq!(s.parameters["type"], "object");
            assert_eq!(
                s.for_app(),
                s.name != TOOL_SHOUT && s.name != TOOL_SHOUT_TEXT,
                "{}",
                s.name
            );
            let needs: &[&str] = match s.name.as_str() {
                TOOL_CHAMPION | TOOL_TIER | TOOL_AUGMENT_OCR => &["stats"],
                TOOL_CLIENT | TOOL_IMPORT => &["client", "control"],
                TOOL_CHAMPIONS | TOOL_SOURCE => &[],
                _ => &["client"],
            };
            assert_eq!(s.needs, needs, "{}", s.name);
            // 读到别人写的字的都按不可信数据；lol.match 不写玩家名（ADR 046 D8）
            let trusted = matches!(
                s.name.as_str(),
                TOOL_MATCH
                    | TOOL_CLIENT
                    | TOOL_CHAMPIONS
                    | TOOL_SHOUT
                    | TOOL_SHOUT_TEXT
                    | TOOL_SOURCE
                    | TOOL_AUGMENT_OCR
                    | TOOL_IMPORT
            );
            assert_eq!(s.untrusted, !trusted, "{}", s.name);
        }
        let client = specs.iter().find(|s| s.name == TOOL_CLIENT).unwrap();
        assert_eq!(
            client.side_effects,
            ["controls-game-client"],
            "默认先问玩家"
        );
        // 给她的都马上返回；单局详情和英雄列表只给页面
        for s in specs.iter().filter(|s| {
            !matches!(
                s.name.as_str(),
                TOOL_GAME
                    | TOOL_HISTORY
                    | TOOL_CHAMPIONS
                    | TOOL_SOURCE
                    | TOOL_AUGMENT_OCR
                    | TOOL_IMPORT
                    | TOOL_CARD
            )
        }) {
            assert!(s.instant && s.for_model(), "{}", s.name);
        }
        // 四张大卡片的数据（ADR 068 第 8a 期审查后）：只给页面（卡片的页面按 {kind, key} 自己取），她的清单里没有；只读
        let card = specs.iter().find(|s| s.name == TOOL_CARD).unwrap();
        assert!(!card.for_model() && card.for_app());
        assert!(card.side_effects.is_empty());
        // 一键喊话：和 game_chat.send 一样的副作用（默认允许，绑热键时不问）
        let shout = specs.iter().find(|s| s.name == TOOL_SHOUT).unwrap();
        assert_eq!(shout.side_effects, ["input"]);
        // 一键喊话要喊的几行（第 4 步 8b-3）：只读、可信（不写玩家名），给她和程序，不给页面
        let text = specs.iter().find(|s| s.name == TOOL_SHOUT_TEXT).unwrap();
        assert!(text.side_effects.is_empty() && !text.untrusted);
        assert!(text.for_model() && !text.for_app());
        let game = specs.iter().find(|s| s.name == TOOL_GAME).unwrap();
        assert!(!game.for_model());
        let history = specs.iter().find(|s| s.name == TOOL_HISTORY).unwrap();
        assert!(history.for_app() && !history.for_model());
        // 换数据源只给页面（ADR 043 D8：点来源标签）
        let source = specs.iter().find(|s| s.name == TOOL_SOURCE).unwrap();
        assert!(!source.for_model() && source.for_app());
        // 下载识别模型的按钮只给页面（ADR 043 D7），页面是那张卡片
        let ocr = specs.iter().find(|s| s.name == TOOL_AUGMENT_OCR).unwrap();
        assert!(!ocr.for_model() && ocr.for_app());
        assert_eq!(ocr.page.as_deref(), Some(crate::pushes::PAGE_AUGMENT_OCR));
        // 一键导入只给页面（卡片上的按钮），要“操作客户端”，副作用和 lol.client 一样
        let import = specs.iter().find(|s| s.name == TOOL_IMPORT).unwrap();
        assert!(!import.for_model() && import.for_app());
        assert_eq!(import.side_effects, ["controls-game-client"]);
        assert_eq!(specs[2].page.as_deref(), Some(crate::pages::PAGE_MATCH));
    }
}
