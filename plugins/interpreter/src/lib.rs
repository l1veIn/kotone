//! 同传插件（ADR 021、038、071；ADR 068 第 4 步 6a 走插件桥）。
//!
//! - **听**（ADR 071 第 1 期，[`listen`]）：`interpreter.speaker.start / read`（某几个程序的声音）、`interpreter.mic.start / read`
//!   （玩家的麦克风）、`interpreter.stop`、`interpreter.status`。录音、切句、识别都是地基的（插件桥的 `kotone/listen.start`），插件
//!   一句一句收下原文、语种、哪个程序 / 麦克风，攒着等读（`read` 长轮询），每句发事件 `interpreter.heard`（不可信、不给外部
//!   Agent），在听什么写进状态表。只管“听到了什么”：不翻译、不显示——翻译是她的本事（ADR 021），显示是输出的事。
//! - **技能**（ADR 071 第 2 期，[`SKILLS`]）：教她派一件后台的事跑同传——用上面的工具听、自己翻、用地基的输出 `card` 显示、
//!   翻玩家说的话发到游戏聊天。平时她只看得到“有这个技能”，要跑同传时才读全文（ADR 065）。
//! - **首页**（ADR 066 的 MCP App，[`HOME_PAGE`]）：选程序、开始 / 停止、在听什么、最近几句、设置入口。“开始”跑自带的两条自动化
//!   （[`AUTOMATIONS`]：开始听队友、开始翻我说的话，内容是 `ask("帮我跑同传：……")`；页面跑的记为玩家，她派的后台的事能标
//!   “玩家开的”），“停止”调 [`TOOL_STOP`]；状态（含开始前识别能不能用）、改设置是只给首页的 [`TOOL_HOME`]、[`TOOL_HOME_SAVE`]。
//! - 旧的显示一句（`interpreter.show`）、“这局的同传”推送、事件 `interpreter.line` 第 4 步 6c（ADR 071 第 3 期）删了：译文由她用
//!   地基的输出 `card` 显示（旧对话里的旧卡片经 [`OLD_PAGES`] 落到 `card` 的那一种样子）。
//!
//! 只依赖插件桥（`kotone-plugin`）：不碰 Kotone 本体（`cargo tree -p kotone-plugin-interpreter` 里没有 kotone-core）。

use std::sync::Arc;
use std::time::Duration;

use kotone_plugin::bridge::ListenSource;
use kotone_plugin::sdk::{Bridge, Context, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Value};

pub mod listen;
pub mod prefs;
pub mod upgrade;

pub use prefs::{Prefs, TARGETS};

/// 插件 id。
pub const ID: &str = "interpreter";
/// 清单。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 给玩家看的字的翻译（清单、首页、自动化的：写的中文就是键，ADR 066“国际化”）。“怎么显示”的两个选项存的是 `bubble` /
/// `danmaku`（以前的页面照它存），中文界面上照 `zh.json` 显示成气泡、弹幕（界面找翻译时语言名一律小写、`zh-CN` 也找 `zh`）。
pub const MESSAGES: &[(&str, &str)] = &[
    ("en", include_str!("../messages/en.json")),
    ("zh", include_str!("../messages/zh.json")),
];
/// 技能（`skills/<名字>/SKILL.md`，（名字，文字））：她的上下文里放名字和一句描述，要跑同传时读全文（ADR 065、071）。
pub const SKILLS: &[(&str, &str)] = &[(
    "interpreter",
    include_str!("../skills/interpreter/SKILL.md"),
)];
/// 自带的自动化（`automations/*.luau`，编进来：（文件名，文字））：首页的“开始”跑它们（ADR 071“页面上的开始”）。
pub const AUTOMATIONS: &[(&str, &str)] = &[
    ("listen.luau", include_str!("../automations/listen.luau")),
    ("speak.luau", include_str!("../automations/speak.luau")),
];
/// 首页（清单 `[[pages]]`，6b）：选程序、开始 / 停止、在听什么、最近几句、设置入口。
pub const HOME_PAGE: &str = "ui://interpreter/home";
/// [`HOME_PAGE`] 的页面。
pub const HOME_APP: &str = include_str!("../app/home.html");
/// 6b 以前（页面还是外壳里的 Svelte）的首页地址 → 现在的：她的 `ui.open`、以前对话里记着旧地址，宿主照这张表改到新地址。
/// 旧的“这局的同传”推送卡片（[`OLD_LINES_PAGE`]，6c 随推送删）落到她用地基输出 `card` 放的“这局的同传”那一种样子
/// （[`LINES_CARD`]：数据一样是一行一行的 `{text, atMs}`，旧卡片的原话 `heard` 显示在小字那一行）。
pub const OLD_PAGES: &[(&str, &str)] = &[
    ("ui://kotone/interpreter/home", HOME_PAGE),
    (OLD_LINES_PAGE, LINES_CARD),
];
/// 6c 以前“这局的同传”推送的卡片地址（旧对话里记着它）。
pub const OLD_LINES_PAGE: &str = "ui://kotone/interpreter/lines";
/// 地基输出 `card` 一行一行累积的那种卡片（Kotone 自己画的，6b 加的 `append`）。
pub const LINES_CARD: &str = "ui://kotone/companion/lines";
/// 页面里放文字的那个位置：`var MESSAGES = /*KOTONE_MESSAGES*/{};`。
pub const MESSAGES_SLOT: &str = "/*KOTONE_MESSAGES*/{}";

pub const TOOL_SPEAKER_START: &str = "interpreter.speaker.start";
pub const TOOL_SPEAKER_READ: &str = "interpreter.speaker.read";
pub const TOOL_MIC_START: &str = "interpreter.mic.start";
pub const TOOL_MIC_READ: &str = "interpreter.mic.read";
pub const TOOL_STOP: &str = "interpreter.stop";
pub const TOOL_STATUS: &str = "interpreter.status";
/// 只给首页：状态（设置、在听什么、最近几句、她的模型能不能用、识别能不能用）。
pub const TOOL_HOME: &str = "interpreter.home";
/// 只给首页：改“听哪个程序”“译成”。
pub const TOOL_HOME_SAVE: &str = "interpreter.home.save";
/// 保存设置前宿主调它（`[settings.test]`，插件设置页、`config.set` 都走这一道）：“听哪个程序”只能是进程名（第 4 步 6b 审查）。
pub const TOOL_SETTINGS_CHECK: &str = "interpreter.settings.check";
/// 自带的自动化的 id（`automations/*.luau`）：开始听队友、开始翻我说的话。
pub const AUTOMATION_LISTEN: &str = "listen";
pub const AUTOMATION_SPEAK: &str = "speak";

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
    let with = |l: &Arc<listen::Listening>| l.clone();
    let (speaker_start, speaker_read, mic_start, mic_read, stop, status) = (
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
    );
    let (heard, ended, home) = (with(&listening), with(&listening), with(&listening));
    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool(TOOL_SPEAKER_START, move |ctx: Context, args: Value| {
            let l = speaker_start.clone();
            async move { done(l.start(ctx.bridge(), ListenSource::Speaker, &args).await) }
        })
        .tool(TOOL_SPEAKER_READ, move |ctx: Context, args: Value| {
            let l = speaker_read.clone();
            async move { done(l.read(ListenSource::Speaker, &args, Some(&ctx)).await) }
        })
        .tool(TOOL_MIC_START, move |ctx: Context, args: Value| {
            let l = mic_start.clone();
            async move { done(l.start(ctx.bridge(), ListenSource::Mic, &args).await) }
        })
        .tool(TOOL_MIC_READ, move |ctx: Context, args: Value| {
            let l = mic_read.clone();
            async move { done(l.read(ListenSource::Mic, &args, Some(&ctx)).await) }
        })
        .tool(TOOL_STOP, move |ctx: Context, args: Value| {
            let l = stop.clone();
            async move { done(l.stop(ctx.bridge(), &args).await) }
        })
        .tool(TOOL_STATUS, move |ctx: Context, _args: Value| {
            let l = status.clone();
            async move {
                let mut out = l.snapshot();
                out["prefs"] = prefs(ctx.bridge()).await.to_json();
                Ok(ToolOutput::json(out))
            }
        })
        .tool(TOOL_HOME, move |ctx: Context, _args: Value| {
            let l = home.clone();
            async move { Ok(ToolOutput::json(home_status(&l, ctx.bridge()).await)) }
        })
        .tool(
            TOOL_HOME_SAVE,
            move |ctx: Context, args: Value| async move { done(save(ctx.bridge(), &args).await) },
        )
        .tool(
            TOOL_SETTINGS_CHECK,
            |ctx: Context, _args: Value| async move {
                done(check_settings(ctx.settings_test().map(|t| &t.values)))
            },
        )
        .app(HOME_PAGE, app_html(HOME_APP))
        .on_heard(move |bridge: Bridge, h| {
            let l = heard.clone();
            async move { l.heard(&bridge, h).await }
        })
        .on_listen_ended(move |bridge: Bridge, e| {
            let l = ended.clone();
            async move { l.ended(&bridge, e).await }
        })
}

/// 首页的状态（[`TOOL_HOME`]）：在听什么（和 `interpreter.status` 一样）、设置、能选的语言、最近几句原文、她的模型能不能用
/// （`{ready, reason?}`；问不到时 ready 是 null，页面不提）、开始前识别能不能用（`recognition`：`{ready, recognizer?, online?,
/// reason?}`，地基照它的规则挑的那一个，和开始听时用的同一个；问不到时 ready 是 null，页面不提；第 4 步 6c）。
pub async fn home_status(listening: &listen::Listening, bridge: &Bridge) -> Value {
    let mut out = listening.snapshot();
    out["prefs"] = prefs(bridge).await.to_json();
    out["targets"] = json!(TARGETS);
    out["recent"] = json!(listening.recent());
    out["model"] = match bridge.model_status().await {
        Ok(status) => json!({"ready": status.ready, "reason": status.reason}),
        Err(_) => json!({"ready": null}),
    };
    out["recognition"] = match bridge.listen_status().await {
        Ok(status) if status.ready => json!({
            "ready": true,
            "recognizer": status.recognizer,
            "online": status.online,
        }),
        Ok(status) => json!({"ready": false, "reason": status.reason}),
        Err(_) => json!({"ready": null}),
    };
    out["automations"] = json!({"listen": AUTOMATION_LISTEN, "speak": AUTOMATION_SPEAK});
    out
}

/// 首页改“听哪个程序”“译成”（[`TOOL_HOME_SAVE`]）：写进插件自己的设置（和插件设置页的表单是同一份），回改过以后的设置。
async fn save(bridge: &Bridge, args: &Value) -> Result<Value, String> {
    let mut values = serde_json::Map::new();
    if let Some(app) = args.get("app").and_then(Value::as_str) {
        values.insert("app".into(), json!(prefs::parse_apps(app)?));
    }
    if let Some(target) = args.get("target").and_then(Value::as_str) {
        if !TARGETS.contains(&target) {
            return Err(format!("译成只能是 {}", TARGETS.join("、")));
        }
        values.insert("target".into(), json!(target));
    }
    if values.is_empty() {
        return Err("要写 app 或 target".into());
    }
    bridge
        .settings_update(values)
        .await
        .map_err(|e| format!("没存上：{}", e.message))?;
    Ok(json!({"prefs": prefs(bridge).await.to_json()}))
}

/// 保存设置前的那一道（[`TOOL_SETTINGS_CHECK`]）：要存的那份里“听哪个程序”不是进程名就不存、说原因。不是保存前调的什么都不查。
fn check_settings(values: Option<&serde_json::Map<String, Value>>) -> Result<Value, String> {
    if let Some(app) = values.and_then(|v| v.get("app")).and_then(Value::as_str) {
        prefs::parse_apps(app)?;
    }
    Ok(json!("能用"))
}

/// 同传首页上设的那三样（`plugins.interpreter.settings`）；读不到时按默认。
async fn prefs(bridge: &Bridge) -> Prefs {
    match bridge.settings().await {
        Ok(settings) => Prefs::from_settings(&Value::Object(settings.values)),
        Err(_) => Prefs::from_settings(&json!({})),
    }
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
                TOOL_HOME,
                TOOL_HOME_SAVE,
                TOOL_SETTINGS_CHECK
            ]
        );
        assert_eq!(
            settings_test_tool(&manifest),
            Some(TOOL_SETTINGS_CHECK),
            "保存设置前查“听哪个程序”"
        );
        let settings = manifest.settings.as_ref().unwrap();
        assert_eq!(settings.version, upgrade::SETTINGS_VERSION);
        fn settings_test_tool(m: &kotone_plugin::Manifest) -> Option<&str> {
            m.settings.as_ref()?.test.as_ref().map(|t| t.tool.as_str())
        }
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
        // 首页、旧地址
        assert_eq!(manifest.pages.len(), 1);
        assert_eq!(manifest.pages[0].uri, HOME_PAGE);
        assert_eq!(
            OLD_PAGES,
            [
                ("ui://kotone/interpreter/home", HOME_PAGE),
                (
                    "ui://kotone/interpreter/lines",
                    "ui://kotone/companion/lines"
                )
            ]
        );
        // 页面的字嵌进去了（en 的翻译在页面里，`</` 不会结束 <script>）
        let html = app_html(HOME_APP);
        assert!(!html.contains(MESSAGES_SLOT));
        assert!(html.contains("\"en\":{"));
        for (_, text) in MESSAGES {
            let _: serde_json::Map<String, Value> = serde_json::from_str(text).unwrap();
        }
        // 服务起得来（每个工具都有处理函数）
        let _ = server();
    }
}
