//! 假宿主测试框架（`testing` 特性，ADR 065 第 4 期）自己的测试：规矩和真宿主一样（命名空间、登记、Schema、令牌只在这一次、
//! 持锁硬上限、数据开关、共享资源），记下插件发了什么。
#![cfg(feature = "testing")]

use std::time::{Duration, Instant};

use kotone_plugin::bridge::{method, ErrorKind, KeyAction, ListenSource};
use kotone_plugin::sdk::{Context, LogLevel, PluginServer, ToolError, ToolOutput};
use kotone_plugin::testing::{Fake, FakeHost, Lent, KEYBOARD_BUSY, TIMED_OUT};
use serde_json::{json, Value};

const MANIFEST: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "probe"
name = "探针"
version = "0.1.0"
activation = "always"

[[tools]]
name = "probe.raw"
description = "直接发一个桥的请求，把结果或错误种类交回去"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "probe.method"
description = "入口回调：按下 Shift、按一下 Enter、睡 sleep 毫秒；late 毫秒以后再按一下（看令牌作废没有）"
effect = "game"
visible_to = []

[[tools]]
name = "probe.ask"
description = "问玩家"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "probe.sleep"
description = "睡 ms 毫秒，每 progress_ms 报一次进度"
effect = "read"
visible_to = ["automation"]

[[methods]]
name = "probe.chat"
entry = "game_chat.send"
games = ["farmsim"]
tool = "probe.method"

[[methods]]
name = "probe.voice"
entry = "game_voice.say"
tool = "probe.method"

[[events]]
name = "probe.ping"
label = "测试的一件事"
schema = { type = "object", properties = { n = { type = "integer", description = "第几件" } }, required = ["n"] }

[[events]]
name = "probe.live"
label = "要实时数据开着才发"
needs = ["live"]
schema = { type = "object" }

[state]
schema = { type = "object", properties = { hp = { type = "integer", description = "血量（点）" } } }

[[sources]]
id = "live"
name = "实时数据"
description = "测试用"
"#;

async fn raw(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    // started：这一次声明的“玩家开的”；fail：这一次说没做成
    for key in args["started"].as_array().into_iter().flatten() {
        ctx.player_started(key.as_str().unwrap_or_default());
    }
    if args["fail"].as_bool() == Some(true) {
        return Err(ToolError::new("说好了没做成"));
    }
    // switch：SDK 记着的那条自带自动化开没开（收尾小修 11f；probe 没注册 on_automations_changed）
    if let Some(name) = args["switch"].as_str() {
        return Ok(ToolOutput::json(json!({
            "enabled": ctx.bridge().automation_enabled(name),
            "known": ctx.bridge().automation_switches().is_some(),
        })));
    }
    let name = args["method"].as_str().unwrap_or_default().to_string();
    if name.is_empty() {
        return Ok(ToolOutput::json(json!({})));
    }
    Ok(ToolOutput::json(
        match ctx.bridge().request(&name, args["params"].clone()).await {
            Ok(value) => json!({"ok": value}),
            Err(e) => json!({"error": e.kind.map(|k| k.name())}),
        },
    ))
}

async fn entry_method(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let entry = ctx.entry().ok_or_else(|| ToolError::new("不是入口回调"))?;
    // steps：带上这一次的令牌直接发桥的请求，把每个的结果（或错误种类）交回去
    if let Some(steps) = args["steps"].as_array() {
        let mut out = Vec::new();
        for step in steps {
            let mut params = step["params"].clone();
            params["token"] = json!(entry.token());
            out.push(
                match ctx
                    .bridge()
                    .request(step["method"].as_str().unwrap_or_default(), params)
                    .await
                {
                    Ok(_) => json!("ok"),
                    Err(e) => json!(e.kind.map(|k| k.name())),
                },
            );
        }
        return Ok(ToolOutput::json(json!({ "results": out })));
    }
    entry.key_down("Shift").await?;
    entry.key("Enter").await?;
    if let Some(text) = args["say"].as_str() {
        let first = entry.synthesize(text).await.is_ok();
        let second = entry.synthesize(text).await.is_ok();
        let other = entry.synthesize("别的话").await.is_ok();
        return Ok(ToolOutput::json(
            json!({"first": first, "second": second, "other": other}),
        ));
    }
    if let Some(late) = args["late"].as_u64() {
        let entry = entry.clone();
        let bridge = ctx.bridge().clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(late)).await;
            let what = match entry.key("Enter").await {
                Ok(()) => "ok".to_string(),
                Err(e) => e.kind.map_or("other", |k| k.name()).to_string(),
            };
            bridge.log(LogLevel::Warning, format!("late: {what}")).await;
        });
    }
    let sleep = Duration::from_millis(args["sleep"].as_u64().unwrap_or(0));
    // progress_ms：睡的时候每这么久报一次进度
    match args["progress_ms"].as_u64().map(Duration::from_millis) {
        Some(every) => {
            let start = Instant::now();
            while start.elapsed() < sleep {
                tokio::time::sleep(every).await;
                ctx.progress("还在睡").await;
            }
        }
        None => tokio::time::sleep(sleep).await,
    }
    Ok(ToolOutput::json(json!({"token": entry.token()})))
}

async fn ask(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    let choice = ctx.bridge().ask_player("选一个", &["上路", "下路"]).await?;
    Ok(ToolOutput::json(json!({"choice": choice})))
}

async fn sleep(ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let total = Duration::from_millis(args["ms"].as_u64().unwrap_or(0));
    let every = args["progress_ms"].as_u64().map(Duration::from_millis);
    let start = Instant::now();
    while start.elapsed() < total {
        let left = total - start.elapsed();
        tokio::time::sleep(every.map_or(left, |e| e.min(left))).await;
        if every.is_some() {
            ctx.progress("还在睡").await;
        }
    }
    Ok(ToolOutput::text("睡醒了"))
}

fn server_from(manifest: &str) -> PluginServer {
    PluginServer::from_toml(manifest)
        .unwrap()
        .tool("probe.raw", raw)
        .tool("probe.method", entry_method)
        .tool("probe.ask", ask)
        .tool("probe.sleep", sleep)
}

fn server() -> PluginServer {
    server_from(MANIFEST)
}

async fn bridge_call(host: &FakeHost, name: &str, params: Value) -> Value {
    host.call_tool("probe.raw", json!({"method": name, "params": params}))
        .await
        .unwrap()
        .structured
        .unwrap()
}

/// 事件：登记过、自己的、合 Schema 的才记下；数据开关关着的回 source_off。
#[tokio::test]
async fn events_follow_the_rules() {
    let host = FakeHost::start_with(
        server(),
        Fake {
            sources_off: vec!["live".into()],
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let ok = bridge_call(
        &host,
        method::EVENT_EMIT,
        json!({"event": "probe.ping", "data": {"n": 1}, "game": "farmsim"}),
    )
    .await;
    assert_eq!(ok["ok"]["seq"], 1, "{ok}");
    for (event, data, kind) in [
        ("probe.nope", json!({}), "not_declared"),
        ("other.ping", json!({"n": 1}), "not_yours"),
        ("probe.ping", json!({"n": "一"}), "schema"),
        ("probe.live", json!({}), "source_off"),
    ] {
        let out = bridge_call(
            &host,
            method::EVENT_EMIT,
            json!({"event": event, "data": data}),
        )
        .await;
        assert_eq!(out["error"], kind, "{event}: {out}");
    }
    let events = host.events();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (events[0].event.as_str(), &events[0].data),
        ("probe.ping", &json!({"n": 1}))
    );
    assert_eq!(events[0].game.as_deref(), Some("farmsim"));
    assert_eq!(host.refused().len(), 4);
    assert!(host
        .refused()
        .iter()
        .all(|(name, _)| name == method::EVENT_EMIT));
    host.close().await;
}

/// 状态：整块覆盖、合并（null 删掉）、只写自己的、合 Schema；数据源报不可用就清空。
#[tokio::test]
async fn state_and_sources_follow_the_rules() {
    let host = FakeHost::start(server()).await.unwrap();
    bridge_call(&host, method::STATE_PUT, json!({"value": {"hp": 3}})).await;
    assert_eq!(host.state(), Some(json!({"hp": 3})));
    bridge_call(&host, method::STATE_PATCH, json!({"patch": {"hp": null}})).await;
    assert_eq!(host.state(), Some(json!({})));
    let out = bridge_call(
        &host,
        method::STATE_PUT,
        json!({"namespace": "kotone", "value": {"hp": 1}}),
    )
    .await;
    assert_eq!(out["error"], "not_yours");
    let out = bridge_call(&host, method::STATE_PUT, json!({"value": {"hp": "满"}})).await;
    assert_eq!(out["error"], "schema");
    bridge_call(&host, method::STATE_PUT, json!({"value": {"hp": 5}})).await;
    bridge_call(
        &host,
        method::SOURCE_STATUS,
        json!({"source": "live", "available": false, "reason": "游戏没开"}),
    )
    .await;
    assert_eq!(host.state(), None, "数据源不可用：旧状态不能当真");
    assert_eq!(
        host.sources()["live"],
        (false, Some("游戏没开".to_string()))
    );
    // 没声明扬声器：伙伴在不在出声拿不到
    let out = bridge_call(&host, method::COMPANION_AUDIBLE, json!({})).await;
    assert_eq!(out["error"], "not_declared");
    // 凭据在内存里，只能是短名
    bridge_call(
        &host,
        method::SECRET_SET,
        json!({"name": "token", "value": "abc"}),
    )
    .await;
    assert_eq!(host.secrets()["token"], "abc");
    let out = bridge_call(&host, method::SECRET_GET, json!({"name": "other:token"})).await;
    assert_eq!(out["error"], "not_yours");
    let out = bridge_call(&host, "kotone/nope", json!({})).await;
    assert_eq!(out["error"], "method_not_found");
    host.close().await;
}

/// 入口回调：借出的假原语记下来；结束时按着的键替它松开；回调外、这一次结束以后令牌一律 not_here。
#[tokio::test]
async fn lent_primitives_live_for_one_callback() {
    let host = FakeHost::start(server()).await.unwrap();
    let out = host
        .call_method("probe.chat", json!({"late": 100}))
        .await
        .unwrap();
    let token = out.structured.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        host.lent(),
        [
            Lent::Key {
                keys: "Shift".into(),
                action: KeyAction::Down
            },
            Lent::Key {
                keys: "Enter".into(),
                action: KeyAction::Press
            },
            Lent::Released {
                keys: "Shift".into()
            },
        ]
    );
    // 留着的后台任务过一会儿再按：令牌作废了
    let start = Instant::now();
    while !host.logs().iter().any(|l| l.message.starts_with("late:")) {
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(host.logs().iter().any(|l| l.message == "late: not_here"));
    let out = bridge_call(
        &host,
        method::INPUT_KEY,
        json!({"token": token, "keys": "Enter"}),
    )
    .await;
    assert_eq!(out["error"], "not_here");
    // 按键数据不回调插件；没登记的方法没有
    assert!(host.call_method("probe.nope", json!({})).await.is_err());
    host.close().await;
}

/// 持锁硬上限：卡住的方法到点回“插件方法超时”，之后它再按一律 not_here。
#[tokio::test]
async fn a_stalled_method_times_out() {
    let host = FakeHost::start_with(
        server(),
        Fake {
            method_hold: Duration::from_millis(300),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let start = Instant::now();
    let error = host
        .call_method("probe.chat", json!({"sleep": 5000, "late": 600}))
        .await
        .unwrap_err();
    assert_eq!(error, TIMED_OUT);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    while !host.logs().iter().any(|l| l.message.starts_with("late:")) {
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(host.logs().iter().any(|l| l.message == "late: not_here"));
    assert!(host
        .refused()
        .iter()
        .any(|(name, kind)| name == method::INPUT_KEY && *kind == ErrorKind::NotHere));
    host.close().await;
}

/// 合成只在 game_voice.say 的回调里、只合成那一句、只合成一次。
#[tokio::test]
async fn synthesis_only_for_the_voice_line() {
    let host = FakeHost::start(server()).await.unwrap();
    let out = host
        .call_method("probe.voice", json!({"text": "集合", "say": "集合"}))
        .await
        .unwrap();
    assert_eq!(
        out.structured.unwrap(),
        json!({"first": true, "second": false, "other": false})
    );
    assert!(host.lent().contains(&Lent::Synthesize {
        text: "集合".into()
    }));
    // 发聊天的回调里不能合成
    let out = host
        .call_method("probe.chat", json!({"say": "集合"}))
        .await
        .unwrap();
    assert_eq!(out.structured.unwrap()["first"], false);
    host.close().await;
}

/// 问玩家：第三方插件（默认，没点过“好”）和 Kotone 一样回 `denied`；内置插件、点过“好”的第三方按设定回答，问了什么记下来。
#[tokio::test]
async fn asks_follow_the_real_host() {
    let host = FakeHost::start_with(
        server(),
        Fake {
            answer: Some("下路".into()),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = host.call_tool("probe.ask", json!({})).await.unwrap();
    assert!(out.is_error, "第三方插件问玩家被拒：{}", out.text);
    assert!(host
        .refused()
        .contains(&("elicitation/create".to_string(), ErrorKind::Denied)));
    host.close().await;
    let host = FakeHost::start_with(
        server(),
        Fake {
            answer: Some("下路".into()),
            builtin: true,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = host.call_tool("probe.ask", json!({})).await.unwrap();
    assert_eq!(out.structured.unwrap()["choice"], "下路");
    assert_eq!(host.asks(), ["选一个"]);
    host.close().await;
    // 第三方插件、玩家在弹窗里点过“好”（ADR 067：问玩家是第一档）：和内置的一样问
    let host = FakeHost::start_with(
        server(),
        Fake {
            answer: Some("下路".into()),
            accepted: true,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = host.call_tool("probe.ask", json!({})).await.unwrap();
    assert_eq!(out.structured.unwrap()["choice"], "下路");
    assert_eq!(host.asks(), ["选一个"]);
    host.close().await;
    // 没设回答：玩家没回答
    let host = FakeHost::start_with(
        server(),
        Fake {
            builtin: true,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = host.call_tool("probe.ask", json!({})).await.unwrap();
    assert_eq!(out.structured.unwrap()["choice"], Value::Null);
    host.close().await;
}

/// 真宿主会拒的，假宿主一样拒（每种一条；种类和 `docs/plugin-standard.md` 5.2 的错误码表一样）。
#[tokio::test]
async fn every_refusal_of_the_real_host_is_kept() {
    let host = FakeHost::start(server()).await.unwrap();
    let big = "x".repeat(300 * 1024);
    let cases: Vec<(&str, &str, Value, &str)> = vec![
        // 发事件
        (
            "别人的事件",
            method::EVENT_EMIT,
            json!({"event": "other.ping", "data": {"n": 1}}),
            "not_yours",
        ),
        (
            "没登记的事件",
            method::EVENT_EMIT,
            json!({"event": "probe.nope"}),
            "not_declared",
        ),
        (
            "不合 Schema 的事件",
            method::EVENT_EMIT,
            json!({"event": "probe.ping", "data": {"n": "一"}}),
            "schema",
        ),
        (
            "参数里多了字段",
            method::EVENT_EMIT,
            json!({"event": "probe.ping", "data": {"n": 1}, "extra": 1}),
            "invalid_params",
        ),
        // 状态
        (
            "别人的命名空间",
            method::STATE_PATCH,
            json!({"namespace": "other", "patch": {"hp": 1}}),
            "not_yours",
        ),
        (
            "状态不是对象",
            method::STATE_PUT,
            json!({"value": [1]}),
            "invalid_params",
        ),
        (
            "patch 不是对象",
            method::STATE_PATCH,
            json!({"patch": 1}),
            "invalid_params",
        ),
        (
            "状态不合 Schema",
            method::STATE_PUT,
            json!({"value": {"hp": "满"}}),
            "schema",
        ),
        (
            "状态太大",
            method::STATE_PUT,
            json!({"value": {"pad": big}}),
            "too_large",
        ),
        // 数据源、凭据
        (
            "没登记的数据源",
            method::SOURCE_STATUS,
            json!({"source": "nope", "available": true}),
            "not_declared",
        ),
        (
            "别人的凭据",
            method::SECRET_GET,
            json!({"name": "lol:token"}),
            "not_yours",
        ),
        (
            "凭据名不是短名",
            method::SECRET_SET,
            json!({"name": "Bad Name", "value": "x"}),
            "invalid_params",
        ),
        // 下载、登录小窗、截图识字：参数照查
        (
            "下载不是 https",
            method::DOWNLOAD,
            json!({"url": "http://a.example/x", "dest": "cache/x"}),
            "invalid_params",
        ),
        (
            "下载到插件目录外面",
            method::DOWNLOAD,
            json!({"url": "https://a.example/x", "dest": "../x"}),
            "not_yours",
        ),
        (
            "登录小窗不是 https",
            method::WEB_WINDOW_OPEN,
            json!({"url": "http://a.example", "title": "登录"}),
            "invalid_params",
        ),
        (
            "截图区域不对",
            method::SCREEN_OCR,
            json!({"process": "a.exe", "region": [0.0, 0.0, 0.0, 1.0]}),
            "invalid_params",
        ),
        // 共享资源没声明
        (
            "没声明扬声器",
            method::COMPANION_AUDIBLE,
            json!({}),
            "not_declared",
        ),
        (
            "没声明麦克风",
            method::MICROPHONE_STATE,
            json!({}),
            "not_declared",
        ),
        // 入口回调外
        (
            "回调外按键",
            method::INPUT_KEY,
            json!({"token": "x", "keys": "Enter"}),
            "not_here",
        ),
        (
            "回调外看前台",
            method::INPUT_FOREGROUND,
            json!({"token": "x"}),
            "not_here",
        ),
        (
            "回调外合成",
            method::VOICE_SYNTHESIZE,
            json!({"text": "集合"}),
            "not_here",
        ),
        ("桥没有的方法", "kotone/nope", json!({}), "method_not_found"),
    ];
    for (what, name, params, kind) in &cases {
        let out = bridge_call(&host, name, params.clone()).await;
        assert_eq!(out["error"], *kind, "{what}：{out}");
    }
    // 入口回调里：不认识的键、打字太长、等太久
    let out = host
        .call_method(
            "probe.chat",
            json!({"steps": [
                {"method": method::INPUT_KEY, "params": {"keys": "Nope"}},
                {"method": method::INPUT_KEY, "params": {"keys": "Shift+F25"}},
                {"method": method::INPUT_TYPE, "params": {"text": "字".repeat(201)}},
                {"method": method::INPUT_WAIT, "params": {"ms": 3001}},
                {"method": method::INPUT_KEY, "params": {"keys": "Ctrl+V"}},
            ]}),
        )
        .await
        .unwrap();
    assert_eq!(
        out.structured.unwrap()["results"],
        json!([
            "invalid_params",
            "invalid_params",
            "invalid_params",
            "invalid_params",
            "ok"
        ])
    );
    // 每秒最多 20 件
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let mut kinds = Vec::new();
    for n in 0..25 {
        let out = bridge_call(
            &host,
            method::EVENT_EMIT,
            json!({"event": "probe.ping", "data": {"n": n}}),
        )
        .await;
        kinds.push(out["error"].as_str().unwrap_or("ok").to_string());
    }
    assert_eq!(kinds.iter().filter(|k| *k == "ok").count(), 20, "{kinds:?}");
    assert!(kinds[20..].iter().all(|k| k == "rate_limited"), "{kinds:?}");
    // 写状态每秒最多直接写 10 次（put、patch 一起算，ADR 075 第 2 期）；超了照样回 ok、只留最新一帧，到点写进去——不丢最新态
    // （第 2 期审查：原来超了的回 rate_limited、停在第 10 次的 {"hp": 9}，改成尾沿合并以后最后是最后写的 {"hp": 14}）
    let settle = |want: Value| {
        let host = &host;
        async move {
            let start = std::time::Instant::now();
            while host.state() != Some(want.clone()) {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "等 {want} 没等到：{:?}",
                    host.state()
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let mut kinds = Vec::new();
    for n in 0..15 {
        let (name, params) = if n % 2 == 0 {
            (method::STATE_PUT, json!({"value": {"hp": n}}))
        } else {
            (method::STATE_PATCH, json!({"patch": {"hp": n}}))
        };
        let out = bridge_call(&host, name, params).await;
        kinds.push(out["error"].as_str().unwrap_or("ok").to_string());
    }
    assert_eq!(kinds, vec!["ok"; 15], "{kinds:?}");
    settle(json!({"hp": 14})).await;
    // 合并进槽的 patch 一起写进去；到点时查不过 Schema 的不写、记进日志（插件已经拿到 ok 了）
    tokio::time::sleep(Duration::from_millis(1100)).await;
    for n in 0..10 {
        let out = bridge_call(&host, method::STATE_PUT, json!({"value": {"hp": n}})).await;
        assert!(out["error"].is_null(), "{out}");
    }
    let out = bridge_call(&host, method::STATE_PATCH, json!({"patch": {"name": "乙"}})).await;
    assert!(out["error"].is_null(), "{out}");
    settle(json!({"hp": 9, "name": "乙"})).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    for _ in 0..10 {
        let out = bridge_call(&host, method::STATE_PATCH, json!({"patch": {"hp": 1}})).await;
        assert!(out["error"].is_null(), "{out}");
    }
    let out = bridge_call(&host, method::STATE_PATCH, json!({"patch": {"hp": "满血"}})).await;
    assert!(out["error"].is_null(), "超了的先回 ok：{out}");
    let start = std::time::Instant::now();
    while !host.logs().iter().any(|l| l.message.contains("没写成")) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            host.logs()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(host.state(), Some(json!({"hp": 1, "name": "乙"})));
    // watches 是宿主的：插件写不了
    tokio::time::sleep(Duration::from_millis(1100)).await;
    for (name, params) in [
        (method::STATE_PUT, json!({"value": {"watches": {}}})),
        (method::STATE_PATCH, json!({"patch": {"watches": null}})),
    ] {
        let out = bridge_call(&host, name, params).await;
        assert_eq!(out["error"], "not_yours", "{out}");
    }
    host.close().await;

    // 没有 [state] 的插件不能写状态
    let start = MANIFEST.find("[state]").unwrap();
    let end = MANIFEST.find("[[sources]]").unwrap();
    let stateless = format!("{}{}", &MANIFEST[..start], &MANIFEST[end..]);
    let host = FakeHost::start(server_from(&stateless)).await.unwrap();
    let out = bridge_call(&host, method::STATE_PUT, json!({"value": {"hp": 1}})).await;
    assert_eq!(out["error"], "not_declared");
    host.close().await;
}

/// 工具时限和 Kotone 一样：默认时限内没回算超时，报进度从那时起重新算，总上限到了也算超时（这里调小）。
#[tokio::test]
async fn tool_calls_time_out_like_the_real_host() {
    let host = FakeHost::start_with(
        server(),
        Fake {
            tool_timeout: Duration::from_millis(300),
            tool_max: Duration::from_millis(1200),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let error = host
        .call_tool("probe.sleep", json!({"ms": 1000}))
        .await
        .unwrap_err();
    assert!(error.contains("没回"), "{error}");
    // 每 100 毫秒报一次进度：睡 800 毫秒也等得到
    let out = host
        .call_tool("probe.sleep", json!({"ms": 800, "progress_ms": 100}))
        .await
        .unwrap();
    assert_eq!(out.text, "睡醒了");
    // 报进度也不能超过总上限
    let error = host
        .call_tool("probe.sleep", json!({"ms": 3000, "progress_ms": 100}))
        .await
        .unwrap_err();
    assert!(error.contains("没回"), "{error}");
    host.close().await;
}

/// 清单有 ✗ 的、注册的工具和清单对不上的装不上。
#[tokio::test]
async fn broken_plugins_do_not_start() {
    let missing = PluginServer::from_toml(MANIFEST).unwrap();
    assert!(FakeHost::start(missing).await.is_err(), "工具没注册");
    let bad = server_from(&MANIFEST.replace("\"probe.ping\"", "\"other.ping\""));
    assert!(
        FakeHost::start(bad).await.is_err(),
        "事件不在自己的命名空间"
    );
    // 内置插件的 id：第三方（默认）装不上，按内置装得上
    let lol = MANIFEST.replace("probe", "lol");
    let lol_server = || {
        PluginServer::from_toml(&lol)
            .unwrap()
            .tool("lol.raw", raw)
            .tool("lol.method", entry_method)
            .tool("lol.ask", ask)
            .tool("lol.sleep", sleep)
    };
    let error = FakeHost::start(lol_server())
        .await
        .err()
        .expect("第三方不能用 lol");
    assert!(error.contains("lol"), "{error}");
    let host = FakeHost::start_with(
        lol_server(),
        Fake {
            builtin: true,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    host.close().await;
    // 清单里的卡片要注册内容；注册的页面要在自己的 ui://<id>/ 下面
    let with_card = format!("{MANIFEST}\n[[cards]]\nuri = \"ui://probe/card\"\ntitle = \"卡片\"\n");
    let full = server_from;
    let error = full(&with_card).check().unwrap_err();
    assert!(error.0.contains("ui://probe/card"), "{error}");
    let error = full(&with_card)
        .app("ui://probe/card", "<p>卡片</p>")
        .app("ui://other/x", "<p>别人的</p>")
        .check()
        .unwrap_err();
    assert!(error.0.contains("ui://other/x"), "{error}");
    let host = FakeHost::start(full(&with_card).app("ui://probe/card", "<p>卡片</p>"))
        .await
        .unwrap();
    let card = host.read_resource("ui://probe/card").await.unwrap();
    assert_eq!(card.text, "<p>卡片</p>");
    assert_eq!(
        card.mime_type.as_deref(),
        Some(kotone_plugin::sdk::APP_MIME)
    );
    host.close().await;
}

/// 打开程序、切前台（ADR 069 第 1 期）：和 Kotone 一样只给内置插件、只在工具调用里；插件自己的后台循环（`on_start`）里调回
/// `denied`，什么也没打开。
#[tokio::test]
async fn desktop_only_inside_a_tool_call() {
    use kotone_plugin::testing::Desktop;
    let background = server().on_start(|bridge| async move {
        let open = bridge.desktop_open("steam://open/main").await;
        let focus = bridge.window_focus(7).await;
        let kinds = [open, focus].map(|r| match r {
            Ok(()) => "ok".to_string(),
            Err(e) => e.kind.map_or("other", |k| k.name()).to_string(),
        });
        bridge
            .log(LogLevel::Warning, format!("后台：{}", kinds.join(" ")))
            .await;
    });
    let host = FakeHost::start_with(
        background,
        Fake {
            builtin: true,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let start = Instant::now();
    while host.logs().is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等不到后台的日志"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(host.logs()[0].message, "后台：denied denied");
    assert!(host.desktop().is_empty());
    // 工具调用里：放行（假宿主记下来）
    let out = bridge_call(
        &host,
        method::DESKTOP_OPEN,
        json!({"command": "steam://open/main"}),
    )
    .await;
    assert_eq!(out, json!({"ok": {}}), "{out}");
    let out = bridge_call(&host, method::WINDOW_FOCUS, json!({"window": 7})).await;
    assert_eq!(out, json!({"ok": {}}), "{out}");
    assert_eq!(
        host.desktop(),
        [Desktop::Open("steam://open/main".into()), Desktop::Focus(7)]
    );
    host.close().await;
    // 第三方：工具调用里也不让
    let host = FakeHost::start(server()).await.unwrap();
    let out = bridge_call(
        &host,
        method::DESKTOP_OPEN,
        json!({"command": "steam://open/main"}),
    )
    .await;
    assert_eq!(out, json!({"error": "denied"}), "{out}");
    host.close().await;
}

/// 允不允许自动化输入（`kotone/game_input.allowed`，第 4 步 5a）：和 Kotone 一样只给内置插件、只在工具调用里；照
/// `Fake::input_blocked` 回（进程名大小写不敏感），参数和 Kotone 同一份规矩；后台循环里、第三方回 `denied`。
#[tokio::test]
async fn game_input_is_asked_only_inside_a_tool_call() {
    let background = server().on_start(|bridge| async move {
        let asked = bridge.game_input_allowed(&["YuanShen.exe"]).await;
        let kind = match asked {
            Ok(_) => "ok",
            Err(e) => e.kind.map_or("other", |k| k.name()),
        };
        bridge.log(LogLevel::Warning, format!("后台：{kind}")).await;
    });
    let host = FakeHost::start_with(
        background,
        Fake {
            builtin: true,
            input_blocked: vec![(
                "genshin".into(),
                "原神".into(),
                vec!["YuanShen.exe".into(), "GenshinImpact.exe".into()],
            )],
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let start = Instant::now();
    while host.logs().is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等不到后台的日志"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(host.logs()[0].message, "后台：denied");
    let ask = |processes: Value| json!({"processes": processes});
    let out = bridge_call(
        &host,
        method::GAME_INPUT_ALLOWED,
        ask(json!(["yuanshen.exe"])),
    )
    .await;
    assert_eq!(
        out,
        json!({"ok": {"allowed": false, "game": {"id": "genshin", "name": "原神"}}}),
        "{out}"
    );
    let out = bridge_call(
        &host,
        method::GAME_INPUT_ALLOWED,
        ask(json!(["League of Legends.exe"])),
    )
    .await;
    assert_eq!(out, json!({"ok": {"allowed": true}}), "{out}");
    let out = bridge_call(&host, method::GAME_INPUT_ALLOWED, ask(json!([]))).await;
    assert_eq!(out, json!({"error": "invalid_params"}), "{out}");
    host.close().await;
    // 第三方：工具调用里也不让
    let host = FakeHost::start(server()).await.unwrap();
    let out = bridge_call(
        &host,
        method::GAME_INPUT_ALLOWED,
        ask(json!(["YuanShen.exe"])),
    )
    .await;
    assert_eq!(out, json!({"error": "denied"}), "{out}");
    host.close().await;
}

/// 提权票据（`kotone/elevated.ticket`，第 4 步 3b 审查 2）：工具调用里拿一张交给后台任务，工具先回了以后后台任务带着它请宿主
/// 以管理员身份运行照样放行；不带票据的被拒（不在工具调用里）；同一张用第二次被拒（一次性）；后台循环里拿不到票据。和 Kotone
/// 一样。
#[tokio::test]
async fn an_elevation_ticket_lets_the_background_task_elevate_once() {
    let kind = |r: Result<u32, kotone_plugin::bridge::BridgeError>| match r {
        Ok(code) => format!("ok {code}"),
        Err(e) => e.kind.map_or("other", |k| k.name()).to_string(),
    };
    let later = move |ctx: Context, _args: Value| async move {
        let bridge = ctx.bridge().clone();
        let ticket = bridge
            .elevated_ticket()
            .await
            .map_err(|e| ToolError::new(e.message))?;
        tokio::spawn(async move {
            // 等工具回了（不在工具调用里了）再提权
            tokio::time::sleep(Duration::from_millis(200)).await;
            let without = kind(bridge.run_elevated("data/setup.exe", "-i").await);
            let with = kind(
                bridge
                    .run_elevated_with_ticket("data/setup.exe", "-i", &ticket)
                    .await,
            );
            let again = kind(
                bridge
                    .run_elevated_with_ticket("data/setup.exe", "-i", &ticket)
                    .await,
            );
            bridge
                .log(
                    LogLevel::Warning,
                    format!("后台：{without} / {with} / {again}"),
                )
                .await;
        });
        Ok(ToolOutput::text("先回了"))
    };
    let plugin = PluginServer::from_toml(MANIFEST)
        .unwrap()
        .tool("probe.raw", raw)
        .tool("probe.method", entry_method)
        .tool("probe.ask", ask)
        .tool("probe.sleep", later)
        .on_start(move |bridge| async move {
            let ticket = bridge.elevated_ticket().await.map(|_| 0);
            bridge
                .log(LogLevel::Warning, format!("启动：{}", kind(ticket)))
                .await;
        });
    let host = FakeHost::start_with(
        plugin,
        Fake {
            builtin: true,
            elevated: Ok(3),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = host.call_tool("probe.sleep", json!({})).await.unwrap();
    assert_eq!(out.text, "先回了");
    let start = Instant::now();
    while !host.logs().iter().any(|l| l.message.starts_with("后台")) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等不到后台的日志"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let lines: Vec<String> = host.logs().into_iter().map(|l| l.message).collect();
    assert!(lines.contains(&"启动：denied".to_string()), "{lines:?}");
    assert!(
        lines.contains(&"后台：denied / ok 3 / denied".to_string()),
        "{lines:?}"
    );
    assert_eq!(
        host.elevated(),
        [("data/setup.exe".to_string(), "-i".to_string())]
    );
    host.close().await;
}

/// 伙伴的模型（`kotone/model.chat` / `model.status`，第 4 步 ADR 070 第 1 期）：和打开程序一样只给内置插件、只在工具调用里；
/// 没 Key 回 `unavailable`、状态说不能用；有的话照 `Fake::model` 回，请求记下来；参数不对的回 `invalid_params`。
#[tokio::test]
async fn model_only_for_builtin_plugins_inside_a_tool_call() {
    let background = server().on_start(|bridge| async move {
        let chat = bridge
            .model_chat(kotone_plugin::bridge::ModelChatParams {
                messages: vec![kotone_plugin::bridge::ModelMessage {
                    role: "user".into(),
                    content: "你好".into(),
                }],
                temperature: None,
                max_tokens: None,
            })
            .await;
        let kind = match chat {
            Ok(_) => "ok".to_string(),
            Err(e) => e.kind.map_or("other", |k| k.name()).to_string(),
        };
        bridge.log(LogLevel::Warning, format!("后台：{kind}")).await;
    });
    let host = FakeHost::start_with(
        background,
        Fake {
            builtin: true,
            model: Some(Ok("【{input}】".into())),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let start = Instant::now();
    while host.logs().is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等不到后台的日志"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(host.logs()[0].message, "后台：denied");
    assert!(host.model_calls().is_empty());
    let ask = json!({"messages": [{"role": "system", "content": "润色"}, {"role": "user", "content": "你好"}], "temperature": 0.2, "maxTokens": 96});
    let out = bridge_call(&host, method::MODEL_CHAT, ask.clone()).await;
    assert_eq!(out, json!({"ok": {"text": "【你好】"}}), "{out}");
    let out = bridge_call(&host, method::MODEL_STATUS, json!({})).await;
    assert_eq!(out, json!({"ok": {"ready": true}}), "{out}");
    assert_eq!(host.model_calls().len(), 1);
    assert_eq!(host.model_calls()[0].max_tokens, Some(96));
    // 参数不对
    for bad in [
        json!({"messages": []}),
        json!({"messages": [{"role": "tool", "content": "x"}]}),
        json!({"messages": [{"role": "user", "content": "x"}], "temperature": 3.0}),
        json!({"messages": [{"role": "user", "content": "x"}], "maxTokens": 0}),
        json!({"messages": [{"role": "user", "content": "x"}], "stream": true}),
    ] {
        let out = bridge_call(&host, method::MODEL_CHAT, bad.clone()).await;
        assert_eq!(out, json!({"error": "invalid_params"}), "{bad}: {out}");
    }
    assert_eq!(host.model_calls().len(), 1);
    host.close().await;
    // 没 Key
    let host = FakeHost::start_with(
        server(),
        Fake {
            builtin: true,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = bridge_call(&host, method::MODEL_CHAT, ask.clone()).await;
    assert_eq!(out, json!({"error": "unavailable"}), "{out}");
    let out = bridge_call(&host, method::MODEL_STATUS, json!({})).await;
    assert_eq!(out["ok"]["ready"], false, "{out}");
    assert!(out["ok"]["reason"].is_string(), "{out}");
    host.close().await;
    // 第三方：工具调用里也不让
    let host = FakeHost::start_with(
        server(),
        Fake {
            model: Some(Ok("x".into())),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    for (m, args) in [
        (method::MODEL_CHAT, ask.clone()),
        (method::MODEL_STATUS, json!({})),
    ] {
        let out = bridge_call(&host, m, args).await;
        assert_eq!(out, json!({"error": "denied"}), "{m}: {out}");
    }
    host.close().await;
}

/// 改自己的设置（`kotone/settings.update`）、“玩家开的”（工具结果里声明、`kotone/player_started.clear` 去掉；第 4 步 4a）：拒绝和
/// 真宿主一样（`tests/bridge.rs` 的 `settings_update_and_player_started`）——第三方回 `denied`、声明的不理；内置插件改设置只在
/// 工具调用里，secret、没有的字段、`trusted`、超出范围的回 `invalid_params`；存着的格式还没迁成时照旧的版本号存
/// （`bridge::settings_update_version`，两边同一个）；声明的只认成功的调用，名字去空白、去重。
#[tokio::test]
async fn settings_update_and_player_started_like_the_real_host() {
    let manifest = format!(
        "{MANIFEST}{}",
        r#"
[settings]
version = 2

[[settings.fields]]
id = "volume"
type = "number"
label = "音量"
description = "音量（0 到 100）"
min = 0
max = 100

[[settings.fields]]
id = "token"
type = "secret"
label = "令牌"
description = "登录令牌"
"#
    );
    let update = |values: Value| json!({"values": values});
    let clear = |key: &str| json!({"key": key});

    // 第三方：都不让，声明的不理
    let host = FakeHost::start_with(server_from(&manifest), Fake::default())
        .await
        .unwrap();
    let out = bridge_call(
        &host,
        method::SETTINGS_UPDATE,
        update(json!({"volume": 30})),
    )
    .await;
    assert_eq!(out, json!({"error": "denied"}), "{out}");
    let out = bridge_call(&host, method::PLAYER_STARTED_CLEAR, clear("playing")).await;
    assert_eq!(out, json!({"error": "denied"}), "{out}");
    let result = host
        .call_tool("probe.raw", json!({"started": ["playing"]}))
        .await
        .unwrap();
    assert!(result.player_started.is_empty(), "第三方声明的不理");
    assert!(host.player_started().is_empty());
    assert_eq!(host.stored_settings().1, 0, "没写");
    host.close().await;

    // 内置插件的后台（工具调用之外）：改设置不让，去掉标记随时都行
    let background = server_from(&manifest).on_start(|bridge| async move {
        let update = bridge
            .settings_update(json!({"volume": 30}).as_object().unwrap().clone())
            .await;
        let clear = bridge.player_started_clear("playing").await;
        let kind = |r: Result<(), kotone_plugin::bridge::BridgeError>| match r {
            Ok(()) => "ok".to_string(),
            Err(e) => e.kind.map_or("other", |k| k.name()).to_string(),
        };
        bridge
            .log(
                LogLevel::Warning,
                format!("后台：{} {}", kind(update), kind(clear)),
            )
            .await;
    });
    let host = FakeHost::start_with(
        background,
        Fake {
            builtin: true,
            settings_version: 1,
            settings: json!({"volume": 10}).as_object().unwrap().clone(),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let start = Instant::now();
    while host.logs().is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等不到后台的日志"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(host.logs()[0].message, "后台：denied ok");

    // 照清单校验
    for values in [
        json!({"token": "x"}),
        json!({"nope": 1}),
        json!({"trusted": true}),
        json!({"volume": 300}),
    ] {
        let out = bridge_call(&host, method::SETTINGS_UPDATE, update(values.clone())).await;
        assert_eq!(out, json!({"error": "invalid_params"}), "{values}: {out}");
    }
    assert_eq!(host.stored_settings().0["volume"], 10, "拒了的都没写");
    // 存着的第 1 版还没迁成（小插件不迁）：照旧的版本号存
    let out = bridge_call(
        &host,
        method::SETTINGS_UPDATE,
        update(json!({"volume": 30})),
    )
    .await;
    assert_eq!(out, json!({"ok": {}}), "{out}");
    assert_eq!(host.stored_settings().0["volume"], 30);
    assert_eq!(host.stored_settings().1, 1, "还没迁：留着旧版本号");

    // 声明的“玩家开的”：只认成功的；名字去空白、去重，空的不要
    let result = host
        .call_tool(
            "probe.raw",
            json!({"started": ["playing", " ", " playing "]}),
        )
        .await
        .unwrap();
    assert_eq!(result.player_started, vec!["playing"]);
    assert_eq!(host.player_started(), ["playing".to_string()].into());
    let result = host
        .call_tool("probe.raw", json!({"started": ["news"], "fail": true}))
        .await
        .unwrap();
    assert!(result.is_error);
    assert!(result.player_started.is_empty(), "没做成的不算");
    assert_eq!(host.player_started(), ["playing".to_string()].into());
    for bad in ["  ", &"长".repeat(33)] {
        let out = bridge_call(&host, method::PLAYER_STARTED_CLEAR, clear(bad)).await;
        assert_eq!(out, json!({"error": "invalid_params"}), "{bad}: {out}");
    }
    let out = bridge_call(&host, method::PLAYER_STARTED_CLEAR, clear("playing")).await;
    assert_eq!(out, json!({"ok": {}}), "{out}");
    assert!(host.player_started().is_empty());
    host.close().await;

    // 没存过（0）：照清单的版本号
    let host = FakeHost::start_with(
        server_from(&manifest),
        Fake {
            builtin: true,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = bridge_call(
        &host,
        method::SETTINGS_UPDATE,
        update(json!({"volume": 30})),
    )
    .await;
    assert_eq!(out, json!({"ok": {}}), "{out}");
    assert_eq!(host.stored_settings().1, 2);
    host.close().await;
}

/// 发到游戏聊天（`kotone/game_chat.send`，第 4 步 ADR 070 第 2 期）：和 Kotone 一样只给内置插件、只在工具调用里，而且正在调的
/// 工具里要有宿主标了副作用 `input` 的（[`Fake::input_tools`]，第 2c 期补上，和真宿主 `host::connection` 的那道检查一致）——
/// 只读的工具调用里调回 `denied`、什么都没发；标了的工具里放行，请求记下来。
#[tokio::test]
async fn game_chat_only_inside_a_tool_that_types_into_games() {
    let send = json!({"text": "gg", "channel": "all"});
    // 内置、工具调用里，但这个工具宿主没标 input：不让
    let host = FakeHost::start_with(
        server(),
        Fake {
            builtin: true,
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = bridge_call(&host, method::GAME_CHAT_SEND, send.clone()).await;
    assert_eq!(out, json!({"error": "denied"}), "{out}");
    assert!(host.game_chat_calls().is_empty());
    host.close().await;
    // 标了 input：放行，回执照请求的频道
    let host = FakeHost::start_with(
        server(),
        Fake {
            builtin: true,
            input_tools: vec!["probe.raw".into()],
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = bridge_call(&host, method::GAME_CHAT_SEND, send.clone()).await;
    assert_eq!(out["ok"]["ok"], true, "{out}");
    assert_eq!(out["ok"]["channel"]["id"], "all", "{out}");
    assert_eq!(host.game_chat_calls().len(), 1);
    assert_eq!(host.game_chat_calls()[0].text, "gg");
    host.close().await;
    // 第三方：标了也不让
    let host = FakeHost::start_with(
        server(),
        Fake {
            input_tools: vec!["probe.raw".into()],
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = bridge_call(&host, method::GAME_CHAT_SEND, send).await;
    assert_eq!(out, json!({"error": "denied"}), "{out}");
    assert!(host.game_chat_calls().is_empty());
    host.close().await;
}

// ---------------------------------------------------------------- 游戏语音、读游戏聊天只在借原语那一刻拿锁（和 Kotone 一样）

/// 读游戏聊天的方法（接在清单末尾）。
const READ_METHOD: &str = r#"
[[methods]]
name = "probe.read"
entry = "game_chat.read"
games = ["farmsim"]
tool = "probe.method"
"#;

fn entries_server() -> PluginServer {
    server_from(&format!("{MANIFEST}{READ_METHOD}"))
}

fn step(name: &str, params: Value) -> Value {
    json!({"method": name, "params": params})
}

/// 游戏语音的回调不先拿锁、不受持锁上限：等得比持锁上限久照样做完，同期发游戏聊天的回调马上拿到锁。
#[tokio::test]
async fn voice_callbacks_do_not_hold_the_lock() {
    let host = FakeHost::start_with(
        entries_server(),
        Fake {
            method_hold: Duration::from_millis(300),
            lock_wait: Duration::from_millis(100),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let voice = host.call_method(
        "probe.voice",
        json!({"text": "集合", "steps": [step(method::INPUT_WAIT, json!({"ms": 600}))]}),
    );
    let chat = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        host.call_method(
            "probe.chat",
            json!({"steps": [step(method::INPUT_KEY, json!({"keys": "Enter"}))]}),
        )
        .await
    };
    let (voice, chat) = tokio::join!(voice, chat);
    assert_eq!(voice.unwrap().structured.unwrap()["results"], json!(["ok"]));
    assert_eq!(chat.unwrap().structured.unwrap()["results"], json!(["ok"]));
    host.close().await;
}

/// 游戏语音的回调按下不松的键：没松完一直拿着锁（这时整段拿锁的排不上，回“键盘被占着”）；结束时替它松开。借按键时锁被
/// 整段拿锁的回调占着：排队，排不上回 `unavailable`。
#[tokio::test]
async fn voice_callbacks_borrow_the_lock_per_primitive() {
    let host = FakeHost::start_with(
        entries_server(),
        Fake {
            lock_wait: Duration::from_millis(100),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let voice = host.call_method(
        "probe.voice",
        json!({"text": "集合", "steps": [
            step(method::INPUT_KEY, json!({"keys": "V", "action": "down"})),
            step(method::INPUT_WAIT, json!({"ms": 500})),
        ]}),
    );
    let chat = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        host.call_method(
            "probe.chat",
            json!({"steps": [step(method::INPUT_KEY, json!({"keys": "Enter"}))]}),
        )
        .await
    };
    let (voice, chat) = tokio::join!(voice, chat);
    assert_eq!(
        voice.unwrap().structured.unwrap()["results"],
        json!(["ok", "ok"])
    );
    let busy = chat.unwrap_err();
    assert!(busy.starts_with(KEYBOARD_BUSY), "{busy}");
    assert!(host.lent().contains(&Lent::Released { keys: "V".into() }));
    // 反过来：发聊天的回调整段拿着锁，游戏语音借按键排不上
    host.clear();
    let chat = host.call_method("probe.chat", json!({"sleep": 600}));
    let voice = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        host.call_method(
            "probe.voice",
            json!({"text": "集合", "steps": [
                step(method::INPUT_KEY, json!({"keys": "V"})),
                step(method::INPUT_FOREGROUND, json!({})),
            ]}),
        )
        .await
    };
    let (chat, voice) = tokio::join!(chat, voice);
    chat.unwrap();
    assert_eq!(
        voice.unwrap().structured.unwrap()["results"],
        json!(["unavailable", "ok"])
    );
    assert!(!host.lent().contains(&Lent::Key {
        keys: "V".into(),
        action: KeyAction::Press
    }));
    host.close().await;
}

/// 读游戏聊天的回调不受持锁上限，按工具时限算：到时回“插件方法超时”，按着的键替它松开。
#[tokio::test]
async fn chat_read_callbacks_follow_the_tool_timeout() {
    let host = FakeHost::start_with(
        entries_server(),
        Fake {
            method_hold: Duration::from_millis(300),
            tool_timeout: Duration::from_millis(800),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = host
        .call_method(
            "probe.read",
            json!({"steps": [step(method::INPUT_WAIT, json!({"ms": 500}))]}),
        )
        .await
        .unwrap();
    assert_eq!(out.structured.unwrap()["results"], json!(["ok"]));
    let start = Instant::now();
    let error = host
        .call_method("probe.read", json!({"sleep": 5000}))
        .await
        .unwrap_err();
    assert_eq!(error, TIMED_OUT);
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(750) && took < Duration::from_secs(2),
        "{took:?}"
    );
    assert!(host.lent().contains(&Lent::Released {
        keys: "Shift".into()
    }));
    host.close().await;
}

/// 同一个入口的不先拿锁的回调一个一个来（和 Kotone 一样），别的入口不排在后面。
#[tokio::test]
async fn lockless_callbacks_take_turns_per_entry() {
    let host = FakeHost::start(entries_server()).await.unwrap();
    let wait =
        |ms: u64| json!({"text": "集合", "steps": [step(method::INPUT_WAIT, json!({"ms": ms}))]});
    let start = Instant::now();
    let first = async {
        let out = host.call_method("probe.voice", wait(400)).await;
        (out, start.elapsed())
    };
    let second = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let out = host.call_method("probe.voice", wait(400)).await;
        (out, start.elapsed())
    };
    let read = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let out = host.call_method("probe.read", wait(100)).await;
        (out, start.elapsed())
    };
    let ((first, _), (second, second_at), (read, read_at)) = tokio::join!(first, second, read);
    first.unwrap();
    second.unwrap();
    read.unwrap();
    assert!(second_at >= Duration::from_millis(780), "{second_at:?}");
    assert!(read_at < Duration::from_millis(350), "{read_at:?}");
    host.close().await;
}

/// 不先拿锁的回调按工具时限算：默认时限 1 秒、每 300 毫秒报一次进度，跑 2 秒照常做完；总上限 1.5 秒时回“插件方法超时”。
#[tokio::test]
async fn lockless_callbacks_extend_on_progress() {
    let busy = json!({"text": "集合", "sleep": 2000, "progress_ms": 300});
    let host = FakeHost::start_with(
        entries_server(),
        Fake {
            tool_timeout: Duration::from_millis(1000),
            tool_max: Duration::from_secs(60),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    for method in ["probe.voice", "probe.read"] {
        let start = Instant::now();
        host.call_method(method, busy.clone())
            .await
            .unwrap_or_else(|e| panic!("{method}：{e}"));
        assert!(start.elapsed() >= Duration::from_millis(1900), "{method}");
    }
    host.close().await;
    let host = FakeHost::start_with(
        entries_server(),
        Fake {
            tool_timeout: Duration::from_millis(1000),
            tool_max: Duration::from_millis(1500),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    for method in ["probe.voice", "probe.read"] {
        let start = Instant::now();
        let error = host.call_method(method, busy.clone()).await.unwrap_err();
        let took = start.elapsed();
        assert_eq!(error, TIMED_OUT, "{method}");
        assert!(
            took >= Duration::from_millis(1400) && took < Duration::from_millis(2000),
            "{method}：{took:?}"
        );
    }
    host.close().await;
}

/// 听（`kotone/listen.start`，第 4 步 6a）：和 Kotone 一样只给内置插件、只在工具调用里，调的工具要标了这一路的副作用
/// （`listens-to-game-audio` / `listens-to-microphone`，没标的回 `denied`）；没声明扬声器 / 麦克风的回 `not_declared`；
/// 插件被关了、权限表不让回 `denied`；参数同一份规矩；同时最多 4 路；只能停自己开的。测试“说一句”交给插件（`on_heard`），
/// 玩家按着呼叫键 / 说话键时麦克风那一路的不收；停了的、宿主停了的、插件被关了以后的不收。
#[tokio::test]
async fn listening_follows_the_real_host() {
    let with_resources = format!(
        "{MANIFEST}\n[[resources]]\nkind = \"speaker\"\nid = \"out\"\ndescription = \"听队友\"\n\n[[resources]]\nkind = \"microphone\"\nid = \"mic\"\ndescription = \"听玩家\"\n"
    );
    let listening_server = |manifest: &str| {
        server_from(manifest)
            .on_heard(|bridge, heard: kotone_plugin::bridge::Heard| async move {
                bridge
                    .log(
                        LogLevel::Warning,
                        format!(
                            "听到 {} {} {}：{}",
                            heard.session,
                            heard.app.as_deref().unwrap_or("-"),
                            heard.language.as_deref().unwrap_or("-"),
                            heard.text
                        ),
                    )
                    .await;
            })
            .on_listen_ended(
                |bridge, ended: kotone_plugin::bridge::ListenEnded| async move {
                    bridge
                        .log(
                            LogLevel::Warning,
                            format!("停了一路 {}：{}", ended.session, ended.reason),
                        )
                        .await;
                },
            )
    };
    async fn logs_at_least(host: &FakeHost, n: usize) -> Vec<String> {
        let start = Instant::now();
        loop {
            let logs: Vec<String> = host.logs().into_iter().map(|l| l.message).collect();
            if logs.len() >= n {
                return logs;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "等不到第 {n} 条日志：{logs:?}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    // 宿主给 probe.raw 标了两路的副作用（Kotone 里外壳给同传的 speaker.start / mic.start 标）
    let marked = || {
        vec![
            ("probe.raw".to_string(), ListenSource::Speaker),
            ("probe.raw".to_string(), ListenSource::Mic),
        ]
    };
    let builtin = || Fake {
        builtin: true,
        listen_tools: marked(),
        ..Fake::default()
    };
    let speaker =
        json!({"source": "speaker", "apps": ["Discord.exe", " discord.exe "], "language": "en"});
    let host = FakeHost::start_with(listening_server(&with_resources), builtin())
        .await
        .unwrap();
    let out = bridge_call(&host, method::LISTEN_START, speaker.clone()).await;
    let session = out["ok"]["session"].as_str().unwrap().to_string();
    assert_eq!(
        out["ok"],
        json!({"session": session, "source": "speaker", "apps": ["Discord.exe"], "recognizer": "sensevoice", "online": false})
    );
    assert!(host.hear(&session, None, "push mid", Some("en")).await);
    assert!(
        !host
            .hear(&session, Some("KOOK.exe"), "not this one", None)
            .await,
        "没在听的程序"
    );
    let mic = bridge_call(&host, method::LISTEN_START, json!({"source": "mic"})).await["ok"]
        ["session"]
        .as_str()
        .unwrap()
        .to_string();
    host.set_player_talking(true);
    assert!(
        !host.hear(&mic, None, "按着说话键说的", None).await,
        "按着呼叫键 / 说话键时不收"
    );
    host.set_player_talking(false);
    assert!(host.hear(&mic, None, "我去拿龙", Some("zh")).await);
    let logs = logs_at_least(&host, 2).await;
    assert_eq!(
        logs,
        [
            format!("听到 {session} Discord.exe en：push mid"),
            format!("听到 {mic} - zh：我去拿龙")
        ]
    );
    assert_eq!(host.listening().len(), 2);
    // 参数不对
    for bad in [
        json!({"source": "speaker"}),
        json!({"source": "mic", "apps": ["a.exe"]}),
    ] {
        let out = bridge_call(&host, method::LISTEN_START, bad.clone()).await;
        assert_eq!(out, json!({"error": "invalid_params"}), "{bad}");
    }
    // 停：只能停自己开的；停了的不收
    let out = bridge_call(&host, method::LISTEN_STOP, json!({"session": "mic-99"})).await;
    assert_eq!(out, json!({"error": "not_yours"}));
    let out = bridge_call(&host, method::LISTEN_STOP, json!({"session": session})).await;
    assert_eq!(out, json!({"ok": {}}));
    assert!(!host.hear(&session, None, "too late", None).await);
    // 宿主停了一路
    assert!(host.end_listen(&mic, "本地语音识别停了").await);
    let logs = logs_at_least(&host, 3).await;
    assert_eq!(logs[2], format!("停了一路 {mic}：本地语音识别停了"));
    assert!(host.listening().is_empty());
    // 同时最多 4 路
    for _ in 0..kotone_plugin::bridge::MAX_LISTEN_SESSIONS {
        let out = bridge_call(&host, method::LISTEN_START, json!({"source": "mic"})).await;
        assert!(out["ok"]["session"].is_string(), "{out}");
    }
    let out = bridge_call(&host, method::LISTEN_START, json!({"source": "mic"})).await;
    assert_eq!(out, json!({"error": "denied"}));
    // 玩家关了插件：开着的全停，再开回 denied
    host.disable();
    assert!(host.listening().is_empty());
    let out = bridge_call(&host, method::LISTEN_START, json!({"source": "mic"})).await;
    assert_eq!(out, json!({"error": "denied"}));
    host.close().await;

    // 插件自己的后台循环里开不了
    let background = listening_server(&with_resources).on_start(|bridge| async move {
        let kind = match bridge
            .listen_start(kotone_plugin::bridge::ListenStartParams {
                source: kotone_plugin::bridge::ListenSource::Mic,
                apps: Vec::new(),
                language: None,
            })
            .await
        {
            Ok(_) => "ok",
            Err(e) => e.kind.map_or("other", |k| k.name()),
        };
        bridge.log(LogLevel::Warning, format!("后台：{kind}")).await;
    });
    let host = FakeHost::start_with(background, builtin()).await.unwrap();
    assert_eq!(logs_at_least(&host, 1).await, ["后台：denied"]);
    host.close().await;

    // 没声明扬声器 / 麦克风：not_declared
    let host = FakeHost::start_with(listening_server(MANIFEST), builtin())
        .await
        .unwrap();
    for params in [speaker.clone(), json!({"source": "mic"})] {
        let out = bridge_call(&host, method::LISTEN_START, params.clone()).await;
        assert_eq!(out, json!({"error": "not_declared"}), "{params}");
    }
    host.close().await;

    // 插件关着、权限表不让：denied
    for fake in [
        Fake {
            plugin_off: true,
            ..builtin()
        },
        Fake {
            read_denied: Some("只读模式".into()),
            ..builtin()
        },
    ] {
        let host = FakeHost::start_with(listening_server(&with_resources), fake)
            .await
            .unwrap();
        let out = bridge_call(&host, method::LISTEN_START, json!({"source": "mic"})).await;
        assert_eq!(out, json!({"error": "denied"}));
        assert!(host.listening().is_empty());
        host.close().await;
    }

    // 调的工具没标这一路的副作用：denied（只标了听程序的工具里开不了麦克风；什么都没标的两路都开不了）
    let host = FakeHost::start_with(
        listening_server(&with_resources),
        Fake {
            listen_tools: vec![("probe.raw".to_string(), ListenSource::Speaker)],
            ..builtin()
        },
    )
    .await
    .unwrap();
    let out = bridge_call(&host, method::LISTEN_START, json!({"source": "mic"})).await;
    assert_eq!(
        out,
        json!({"error": "denied"}),
        "没标 listens-to-microphone"
    );
    let out = bridge_call(&host, method::LISTEN_START, speaker.clone()).await;
    assert!(out["ok"]["session"].is_string(), "{out}");
    host.close().await;
    let host = FakeHost::start_with(
        listening_server(&with_resources),
        Fake {
            listen_tools: Vec::new(),
            ..builtin()
        },
    )
    .await
    .unwrap();
    for params in [speaker.clone(), json!({"source": "mic"})] {
        let out = bridge_call(&host, method::LISTEN_START, params.clone()).await;
        assert_eq!(out, json!({"error": "denied"}), "{params}");
    }
    assert!(host.listening().is_empty());
    host.close().await;

    // 第三方：denied
    let host = FakeHost::start(listening_server(&with_resources))
        .await
        .unwrap();
    let out = bridge_call(&host, method::LISTEN_START, speaker).await;
    assert_eq!(out, json!({"error": "denied"}));
    host.close().await;
}

/// 开始前识别用不用得了（`kotone/listen.status`，第 4 步 6c）：和 Kotone 一样只给内置插件（第三方回 `denied`），不用在工具调用里；
/// 回 [`Fake::recognizer`]。识别用不了（`Fake::recognizer_missing`）时回 `ready: false` 和原因，开始听回 `unavailable`。
#[tokio::test]
async fn listen_status_follows_the_real_host() {
    let with_resources = format!(
        "{MANIFEST}\n[[resources]]\nkind = \"speaker\"\nid = \"out\"\ndescription = \"听队友\"\n"
    );
    let host = FakeHost::start_with(
        server_from(&with_resources),
        Fake {
            builtin: true,
            recognizer: ("deepseek-asr".into(), true),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = bridge_call(&host, method::LISTEN_STATUS, json!({})).await;
    assert_eq!(
        out,
        json!({"ok": {"ready": true, "recognizer": "deepseek-asr", "online": true}}),
        "{out}"
    );
    host.close().await;
    let missing = "要先下载 SenseVoice";
    let host = FakeHost::start_with(
        server_from(&with_resources),
        Fake {
            builtin: true,
            recognizer_missing: Some(missing.into()),
            listen_tools: vec![("probe.raw".into(), ListenSource::Speaker)],
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let out = bridge_call(&host, method::LISTEN_STATUS, json!({})).await;
    assert_eq!(
        out,
        json!({"ok": {"ready": false, "online": false, "reason": missing}}),
        "{out}"
    );
    let out = bridge_call(
        &host,
        method::LISTEN_START,
        json!({"source": "speaker", "apps": ["Discord.exe"]}),
    )
    .await;
    assert_eq!(out, json!({"error": "unavailable"}), "{out}");
    host.close().await;
    // 第三方
    let host = FakeHost::start_with(server_from(&with_resources), Fake::default())
        .await
        .unwrap();
    let out = bridge_call(&host, method::LISTEN_STATUS, json!({})).await;
    assert_eq!(out, json!({"error": "denied"}), "{out}");
    host.close().await;
}

// ---------- 第 4 步 8c：页面素材、下载本地文字识别模型 ----------

const PICTURES: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "pictures"
name = "图片"
version = "0.1.0"
activation = "on_demand"

[[tools]]
name = "pictures.download_ocr"
description = "下本地文字识别模型，把结果或错误交回去"
effect = "local"
visible_to = ["automation"]

[[pages]]
uri = "ui://pictures/main"
title = "图片"

[ui]
assets = true
"#;

/// 插件被问到的素材路径（看不合规矩的有没有交到插件手里）。
static ASKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// 一段 png 文件头开头的“图片”（内容要和扩展名对得上）。
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake";

/// 素材：`a.png` 三个字节；`big.png` 超过上限；`lie.png` 说自己是 svg；别的没有。
fn pictures_server(manifest: &str) -> PluginServer {
    PluginServer::from_toml(manifest)
        .unwrap()
        .app("ui://pictures/main", "<p>图片</p>")
        .tool("pictures.download_ocr", download_ocr)
        .assets(|_bridge, path: String| async move {
            ASKED.lock().unwrap().push(path.clone());
            match path.as_str() {
                "a.png" | "icons/b.png" => Some(kotone_plugin::assets::Asset {
                    mime_type: "image/png".into(),
                    bytes: PNG.to_vec(),
                }),
                // 扩展名、类型都说是 png，内容是网页；svg 里有脚本（第 4 步 8c 评审：内容也要对得上）
                "fake.png" => Some(kotone_plugin::assets::Asset {
                    mime_type: "image/png".into(),
                    bytes: b"<html><script>alert(1)</script></html>".to_vec(),
                }),
                "evil.svg" => Some(kotone_plugin::assets::Asset {
                    mime_type: "image/svg+xml".into(),
                    bytes: b"<svg onload=alert(1)/>".to_vec(),
                }),
                "big.png" => Some(kotone_plugin::assets::Asset {
                    mime_type: "image/png".into(),
                    bytes: vec![0; kotone_plugin::assets::MAX_ASSET_BYTES + 1],
                }),
                "lie.png" => Some(kotone_plugin::assets::Asset {
                    mime_type: "image/svg+xml".into(),
                    bytes: b"<svg/>".to_vec(),
                }),
                _ => None,
            }
        })
}

fn builtin() -> Fake {
    Fake {
        builtin: true,
        ..Fake::default()
    }
}

/// 素材经桥读（`ui://<id>/assets/<路径>` 回 blob）；`..`、绝对路径、不认的扩展名不交给插件；超大的、类型和扩展名对不上的、
/// 没有的读不到；第三方插件（假宿主按第三方装）读不了，也写不了 `[ui] assets`。
#[tokio::test]
async fn assets_come_through_the_bridge_within_the_rules() {
    let host = FakeHost::start_with(pictures_server(PICTURES), builtin())
        .await
        .unwrap();
    let asset = host.read_asset("a.png").await.unwrap();
    assert_eq!(asset.mime_type, "image/png");
    assert_eq!(asset.bytes, PNG);
    assert_eq!(host.read_asset("icons/b.png").await.unwrap().bytes, PNG);
    ASKED.lock().unwrap().clear();
    for bad in [
        "../a.png",
        "icons/../a.png",
        "/a.png",
        "C:/a.png",
        "a\\b.png",
        "a.html",
        "a.js",
        "a",
    ] {
        assert!(host.read_asset(bad).await.is_err(), "{bad}");
    }
    assert!(ASKED.lock().unwrap().is_empty(), "不合规矩的路径不交给插件");
    for refused in ["big.png", "lie.png", "none.png", "fake.png", "evil.svg"] {
        assert!(host.read_asset(refused).await.is_err(), "{refused}");
    }
    // SDK 那一边也照规矩：不合规矩的地址直接回“没有这个资源”，不问处理函数
    assert!(host
        .read_resource("ui://pictures/assets/../main")
        .await
        .is_err());
    host.close().await;
    // 第三方：清单写了 [ui] assets 装不上；没写的读不了素材
    let refused = FakeHost::start_with(pictures_server(PICTURES), Fake::default()).await;
    assert!(refused.is_err_and(|e| e.contains("ui.assets")));
}

/// 清单的 `[ui] assets` 和注册的处理函数要对得上（SDK 起不来的写法）。
#[tokio::test]
async fn assets_need_both_the_manifest_and_the_handler() {
    let without_handler = PluginServer::from_toml(PICTURES)
        .unwrap()
        .app("ui://pictures/main", "<p>图片</p>")
        .tool("pictures.download_ocr", |_ctx: Context, _args| async move {
            Ok(ToolOutput::text("不用"))
        });
    let err = without_handler.check().unwrap_err();
    assert!(err.0.contains("PluginServer::assets"), "{err}");
    let undeclared = pictures_server(&PICTURES.replace("assets = true", "assets = false"));
    let err = undeclared.check().unwrap_err();
    assert!(err.0.contains("[ui] assets"), "{err}");
    let inside = pictures_server(PICTURES).resource("ui://pictures/assets/x.png", "image/png", "x");
    let err = inside.check().unwrap_err();
    assert!(err.0.contains("素材的地方"), "{err}");
}

/// 下载本地文字识别模型（`kotone/ocr.download_local`）：只给内置插件，第三方回 denied；插件被关了回 denied；下好了回 ready，
/// 没下成回 unavailable、原因写着。
#[tokio::test]
async fn the_local_ocr_download_is_for_built_in_plugins_only() {
    let manifest = PICTURES.replace("\n[ui]\nassets = true\n", "\n");
    // 这份清单没有素材（第三方也装得上）：不注册素材的处理函数
    let server = || {
        PluginServer::from_toml(&manifest)
            .unwrap()
            .app("ui://pictures/main", "<p>图片</p>")
            .tool("pictures.download_ocr", download_ocr)
    };
    // 下好了
    let host = FakeHost::start_with(
        server(),
        Fake {
            local_ocr_download: Ok(()),
            download_delay: Duration::from_millis(50),
            ..builtin()
        },
    )
    .await
    .unwrap();
    let out = host
        .call_tool("pictures.download_ocr", json!({}))
        .await
        .unwrap()
        .structured
        .unwrap();
    assert_eq!(out["ok"]["state"], "ready", "{out}");
    assert_eq!(host.ocr_downloads(), 1);
    host.close().await;
    // 没下成：原因写着
    let host = FakeHost::start_with(
        server(),
        Fake {
            local_ocr_download: Err("磁盘满了".into()),
            ..builtin()
        },
    )
    .await
    .unwrap();
    let out = host
        .call_tool("pictures.download_ocr", json!({}))
        .await
        .unwrap()
        .structured
        .unwrap();
    assert_eq!(out["error"], "unavailable", "{out}");
    assert!(
        out["message"].as_str().unwrap().contains("磁盘满了"),
        "{out}"
    );
    host.close().await;
    // 插件被关了、第三方：denied，不下
    for fake in [
        Fake {
            plugin_off: true,
            local_ocr_download: Ok(()),
            ..builtin()
        },
        Fake {
            local_ocr_download: Ok(()),
            ..Fake::default()
        },
    ] {
        let host = FakeHost::start_with(server(), fake).await.unwrap();
        let out = host
            .call_tool("pictures.download_ocr", json!({}))
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(out["error"], "denied", "{out}");
        assert_eq!(host.ocr_downloads(), 0);
        host.close().await;
    }
}

async fn download_ocr(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(
        match ctx.bridge().download_local_ocr().await {
            Ok(state) => json!({"ok": state}),
            Err(e) => json!({"error": e.kind.map(|k| k.name()), "message": e.message}),
        },
    ))
}

/// 收尾小修 11f：插件没注册 `on_automations_changed`（probe 就没有）时收到自带自动化开关通知不出错，工具照常；SDK 照样记着，
/// `automation_enabled` 查得到；没收到过、名单里没有的当开着。
#[tokio::test]
async fn automation_switches_without_a_hook_do_no_harm() {
    let host = FakeHost::start(server()).await.unwrap();
    let ask = |name: &'static str| json!({"switch": name});
    let out = host.call_tool("probe.raw", ask("augment")).await.unwrap();
    assert_eq!(
        out.structured.unwrap(),
        json!({"enabled": true, "known": false}),
        "还没收到过：当开着"
    );
    host.set_automations(
        [("augment".to_string(), false), ("draft".to_string(), true)]
            .into_iter()
            .collect(),
    )
    .await;
    let start = Instant::now();
    loop {
        let out = host.call_tool("probe.raw", ask("augment")).await.unwrap();
        assert!(!out.is_error);
        if out.structured.as_ref().unwrap()["enabled"] == false {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "没记下");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let out = host.call_tool("probe.raw", ask("draft")).await.unwrap();
    assert_eq!(out.structured.unwrap()["enabled"], true);
    let out = host.call_tool("probe.raw", ask("other")).await.unwrap();
    assert_eq!(
        out.structured.unwrap(),
        json!({"enabled": true, "known": true}),
        "名单里没有的当开着"
    );
    // 一开始就交了的（像 Kotone 接上桥时那样）
    let host2 = FakeHost::start_with(
        server(),
        Fake {
            automations: Some([("augment".to_string(), false)].into_iter().collect()),
            ..Fake::default()
        },
    )
    .await
    .unwrap();
    let start = Instant::now();
    loop {
        let out = host2.call_tool("probe.raw", ask("augment")).await.unwrap();
        if out.structured.as_ref().unwrap()["enabled"] == false {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "接上时那份没记下");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    host.close().await;
    host2.close().await;
}
