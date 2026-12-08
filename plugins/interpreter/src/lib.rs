//! 同传插件（ADR 021、038、068、071；走插件桥，事件驱动）。
//!
//! - **听**（[`listen`]）：`interpreter.speaker.start`（某几个程序的声音）、`interpreter.mic.start`（玩家的麦克风）、
//!   `interpreter.stop`、`interpreter.status`。录音、切句、识别都是地基的（插件桥的 `kotone/listen.start`），插件
//!   每收到一句就发事件 `interpreter.heard`（附带分块滑动窗口双语历史 `history` 与最近原话 `recent`；不可信、不给外部 Agent），
//!   停听时发 `interpreter.stopped`，在听什么与偏好写进状态表。
//! - **记录**（`interpreter.record`）：自动化翻好一句后回写双语字幕，并推进分块滑动窗口（满 20 条截断保留最近 5 条）。
//! - **首页**（ADR 066 的 MCP App，[`HOME_PAGE`]）：选程序（含进程扫描 `interpreter.processes`）、开始 / 停止、在听什么、
//!   最近几句双语字幕、设置入口。
//!
//! 只依赖插件桥（`kotone-plugin`）：不碰 Kotone 本体（`cargo tree -p kotone-plugin-interpreter` 里没有 `kotone-core`、
//! `kotone-platform-windows`）。

use std::sync::Arc;

use kotone_plugin::bridge::ListenSource;
use kotone_plugin::sdk::{Bridge, Context, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Value};

pub mod listen;
pub mod prefs;
pub mod processes;
pub mod upgrade;

pub use prefs::{Prefs, TARGETS};

/// 插件 id。
pub const ID: &str = "interpreter";
/// 清单。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 给玩家看的字的翻译（清单、首页、自动化的：写的中文就是键，ADR 066“国际化”）。
pub const MESSAGES: &[(&str, &str)] = &[
    ("en", include_str!("../messages/en.json")),
    ("zh", include_str!("../messages/zh.json")),
];
/// 技能（`skills/<名字>/SKILL.md`，（名字，文字））：她的上下文里放名字和一句描述，要跑同传时读全文（ADR 065、071）。
pub const SKILLS: &[(&str, &str)] = &[(
    "interpreter",
    include_str!("../skills/interpreter/SKILL.md"),
)];
/// 自带的自动化（`automations/*.luau`，编进来：（文件名，文字））。
pub const AUTOMATIONS: &[(&str, &str)] = &[
    ("listen.luau", include_str!("../automations/listen.luau")),
    ("speak.luau", include_str!("../automations/speak.luau")),
];
/// 首页（清单 `[[pages]]`）：选程序、开始 / 停止、在听什么、最近几句、设置入口。
pub const HOME_PAGE: &str = "ui://interpreter/home";
/// [`HOME_PAGE`] 的页面。
pub const HOME_APP: &str = include_str!("../app/home.html");
/// 旧地址迁移表。
pub const OLD_PAGES: &[(&str, &str)] = &[
    ("ui://kotone/interpreter/home", HOME_PAGE),
    (OLD_LINES_PAGE, LINES_CARD),
];
/// 旧版“这局的同传”卡片地址（迁移目标为 [`LINES_CARD`]）。
pub const OLD_LINES_PAGE: &str = "ui://kotone/interpreter/lines";
/// 地基输出 `card` 一行一行累积的那种卡片。
pub const LINES_CARD: &str = "ui://kotone/companion/lines";
/// 页面里放文字的那个位置：`var MESSAGES = /*KOTONE_MESSAGES*/{};`。
pub const MESSAGES_SLOT: &str = "/*KOTONE_MESSAGES*/{}";

pub const TOOL_SPEAKER_START: &str = "interpreter.speaker.start";
pub const TOOL_MIC_START: &str = "interpreter.mic.start";
pub const TOOL_STOP: &str = "interpreter.stop";
pub const TOOL_STATUS: &str = "interpreter.status";
/// 只给自动化：记录翻好的一句双语字幕并推进分块滑动窗口。
pub const TOOL_RECORD: &str = "interpreter.record";
/// 只给首页：状态（设置、在听什么、最近几句、可监听的程序、她的模型能不能用、识别能不能用）。
pub const TOOL_HOME: &str = "interpreter.home";
/// 只给首页：扫描正在运行的语音软件和游戏进程。
pub const TOOL_PROCESSES: &str = "interpreter.processes";
/// 只给首页：保存同传设置。
pub const TOOL_HOME_SAVE: &str = "interpreter.home.save";
/// 保存设置前宿主调它（`[settings.test]`，插件设置页、`config.set` 都走这一道）。
pub const TOOL_SETTINGS_CHECK: &str = "interpreter.settings.check";
/// 自带的自动化的 id（`automations/*.luau`）。
pub const AUTOMATION_LISTEN: &str = "listen";
pub const AUTOMATION_SPEAK: &str = "speak";

/// 每听到一句发的事件。
pub const EVENT_HEARD: &str = "interpreter.heard";
/// 任一路停听时发的事件。
pub const EVENT_STOPPED: &str = "interpreter.stopped";

fn done(result: Result<Value, String>) -> Result<ToolOutput, ToolError> {
    result.map(ToolOutput::json).map_err(ToolError::new)
}

pub fn server() -> PluginServer {
    let listening = listen::Listening::new();
    let with = |l: &Arc<listen::Listening>| l.clone();
    let (speaker_start, mic_start, stop, status, record) = (
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
    );
    let (home, home_save, heard, ended, on_start, on_settings) = (
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
        with(&listening),
    );
    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool(TOOL_SPEAKER_START, move |ctx: Context, args: Value| {
            let l = speaker_start.clone();
            async move { done(l.start(ctx.bridge(), ListenSource::Speaker, &args).await) }
        })
        .tool(TOOL_MIC_START, move |ctx: Context, args: Value| {
            let l = mic_start.clone();
            async move { done(l.start(ctx.bridge(), ListenSource::Mic, &args).await) }
        })
        .tool(TOOL_STOP, move |ctx: Context, args: Value| {
            let l = stop.clone();
            async move { done(l.stop(ctx.bridge(), &args).await) }
        })
        .tool(TOOL_STATUS, move |ctx: Context, _args: Value| {
            let l = status.clone();
            async move { Ok(ToolOutput::json(l.full_state(ctx.bridge()).await)) }
        })
        .tool(TOOL_RECORD, move |ctx: Context, args: Value| {
            let l = record.clone();
            async move { done(l.record(ctx.bridge(), &args)) }
        })
        .tool(TOOL_HOME, move |ctx: Context, _args: Value| {
            let l = home.clone();
            async move { Ok(ToolOutput::json(home_status(&l, ctx.bridge()).await)) }
        })
        .tool(
            TOOL_PROCESSES,
            move |ctx: Context, _args: Value| async move {
                Ok(ToolOutput::json(json!({
                    "processes": processes::scan(ctx.bridge()).await,
                })))
            },
        )
        .tool(TOOL_HOME_SAVE, move |ctx: Context, args: Value| {
            let l = home_save.clone();
            async move { done(save(&l, ctx.bridge(), &args).await) }
        })
        .tool(
            TOOL_SETTINGS_CHECK,
            |ctx: Context, _args: Value| async move {
                done(check_settings(ctx.settings_test().map(|t| &t.values)))
            },
        )
        .app(HOME_PAGE, app_html(HOME_APP))
        .on_start(move |bridge: Bridge| {
            let l = on_start.clone();
            async move { l.publish(&bridge).await }
        })
        .on_settings_changed(move |bridge: Bridge, _changed| {
            let l = on_settings.clone();
            async move { l.publish(&bridge).await }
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

/// 首页的状态（[`TOOL_HOME`]）：在听什么、设置、已检测队友语言、常见目标语言、最近几句双语字幕、可监听程序、她的模型和识别能不能用。
pub async fn home_status(listening: &listen::Listening, bridge: &Bridge) -> Value {
    let mut out = listening.full_state(bridge).await;
    out["targets"] = json!(TARGETS);
    out["recent"] = json!(listening.recent());
    out["runningProcesses"] = json!(processes::scan(bridge).await);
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
    if let Ok(kotone) = bridge.state_get("kotone").await {
        if let Some(status) = kotone
            .get("plugins")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|p| p.get("id").and_then(Value::as_str) == Some("game-voice"))
            })
            .and_then(|p| p.get("status").and_then(Value::as_str))
        {
            out["gameVoiceEnabled"] = json!(status == "running");
        }
    }
    out["automations"] = json!({"listen": AUTOMATION_LISTEN, "speak": AUTOMATION_SPEAK});
    out
}

/// 首页改设置（[`TOOL_HOME_SAVE`]）：写进插件自己的设置（和插件设置页的表单是同一份），同步状态表，回改过以后的设置。
async fn save(
    listening: &listen::Listening,
    bridge: &Bridge,
    args: &Value,
) -> Result<Value, String> {
    let mut values = serde_json::Map::new();
    if let Some(app) = args.get("app").and_then(Value::as_str) {
        values.insert("app".into(), json!(prefs::parse_apps(app)?));
    }
    if let Some(target) = args.get("target").and_then(Value::as_str) {
        values.insert("target".into(), json!(prefs::parse_target(target)?));
    }
    if let Some(display) = args.get("display").and_then(Value::as_str) {
        match display {
            "bubble" | "danmaku" => {
                values.insert("display".into(), json!(display));
            }
            _ => return Err("怎么显示只能是 bubble 或 danmaku".into()),
        }
    }
    if let Some(speak_output) = args.get("speakOutput").and_then(Value::as_str) {
        match speak_output {
            "chat" | "voice" => {
                values.insert("speak_output".into(), json!(speak_output));
            }
            _ => return Err("我的发言输出方式只能是 chat 或 voice".into()),
        }
    }
    if let Some(speak_target) = args.get("speakTarget").and_then(Value::as_str) {
        let trimmed = speak_target.trim();
        let saved = if trimmed.is_empty() {
            String::new()
        } else {
            prefs::parse_target(trimmed)?
        };
        values.insert("speak_target".into(), json!(saved));
    }
    if let Some(engine_tool) = args.get("engineTool").and_then(Value::as_str) {
        values.insert(
            "engine_tool".into(),
            json!(prefs::parse_engine_tool(engine_tool)?),
        );
    }
    if values.is_empty() {
        return Err("要写至少一项设置".into());
    }
    bridge
        .settings_update(values)
        .await
        .map_err(|e| format!("没存上：{}", e.message))?;
    listening.publish(bridge).await;
    Ok(json!({"prefs": prefs(bridge).await.to_json()}))
}

/// 保存设置前的那一道（[`TOOL_SETTINGS_CHECK`]）：查进程名、目标语言、翻译引擎工具。
fn check_settings(values: Option<&serde_json::Map<String, Value>>) -> Result<Value, String> {
    let Some(values) = values else {
        return Ok(json!("能用"));
    };
    if let Some(app) = values.get("app").and_then(Value::as_str) {
        prefs::parse_apps(app)?;
    }
    if let Some(target) = values.get("target").and_then(Value::as_str) {
        prefs::parse_target(target)?;
    }
    if let Some(speak_target) = values.get("speak_target").and_then(Value::as_str) {
        if !speak_target.trim().is_empty() {
            prefs::parse_target(speak_target)?;
        }
    }
    if let Some(engine_tool) = values.get("engine_tool").and_then(Value::as_str) {
        prefs::parse_engine_tool(engine_tool)?;
    }
    Ok(json!("能用"))
}

/// 同传首页上设的那些（`plugins.interpreter.settings`）；读不到时按默认。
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

    /// 清单按内置插件校验无误；工具处理函数、旧页面迁移路径、配置字段及默认语言与 [`Prefs`] 一致。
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
        assert_eq!(manifest.uses, ["game-voice"]);
        let names: Vec<&str> = manifest.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                TOOL_SPEAKER_START,
                TOOL_MIC_START,
                TOOL_STOP,
                TOOL_STATUS,
                TOOL_RECORD,
                TOOL_HOME,
                TOOL_PROCESSES,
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
        assert_eq!(target.kind, kotone_plugin::FieldKind::String);
        assert!(target.options.is_empty());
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
