//! 插件桥（ADR 065 第 2 期）：宿主 + SDK，两种传输跑**同一份**测试（ADR“风险”：进程内和 stdio 行为不一致）。
//!
//! 每个场景是一个 `async fn(Transport)`，[`both!`] 给它生成 `in_process` 和 `stdio` 两个测试。用的是测试里的小插件
//! （`support/test_plugin.rs`；独立进程那一种是 `examples/bridge_test_plugin.rs`，`cargo test -p kotone-plugin` 会先编译它）。
#![cfg(feature = "host")]

#[path = "support/test_plugin.rs"]
mod test_plugin;
#[cfg(windows)]
#[path = "support/win.rs"]
mod win;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::bus::{Bus, Filter};
use kotone_core::catalog::{Caller, EventCatalog};
use kotone_core::output::args::AskPlayer;
use kotone_plugin::bridge::{LocalOcr, ScreenText};
use kotone_plugin::host::{
    CallError, HostConfig, Launch, Limits, PluginHost, Services, Status, NOT_RUNNING,
};
use kotone_plugin::sdk::BoxFuture;
use kotone_plugin::Manifest;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transport {
    InProcess,
    Stdio,
}

macro_rules! both {
    ($name:ident) => {
        mod $name {
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn in_process() {
                super::$name(super::Transport::InProcess).await
            }
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn stdio() {
                super::$name(super::Transport::Stdio).await
            }
        }
    };
}

/// `target/debug/examples/bridge_test_plugin(.exe)`：从测试程序往上一级级找（同 kotone-mcp 的 `tests/stdio.rs`）。
fn plugin_exe() -> PathBuf {
    let name = format!("bridge_test_plugin{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap();
    for dir in exe.ancestors().skip(1) {
        let path = dir.join("examples").join(&name);
        if path.is_file() {
            return path;
        }
    }
    panic!("找不到 {name}：先 `cargo test -p kotone-plugin --features host`（会编译 examples）");
}

/// 外壳那一侧的服务：内存里的凭据库、记下问了玩家什么、按预设回答、可以关的数据开关和插件、假的 OCR。
#[derive(Default)]
struct TestServices {
    secrets: Mutex<HashMap<String, String>>,
    asks: Mutex<Vec<AskPlayer>>,
    answer: Mutex<Option<String>>,
    /// 问玩家时一直不回答，等到被取消（看卡片会不会收掉）。
    hold_ask: Mutex<bool>,
    cancelled_asks: Arc<std::sync::atomic::AtomicUsize>,
    audible: Mutex<bool>,
    sources_off: Mutex<Vec<String>>,
    plugin_off: Mutex<bool>,
    deny_reads: Mutex<bool>,
    player_started: Mutex<bool>,
}

impl Services for TestServices {
    fn source_enabled(&self, _plugin: &str, source: &str) -> bool {
        !self.sources_off.lock().unwrap().iter().any(|s| s == source)
    }
    fn plugin_enabled(&self, _plugin: &str) -> bool {
        !*self.plugin_off.lock().unwrap()
    }
    fn permit_read(&self, _plugin: &str, capability: &str) -> Result<(), String> {
        if *self.deny_reads.lock().unwrap() {
            Err(format!("权限表不让 {capability}"))
        } else {
            Ok(())
        }
    }
    fn screen_text(
        &self,
        _plugin: &str,
        process: &str,
        region: [f64; 4],
        _local_only: bool,
    ) -> BoxFuture<Result<Vec<ScreenText>, String>> {
        let text = format!("{process} 上的字");
        Box::pin(async move { Ok(vec![ScreenText { text, rect: region }]) })
    }
    fn local_ocr(&self, _plugin: &str) -> LocalOcr {
        LocalOcr::Ready {
            model: "ppocr".into(),
            name: "本地识别".into(),
        }
    }
    fn player_started(&self, _plugin: &str) -> bool {
        *self.player_started.lock().unwrap()
    }
    fn secret_get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.secrets.lock().unwrap().get(key).cloned())
    }
    fn secret_set(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        let mut secrets = self.secrets.lock().unwrap();
        match value {
            Some(v) => secrets.insert(key.to_string(), v.to_string()),
            None => secrets.remove(key),
        };
        Ok(())
    }
    fn companion_audible(&self) -> bool {
        *self.audible.lock().unwrap()
    }
    fn ask_player(
        &self,
        _plugin: &str,
        ask: AskPlayer,
        cancel: CancellationToken,
    ) -> BoxFuture<Option<String>> {
        self.asks.lock().unwrap().push(ask);
        let answer = self.answer.lock().unwrap().clone();
        if *self.hold_ask.lock().unwrap() {
            let cancelled = self.cancelled_asks.clone();
            return Box::pin(async move {
                cancel.cancelled().await;
                cancelled.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                None
            });
        }
        Box::pin(async move { answer })
    }
}

fn limits() -> Limits {
    Limits {
        // 调试构建起进程可能慢
        startup: Duration::from_secs(30),
        tool_timeout: Duration::from_millis(500),
        tool_max: Duration::from_millis(1500),
        backoff: vec![Duration::from_millis(50); 3],
        crash_window: Duration::from_secs(60),
        crash_limit: 3,
        shutdown_grace: Duration::from_secs(1),
        on_game_linger: Duration::from_millis(100),
        state_max_bytes: 1024,
        log_max_bytes: 64 * 1024,
    }
}

struct Rig {
    host: PluginHost,
    bus: Arc<Bus>,
    services: Arc<TestServices>,
    home: tempfile::TempDir,
}

fn launch(transport: Transport, id: &str, activation: &str) -> Launch {
    match transport {
        Transport::InProcess => {
            let (id, activation) = (id.to_string(), activation.to_string());
            Launch::in_process(move || test_plugin::server_with(&id, &activation))
        }
        Transport::Stdio => {
            let mut env = std::collections::BTreeMap::new();
            env.insert("BRIDGE_TEST_ID".to_string(), id.to_string());
            env.insert("BRIDGE_TEST_ACTIVATION".to_string(), activation.to_string());
            Launch::Stdio {
                command: plugin_exe().to_string_lossy().into_owned(),
                args: Vec::new(),
                env,
                cwd: None,
            }
        }
    }
}

/// 一个宿主，装上 `ids` 这几个（同一个小插件换 id），按 `activation` 启动。
fn rig_with(transport: Transport, ids: &[&str], activation: &str) -> Rig {
    let home = tempfile::tempdir().unwrap();
    let bus = Arc::new(Bus::default().checking_schema(true));
    let services = Arc::new(TestServices::default());
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits = limits();
    let host = PluginHost::new(config, services.clone(), bus.clone());
    for id in ids {
        let manifest = Manifest::from_toml(&test_plugin::manifest_text(id, activation)).unwrap();
        host.add(manifest, launch(transport, id, activation))
            .unwrap();
    }
    let mut catalog = EventCatalog::generic();
    for entry in host.catalog_entries() {
        catalog.add(entry).unwrap();
    }
    bus.set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
    Rig {
        host,
        bus,
        services,
        home,
    }
}

fn rig(transport: Transport) -> Rig {
    rig_with(transport, &[test_plugin::ID], r#""on_demand""#)
}

impl Rig {
    async fn call(&self, tool: &str, args: Value) -> Value {
        let outcome = self
            .host
            .call_tool(&format!("{}.{tool}", test_plugin::ID), args)
            .await
            .unwrap_or_else(|e| panic!("{tool}: {e}"));
        assert!(!outcome.is_error, "{tool}: {}", outcome.text);
        outcome.structured.unwrap_or(Value::String(outcome.text))
    }

    async fn call_in(&self, id: &str, tool: &str, args: Value) -> Value {
        let outcome = self
            .host
            .call_tool(&format!("{id}.{tool}"), args)
            .await
            .unwrap_or_else(|e| panic!("{id}.{tool}: {e}"));
        outcome.structured.unwrap_or(Value::String(outcome.text))
    }

    fn status(&self) -> Status {
        self.host.status(test_plugin::ID).unwrap().status
    }

    async fn wait_for(&self, want: Status) {
        let start = Instant::now();
        while self.status() != want {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "等 {want:?}，现在是 {:?}",
                self.host.status(test_plugin::ID)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(
            self.home
                .path()
                .join("plugins")
                .join(test_plugin::ID)
                .join("logs")
                .join("plugin.log"),
        )
        .unwrap_or_default()
    }

    async fn wait_log(&self, needle: &str) {
        let start = Instant::now();
        while !self.log().contains(needle) {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "日志里没有“{needle}”：\n{}",
                self.log()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn close(self) {
        self.host.shutdown().await;
    }
}

fn error_of(value: &Value) -> Option<&str> {
    value.get("error").and_then(Value::as_str)
}

// ---------------------------------------------------------------- 发事件

async fn events(transport: Transport) {
    let rig = rig(transport);
    let seen = rig
        .bus
        .subscribe("test", Filter::types(["bridge-test.*"]), 64);
    // 按需启动：第一次调工具时起来
    assert_eq!(rig.status(), Status::NotStarted);
    let sent = rig
        .call(
            "emit",
            json!({"event": "bridge-test.ping", "data": {"n": 1}}),
        )
        .await;
    assert_eq!(sent["sent"], 1, "{sent}");
    assert_eq!(rig.status(), Status::Running);
    let event = seen.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(event.kind, "bridge-test.ping");
    assert_eq!(event.data, json!({"n": 1}));
    assert_eq!(
        event.source,
        Caller::plugin(test_plugin::ID),
        "来源是这个插件"
    );

    // 清单里没登记的、别人命名空间的、不合 Schema 的：拒绝
    for (event, data, kind) in [
        ("bridge-test.nope", json!({}), "not_declared"),
        ("other.ping", json!({"n": 1}), "not_yours"),
        ("bridge-test.ping", json!({"n": "一"}), "schema"),
        ("bridge-test.ping", json!({}), "schema"),
        ("bridge-test.ping", json!({"n": 1, "extra": true}), "schema"),
    ] {
        let out = rig
            .call("emit", json!({"event": event, "data": data}))
            .await;
        assert_eq!(out["sent"], 0, "{event} {out}");
        assert_eq!(out["errors"][0]["error"], kind, "{event} {out}");
    }
    assert!(seen.try_recv().is_none(), "被拒的一件都没发出去");

    // 每秒最多 20 件：一口气发 30 件，超出的被拒
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let burst = rig
        .call(
            "emit",
            json!({"event": "bridge-test.ping", "data": {"n": 2}, "count": 30}),
        )
        .await;
    let sent = burst["sent"].as_u64().unwrap();
    assert!((1..=20).contains(&sent), "{burst}");
    assert!(
        burst["errors"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["error"] == "rate_limited"),
        "{burst}"
    );
    rig.close().await;
}
both!(events);

// ---------------------------------------------------------------- 状态

async fn state(transport: Transport) {
    let rig = rig(transport);
    let id = test_plugin::ID;
    let ok = |v: &Value| v["ok"] == true;
    assert!(ok(&rig
        .call("state", json!({"op": "put", "value": {"hp": 10}}))
        .await));
    assert_eq!(rig.host.state_of(id), Some(json!({"hp": 10})));
    assert!(ok(&rig
        .call("state", json!({"op": "patch", "value": {"name": "甲"}}))
        .await));
    assert_eq!(rig.host.state_of(id), Some(json!({"hp": 10, "name": "甲"})));
    assert!(ok(&rig
        .call("state", json!({"op": "patch", "value": {"hp": null}}))
        .await));
    assert_eq!(
        rig.host.state_of(id),
        Some(json!({"name": "甲"})),
        "null 删掉"
    );
    // 写自己的命名空间（写明了）可以；写别人的、Kotone 的拒绝
    assert!(ok(&rig
        .call(
            "state",
            json!({"op": "put", "namespace": id, "value": {"hp": 1}})
        )
        .await));
    for ns in ["other", "kotone"] {
        for op in ["put", "patch"] {
            let out = rig
                .call(
                    "state",
                    json!({"op": op, "namespace": ns, "value": {"hp": 2}}),
                )
                .await;
            assert_eq!(error_of(&out), Some("not_yours"), "{op} {ns}: {out}");
        }
    }
    assert_eq!(rig.host.state_of(id), Some(json!({"hp": 1})));
    // 超大（上限 1024 字节）、不合 Schema 的拒绝，原来的不变
    let big = "x".repeat(2000);
    let out = rig
        .call("state", json!({"op": "put", "value": {"name": big}}))
        .await;
    assert_eq!(error_of(&out), Some("too_large"), "{out}");
    let out = rig
        .call("state", json!({"op": "put", "value": {"hp": "满"}}))
        .await;
    assert_eq!(error_of(&out), Some("schema"), "{out}");
    assert_eq!(rig.host.state_of(id), Some(json!({"hp": 1})));

    // 数据源不可用：进 kotone.state，状态清空
    let out = rig
        .call(
            "source",
            json!({"source": "live", "available": false, "reason": "客户端没开"}),
        )
        .await;
    assert!(ok(&out), "{out}");
    assert_eq!(rig.host.state_of(id), None);
    let plugins = rig.host.kotone_state();
    assert_eq!(plugins[0]["id"], id);
    assert_eq!(plugins[0]["status"], "running");
    assert_eq!(
        plugins[0]["sources"],
        json!([{"source": "live", "available": false, "reason": "客户端没开"}])
    );
    let out = rig
        .call("source", json!({"source": "nope", "available": true}))
        .await;
    assert_eq!(error_of(&out), Some("not_declared"));

    // 崩了：清空
    assert!(ok(&rig
        .call("state", json!({"op": "put", "value": {"hp": 3}}))
        .await));
    rig.call("crash", json!({})).await;
    rig.wait_for(Status::Retrying).await;
    assert_eq!(rig.host.state_of(id), None, "崩了就清空");
    assert_eq!(rig.host.kotone_state()[0]["sources"], json!([]));
    rig.wait_for(Status::Running).await;

    // 停了：清空
    assert!(ok(&rig
        .call("state", json!({"op": "put", "value": {"hp": 4}}))
        .await));
    rig.host.stop(id).await;
    assert_eq!(rig.status(), Status::Stopped);
    assert_eq!(rig.host.state_of(id), None, "停了就清空");
    rig.close().await;
}
both!(state);

// ---------------------------------------------------------------- 凭据

async fn secrets(transport: Transport) {
    let rig = rig_with(transport, &["bridge-test", "bridge-two"], r#""on_demand""#);
    // 凭据库里已经有模型的 Key 和老宿主的插件凭据：新宿主的插件一条都读不到
    {
        let mut secrets = rig.services.secrets.lock().unwrap();
        secrets.insert("tts:minimax-tts".into(), "模型的 Key".into());
        secrets.insert("bridge-test:old".into(), "老宿主的".into());
    }
    let set = |id: &'static str, name: &'static str, value: &'static str| {
        let rig = &rig;
        async move {
            rig.call_in(
                id,
                "secret",
                json!({"op": "set", "name": name, "value": value}),
            )
            .await
        }
    };
    let get = |id: &'static str, name: &'static str| {
        let rig = &rig;
        async move {
            rig.call_in(id, "secret", json!({"op": "get", "name": name}))
                .await
        }
    };
    assert_eq!(
        get("bridge-test", "minimax-tts").await["value"],
        Value::Null
    );
    assert_eq!(get("bridge-test", "old").await["value"], Value::Null);
    assert_eq!(set("bridge-test", "token", "甲的秘密").await["ok"], true);
    assert_eq!(get("bridge-test", "token").await["value"], "甲的秘密");
    // 另一个插件同名的凭据是它自己的一份，读不到甲的
    assert_eq!(get("bridge-two", "token").await["value"], Value::Null);
    assert_eq!(set("bridge-two", "token", "乙的秘密").await["ok"], true);
    assert_eq!(get("bridge-test", "token").await["value"], "甲的秘密");
    {
        let secrets = rig.services.secrets.lock().unwrap();
        assert_eq!(
            secrets.get("plugin:bridge-test:token").map(String::as_str),
            Some("甲的秘密")
        );
        assert_eq!(
            secrets.get("plugin:bridge-two:token").map(String::as_str),
            Some("乙的秘密")
        );
        // 老宿主的条目（bridge-test:old）、模型的 Key（tts:minimax-tts）另算，不动
        assert_eq!(secrets.len(), 4);
    }
    // 名字里带别的插件：拒绝
    for name in ["bridge-two:token", "bridge-two.token"] {
        assert_eq!(
            error_of(&get("bridge-test", name).await),
            Some("not_yours"),
            "{name}"
        );
        assert_eq!(
            error_of(&set("bridge-test", name, "x").await),
            Some("not_yours"),
            "{name}"
        );
    }
    assert_eq!(
        error_of(&get("bridge-test", "Bad Name").await),
        Some("invalid_params")
    );
    // 删掉
    let out = rig
        .call_in(
            "bridge-test",
            "secret",
            json!({"op": "set", "name": "token", "value": null}),
        )
        .await;
    assert_eq!(out["ok"], true);
    assert_eq!(get("bridge-test", "token").await["value"], Value::Null);
    // 凭据永远不进日志
    assert!(!rig.log().contains("甲的秘密"));
    rig.close().await;
}
both!(secrets);

// ---------------------------------------------------------------- 崩溃和不在线

async fn crashes(transport: Transport) {
    let rig = rig(transport);
    rig.call("whoami", json!({})).await;
    for round in 1..=3 {
        assert_eq!(rig.call("crash", json!({})).await, json!("要结束了"));
        if round < 3 {
            rig.wait_for(Status::Retrying).await;
            let status = rig.host.status(test_plugin::ID).unwrap();
            assert_eq!(status.crashes, round, "{status:?}");
            // 重试中：工具立刻返回“插件没在运行”
            let start = Instant::now();
            match rig.host.call_tool("bridge-test.whoami", json!({})).await {
                Err(CallError::NotRunning { status, .. }) => assert_eq!(status, Status::Retrying),
                // 50 毫秒的退避可能已经重启完了
                Ok(_) => {}
                Err(other) => panic!("{other}"),
            }
            assert!(start.elapsed() < Duration::from_millis(500));
            rig.wait_for(Status::Running).await;
        }
    }
    // 10 分钟（测试里 1 分钟）内第 3 次：出错，不再重启
    rig.wait_for(Status::Error).await;
    let status = rig.host.status(test_plugin::ID).unwrap();
    assert!(
        status
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("崩了 3 次"),
        "{status:?}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.status(), Status::Error, "出错了就停着，不自己重启");
    let start = Instant::now();
    let error = rig
        .host
        .call_tool("bridge-test.whoami", json!({}))
        .await
        .unwrap_err();
    assert!(start.elapsed() < Duration::from_millis(200), "立刻返回");
    assert!(
        matches!(
            error,
            CallError::NotRunning {
                status: Status::Error,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains(NOT_RUNNING));
    // 玩家点“重启”：又能用了
    rig.host.restart(test_plugin::ID).await.unwrap();
    assert_eq!(rig.status(), Status::Running);
    assert_eq!(rig.host.status(test_plugin::ID).unwrap().crashes, 0);
    rig.call("whoami", json!({})).await;
    rig.close().await;
}
both!(crashes);

// ---------------------------------------------------------------- 时限

async fn timeouts(transport: Transport) {
    let rig = rig(transport);
    rig.call("whoami", json!({})).await;
    // 默认时限（测试里 500 毫秒）：不报进度的超时
    let start = Instant::now();
    let error = rig
        .host
        .call_tool("bridge-test.sleep", json!({"ms": 3000}))
        .await
        .unwrap_err();
    assert!(matches!(error, CallError::Timeout(_)), "{error:?}");
    assert!(
        start.elapsed() < Duration::from_millis(1400),
        "{:?}",
        start.elapsed()
    );
    // 报进度可以延长
    let slept = rig
        .call("sleep", json!({"ms": 1000, "progress_ms": 100}))
        .await;
    assert_eq!(slept, json!("睡醒了"));
    // 报进度也不能超过总上限（测试里 1.5 秒）
    let start = Instant::now();
    let error = rig
        .host
        .call_tool("bridge-test.sleep", json!({"ms": 5000, "progress_ms": 100}))
        .await
        .unwrap_err();
    assert!(matches!(error, CallError::Timeout(_)), "{error:?}");
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(1400) && took < Duration::from_millis(3000),
        "{took:?}"
    );
    // 超时不算崩：插件还在
    assert_eq!(rig.status(), Status::Running);
    rig.call("whoami", json!({})).await;
    rig.close().await;
}
both!(timeouts);

// ---------------------------------------------------------------- 只在入口回调里能用的、伙伴出声、问玩家

async fn services(transport: Transport) {
    let rig = rig(transport);
    // 合成：入口回调外一律拒绝
    let out = rig.call("synthesize", json!({"text": "你好"})).await;
    assert_eq!(error_of(&out), Some("not_here"), "{out}");
    *rig.services.audible.lock().unwrap() = true;
    assert_eq!(
        rig.call("audible", json!({})).await,
        json!({"audible": true})
    );
    // 问玩家：第三方（独立进程）插件在 ADR 067 的授权做好以前一律拒绝；内置的按选择题问
    if transport == Transport::Stdio {
        let out = rig.call("ask", json!({"message": "现在开始吗"})).await;
        assert_eq!(error_of(&out), Some("denied"), "{out}");
        assert!(rig.services.asks.lock().unwrap().is_empty(), "没问玩家");
    } else {
        *rig.services.answer.lock().unwrap() = Some("下路".into());
        let out = rig
            .call(
                "ask",
                json!({"message": "去哪一路", "choices": ["上路", "下路"]}),
            )
            .await;
        assert_eq!(out, json!({"choice": "下路"}));
        // 缺省“可以 / 不要”
        *rig.services.answer.lock().unwrap() = Some("可以".into());
        let out = rig.call("ask", json!({"message": "现在开始吗"})).await;
        assert_eq!(out, json!({"choice": "可以"}));
        *rig.services.answer.lock().unwrap() = Some("不要".into());
        assert_eq!(
            rig.call("ask", json!({"message": "现在开始吗"})).await,
            json!({"choice": null})
        );
        *rig.services.answer.lock().unwrap() = None;
        assert_eq!(
            rig.call("ask", json!({"message": "没人回答"})).await,
            json!({"choice": null})
        );
        {
            let asks = rig.services.asks.lock().unwrap();
            assert_eq!(asks[0].text, "去哪一路");
            assert_eq!(asks[0].choices, vec!["上路", "下路"]);
            assert_eq!(asks[1].choices, vec!["可以", "不要"]);
        }
    }
    // 读“看”：截屏识字、本地识别的状态
    let out = rig.call("ocr", json!({"process": "game.exe"})).await;
    assert_eq!(
        out["texts"],
        json!([{"text": "game.exe 上的字", "rect": [0.0, 0.0, 0.5, 0.5]}])
    );
    assert_eq!(out["local"]["state"], "ready");
    // 权限表不让、插件被关了：拒绝
    *rig.services.deny_reads.lock().unwrap() = true;
    let out = rig.call("ocr", json!({"process": "game.exe"})).await;
    assert_eq!(out["texts"]["error"], "denied", "{out}");
    assert_eq!(out["local"]["error"], "denied", "{out}");
    *rig.services.deny_reads.lock().unwrap() = false;
    *rig.services.plugin_off.lock().unwrap() = true;
    let out = rig.call("ocr", json!({"process": "game.exe"})).await;
    assert_eq!(out["texts"]["error"], "denied", "{out}");
    *rig.services.plugin_off.lock().unwrap() = false;
    // 宿主没有的服务（下载、登录小窗）：说做不了；不认识的方法
    let out = rig
        .call(
            "raw",
            json!({"method": "kotone/download", "params": {"url": "https://example.com/a", "dest": "cache/a"}}),
        )
        .await;
    assert_eq!(error_of(&out), Some("unavailable"), "{out}");
    let out = rig
        .call(
            "raw",
            json!({"method": "kotone/download", "params": {"url": "https://example.com/a", "dest": "../a"}}),
        )
        .await;
    assert_eq!(error_of(&out), Some("not_yours"), "{out}");
    let out = rig
        .call(
            "raw",
            json!({"method": "kotone/companion.speak", "params": {"text": "x"}}),
        )
        .await;
    assert_eq!(error_of(&out), Some("method_not_found"), "{out}");
    rig.close().await;
}
both!(services);

// ---------------------------------------------------------------- 日志、目录、诊断、停下

async fn logs_and_dirs(transport: Transport) {
    let rig = rig(transport);
    let who = rig.call("whoami", json!({})).await;
    let data = rig
        .home
        .path()
        .join("plugins")
        .join(test_plugin::ID)
        .join("data");
    assert!(data.is_dir());
    assert_eq!(who["host"], test_plugin::ID, "握手里有宿主信息");
    assert_eq!(who["data"], data.to_string_lossy().as_ref());
    if transport == Transport::Stdio {
        // 独立进程：数据目录也经环境变量给；Kotone 自己的环境（KOTONE_HOME）不传下去
        assert_eq!(who["envData"], data.to_string_lossy().as_ref());
        assert_eq!(who["envKotoneHome"], Value::Null);
        // stderr 进插件日志
        rig.wait_log("stderr: bridge-test: 起来了").await;
    }
    // MCP 日志：warning 以上才记
    rig.call("log", json!({"level": "info", "message": "这句不记"}))
        .await;
    rig.call("log", json!({"level": "warning", "message": "这句要记"}))
        .await;
    rig.wait_log("mcp:warning: 这句要记").await;
    assert!(!rig.log().contains("这句不记"));
    // 诊断：清单 redact 的键换成 ***
    rig.call(
        "state",
        json!({"op": "put", "value": {"hp": 1, "token": "藏起来"}}),
    )
    .await;
    rig.call(
        "log",
        json!({"level": "error", "message": "got {\"token\": \"藏起来\"}"}),
    )
    .await;
    rig.wait_log("mcp:error").await;
    let diagnostics = rig.host.diagnostics(None).to_string();
    assert!(!diagnostics.contains("藏起来"), "{diagnostics}");
    assert!(diagnostics.contains("***"));
    // 诊断照时间窗截取：从现在起的日志里没有前面那几行
    let later = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 1;
    let windowed = rig.host.diagnostics(Some(later));
    assert_eq!(windowed["plugins"][0]["log"], json!([]), "{windowed}");
    // 停下（ADR 062）：标着“玩家开的”插件不通知
    *rig.services.player_started.lock().unwrap() = true;
    assert_eq!(rig.host.stop_methods("玩家开的不停"), 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!rig.log().contains("停下了：玩家开的不停"));
    *rig.services.player_started.lock().unwrap() = false;
    // 没标的收到通知
    assert_eq!(rig.host.stop_methods("测试按了停下"), 1);
    rig.wait_log("停下了：测试按了停下").await;
    rig.close().await;
}
both!(logs_and_dirs);

// ---------------------------------------------------------------- 等游戏启动

async fn on_game(transport: Transport) {
    let rig = rig_with(
        transport,
        &[test_plugin::ID],
        r#"{ on_game = ["farmsim"] }"#,
    );
    let _watch = rig.host.start(Vec::new).await;
    assert_eq!(rig.status(), Status::NotStarted);
    // 游戏没开：不在线
    let error = rig
        .host
        .call_tool("bridge-test.whoami", json!({}))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        CallError::NotRunning {
            status: Status::NotStarted,
            ..
        }
    ));
    // 别的游戏开了不管
    rig.bus
        .publish(kotone_core::bus::Event::new("game.started", Caller::Kotone).in_game("other"))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.status(), Status::NotStarted);
    rig.bus
        .publish(kotone_core::bus::Event::new("game.started", Caller::Kotone).in_game("farmsim"))
        .unwrap();
    rig.wait_for(Status::Running).await;
    rig.call("whoami", json!({})).await;
    // 游戏关了过一会儿停
    rig.bus
        .publish(kotone_core::bus::Event::new("game.stopped", Caller::Kotone).in_game("farmsim"))
        .unwrap();
    rig.wait_for(Status::NotStarted).await;
    rig.close().await;
}
both!(on_game);

/// 一直开着的：`start` 时就起来；关闭以后是“已停止”，工具不在线。
async fn always(transport: Transport) {
    let rig = rig_with(transport, &[test_plugin::ID], r#""always""#);
    let _watch = rig.host.start(Vec::new).await;
    assert_eq!(rig.status(), Status::Running);
    rig.host.shutdown().await;
    assert_eq!(rig.status(), Status::Stopped);
    assert!(matches!(
        rig.host.call_tool("bridge-test.whoami", json!({})).await,
        Err(CallError::NotRunning {
            status: Status::Stopped,
            ..
        })
    ));
}
both!(always);

/// `start()` 之前游戏就开着了（Kotone 晚于游戏启动、或者事件先到）：按“现在在玩什么”补一遍，插件照样起来。
async fn on_game_already_running(transport: Transport) {
    let rig = rig_with(
        transport,
        &[test_plugin::ID],
        r#"{ on_game = ["farmsim"] }"#,
    );
    let board = Arc::new(kotone_core::catalog::state::Board::new());
    let _board_tap = board.watch(&rig.bus);
    rig.bus
        .publish(kotone_core::bus::Event::new("game.started", Caller::Kotone).in_game("farmsim"))
        .unwrap();
    assert_eq!(rig.status(), Status::NotStarted);
    let playing = board.clone();
    let _watch = rig
        .host
        .start(move || playing.playing().into_iter().map(|p| p.game).collect())
        .await;
    rig.wait_for(Status::Running).await;
    rig.call("whoami", json!({})).await;
    rig.close().await;
}
both!(on_game_already_running);

/// 发事件时它要的数据开关（`needs`）被玩家关了：拒绝。
async fn source_switches(transport: Transport) {
    let rig = rig(transport);
    let out = rig
        .call(
            "emit",
            json!({"event": "bridge-test.live_ping", "data": {}}),
        )
        .await;
    assert_eq!(out["sent"], 1, "{out}");
    rig.services.sources_off.lock().unwrap().push("live".into());
    let out = rig
        .call(
            "emit",
            json!({"event": "bridge-test.live_ping", "data": {}}),
        )
        .await;
    assert_eq!(out["errors"][0]["error"], "source_off", "{out}");
    rig.close().await;
}
both!(source_switches);

/// 起不来（命令不对、握手超时）算崩，按退避重试，累计到“出错”；工具立刻返回“插件没在运行”。
async fn startup_failures(launch: Launch) -> Rig {
    let home = tempfile::tempdir().unwrap();
    let bus = Arc::new(Bus::default());
    let services = Arc::new(TestServices::default());
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits = limits();
    config.limits.startup = Duration::from_millis(500);
    let host = PluginHost::new(config, services.clone(), bus.clone());
    let manifest = Manifest::from_toml(&test_plugin::manifest_text(
        test_plugin::ID,
        r#""on_demand""#,
    ))
    .unwrap();
    host.add(manifest, launch).unwrap();
    let rig = Rig {
        host,
        bus,
        services,
        home,
    };
    // 按需启动：第一次调工具时起，起不来
    let error = rig
        .host
        .call_tool("bridge-test.whoami", json!({}))
        .await
        .unwrap_err();
    assert!(matches!(error, CallError::NotRunning { .. }), "{error:?}");
    rig.wait_for(Status::Error).await;
    let status = rig.host.status(test_plugin::ID).unwrap();
    assert_eq!(status.crashes, 3, "{status:?}");
    assert!(
        status
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("崩了 3 次"),
        "{status:?}"
    );
    rig
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_program_counts_as_a_crash() {
    let rig = startup_failures(Launch::stdio("no-such-plugin-program-kotone", Vec::new())).await;
    let reason = rig.host.status(test_plugin::ID).unwrap().reason.unwrap();
    assert!(reason.contains("找不到程序"), "{reason}");
    rig.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handshake_timeout_counts_as_a_crash() {
    let mut env = std::collections::BTreeMap::new();
    env.insert("BRIDGE_TEST_HANG".to_string(), "1".to_string());
    let rig = startup_failures(Launch::Stdio {
        command: plugin_exe().to_string_lossy().into_owned(),
        args: Vec::new(),
        env,
        cwd: None,
    })
    .await;
    let reason = rig.host.status(test_plugin::ID).unwrap().reason.unwrap();
    assert!(reason.contains("没起来"), "{reason}");
    rig.close().await;
}

/// 关闭：先关输入，插件不理（标准输入关了也不退出）就等 3 秒（默认值）再强杀。
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plugin_that_ignores_stdin_is_killed_after_three_seconds() {
    let home = tempfile::tempdir().unwrap();
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits.startup = Duration::from_secs(30);
    assert_eq!(config.limits.shutdown_grace, Duration::from_secs(3));
    let host = PluginHost::new(
        config,
        Arc::new(TestServices::default()),
        Arc::new(Bus::default()),
    );
    let mut env = std::collections::BTreeMap::new();
    env.insert("BRIDGE_TEST_IGNORE_STDIN".to_string(), "1".to_string());
    host.add(
        Manifest::from_toml(test_plugin::MANIFEST).unwrap(),
        Launch::Stdio {
            command: plugin_exe().to_string_lossy().into_owned(),
            args: Vec::new(),
            env,
            cwd: None,
        },
    )
    .unwrap();
    let pid = host
        .call_tool("bridge-test.whoami", json!({}))
        .await
        .unwrap()
        .structured
        .unwrap()["pid"]
        .as_u64()
        .unwrap() as u32;
    let start = Instant::now();
    host.stop(test_plugin::ID).await;
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(2900),
        "等够 3 秒才强杀：{took:?}"
    );
    assert!(took < Duration::from_secs(6), "{took:?}");
    let gone = Instant::now();
    while win::alive(pid) && gone.elapsed() < Duration::from_secs(3) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let alive = win::alive(pid);
    if alive {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .output();
    }
    assert!(!alive, "3 秒后强杀了");
    let log = std::fs::read_to_string(
        home.path()
            .join("plugins")
            .join(test_plugin::ID)
            .join("logs")
            .join("plugin.log"),
    )
    .unwrap_or_default();
    assert!(log.contains("标准输入关了，我偏不走"), "{log}");
}

/// 问玩家（内置插件）：同一时间只能有一个；插件停了、玩家按“停下”时卡片收掉。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn questions_are_one_at_a_time_and_go_away_on_stop() {
    let rig = rig(Transport::InProcess);
    *rig.services.hold_ask.lock().unwrap() = true;
    rig.call("whoami", json!({})).await;
    let host = rig.host.clone();
    let first = tokio::spawn(async move {
        host.call_tool("bridge-test.ask", json!({"message": "第一个问题"}))
            .await
    });
    let start = Instant::now();
    while rig.services.asks.lock().unwrap().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // 第二个问题：拒绝
    let out = rig.call("ask", json!({"message": "第二个问题"})).await;
    assert_eq!(error_of(&out), Some("denied"), "{out}");
    // 玩家按“停下”：第一个问题的卡片收掉，插件拿到“没回答”
    rig.host.stop_methods("停下");
    let first = first.await.unwrap().unwrap();
    assert_eq!(first.structured.unwrap(), json!({"choice": null}));
    assert_eq!(
        rig.services
            .cancelled_asks
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    // 停了以后又能问；插件被停下时，正在问的也收掉
    let host = rig.host.clone();
    let second = tokio::spawn(async move {
        host.call_tool("bridge-test.ask", json!({"message": "又一个问题"}))
            .await
    });
    while rig.services.asks.lock().unwrap().len() < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.host.stop(test_plugin::ID).await;
    let _ = second.await.unwrap();
    let start = Instant::now();
    while rig
        .services
        .cancelled_asks
        .load(std::sync::atomic::Ordering::SeqCst)
        < 2
    {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "停了以后卡片要收掉"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.close().await;
}

/// 模型的类别是保留名：没有插件能叫 tts（就算叫了，凭据也在 `plugin:tts:` 下面，见 host 的单元测试）。
#[tokio::test]
async fn a_plugin_cannot_take_a_model_category_as_its_id() {
    let rig = rig(Transport::InProcess);
    let manifest =
        Manifest::from_toml(&test_plugin::manifest_text("tts", r#""on_demand""#)).unwrap();
    let error = rig
        .host
        .add(
            manifest,
            launch(Transport::InProcess, "tts", r#""on_demand""#),
        )
        .unwrap_err();
    assert!(error.contains("tts"), "{error}");
}
