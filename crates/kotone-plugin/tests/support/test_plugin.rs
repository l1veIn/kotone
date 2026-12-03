//! 测试用的小插件（不是第 4 期的 `hello`）：两种传输跑同一份测试（ADR 065“风险”）。进程内的由测试直接起
//! （`server()`），独立进程的是 `examples/bridge_test_plugin.rs`（同一份代码）。
//!
//! 每个工具调一样桥上的东西，把结果（或者错误种类）原样交回去，测试看宿主怎么回。

#![allow(dead_code)]

use std::time::Duration;

use kotone_plugin::bridge::{method, BridgeError};
use kotone_plugin::sdk::{
    Bridge, Context, EntryCall, LogLevel, PluginServer, ToolError, ToolOutput,
};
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
description = "写状态：put / patch，可以指定命名空间；count = 连写几次（vary = 第 i 次的 hp 写成 i）；raw = 原样当桥请求的参数发"
effect = "read"
visible_to = ["automation"]
input_schema = { type = "object", properties = { op = { type = "string" }, namespace = { type = "string" }, value = { type = "object" }, count = { type = "integer" }, vary = { type = "boolean" }, raw = { type = "object" } }, required = ["op", "value"] }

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

[[tools]]
name = "bridge-test.method"
description = "入口回调：照 steps 一步步用借来的原语"
effect = "game"
visible_to = []

[[tools]]
name = "bridge-test.mic"
description = "麦克风在不在用"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "bridge-test.hotwords"
description = "识别时的热词：game 的词"
effect = "read"
visible_to = []

[[methods]]
name = "bridge-test.chat_tool"
entry = "game_chat.send"
games = ["farmsim"]
tool = "bridge-test.method"

[[methods]]
name = "bridge-test.voice"
entry = "game_voice.say"
tool = "bridge-test.method"

[[methods]]
name = "bridge-test.chat_keys"
entry = "game_chat.send"
games = ["farmsim"]
scene = "inGame"
keys = { open = "Shift+Enter", send = "Enter", pre_send_ms = 20, channels = [{ id = "team", label = "队伍", open = "Y", default = true }] }

[hotwords]
tool = "bridge-test.hotwords"

#resources
[[resources]]
kind = "speaker"
id = "out"
description = "放声音时让着她"

[[resources]]
kind = "microphone"
id = "mic"
description = "玩家说话时不抢麦"

[[resources]]
kind = "screen_region"
id = "minimap"
label = "小地图"
description = "弹幕和标注让开小地图"
game = "farmsim"
space = "game"
rect = [0.82, 0.72, 1.0, 1.0]
#end-resources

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
schema = { type = "object", properties = { hp = { type = "integer", description = "血量（点）" }, name = { type = "string", description = "名字" }, chat = { type = "object", description = "每个游戏发聊天的按键数据" } } }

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
    // 原样发（看宿主认不认参数里多写的东西，比如自己报的身份）
    if let Some(raw) = args.get("raw") {
        let method = if op == "patch" {
            method::STATE_PATCH
        } else {
            method::STATE_PUT
        };
        let outcome = bridge.request(method, raw.clone()).await.map(drop);
        return Ok(ToolOutput::json(match outcome {
            Ok(()) => json!({"ok": true}),
            Err(e) => kind(&e),
        }));
    }
    // 连写几次（看写入频率保护）
    if let Some(count) = arg(&args, "count").as_u64() {
        let mut written = 0;
        let mut errors = Vec::new();
        let vary = arg(&args, "vary") == &json!(true);
        for i in 0..count {
            let mut value = value.clone();
            if vary {
                value["hp"] = json!(i);
            }
            let outcome = if op == "patch" {
                bridge.state_patch(value).await
            } else {
                bridge.state_put(value).await
            };
            match outcome {
                Ok(()) => written += 1,
                Err(e) => errors.push(kind(&e)),
            }
        }
        return Ok(ToolOutput::json(
            json!({"written": written, "errors": errors}),
        ));
    }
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

/// 听到的句子、宿主停了一路交到插件的钩子（`on_heard` / `on_listen_ended`）的先后：第几个交到的（写进日志，测试照它比先后）。
static LISTEN_DELIVERED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 正在睡的几次 `sleep`，按 `tag` 分（被取消、丢掉时减一）：`{"count": true, "tag": …}` 时回它（看宿主丢掉调用时有没有告诉
/// 插件；按 tag 分免得和同一进程里别的测试的 `sleep` 混在一起）。
static SLEEPING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

async fn sleep(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let tag = arg(&args, "tag").as_str().unwrap_or("").to_string();
    if arg(&args, "count").as_bool() == Some(true) {
        let n = SLEEPING
            .lock()
            .unwrap()
            .iter()
            .filter(|t| **t == tag)
            .count();
        return Ok(ToolOutput::json(json!(n)));
    }
    struct Sleeping(String);
    impl Drop for Sleeping {
        fn drop(&mut self) {
            let mut all = SLEEPING.lock().unwrap();
            if let Some(at) = all.iter().position(|t| *t == self.0) {
                all.remove(at);
            }
        }
    }
    SLEEPING.lock().unwrap().push(tag.clone());
    let _sleeping = Sleeping(tag);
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

/// 直接发一个桥请求。带 `laterMs` 时不在这次调用里发：留一个后台任务，调用结束 `laterMs` 毫秒以后再发，结果写进日志
/// （`raw later: <种类或 ok>`）——像插件自己的后台循环。带 `started`（名字的数组）时这一次声明这几件“玩家开的”
/// （`Context::player_started`），没有 `method` 就只声明；`fail: true` 时这一次说没做成。
async fn raw(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    for key in arg(&args, "started")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        ctx.player_started(key);
    }
    if arg(&args, "fail").as_bool() == Some(true) {
        return Err(ToolError::new("说好了没做成"));
    }
    if text(&args, "method").is_empty() {
        return Ok(ToolOutput::json(json!({"started": arg(&args, "started")})));
    }
    if let Some(ms) = arg(&args, "laterMs").as_u64() {
        let bridge = ctx.bridge().clone();
        let method = text(&args, "method");
        let params = arg(&args, "params").clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            let what = match bridge.request(&method, params).await {
                Ok(_) => "ok".to_string(),
                Err(e) => e.kind.map_or("other", |k| k.name()).to_string(),
            };
            bridge
                .log(LogLevel::Warning, format!("raw later: {method} {what}"))
                .await;
        });
        return Ok(ToolOutput::json(json!({"later": true})));
    }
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

/// 清单：`id` 换掉 `bridge-test`（凭据隔离要两个插件），`activation` 换掉 `"on_demand"`（写 TOML 的值）。id 以 `-bare`
/// 结尾的不声明共享资源（测“没声明的拿不到”）。
pub fn manifest_text(id: &str, activation: &str) -> String {
    let mut text = MANIFEST.to_string();
    if id.ends_with("-bare") {
        let start = text.find("#resources").unwrap();
        let end = text.find("#end-resources").unwrap();
        text.replace_range(start..end, "");
    }
    text.replace("bridge-test", id).replace(
        r#"activation = "on_demand""#,
        &format!("activation = {activation}"),
    )
}

/// 入口回调里的一步（`steps` 里的一项）：用借来的原语，结果（或错误种类）原样记下。不在入口回调里时，拿 `args.token`
/// （没有就是 `nope`）自己发桥的请求，看宿主拒不拒。
async fn step(ctx: &Context, entry: Option<&EntryCall>, token: &str, step: &Value) -> Value {
    let op = text(step, "op");
    let keys = text(step, "keys");
    let ms = arg(step, "ms").as_u64().unwrap_or(0);
    let done = |r: Result<(), BridgeError>| match r {
        Ok(()) => json!({"ok": true}),
        Err(e) => kind(&e),
    };
    let Some(entry) = entry else {
        // 回调外：自己带令牌发
        let (name, params) = match op.as_str() {
            "type" => (
                method::INPUT_TYPE,
                json!({"token": token, "text": text(step, "text")}),
            ),
            "synth" => (
                method::VOICE_SYNTHESIZE,
                json!({"token": token, "text": text(step, "text")}),
            ),
            "fg" => (method::INPUT_FOREGROUND, json!({"token": token})),
            _ => (
                method::INPUT_KEY,
                json!({"token": token, "keys": keys, "action": "press"}),
            ),
        };
        return match ctx.bridge().request(name, params).await {
            Ok(value) => json!({"ok": true, "result": value}),
            Err(e) => kind(&e),
        };
    };
    match op.as_str() {
        "press" => done(entry.key(&keys).await),
        "down" => done(entry.key_down(&keys).await),
        "up" => done(entry.key_up(&keys).await),
        "type" => done(entry.type_text(&text(step, "text")).await),
        "wait" => done(entry.wait(Duration::from_millis(ms)).await),
        "fg" => match entry.foreground().await {
            Ok(front) => json!({"ok": true, "process": front.process, "isKotone": front.is_kotone}),
            Err(e) => kind(&e),
        },
        "synth" => match entry.synthesize(&text(step, "text")).await {
            Ok((pcm, rate)) => json!({"ok": true, "samples": pcm.len(), "rate": rate}),
            Err(e) => kind(&e),
        },
        // 忙 ms 毫秒，每 every 毫秒报一次进度（`notifications/progress`）
        "busy" => {
            let every = Duration::from_millis(arg(step, "every").as_u64().unwrap_or(300));
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_millis(ms) {
                tokio::time::sleep(every).await;
                ctx.progress("还在忙").await;
            }
            json!({"ok": true})
        }
        // 插件自己睡（卡住不回）
        "sleep" => {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            json!({"ok": true})
        }
        // 卡住、不理取消（不走 SDK 的取消）：一个脱离这次调用的任务睡 ms 毫秒以后拿这一次的原语按键，结果写进日志
        // （`stall: <种类>`）；这一步一直等它（这次调用被取消时这一步被丢掉，任务照样按）
        "stall" => {
            let entry = entry.clone();
            let bridge = ctx.bridge().clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                let what = match entry.key(&keys).await {
                    Ok(()) => "ok".to_string(),
                    Err(e) => e.kind.map_or("other", |k| k.name()).to_string(),
                };
                bridge
                    .log(LogLevel::Warning, format!("stall: {what}"))
                    .await;
                let _ = tx.send(());
            });
            let _ = rx.await;
            json!({"ok": true})
        }
        // 留一个后台任务，回调结束 ms 毫秒以后还拿这一次的原语按键：结果写进日志
        "late" => {
            let entry = entry.clone();
            let bridge = ctx.bridge().clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                let outcome = entry.key(&keys).await;
                let what = match outcome {
                    Ok(()) => "ok".to_string(),
                    Err(e) => e.kind.map_or("other", |k| k.name()).to_string(),
                };
                bridge.log(LogLevel::Warning, format!("late: {what}")).await;
            });
            json!({"ok": true})
        }
        other => json!({"error": "unknown", "message": other}),
    }
}

async fn entry_method(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let entry = ctx.entry();
    let token = args
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("nope")
        .to_string();
    let mut results = Vec::new();
    for item in arg(&args, "steps").as_array().cloned().unwrap_or_default() {
        results.push(step(&ctx, entry.as_ref(), &token, &item).await);
    }
    Ok(ToolOutput::json(json!({
        "inEntry": entry.is_some(),
        "entry": entry.as_ref().map(|e| e.entry().to_string()),
        "game": entry.as_ref().and_then(|e| e.game().map(str::to_string)),
        "token": entry.as_ref().map(|e| e.token().to_string()),
        "args": args,
        "results": results,
    })))
}

async fn mic(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(
        match ctx.bridge().microphone_in_use().await {
            Ok(in_use) => json!({"inUse": in_use}),
            Err(e) => kind(&e),
        },
    ))
}

/// 热词：`{game}的词`，带一个要去掉的空词和一个前后有空白的。
async fn hotwords(_ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let game = text(&args, "game");
    Ok(ToolOutput::json(
        json!({"words": [format!("{game}的词"), "", "  补刀  ", "补刀"]}),
    ))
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
        .tool(&tool("method"), entry_method)
        .tool(&tool("mic"), mic)
        .tool(&tool("hotwords"), hotwords)
        .on_stop(|bridge: Bridge, reason: String| async move {
            bridge
                .log(LogLevel::Warning, format!("停下了：{reason}"))
                .await;
        })
        // 听到的一句（第 4 步 6a）：写进日志（`听到 <id> <哪一路> <程序或 -> <语种或 -> ：<原文>（第 n 个交到）`；日志也是通知，
        // 到宿主的先后不一定——宿主（rmcp）每条通知起一个任务处理——交到的先后看 n，[`LISTEN_DELIVERED`]）
        .on_heard(
            |bridge: Bridge, heard: kotone_plugin::bridge::Heard| async move {
                let n = LISTEN_DELIVERED.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                bridge
                    .log(
                        LogLevel::Warning,
                        format!(
                            "听到 {} {} {} {}：{}（第 {n} 个交到）",
                            heard.session,
                            heard.source.as_str(),
                            heard.app.as_deref().unwrap_or("-"),
                            heard.language.as_deref().unwrap_or("-"),
                            heard.text
                        ),
                    )
                    .await;
            },
        )
        .on_listen_ended(
            |bridge: Bridge, ended: kotone_plugin::bridge::ListenEnded| async move {
                bridge
                    .log(
                        LogLevel::Warning,
                        // 和听到的句子同一个计数：结束是不是在它前面的句子之后交到插件，看 n（日志到宿主的先后不一定）
                        format!(
                            "停了一路 {}：{}（第 {} 个交到）",
                            ended.session,
                            ended.reason,
                            LISTEN_DELIVERED.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
                        ),
                    )
                    .await;
            },
        )
}
