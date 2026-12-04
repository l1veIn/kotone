//! CS2 插件（ADR 036 D9、ADR 047 第 3 期“自己做”；ADR 068 第 4 步 7a 走插件桥）：
//!
//! - **收数据**：Valve 官方的游戏状态接口（GSI）。插件在 127.0.0.1 上听一个端口（[`server`]，默认 [`server::DEFAULT_PORT`]，
//!   被占了往后找），游戏每份 POST 带 cfg 里的随机令牌，不对的丢掉。端口和令牌记在插件的数据目录（`gsi.json`）。
//! - **写 cfg**（[`cfg`]）：默认就往 CS2 的 cfg 目录写 `gamestate_integration_kotone.cfg`（设置 `write_cfg`，缺省开），关了就
//!   删掉我们写的那个；只在 CS2 没开时写、删；同名的不是我们写的文件先备份，卸载时（`cs2.cleanup`）放回去。找 CS2 装在哪的
//!   那一小段平台代码在 [`steam`]、[`system`]。
//! - **事件** `cs2.*`、**状态表**：[`engine`] 把一份份 POST 变成事件和这一局现在的样子（纯逻辑）；[`plugin`] 经桥报出去。
//!   以前的五条推送拆成了事件 + 自带的自动化（`automations/*.luau`：下包倒数、赛点、半场、比赛结束，文案写在那里）。
//! - **工具**：`cs2.state`（这一局现在的样子）、`cs2.rounds`（每回合的结果），给她也给页面；`cs2.status`、`cs2.cfg` 只给页面
//!   （收数据和 cfg 的情况、cfg 的开关）；`cs2.cleanup` 卸载时宿主调。
//!
//! 只说事实：比分、回合、时间、谁赢；不评价玩家、不说该怎么打（判断归她，只经自动化）。只依赖插件桥（`kotone-plugin`）：不碰
//! Kotone 本体（`cargo tree -p kotone-plugin-cs2` 里没有 kotone-core、kotone-platform-windows、kotone-plugin-api）。

use std::sync::Arc;

use kotone_plugin::sdk::{Context, PluginServer, ToolError, ToolOutput};
use serde_json::Value;

pub mod cfg;
pub mod engine;
pub mod gsi;
pub mod plugin;
pub mod rules;
pub mod server;
pub mod steam;
pub mod system;
pub mod upgrade;

use plugin::Cs2;
use system::System;

/// 插件 id。
pub const ID: &str = "cs2";
/// 清单。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 技能（插件开着时她的上下文里有名字和一句说明，要用时读全文；以前清单的 `[agent]`）。
pub const SKILLS: &[(&str, &str)] = &[("cs2", include_str!("../skills/cs2/SKILL.md"))];
/// 给玩家看的字的翻译（清单、自动化里写的中文就是键，ADR 066“国际化”）。界面还在外壳里的这一期，`messages/<语言>.json` 是
/// 外壳 Svelte 页面的 `plugin_cs2_*` 文案，插件自己的在 `messages/bridge/`（照 5a 原神的先例，7b 搬界面时并成一份）。
pub const MESSAGES: &[(&str, &str)] = &[("en", include_str!("../messages/bridge/en.json"))];
/// 自带的自动化（以前的五条推送，ADR 068“推送怎么拆”）。
pub const AUTOMATIONS: &[(&str, &str)] = &[
    (
        "bomb-countdown.luau",
        include_str!("../automations/bomb-countdown.luau"),
    ),
    (
        "halftime.luau",
        include_str!("../automations/halftime.luau"),
    ),
    (
        "match-end.luau",
        include_str!("../automations/match-end.luau"),
    ),
    (
        "match-point.luau",
        include_str!("../automations/match-point.luau"),
    ),
];
/// 下包倒数的卡片（自带的自动化“下包倒数”放）。7a 还没有插件自己的页面（7b 做成 `app/cards/bomb.html`，清单 `[[cards]]`）：
/// 外壳照 `plugins/cs2/ui/index.ts` 用以前的 Svelte 卡片显示它（数据和以前推送的卡片一样）。
pub const BOMB_CARD: &str = "ui://cs2/cards/bomb";
/// 比赛结束的卡片（自带的自动化“比赛结束”放）；同上，7b 做成 `app/cards/match.html`。
pub const MATCH_CARD: &str = "ui://cs2/cards/match";
/// 还在外壳里（Svelte，`plugins/cs2/ui/`）的页面：（地址，标题，要哪些数据开关开着）。她的 `ui.open`、“打开页面”的热键、插件页
/// 照旧打得开（外壳的内置插件表 `shell_pages`，照 5a 原神的先例）。7b 搬进插件时删掉，改记 `OLD_PAGES`（旧地址 → 插件的页面）。
/// 7a 审查：“这一局”“下包倒数”要数据开关“收 CS2 的数据”开着（关着时没有这一局）；首页不要（cfg 的开关在上面）。
pub const SHELL_PAGES: &[(&str, &str, &[&str])] = &[
    ("ui://kotone/cs2/home", "CS2", &[]),
    ("ui://kotone/cs2/match", "这一局", &[SOURCE]),
    ("ui://kotone/cs2/bomb", "下包倒数", &[SOURCE]),
];
/// 唯一的数据开关：收 CS2 的数据（`source.status` 报在它上面）。
pub const SOURCE: &str = "gsi";
/// 关联的游戏（游戏库的游戏 id；以前老清单的 `games`）。新清单只有 `[activation] on_game` 写游戏，CS2 插件是 `always`（见清单），
/// 外壳的内置插件表照这个补上（插件信息、自动化页分组、开局 / 退出复位、`ask()` 按局计数）。
pub const GAMES: &[&str] = &[engine::GAME];

pub const TOOL_STATE: &str = "cs2.state";
pub const TOOL_ROUNDS: &str = "cs2.rounds";
/// 只给页面：收数据和 cfg 的情况。
pub const TOOL_STATUS: &str = "cs2.status";
/// 只给页面：“写入游戏的配置文件”的开关。
pub const TOOL_CFG: &str = "cs2.cfg";
/// 卸载时：删掉写进 CS2 的 cfg、放回备份。
pub const TOOL_CLEANUP: &str = "cs2.cleanup";

/// CS2 插件（真的系统）。
pub fn server() -> PluginServer {
    server_with(Arc::new(system::Windows))
}

/// CS2 插件，看 CS2 开着没有、找 CS2 用 `system`（测试给假的），数据开关一直开着。
pub fn server_with(system: Arc<dyn System>) -> PluginServer {
    server_switched(system, Arc::new(|| true))
}

/// CS2 插件，数据开关“收 CS2 的数据”开着没有照 `switch`（外壳交进来，现读：插件桥没有“数据开关变了”的通知，见 [`plugin`]）。
pub fn server_switched(system: Arc<dyn System>, switch: plugin::Switch) -> PluginServer {
    let c = Cs2::switched(system, switch);
    let with = |c: &Arc<Cs2>| c.clone();
    let (state, rounds, status, cfg, cleanup) = (with(&c), with(&c), with(&c), with(&c), with(&c));
    let (start, changed) = (with(&c), with(&c));
    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool(TOOL_STATE, move |_ctx: Context, _args: Value| {
            let c = state.clone();
            async move { Ok(c.state_tool()) }
        })
        .tool(TOOL_ROUNDS, move |_ctx: Context, _args: Value| {
            let c = rounds.clone();
            async move { Ok(c.rounds_tool()) }
        })
        .tool(TOOL_STATUS, move |ctx: Context, _args: Value| {
            let c = status.clone();
            async move { Ok(c.status_tool(ctx.bridge()).await) }
        })
        .tool(TOOL_CFG, move |ctx: Context, args: Value| {
            let c = cfg.clone();
            async move { done(c.cfg_tool(ctx.bridge(), &args).await) }
        })
        .tool(TOOL_CLEANUP, move |ctx: Context, _args: Value| {
            let c = cleanup.clone();
            async move { done(c.cleanup_tool(ctx.bridge())) }
        })
        // 插件开着就一直跑：收数据的端口、cfg、状态表
        .on_start(move |bridge| start.clone().run_loop(bridge))
        // 改了“写入游戏的配置文件”：马上对一下 cfg
        .on_settings_changed(move |bridge, _changed| {
            let c = changed.clone();
            async move { c.settings_changed(&bridge).await }
        })
}

fn done(result: Result<ToolOutput, String>) -> Result<ToolOutput, ToolError> {
    result.map_err(ToolError::new)
}

/// 令牌的写法：32 个小写十六进制字符。
pub fn valid_token(token: &str) -> bool {
    token.len() == 32
        && token
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// 新的随机令牌。
pub fn new_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::getrandom(&mut bytes).is_err() {
        // 系统随机数用不了（几乎不会）：用时间和地址凑，照样不是固定的
        let seed = plugin::now_ms() ^ (bytes.as_ptr() as usize as u64);
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (seed.rotate_left(i as u32 * 5) as u8) ^ (i as u8).wrapping_mul(151);
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_hex() {
        let a = new_token();
        let b = new_token();
        assert!(valid_token(&a) && valid_token(&b));
        assert_ne!(a, b);
        assert!(!valid_token("0123456789ABCDEF0123456789ABCDEF"));
    }
}
