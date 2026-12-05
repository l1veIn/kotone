//! `hello`：Kotone 插件桥的最小例子（ADR 065 第 4 期）。只用官方 Rust SDK（`kotone-plugin` 的默认特性），每样东西一个：
//!
//! - 工具 `hello.greet`：跟某人打个招呼——发一件 `hello.greeted` 事件（清单 `[[events]]`），整块写自己的状态（`[state]`）；
//!   招呼语、语气取现在的设置（`kotone/settings.get`）；
//! - 设置（ADR 066 第 2 期）：`greeting`（文字）、`tone`（选项）、`token`（`secret`，凭据库里）；保存前 Kotone 调
//!   `hello.check_token`（`[settings.test]`，口令是 `wrong` 就不让存）；改了以后收到 `settings_changed`，把读到的设置记进状态；
//!   第 1 版的布尔 `formal` 在第 2 版换成了 `tone`，`on_migrate` 把旧值搬过去；
//! - `hello.check_token` 平时被调到、口令是 `expired` 时报“口令失效了”（插件页出“重新登录”）；
//! - 入口方法 `hello.chat`（`game_chat.send`，只给假游戏 `hello-game`）：Kotone 拿着输入锁回调工具 `hello.send_chat`，
//!   这一次调用期间借给它打字、按键，它把每一行打出去；
//! - 页面 `ui://hello/main` 和卡片 `ui://hello/cards/greeting`：同一份 MCP App 的 HTML（`app/greeting.html`），插件页里是
//!   整页（fullscreen），聊天里是卡片（inline），悬浮窗和游戏里只显示卡片的摘要（ADR 066）。它照 MCP Apps 跟宿主握手、
//!   跟着宿主的主题变、页面上的“再打个招呼”调 `hello.greet`（页面调工具，宿主记为玩家）；
//! - 侧栏小页面 `ui://hello/mini`（`app/mini.html`，ADR 066 第 3 期）：Kotone 左侧栏底部很小的一条，点“打招呼”调
//!   `hello.greet`（同样记为玩家在页面上点的）；
//! - 给玩家看的字的英文在 `messages/en.json`（ADR 066“国际化”：清单里写的中文就是键）；
//! - `hello.quit`：演示用，插件自己退出，Kotone 当它崩了、按退避重启。
//!
//! 同一份代码两种跑法：`hello.exe`（`src/main.rs`，第三方那样独立进程、经标准输入输出）和编进 Kotone（宿主给内存里的一对
//! 管道，`server().serve(read, write)`）。插件代码看不出区别。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kotone_plugin::sdk::{Context, LogLevel, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Value};

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 插件 id。
pub const ID: &str = "hello";
/// 卡片的地址。
pub const CARD: &str = "ui://hello/cards/greeting";
/// 整页的地址（和卡片同一份 HTML）。
pub const PAGE: &str = "ui://hello/main";
/// 页面和卡片的 HTML。
pub const APP_HTML: &str = include_str!("../app/greeting.html");
/// 侧栏底部的小页面的地址（清单 `[sidebar]`，ADR 066 第 3 期）。
pub const SIDEBAR: &str = "ui://hello/mini";
/// 侧栏小页面的 HTML。
pub const MINI_HTML: &str = include_str!("../app/mini.html");

/// 现在的招呼语和语气（读不到设置时用清单里的默认值）。
async fn greeting(ctx: &Context) -> (String, String) {
    let values = match ctx.bridge().settings().await {
        Ok(settings) => settings.values,
        Err(_) => kotone_plugin::validate::effective_values(
            &ctx.bridge()
                .manifest()
                .settings
                .as_ref()
                .map(|s| s.fields.clone())
                .unwrap_or_default(),
            &serde_json::Map::new(),
        ),
    };
    let text = |key: &str, fallback: &str| {
        values
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or(fallback)
            .to_string()
    };
    (text("greeting", "你好"), text("tone", "随意"))
}

/// `hello.greet`：发事件、写状态、回一句话（`structuredContent` 给自动化和卡片）。
async fn greet(ctx: Context, args: Value, count: Arc<AtomicU64>) -> Result<ToolOutput, ToolError> {
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if name.is_empty() {
        return Err(ToolError::new("要写跟谁打招呼（name）"));
    }
    let count = count.fetch_add(1, Ordering::SeqCst) + 1;
    let bridge = ctx.bridge();
    // 一瞬间发生的事：发事件（自动化可以 on.event 它）
    bridge
        .emit("hello.greeted", json!({ "name": name, "count": count }))
        .await?;
    // “此刻长什么样”：写状态（不上总线）
    bridge
        .state_put(json!({ "greetings": count, "last": name }))
        .await?;
    bridge
        .log(LogLevel::Info, format!("跟 {name} 打了第 {count} 次招呼"))
        .await;
    let (greeting, tone) = greeting(&ctx).await;
    let end = if tone == "正式" { "。" } else { "！" };
    let text = format!("{greeting}，{name}{end}");
    Ok(ToolOutput {
        text: text.clone(),
        structured: Some(json!({ "text": text, "name": name, "count": count })),
    })
}

/// `hello.send_chat`：只在入口回调里能用。参数是入口给的 `{text, lines, channel, send}`；每一行：按 Enter 打开聊天框、
/// 打字、（`send` 时）按 Enter 发出去。回 `{sentLines}`。
async fn send_chat(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let Some(entry) = ctx.entry() else {
        return Err(ToolError::new(
            "hello.send_chat 只在 Kotone 的入口回调里用（发到游戏聊天）",
        ));
    };
    let lines: Vec<String> = match args.get("lines").and_then(Value::as_array) {
        Some(lines) => lines
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        None => args
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect(),
    };
    let send = args.get("send").and_then(Value::as_bool).unwrap_or(true);
    // 按键前看一眼前台（前台不是游戏就别按；这里只记下来，假游戏没有窗口）
    let front = entry.foreground().await?;
    let mut sent = 0;
    for line in lines.iter().filter(|l| !l.trim().is_empty()) {
        entry.key("Enter").await?;
        entry.type_text(line).await?;
        if send {
            entry.key("Enter").await?;
        }
        sent += 1;
    }
    Ok(ToolOutput {
        text: format!("发了 {sent} 行"),
        structured: Some(json!({ "sentLines": sent, "foreground": front.process })),
    })
}

/// `hello.check_token`：保存设置前的测试（`_meta.kotone/settingsTest` 里是还没存的那份）——口令是 `wrong` 就说不能用。
/// 平时被调到（不是测试）时看存着的口令：是 `expired` 就报“口令失效了”。
async fn check_token(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    let bridge = ctx.bridge();
    if let Some(test) = ctx.settings_test() {
        let token = match test.secrets.get("token") {
            Some(changed) => changed.as_str().map(str::to_string),
            None => bridge.secret_get("token").await?,
        };
        return match token.as_deref() {
            Some("wrong") => Err(ToolError::new("口令不对，换一个再存")),
            _ => Ok(ToolOutput::text("能用")),
        };
    }
    if bridge.secret_get("token").await?.as_deref() == Some("expired") {
        bridge.settings_invalid("token", Some("口令过期了")).await?;
        return Err(ToolError::new("口令过期了"));
    }
    Ok(ToolOutput::text("能用"))
}

/// 设置改了：读一遍现在的设置，记进状态（让人看得到插件收到了）。
async fn settings_changed(bridge: kotone_plugin::sdk::Bridge, changed: Vec<String>) {
    let values = bridge
        .settings()
        .await
        .map(|s| s.values)
        .unwrap_or_default();
    let _ = bridge
        .state_patch(json!({ "settings": {
            "changed": changed,
            "greeting": values.get("greeting"),
            "tone": values.get("tone"),
        }}))
        .await;
}

/// 自带的自动化开关变了（收尾小修 11f）：记进状态（让人看得到插件收到了）。
async fn automations_changed(
    bridge: kotone_plugin::sdk::Bridge,
    switches: std::collections::BTreeMap<String, bool>,
) {
    let _ = bridge.state_patch(json!({ "automations": switches })).await;
}

/// 第 1 版（布尔 `formal`）→ 第 2 版（选项 `tone`）。招呼语原样留着。
async fn migrate(
    _bridge: kotone_plugin::sdk::Bridge,
    params: kotone_plugin::bridge::MigrateParams,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut values = params.values;
    if params.from < 2 {
        let formal = values
            .remove("formal")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        values.insert("tone".into(), json!(if formal { "正式" } else { "随意" }));
    }
    Ok(values)
}

/// `hello.quit`：过一小会儿自己退出（先把这次调用回完）。
async fn quit(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    let bridge = ctx.bridge().clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        bridge.exit(3);
    });
    Ok(ToolOutput::text("这就退出"))
}

/// 这个插件（MCP 服务器）。每次调都是新的一份（宿主每次启动进程内的插件都要一份新的）。
pub fn server() -> PluginServer {
    let count = Arc::new(AtomicU64::new(0));
    PluginServer::from_toml(MANIFEST)
        .expect("hello 的清单读得进来")
        .tool("hello.greet", move |ctx, args| {
            greet(ctx, args, count.clone())
        })
        .tool("hello.send_chat", send_chat)
        .tool("hello.check_token", check_token)
        .tool("hello.quit", quit)
        .app(PAGE, APP_HTML)
        .app(CARD, APP_HTML)
        .app(SIDEBAR, MINI_HTML)
        .on_settings_changed(settings_changed)
        .on_automations_changed(automations_changed)
        .on_migrate(migrate)
        .on_stop(|bridge, reason| async move {
            bridge
                .log(LogLevel::Warning, format!("停下了：{reason}"))
                .await;
        })
}
