//! 游戏语音插件（ADR 020、068）：她用虚拟麦克风 VB-CABLE 替玩家在游戏语音里对队友说话。走插件桥（ADR 065），编进 Kotone、在
//! Kotone 进程里跑（进程内传输），默认关；插件开着 = 转发开着（`activation = "always"`）。第 4 步 3b 从老插件表（老插件契约）
//! 搬上来，只依赖插件桥：
//!
//! - [`voice_chat`]：状态、安装 VB-CABLE、切 Windows 默认麦克风、入口 `game_voice.say` 的方法、自检、卸载时改回（[`System`] 后面是
//!   碰系统的那几样，测试换成假的）；
//! - [`router`]：真麦克风 + 她的语音 → CABLE Input 的转发与混音；[`cable`]：VB-CABLE 的检测、Windows 默认录音设备；[`devices`]：
//!   录音设备怎么挑、重采样（系统适配层那份的抄本，见模块说明）；
//! - [`config`]：插件设置（`include_mic` / `mic_device` / `mic_gain`）；[`remembered`]：改默认麦克风前记下的原来的设备；
//! - [`upgrade`]：0.1 / rc 的设置升上来（外壳启动时调）；
//! - 自带的自动化（[`AUTOMATIONS`]）：事件 `game-voice.said` 以后留一张卡片（[`SAID_CARD`]，摘要带最新一句）、玩家自己也听一遍
//!   （以前的 said 推送和插件自己在玩家这边放的那一遍）；“试说一句”（没有触发，首页上点“说一句”时页面经 `kotone.automation.run`
//!   跑它，记为玩家；它经入口 `game_voice.say` 说）；
//! - 界面（第 4 步 3c，ADR 066 的 MCP App）：首页 [`HOME_PAGE`]（`app/home.html`）、卡片 [`SAID_CARD`]（`app/cards/said.html`），
//!   旧地址照 [`OLD_PAGES`] 改过来。
//!
//! 外壳拿 [`MANIFEST`] 和 [`server`] 登记成内置插件。

use std::sync::Arc;

use kotone_plugin::sdk::{Context, PluginServer, ToolError, ToolOutput};
use serde_json::Value;

pub mod cable;
pub mod changer;
pub mod config;
pub mod devices;
pub mod remembered;
pub mod router;
pub mod rvc;
pub mod upgrade;
pub mod voice_chat;

pub use voice_chat::{GameVoice, Route, System};

/// 插件 id。
pub const ID: &str = "game-voice";
/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 技能（`skills/<名字>/SKILL.md`，（名字，文字））：她的上下文里放名字和一句描述（用嘴说还是打字的那条规矩写在描述里，插件开着
/// 她就看得到），要用时读全文（锚点原则 5）。
pub const SKILLS: &[(&str, &str)] =
    &[("game-voice", include_str!("../skills/game-voice/SKILL.md"))];
/// 给玩家看的字的翻译（清单、页面、卡片、自动化的：写的中文就是键，ADR 066“国际化”）。
pub const MESSAGES: &[(&str, &str)] = &[("en", include_str!("../messages/en.json"))];
/// 首页（清单 `[[pages]]`，第 4 步 3c）：状态、一步步设好、测试音、说一句。
pub const HOME_PAGE: &str = "ui://game-voice/home";
/// [`HOME_PAGE`] 的页面。
pub const HOME_APP: &str = include_str!("../app/home.html");
/// 3c 以前（页面还是外壳里的 Svelte）的页面地址 → 现在的：她的 `ui.open`、热键（“打开页面”升级成的自动化）、以前对话里的卡片
/// 记着旧地址，宿主照这张表改到新地址（`plugins_list` 的 `bridge.oldPages`）。旧的“她对队友说了”页面就是现在的卡片（数据一样）。
pub const OLD_PAGES: &[(&str, &str)] = &[
    ("ui://kotone/game-voice/home", HOME_PAGE),
    ("ui://kotone/game-voice/said", SAID_CARD),
];
/// “她对队友说了”的卡片（清单 `[[cards]]`）：自带的“替你说了一句以后留一张卡片”放。
pub const SAID_CARD: &str = "ui://game-voice/cards/said";
/// [`SAID_CARD`] 的页面。
pub const SAID_APP: &str = include_str!("../app/cards/said.html");
/// 自带的自动化（`automations/*.luau`，编进来：（文件名，文字））：外壳启动时交给宿主（`PluginHost::embed_automations`，ADR 067）。
pub const AUTOMATIONS: &[(&str, &str)] = &[
    ("said.luau", include_str!("../automations/said.luau")),
    ("echo.luau", include_str!("../automations/echo.luau")),
    ("try-say.luau", include_str!("../automations/try-say.luau")),
];
/// 页面里放文字的那个位置：`var MESSAGES = /*KOTONE_MESSAGES*/{};`。
pub const MESSAGES_SLOT: &str = "/*KOTONE_MESSAGES*/{}";

/// 工具名。
pub const TOOL_STATUS: &str = "game-voice.status";
pub const TOOL_INSTALL: &str = "game-voice.install";
pub const TOOL_DEFAULT_MIC: &str = "game-voice.default_mic";
pub const TOOL_TEST: &str = "game-voice.test";
/// 只给首页：能写进设置 `mic_device` 的录音设备。
pub const TOOL_MICS: &str = "game-voice.mics";
/// 对队友说话的工具。
pub const TOOL_SAY: &str = "game-voice.say";
/// 实时变声器设置与状态工具。
pub const TOOL_CHANGER_SET: &str = "game-voice.changer_set";
pub const TOOL_CHANGER_STATUS: &str = "game-voice.changer_status";
/// RVC 运行时、基础模型与声线管理工具（仅首页）。
pub const TOOL_RVC_DOWNLOAD: &str = "game-voice.rvc_download";
pub const TOOL_RVC_CLEANUP: &str = "game-voice.rvc_cleanup";
pub const TOOL_RVC_VOICE_IMPORT: &str = "game-voice.rvc_voice_import";
pub const TOOL_RVC_VOICE_RENAME: &str = "game-voice.rvc_voice_rename";
pub const TOOL_RVC_VOICE_DELETE: &str = "game-voice.rvc_voice_delete";
pub const TOOL_RVC_VOICE_UPDATE: &str = "game-voice.rvc_voice_update";
/// 卸载时调（清单 `[declares] cleanup`）。
pub const TOOL_CLEANUP: &str = "game-voice.cleanup";
/// 0.2 以前的工具名（`voice_chat.*`，老插件表的 `tool_prefix`）和现在的名字：参数前后一样，是改名（`kotone_core::upgrade::RENAMED_TOOLS`
/// 同一张表），热键、程序、权限规则里用到的升级时改成新名字。
pub const OLD_TOOLS: &[(&str, &str)] = &[
    ("voice_chat.status", TOOL_STATUS),
    ("voice_chat.install", TOOL_INSTALL),
    ("voice_chat.default_mic", TOOL_DEFAULT_MIC),
    ("voice_chat.say", TOOL_SAY),
    ("voice_chat.test", TOOL_TEST),
];

/// 游戏语音插件（真的系统）。
pub fn server() -> PluginServer {
    server_with(Arc::new(voice_chat::Windows))
}

fn done(result: Result<Value, String>) -> Result<ToolOutput, ToolError> {
    result.map(ToolOutput::json).map_err(ToolError::new)
}

/// 游戏语音插件，碰系统的那几样用 `system`（测试给假的）。
pub fn server_with(system: Arc<dyn System>) -> PluginServer {
    server_of(GameVoice::new(system))
}

/// [`server_with`]，装 VB-CABLE 的工具最多等 `install_wait` 就先回（测试用：不用真等 [`voice_chat::INSTALL_WAIT`]）。
pub fn server_with_install_wait(
    system: Arc<dyn System>,
    install_wait: std::time::Duration,
) -> PluginServer {
    server_of(GameVoice::with_install_wait(system, install_wait))
}

fn server_of(gv: Arc<GameVoice>) -> PluginServer {
    let with = |gv: &Arc<GameVoice>| gv.clone();
    let (
        status,
        install,
        default_mic,
        test,
        say,
        cleanup,
        mics,
        changer_set,
        changer_status,
        rvc_download,
        rvc_cleanup,
        rvc_voice_import,
        rvc_voice_rename,
        rvc_voice_delete,
        rvc_voice_update,
    ) = (
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
        with(&gv),
    );
    let (start, changed, stop) = (with(&gv), with(&gv), with(&gv));
    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool(TOOL_STATUS, move |ctx: Context, _args: Value| {
            let gv = status.clone();
            async move { done(voice_chat::status(&gv, ctx.bridge()).await) }
        })
        .tool(TOOL_INSTALL, move |ctx: Context, _args: Value| {
            let gv = install.clone();
            async move { done(voice_chat::install(&gv, &ctx).await) }
        })
        .tool(TOOL_DEFAULT_MIC, move |ctx: Context, args: Value| {
            let gv = default_mic.clone();
            async move {
                let use_cable = match args.get("use").and_then(Value::as_str) {
                    Some("cable") => true,
                    Some("restore") => false,
                    _ => return Err(ToolError::new("use 只能是 cable 或 restore")),
                };
                done(voice_chat::default_mic(&gv, ctx.bridge(), use_cable).await)
            }
        })
        .tool(TOOL_TEST, move |_ctx: Context, _args: Value| {
            let gv = test.clone();
            async move { done(voice_chat::test(&gv).await) }
        })
        .tool(TOOL_MICS, move |_ctx: Context, _args: Value| {
            let gv = mics.clone();
            async move { done(voice_chat::mics(&gv).await) }
        })
        .tool(TOOL_SAY, move |ctx: Context, args: Value| {
            let gv = say.clone();
            async move { done(voice_chat::say(&gv, &ctx, &args).await) }
        })
        .tool(TOOL_CHANGER_SET, move |ctx: Context, args: Value| {
            let gv = changer_set.clone();
            async move { done(voice_chat::changer_set(&gv, ctx.bridge(), &args).await) }
        })
        .tool(TOOL_CHANGER_STATUS, move |ctx: Context, _args: Value| {
            let gv = changer_status.clone();
            async move { done(voice_chat::changer_status(&gv, ctx.bridge()).await) }
        })
        .tool(TOOL_RVC_DOWNLOAD, move |ctx: Context, args: Value| {
            let gv = rvc_download.clone();
            async move { done(voice_chat::rvc_download(&gv, &ctx, &args).await) }
        })
        .tool(TOOL_RVC_CLEANUP, move |ctx: Context, args: Value| {
            let gv = rvc_cleanup.clone();
            async move { done(voice_chat::rvc_cleanup(&gv, ctx.bridge(), &args).await) }
        })
        .tool(TOOL_RVC_VOICE_IMPORT, move |ctx: Context, args: Value| {
            let gv = rvc_voice_import.clone();
            async move { done(voice_chat::rvc_voice_import(&gv, ctx.bridge(), &args).await) }
        })
        .tool(TOOL_RVC_VOICE_RENAME, move |ctx: Context, args: Value| {
            let gv = rvc_voice_rename.clone();
            async move { done(voice_chat::rvc_voice_rename(&gv, ctx.bridge(), &args).await) }
        })
        .tool(TOOL_RVC_VOICE_DELETE, move |ctx: Context, args: Value| {
            let gv = rvc_voice_delete.clone();
            async move { done(voice_chat::rvc_voice_delete(&gv, ctx.bridge(), &args).await) }
        })
        .tool(TOOL_RVC_VOICE_UPDATE, move |ctx: Context, args: Value| {
            let gv = rvc_voice_update.clone();
            async move { done(voice_chat::rvc_voice_update(&gv, ctx.bridge(), &args).await) }
        })
        .tool(TOOL_CLEANUP, move |ctx: Context, _args: Value| {
            let gv = cleanup.clone();
            async move { done(voice_chat::cleanup(&gv, ctx.bridge()).await) }
        })
        .app(HOME_PAGE, app_html(HOME_APP))
        .app(SAID_CARD, app_html(SAID_APP))
        // 插件开着就一直跑：开转发、每隔一会儿看一眼、插件关了关掉转发
        .on_start(move |bridge| start.clone().run(bridge))
        // 改了设置（开关、麦克风、音量、变声器）：热更新或重开转发
        .on_settings_changed(move |bridge, fields| {
            let gv = changed.clone();
            async move { gv.settings_changed(&bridge, &fields).await }
        })
        // 玩家让她停下：还没对队友说完的话也停掉
        .on_stop(move |_bridge, _reason| {
            let gv = stop.clone();
            async move { gv.hush() }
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
