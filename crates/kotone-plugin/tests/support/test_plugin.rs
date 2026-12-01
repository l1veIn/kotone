//! 测试用的小插件（不是第 4 期的 `hello`）：两种传输跑同一份测试（ADR 065“风险”）。进程内的由测试直接起
//! （`server()`），独立进程的是 `examples/bridge_test_plugin.rs`（同一份代码）。
//!
//! 每个工具调一样桥上的东西，把结果（或者错误种类）原样交回去，测试看宿主怎么回。

#![allow(dead_code)]

use std::time::Duration;

use kotone_plugin::bridge::{method, BridgeError};
use kotone_plugin::sdk::{Bridge, Context, LogLevel, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Value};

pub const ID: &str = "bridge-test";

pub const MANIFEST: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "bridge-test"
name = "桥测试"
version = "0.1.0"
activation = "on_demand"
redact = ["token"]

[[tools]]
name = "bridge-test.emit"
description = "发 count 件事"
effect = "read"
visible_to = ["automation"]
input_schema = { type = "object", properties = { event = { type = "string" }, data = { type = "object" }, count = { type = "integer" } }, required = ["event"] }

[[tools]]
name = "bridge-test.state"
description = "写状态：put / patch，可以指定命名空间"
effect = "read"
visible_to = ["automation"]
input_schema = { type = "object", properties = { op = { type = "string" }, namespace = { type = "string" }, value = { type = "object" } }, required = ["op", "value"] }

[[tools]]
name = "bridge-test.source"
description = "报数据源"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.secret"
description = "读写凭据：get / set"
effect = "local"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.synthesize"
description = "合成一句"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.audible"
description = "伙伴在不在出声"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.sleep"
description = "睡 ms 毫秒，每 progress_ms 报一次进度"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.crash"
description = "自己结束"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.whoami"
description = "进程号和目录"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.log"
description = "写一条日志"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.ask"
description = "问玩家"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.raw"
description = "直接发一个桥的请求"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.ocr"
description = "读屏幕上的字、看本地识别能不能用"
effect = "read"
visible_to = ["automation"]

[[events]]
name = "bridge-test.live_ping"
label = "要实时数据开着才发的事"
needs = ["live"]
schema = { type = "object" }

[[events]]
name = "bridge-test.ping"
label = "测试的一件事"
schema = { type = "object", properties = { n = { type = "integer", description = "第几件" } }, required = ["n"], additionalProperties = false }

[state]
schema = { type = "object", properties = { hp = { type = "integer", description = "血量（点）" }, name = { type = "string", description = "名字" } } }

[[sources]]
id = "live"
name = "实时数据"
description = "测试用的数据源"
"#;

fn kind(error: &BridgeError) -> Value {
    json!({"error": error.kind.map(|k| k.name()), "message": error.message})
}

fn arg<'a>(args: &'a Value, name: &str) -> &'a Value {
    args.get(name).unwrap_or(&Value::Null)
}

fn text(args: &Value, name: &str) -> String {
    arg(args, name).as_str().unwrap_or_default().to_string()
}

async fn emit(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let event = text(&args, "event");
    let count = arg(&args, "count").as_u64().unwrap_or(1);
    let data = args.get("data").cloned().unwrap_or_else(|| json!({}));
    let mut sent = 0;
    let mut errors = Vec::new();
    for _ in 0..count {
        match ctx.bridge().emit(&event, data.clone()).await {
            Ok(_) => sent += 1,
            Err(e) => errors.push(kind(&e)),
        }
    }
    Ok(ToolOutput::json(json!({"sent": sent, "errors": errors})))
}

async fn state(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let op = text(&args, "op");
    let value = arg(&args, "value").clone();
    let bridge = ctx.bridge();
    let outcome = match (op.as_str(), args.get("namespace")) {
        ("put", None) => bridge.state_put(value).await,
        ("patch", None) => bridge.state_patch(value).await,
        ("put", Some(ns)) => bridge
            .request(method::STATE_PUT, json!({"namespace": ns, "value": value}))
            .await
            .map(drop),
        ("patch", Some(ns)) => bridge
            .request(
                method::STATE_PATCH,
                json!({"namespace": ns, "patch": value}),
            )
            .await
            .map(drop),
        _ => return Err(ToolError::new("op 是 put / patch")),
    };
    Ok(ToolOutput::json(match outcome {
        Ok(()) => json!({"ok": true}),
        Err(e) => kind(&e),
    }))
}

async fn source(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let outcome = ctx
        .bridge()
        .source_status(
            &text(&args, "source"),
            arg(&args, "available").as_bool().unwrap_or(true),
            args.get("reason").and_then(Value::as_str),
        )
        .await;
    Ok(ToolOutput::json(match outcome {
        Ok(()) => json!({"ok": true}),
        Err(e) => kind(&e),
    }))
}

async fn secret(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let name = text(&args, "name");
    let bridge = ctx.bridge();
    let outcome = match text(&args, "op").as_str() {
        "get" => bridge.secret_get(&name).await.map(|v| json!({"value": v})),
        "set" => bridge
            .secret_set(&name, args.get("value").and_then(Value::as_str))
            .await
            .map(|()| json!({"ok": true})),
        _ => return Err(ToolError::new("op 是 get / set")),
    };
    Ok(ToolOutput::json(outcome.unwrap_or_else(|e| kind(&e))))
}

async fn synthesize(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(
        match ctx.bridge().synthesize(&text(&args, "text")).await {
            Ok((pcm, rate)) => json!({"samples": pcm.len(), "rate": rate}),
            Err(e) => kind(&e),
        },
    ))
}

async fn audible(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(
        match ctx.bridge().companion_audible().await {
            Ok(audible) => json!({"audible": audible}),
            Err(e) => kind(&e),
        },
    ))
}

async fn sleep(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let ms = arg(&args, "ms").as_u64().unwrap_or(1000);
    let every = arg(&args, "progress_ms").as_u64().unwrap_or(0);
    let start = std::time::Instant::now();
    let total = Duration::from_millis(ms);
    while start.elapsed() < total {
        let step = if every > 0 {
            Duration::from_millis(every).min(total - start.elapsed())
        } else {
            total - start.elapsed()
        };
        tokio::time::sleep(step).await;
        if every > 0 {
            ctx.progress("还在睡").await;
        }
    }
    Ok(ToolOutput::text("睡醒了"))
}

async fn crash(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    let bridge = ctx.bridge().clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        bridge.exit(3);
    });
    Ok(ToolOutput::text("要结束了"))
}

async fn whoami(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    let dirs = ctx.bridge().dirs();
    Ok(ToolOutput::json(json!({
        "pid": std::process::id(),
        "host": ctx.bridge().host().map(|h| h.plugin),
        "data": dirs.map(|d| d.data),
        "envData": std::env::var(kotone_plugin::bridge::env::DATA).ok(),
        "envKotoneHome": std::env::var("KOTONE_HOME").ok(),
    })))
}

async fn log(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let level = match text(&args, "level").as_str() {
        "debug" => LogLevel::Debug,
        "info" => LogLevel::Info,
        "error" => LogLevel::Error,
        _ => LogLevel::Warning,
    };
    ctx.bridge().log(level, text(&args, "message")).await;
    Ok(ToolOutput::text("写了"))
}

async fn ask(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let choices: Vec<String> = arg(&args, "choices")
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| c.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let refs: Vec<&str> = choices.iter().map(String::as_str).collect();
    Ok(ToolOutput::json(
        match ctx
            .bridge()
            .ask_player(&text(&args, "message"), &refs)
            .await
        {
            Ok(choice) => json!({"choice": choice}),
            Err(e) => kind(&e),
        },
    ))
}

async fn ocr(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let bridge = ctx.bridge();
    let texts = bridge
        .screen_ocr(
            &text(&args, "process"),
            [0.0, 0.0, 0.5, 0.5],
            arg(&args, "local_only").as_bool().unwrap_or(false),
        )
        .await;
    let local = bridge.local_ocr().await;
    Ok(ToolOutput::json(json!({
        "texts": match texts {
            Ok(texts) => serde_json::to_value(texts).unwrap(),
            Err(e) => kind(&e),
        },
        "local": match local {
            Ok(local) => serde_json::to_value(local).unwrap(),
            Err(e) => kind(&e),
        },
    })))
}

async fn raw(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(
        match ctx
            .bridge()
            .request(&text(&args, "method"), arg(&args, "params").clone())
            .await
        {
            Ok(value) => json!({"result": value}),
            Err(e) => kind(&e),
        },
    ))
}

/// 清单：`id` 换掉 `bridge-test`（凭据隔离要两个插件），`activation` 换掉 `"on_demand"`（写 TOML 的值）。
pub fn manifest_text(id: &str, activation: &str) -> String {
    MANIFEST.replace("bridge-test", id).replace(
        r#"activation = "on_demand""#,
        &format!("activation = {activation}"),
    )
}

/// 这个小插件（id 是 [`ID`]，按需启动）。
pub fn server() -> PluginServer {
    server_with(ID, r#""on_demand""#)
}

/// 换个 id、换个启动时机的同一个插件。独立进程的经环境变量 `BRIDGE_TEST_ID`、`BRIDGE_TEST_ACTIVATION` 换。
pub fn server_with(id: &str, activation: &str) -> PluginServer {
    let tool = |name: &str| format!("{id}.{name}");
    PluginServer::from_toml(&manifest_text(id, activation))
        .expect("测试插件的清单读得进来")
        .tool(&tool("emit"), emit)
        .tool(&tool("state"), state)
        .tool(&tool("source"), source)
        .tool(&tool("secret"), secret)
        .tool(&tool("synthesize"), synthesize)
        .tool(&tool("audible"), audible)
        .tool(&tool("sleep"), sleep)
        .tool(&tool("crash"), crash)
        .tool(&tool("whoami"), whoami)
        .tool(&tool("log"), log)
        .tool(&tool("ask"), ask)
        .tool(&tool("raw"), raw)
        .tool(&tool("ocr"), ocr)
        .on_stop(|bridge: Bridge, reason: String| async move {
            bridge
                .log(LogLevel::Warning, format!("停下了：{reason}"))
                .await;
        })
}
