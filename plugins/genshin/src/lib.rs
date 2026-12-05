//! 原神插件（ADR 047 第 3 期，插件标准的“驱动现成工具”这一种；ADR 068 第 4 步 5a 走插件桥）：驱动玩家自己装的 BetterGI。
//!
//! BetterGI（`babalae/better-genshin-impact`，GPL-3.0）只隔着进程调（ADR 030）：命令行启动（[`launch`]，经桥的
//! `kotone/desktop.open`）、读它写的文件（[`bgi`]，只读）、收它的通知 Webhook（[`webhook`]，插件在 127.0.0.1 开的接收端，带令牌）、
//! 它的本机外部访问服务开着时查一下健康状态。玩家的话（2026-11-28 这一轮）：“停止没有接口，就如实说明，不要硬杀进程冒充停止”
//! “驱动 BetterGI 等于模拟键鼠：放在游戏的‘允许自动化输入’后面”。
//!
//! - 工具：`genshin.list`（有哪些一条龙配置、配置组、计划）、`genshin.status`（在不在跑、跑的什么、最近几次）、`genshin.run`
//!   （会操作键鼠：照权限要确认；原神“允许自动化输入”关着就不启动，经桥问宿主）、`genshin.stop`（如实说怎么停）、只给页面的
//!   `genshin.webhook`（“一键填好”：BetterGI 没开着时才改它的 `config.json`，先备份，只改 Webhook 那两个键，[`jsonedit`]）、
//!   卸载时的 `genshin.cleanup`（把那两个键改回去）。
//! - 事件 `genshin.run_started` / `run_updated` / `run_finished` / `run_failed`（[`runs`]）；自带的自动化“BetterGI 任务进度”
//!   （`automations/run-progress.luau`，默认开）照它们放一张卡片（`app/cards/run.html`）、同一次运行原地更新，跑完 / 出错时给她
//!   留一句。以前插件自己推“BetterGI 的运行”（ADR 068“推送怎么拆”）。
//! - 状态表（`[state]`）、数据源 `bettergi` 的可用状态（[`genshin`]）。
//! - 界面（第 4 步 5b，ADR 066 的 MCP App）：首页 [`HOME_PAGE`]（`app/home.html`：只调给页面的工具；“跑”调 `genshin.run`，宿主先问
//!   玩家一次、插件照旧查原神“允许自动化输入”）、卡片 [`RUN_CARD`]（`app/cards/run.html`），旧地址照 [`OLD_PAGES`] 改过来。
//! - 米游社的便笺（树脂、派遣）这一轮不做：没有能测全的假数据，真登录留给玩家（ADR 047 实施记录）。
//!
//! 只依赖插件桥（`kotone-plugin`）：不碰 Kotone 本体（`cargo tree -p kotone-plugin-genshin` 里没有 kotone-core）。

use std::sync::Arc;

use kotone_plugin::sdk::{Context, PluginServer, ToolError, ToolOutput};
use serde_json::Value;

pub mod bgi;
pub mod genshin;
pub mod install;
pub mod jsonedit;
pub mod launch;
pub mod lnk;
pub mod runs;
pub mod system;
pub mod upgrade;
pub mod webhook;

use genshin::Genshin;
use system::System;

/// 插件 id。
pub const ID: &str = "genshin";
/// 清单。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 技能（插件开着时她的上下文里有名字和一句说明，要用时读全文）。
pub const SKILLS: &[(&str, &str)] = &[("genshin", include_str!("../skills/genshin/SKILL.md"))];
/// 给玩家看的字的翻译（清单、页面、卡片、自动化里写的中文就是键，ADR 066“国际化”）。
pub const MESSAGES: &[(&str, &str)] = &[("en", include_str!("../messages/en.json"))];
/// 自带的自动化。
pub const AUTOMATIONS: &[(&str, &str)] = &[(
    "run-progress.luau",
    include_str!("../automations/run-progress.luau"),
)];
/// “BetterGI 任务进度”的卡片（MCP App）。
pub const RUN_CARD: &str = "ui://genshin/cards/run";
pub const RUN_APP: &str = include_str!("../app/cards/run.html");
/// 页面里放翻译的地方（[`app_html`]）。
pub const MESSAGES_SLOT: &str = "/*KOTONE_MESSAGES*/{}";
/// 首页（清单 `[[pages]]`，第 4 步 5b）：BetterGI 在哪、通知 Webhook、能跑的、最近的运行、日志、怎么停。
pub const HOME_PAGE: &str = "ui://genshin/home";
/// [`HOME_PAGE`] 的页面。
pub const HOME_APP: &str = include_str!("../app/home.html");
/// 页面搬进插件以前的地址 → 现在的：她的 `ui.open`、热键（“打开页面”升级成的自动化）、以前对话里的卡片记着旧地址，宿主照这张表
/// 改到新地址（`plugins_list` 的 `bridge.oldPages`）。以前推送的“BetterGI 的运行”卡片就是现在的卡片（数据一样）；首页 5b 以前是
/// 外壳里的 Svelte。
pub const OLD_PAGES: &[(&str, &str)] = &[
    ("ui://kotone/genshin/run", RUN_CARD),
    ("ui://kotone/genshin/home", HOME_PAGE),
];
/// 唯一的数据开关（风险说明在它上面，ADR 043 D8）。
pub const SOURCE: &str = "bettergi";
/// 关联的游戏（游戏库的游戏 id；以前老清单的 `games`）。原神插件是 `always`（原神关着时也要能启动 BetterGI、收跑完的通知），
/// 关联的游戏写在清单的 `games`（第 4 步 9e-1，以前由外壳的内置插件表照这个补上），这里和清单一样（测试对着）。9e-1 审查：
/// 产品代码里已经没人用它（宿主照清单认），只留给插件和外壳的测试对齐游戏 id。
pub const GAMES: &[&str] = &[runs::GAME];

pub const TOOL_LIST: &str = "genshin.list";
pub const TOOL_STATUS: &str = "genshin.status";
pub const TOOL_RUN: &str = "genshin.run";
pub const TOOL_STOP: &str = "genshin.stop";
/// 只给页面：一键把 BetterGI 的通知 Webhook 指向 Kotone。
pub const TOOL_WEBHOOK: &str = "genshin.webhook";
/// 卸载时：把“一键填好”改的改回去。
pub const TOOL_CLEANUP: &str = "genshin.cleanup";

/// 原神插件（真的系统）。
pub fn server() -> PluginServer {
    server_with(Arc::new(system::Windows))
}

fn done(result: Result<Value, String>) -> Result<ToolOutput, ToolError> {
    result.map(ToolOutput::json).map_err(ToolError::new)
}

/// 原神插件，看 BetterGI 开着没有、找 BetterGI 用 `system`（测试给假的）。
pub fn server_with(system: Arc<dyn System>) -> PluginServer {
    server_ticking(system, genshin::TICK)
}

/// 同 [`server_with`]，后台每 `tick` 看一眼（测试调短，看后台每一眼做了什么）。
pub fn server_ticking(system: Arc<dyn System>, tick: std::time::Duration) -> PluginServer {
    let g = Genshin::new(system, tick);
    let with = |g: &Arc<Genshin>| g.clone();
    let (list, status, run, stop, webhook, cleanup) =
        (with(&g), with(&g), with(&g), with(&g), with(&g), with(&g));
    let (start, changed) = (with(&g), with(&g));
    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool(TOOL_LIST, move |ctx: Context, _args: Value| {
            let g = list.clone();
            async move { Ok(ToolOutput::json(g.list(ctx.bridge()).await)) }
        })
        .tool(TOOL_STATUS, move |ctx: Context, _args: Value| {
            let g = status.clone();
            async move { Ok(g.status(ctx.bridge()).await) }
        })
        .tool(TOOL_RUN, move |ctx: Context, args: Value| {
            let g = run.clone();
            async move { done(g.run(ctx.bridge(), &args).await) }
        })
        .tool(TOOL_STOP, move |ctx: Context, _args: Value| {
            let g = stop.clone();
            async move { Ok(ToolOutput::json(g.stop(ctx.bridge()).await)) }
        })
        .tool(TOOL_WEBHOOK, move |ctx: Context, _args: Value| {
            let g = webhook.clone();
            async move { done(g.fill_webhook(ctx.bridge()).await) }
        })
        .tool(TOOL_CLEANUP, move |ctx: Context, _args: Value| {
            let g = cleanup.clone();
            async move { done(g.cleanup(ctx.bridge()).await) }
        })
        .app(HOME_PAGE, app_html(HOME_APP))
        .app(RUN_CARD, app_html(RUN_APP))
        // 插件开着就一直跑：接收端、看一眼、状态表
        .on_start(move |bridge| start.clone().run_loop(bridge))
        // 改了 BetterGI 的目录：忘掉记住的，马上重新找、重写状态
        .on_settings_changed(move |bridge, _changed| {
            let g = changed.clone();
            async move {
                g.forget().await;
                g.step(&bridge).await
            }
        })
}

/// 一页的 HTML，翻译嵌进 [`MESSAGES_SLOT`]（`</` 换成 `<\/`，不让文字结束 `<script>`）。
pub fn app_html(app: &str) -> String {
    let messages: serde_json::Map<String, Value> = MESSAGES
        .iter()
        .map(|(lang, text)| {
            let parsed: Value =
                serde_json::from_str(text).expect("messages/*.json 是 JSON（测试锁着）");
            (lang.to_string(), parsed)
        })
        .collect();
    let json = Value::Object(messages).to_string().replace("</", "<\\/");
    app.replacen(MESSAGES_SLOT, &json, 1)
}
