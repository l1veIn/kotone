//! 同传插件（ADR 021、038、071；ADR 068 第 4 步 6a 走插件桥）。
//!
//! - **听**（ADR 071 第 1 期，[`listen`]）：`interpreter.speaker.start / read`（某几个程序的声音）、`interpreter.mic.start / read`
//!   （玩家的麦克风）、`interpreter.stop`、`interpreter.status`。录音、切句、识别都是地基的（插件桥的 `kotone/listen.start`），插件
//!   一句一句收下原文、语种、哪个程序 / 麦克风，攒着等读（`read` 长轮询），每句发事件 `interpreter.heard`（不可信、不给外部
//!   Agent），在听什么写进状态表。只管“听到了什么”：不翻译、不显示——翻译是她的本事（ADR 021），显示是输出的事。
//! - **旧的**（ADR 071 第 3 期删，[`legacy`]、[`pushes`]）：她当同传时每翻好一句调的 [`TOOL_SHOW`]（推送“这局的同传”、事件
//!   `interpreter.line`）；同传页面（外壳里的 Svelte）的三个按钮 `interpreter.page.*`。插件桥上没有老宿主的推送、替玩家对她说一句、
//!   她的耳朵在听什么、在玩什么游戏：插件在结果里写明要外壳做的（[`legacy::DIRECTIVE`]），外壳过渡那一层照做
//!   （`plugins/host/builtin.rs`）。
//!
//! 只依赖插件桥（`kotone-plugin`）：不碰 Kotone 本体（`cargo tree -p kotone-plugin-interpreter` 里没有 kotone-core）。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kotone_plugin::bridge::ListenSource;
use kotone_plugin::sdk::{Bridge, Context, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Value};

pub mod legacy;
pub mod listen;
pub mod pushes;
pub mod upgrade;

pub use legacy::{Prefs, STOP_TEXT, TARGETS};

/// 插件 id。
pub const ID: &str = "interpreter";
/// 清单。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 搬上插件桥以后还要照旧的老清单那几样（页面、推送、给她的规矩；老格式，外壳并进合成的老清单）。第 3 期删。
pub const LEGACY_MANIFEST: &str = include_str!("../legacy.toml");
/// 给玩家看的字的翻译（清单里写的中文就是键，ADR 066“国际化”）。“怎么显示”的两个选项存的是 `bubble` / `danmaku`（旧页面照它
/// 存），中文界面上照 `zh.json` 显示成气泡、弹幕（界面找翻译时语言名一律小写、`zh-CN` 也找 `zh`）。旧页面（外壳里的 Svelte）的翻译照旧在 `messages/zh-CN.json`、
/// `messages/en.json`（Paraglide），6b 换成 MCP App 页面时并过来。
pub const MESSAGES: &[(&str, &str)] = &[
    ("en", include_str!("../messages/bridge/en.json")),
    ("zh", include_str!("../messages/bridge/zh.json")),
];
/// 技能（6b 才有）。
pub const SKILLS: &[(&str, &str)] = &[];
/// 自带的自动化（6b 才有：页面按钮跑的那几条）。
pub const AUTOMATIONS: &[(&str, &str)] = &[];
/// 页面搬进插件以前的地址（6b 换成 MCP App 页面时才有）。
pub const OLD_PAGES: &[(&str, &str)] = &[];

pub const TOOL_SPEAKER_START: &str = "interpreter.speaker.start";
pub const TOOL_SPEAKER_READ: &str = "interpreter.speaker.read";
pub const TOOL_MIC_START: &str = "interpreter.mic.start";
pub const TOOL_MIC_READ: &str = "interpreter.mic.read";
pub const TOOL_STOP: &str = "interpreter.stop";
pub const TOOL_STATUS: &str = "interpreter.status";
/// 旧的：后台每翻好一句调一次，推送这一句（[`pushes`]）。
pub const TOOL_SHOW: &str = "interpreter.show";
/// 旧的同传页面的三个按钮（以前叫 `interpreter.status / start / stop`）。
pub const TOOL_PAGE_STATUS: &str = "interpreter.page.status";
pub const TOOL_PAGE_START: &str = "interpreter.page.start";
pub const TOOL_PAGE_STOP: &str = "interpreter.page.stop";
/// 旧的同传页面（外壳里的 Svelte）。
pub const PAGE: &str = "ui://kotone/interpreter/home";

/// 每听到一句发的事件。
pub const EVENT_HEARD: &str = "interpreter.heard";

pub fn server() -> PluginServer {
    server_with(listen::IDLE_STOP)
}

fn done(result: Result<Value, String>) -> Result<ToolOutput, ToolError> {
    result.map(ToolOutput::json).map_err(ToolError::new)
}

/// [`server`]，没人读的一路过 `idle` 自己停（测试用短的）。
pub fn server_with(idle: Duration) -> PluginServer {
    let listening = listen::Listening::new(idle);
    let desk = Arc::new(Mutex::new(pushes::Desk::default()));
    let with = |l: &Arc<listen::Listening>| l.clone();
    let (speaker_start, speaker_read, mic_start, mic_read, stop, status) = (
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
    );
    let (heard, ended, page_listening, show_listening) = (
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
    );
    let (show_desk, start_desk, stop_desk, status_desk) =
        (desk.clone(), desk.clone(), desk.clone(), desk);
    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool(TOOL_SPEAKER_START, move |ctx: Context, args: Value| {
            let l = speaker_start.clone();
            async move { done(l.start(ctx.bridge(), ListenSource::Speaker, &args).await) }
        })
        .tool(TOOL_SPEAKER_READ, move |_ctx: Context, args: Value| {
            let l = speaker_read.clone();
            async move { done(l.read(ListenSource::Speaker, &args).await) }
        })
        .tool(TOOL_MIC_START, move |ctx: Context, args: Value| {
            let l = mic_start.clone();
            async move { done(l.start(ctx.bridge(), ListenSource::Mic, &args).await) }
        })
        .tool(TOOL_MIC_READ, move |_ctx: Context, args: Value| {
            let l = mic_read.clone();
            async move { done(l.read(ListenSource::Mic, &args).await) }
        })
        .tool(TOOL_STOP, move |ctx: Context, args: Value| {
            let l = stop.clone();
            async move { done(l.stop(ctx.bridge(), &args).await) }
        })
        .tool(TOOL_STATUS, move |_ctx: Context, _args: Value| {
            let l = status.clone();
            async move { Ok(ToolOutput::json(l.snapshot())) }
        })
        .tool(TOOL_SHOW, move |ctx: Context, mut args: Value| {
            let desk = show_desk.clone();
            let listening = show_listening.clone();
            async move {
                let prefs = prefs(ctx.bridge()).await;
                // 没写程序、外壳照她的耳朵也补不上（她用的是新工具）：插件自己只在听一个程序时就是它
                let given = args
                    .get("app")
                    .and_then(Value::as_str)
                    .is_some_and(|a| !a.trim().is_empty());
                if let (false, [only], Some(args)) = (
                    given,
                    listening.speaker_apps().as_slice(),
                    args.as_object_mut(),
                ) {
                    args.insert("app".into(), json!(only));
                }
                // 推送和事件 interpreter.line 都交给外壳（事件照旧报到现在在玩的游戏上：插件桥上插件不知道在玩什么）
                let directive = pushes::show(&desk, &prefs, &args, pushes::now_ms())?;
                Ok(ToolOutput::json(directive))
            }
        })
        .tool(TOOL_PAGE_STATUS, move |ctx: Context, _args: Value| {
            let desk = status_desk.clone();
            let listening = page_listening.clone();
            async move {
                let prefs = prefs(ctx.bridge()).await;
                let recent = desk.lock().unwrap_or_else(|p| p.into_inner()).recent();
                let apps = listening.speaker_apps();
                Ok(ToolOutput::json(legacy::page_status(&prefs, recent, &apps)))
            }
        })
        .tool(TOOL_PAGE_START, move |ctx: Context, _args: Value| {
            let desk = start_desk.clone();
            async move {
                let prefs = prefs(ctx.bridge()).await;
                // 重新点了开始：下一句另起一张卡片（同一局的照旧并在一起）
                desk.lock().unwrap_or_else(|p| p.into_inner()).reset();
                Ok(ToolOutput::json(legacy::player_says(&prefs.start_text())))
            }
        })
        .tool(TOOL_PAGE_STOP, move |_ctx: Context, _args: Value| {
            let desk = stop_desk.clone();
            async move {
                desk.lock().unwrap_or_else(|p| p.into_inner()).reset();
                Ok(ToolOutput::json(legacy::player_says(STOP_TEXT)))
            }
        })
        .on_heard(move |bridge: Bridge, h| {
            let l = heard.clone();
            async move { l.heard(&bridge, h).await }
        })
        .on_listen_ended(move |bridge: Bridge, e| {
            let l = ended.clone();
            async move { l.ended(&bridge, e).await }
        })
}

/// 同传页面上设的那三样（`plugins.interpreter.settings`）；读不到时按默认。
async fn prefs(bridge: &Bridge) -> Prefs {
    match bridge.settings().await {
        Ok(settings) => Prefs::from_settings(&Value::Object(settings.values)),
        Err(_) => Prefs::from_settings(&json!({})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 清单按内置插件查没有错误；每个工具都有处理函数（SDK 起服务时查）；旧页面的设置字段、语言和 [`Prefs`] 一样。
    #[test]
    fn the_manifest_and_the_tools_agree() {
        let manifest = kotone_plugin::Manifest::from_toml(MANIFEST).unwrap();
        let errors: Vec<_> = manifest
            .validate(&kotone_plugin::Rules { builtin: true })
            .into_iter()
            .filter(|p| p.is_error())
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(manifest.id, ID);
        let names: Vec<&str> = manifest.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                TOOL_SPEAKER_START,
                TOOL_SPEAKER_READ,
                TOOL_MIC_START,
                TOOL_MIC_READ,
                TOOL_STOP,
                TOOL_STATUS,
                TOOL_SHOW,
                TOOL_PAGE_STATUS,
                TOOL_PAGE_START,
                TOOL_PAGE_STOP
            ]
        );
        let settings = manifest.settings.as_ref().unwrap();
        assert_eq!(settings.version, upgrade::SETTINGS_VERSION);
        let target = settings
            .fields
            .iter()
            .find(|f| f.id == upgrade::TARGET)
            .unwrap();
        assert_eq!(target.options, TARGETS);
        assert_eq!(target.default, Some(json!(TARGETS[0])));
        for field in &settings.fields {
            assert!(!field.description.is_empty(), "{}", field.id);
        }
        // 服务起得来（每个工具都有处理函数）
        let _ = server();
    }
}
