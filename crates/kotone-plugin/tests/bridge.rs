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
use kotone_core::catalog::state as now;
use kotone_core::catalog::{Caller, EventCatalog};
use kotone_core::output::args::AskPlayer;
use kotone_core::state::{Change, ChangeKind, StateSubscription};
use kotone_plugin::bridge::{LocalOcr, ScreenText};
use kotone_plugin::host::settings::StoredSettings;
use kotone_plugin::host::{
    CallError, HeardSink, Hearing, HostConfig, Launch, Limits, ListenInfo, ListenRequest,
    PluginHost, Services, Status, WatchState, NOT_RUNNING,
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
    /// 第三方插件的“问玩家”（第一档）放没放开（ADR 067：玩家在弹窗里点过“好”）。
    first_tier: Mutex<bool>,
    cancelled_asks: Arc<std::sync::atomic::AtomicUsize>,
    audible: Mutex<bool>,
    sources_off: Mutex<Vec<String>>,
    plugin_off: Mutex<bool>,
    deny_reads: Mutex<bool>,
    player_started: Mutex<bool>,
    /// 权限表不让入口回调按键。
    deny_input: Mutex<bool>,
    mic_in_use: Mutex<bool>,
    /// 副作用标了 `input` 的工具（全名）：插件只在调它们的时候能发到游戏聊天。
    input_tools: Mutex<Vec<String>>,
    /// 权限表里设成“不允许自动化输入”的游戏（id，名字，进程名）；问过的进程名记下来。
    input_blocked: Mutex<Option<(String, String, String)>>,
    input_asked: Mutex<Vec<(String, Vec<String>)>>,
    /// 存着的设置（`plugins.<id>.settings` + `settingsVersion`；没存过是默认的：版本 0）。
    stored_settings: Mutex<StoredSettings>,
    /// 设置表单要重新读了几次。
    settings_changed: std::sync::atomic::AtomicUsize,
    /// 宿主去掉的“玩家开的”：（插件，名字；None = 这个插件的全部）。
    started_cleared: Mutex<Vec<(String, Option<String>)>>,
    /// 开着的“听”（id → 插件、请求、交句子的口子）：测试拿口子替声音说一句。
    listens: Mutex<HashMap<String, (String, ListenRequest, HeardSink)>>,
    /// 宿主叫停的“听”（插件，id）。
    listen_stops: Mutex<Vec<(String, String)>>,
    /// 副作用标了开某一路要的标记的工具（全名，哪一路）：插件只在调它们的时候能开始听那一路。
    listen_tools: Mutex<Vec<(String, kotone_plugin::bridge::ListenSource)>>,
}

impl TestServices {
    /// 开着的那一路交句子的口子。
    fn sink(&self, session: &str) -> HeardSink {
        self.listens.lock().unwrap()[session].2.clone()
    }
}

impl Services for TestServices {
    fn plugin_settings(&self, _plugin: &str) -> StoredSettings {
        self.stored_settings.lock().unwrap().clone()
    }
    fn save_plugin_settings(&self, _plugin: &str, stored: &StoredSettings) -> Result<(), String> {
        *self.stored_settings.lock().unwrap() = stored.clone();
        Ok(())
    }
    fn settings_changed(&self, _plugin: &str) {
        self.settings_changed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    fn player_started_clear(&self, plugin: &str, key: Option<&str>) {
        self.started_cleared
            .lock()
            .unwrap()
            .push((plugin.to_string(), key.map(str::to_string)));
    }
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
    fn tool_types_into_games(&self, tool: &str) -> bool {
        self.input_tools.lock().unwrap().iter().any(|t| t == tool)
    }
    fn tool_listens(&self, tool: &str, source: kotone_plugin::bridge::ListenSource) -> bool {
        self.listen_tools
            .lock()
            .unwrap()
            .iter()
            .any(|(t, s)| t == tool && *s == source)
    }
    fn game_input_blocked(
        &self,
        plugin: &str,
        processes: &[String],
    ) -> Result<Option<(String, String)>, String> {
        self.input_asked
            .lock()
            .unwrap()
            .push((plugin.to_string(), processes.to_vec()));
        Ok(self
            .input_blocked
            .lock()
            .unwrap()
            .clone()
            .filter(|(_, _, exe)| processes.iter().any(|p| p.eq_ignore_ascii_case(exe)))
            .map(|(id, name, _)| (id, name)))
    }
    fn microphone_in_use(&self) -> bool {
        *self.mic_in_use.lock().unwrap()
    }
    fn listen_start(
        &self,
        plugin: &str,
        request: ListenRequest,
        sink: HeardSink,
    ) -> Result<ListenInfo, String> {
        // 测试里 Mumble 没在运行（外壳照实回）
        let not_running: Vec<String> = request
            .apps
            .iter()
            .filter(|a| a.as_str() == "Mumble.exe")
            .cloned()
            .collect();
        self.listens
            .lock()
            .unwrap()
            .insert(request.session.clone(), (plugin.to_string(), request, sink));
        Ok(ListenInfo {
            recognizer: "sensevoice".into(),
            online: false,
            not_running,
        })
    }
    fn listen_status(&self, _plugin: &str) -> Result<(String, bool), String> {
        Ok(("sensevoice".into(), false))
    }
    fn listen_stop(&self, plugin: &str, session: &str) {
        self.listens.lock().unwrap().remove(session);
        self.listen_stops
            .lock()
            .unwrap()
            .push((plugin.to_string(), session.to_string()));
    }
    fn permit_input(
        &self,
        _plugin: &str,
        capability: &str,
        game: Option<&str>,
    ) -> Result<(), String> {
        if *self.deny_input.lock().unwrap() {
            Err(format!("权限表不让在 {game:?} 里 {capability}"))
        } else {
            Ok(())
        }
    }
    fn synthesize(&self, _plugin: &str, text: &str) -> BoxFuture<Result<(Vec<f32>, u32), String>> {
        let samples = vec![0.25; text.chars().count() * 10];
        Box::pin(async move { Ok((samples, 24_000)) })
    }
    fn third_party_may_ask_player(&self, _plugin: &str) -> bool {
        *self.first_tier.lock().unwrap()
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
        // 入口回调的硬上限照 ADR：3 秒（“一个方法故意卡 5 秒，3 秒时锁被收回”）
        method_hold: Duration::from_secs(3),
        ..Limits::default()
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
    rig_extra(transport, ids, activation, "", limits())
}

/// 同 [`rig_with`]，宿主那边的清单末尾再接上 `extra`（例如观察项），用 `limits`。
fn rig_extra(
    transport: Transport,
    ids: &[&str],
    activation: &str,
    extra: &str,
    limits: Limits,
) -> Rig {
    let home = tempfile::tempdir().unwrap();
    let bus = Arc::new(Bus::default().checking_schema(true));
    let services = Arc::new(TestServices::default());
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits = limits;
    let host = PluginHost::new(config, services.clone(), bus.clone());
    for id in ids {
        let text = format!("{}{extra}", test_plugin::manifest_text(id, activation));
        let manifest = Manifest::from_toml(&text).unwrap();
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
    // 第三方插件（独立进程的这一种）报的原因是它写的字：不进可信的 kotone 命名空间（ADR 075 第 3 期审查），只留有没有
    let expected = match transport {
        Transport::InProcess => {
            json!([{"source": "live", "available": false, "reason": "客户端没开"}])
        }
        Transport::Stdio => json!([{"source": "live", "available": false}]),
    };
    assert_eq!(plugins[0]["sources"], expected);
    match transport {
        Transport::InProcess => assert!(plugins[0].get("thirdParty").is_none()),
        Transport::Stdio => {
            assert_eq!(plugins[0]["thirdParty"], true);
            assert_eq!(plugins[0]["name"], id, "名字是它写的：换成 id");
        }
    }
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
    // 第三方插件崩了的原因（可能带它自己输出的字）：kotone 命名空间里只有固定的话
    if let Transport::Stdio = transport {
        let reason = rig.host.kotone_state()[0]["reason"].clone();
        assert!(
            reason.is_null() || reason == kotone_plugin::host::fixed_reason(Status::Retrying),
            "{reason}"
        );
    }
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

// ---------------------------------------------------------------- 状态进地基共享状态表（ADR 075 第 2 期）

/// 读地基共享状态表（`state.get` 的那个函数）。
fn read_state(rig: &Rig, namespace: &str, path: Option<&str>) -> Value {
    now::get(
        rig.host.state_store(),
        &now::GetArgs {
            namespace: namespace.into(),
            path: path.map(str::to_string),
        },
    )
    .unwrap()
}

/// 等到订阅方收到某一种帧（中间别的帧跳过）。
async fn wait_frame(sub: &StateSubscription, kind: ChangeKind) -> Change {
    let start = Instant::now();
    loop {
        if let Some(change) = sub.try_recv() {
            if change.kind == kind {
                return change;
            }
            continue;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等 {kind:?} 帧没等到"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// `state.put` / `state.patch` 写进地基那张表：`state.get("<id>")` 读得到、订阅方收到帧、不产生任何总线事件；清单 `[state]`
/// 装上就能在 `state.schema` 查到（含义、单位），卸载后查不到、命名空间清空；同一个 id 换一份清单（升级）又登记上新的。
async fn state_goes_into_the_shared_table(transport: Transport) {
    let rig = rig(transport);
    let id = test_plugin::ID;
    let store = rig.host.state_store().clone();
    // 装上（还没起）就登记了说明
    let schema = now::schema(
        &store,
        &now::SchemaArgs {
            namespace: Some(id.into()),
        },
    )
    .unwrap();
    assert_eq!(schema["owner"], format!("plugin:{id}"));
    assert_eq!(schema["label"], "桥测试");
    assert!(
        schema["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "hp" && f["description"] == "血量（点）"),
        "{schema}"
    );
    let everything = rig.bus.subscribe("everything", Filter::all(), 64);
    let frames = store.subscribe("test", &[id], 64);
    let ok = |v: &Value| v["ok"] == true;
    assert!(ok(&rig
        .call("state", json!({"op": "put", "value": {"hp": 10}}))
        .await));
    assert_eq!(read_state(&rig, id, Some("hp"))["value"], 10);
    let frame = wait_frame(&frames, ChangeKind::Updated).await;
    assert_eq!(frame.value.unwrap()["hp"], 10);
    assert!(ok(&rig
        .call("state", json!({"op": "patch", "value": {"name": "甲"}}))
        .await));
    assert_eq!(
        read_state(&rig, id, None)["value"],
        json!({"hp": 10, "name": "甲"})
    );
    assert!(read_state(&rig, id, None)["updatedAtMs"].as_u64().unwrap() > 0);
    // 不合 Schema 的被拒，表里不变
    let out = rig
        .call("state", json!({"op": "patch", "value": {"hp": "满"}}))
        .await;
    assert_eq!(error_of(&out), Some("schema"), "{out}");
    assert_eq!(read_state(&rig, id, Some("hp"))["value"], 10);
    // 写状态不上总线
    assert!(everything.try_recv().is_none(), "写状态不产生总线事件");
    // 这一次读到的是谁写的：进程内的是 Kotone 自己带的，独立进程的按第三方（结果标不可信）
    let marked = now::get_with(
        &store,
        &now::GetArgs {
            namespace: id.into(),
            path: None,
        },
        |p| rig.host.builtin(p).unwrap_or(false),
    )
    .unwrap();
    assert_eq!(
        marked["untrusted"],
        transport == Transport::Stdio,
        "{marked}"
    );
    // 卸载：说明注销、命名空间清空（订阅方马上收到“已清空”）
    rig.host.remove(id).await;
    assert!(store.schema(id).is_none());
    assert!(now::schema(
        &store,
        &now::SchemaArgs {
            namespace: Some(id.into())
        }
    )
    .is_err());
    assert_eq!(read_state(&rig, id, None)["value"], Value::Null);
    wait_frame(&frames, ChangeKind::Cleared).await;
    // 升级：同一个 id 换一份清单再装上，登记的是新的说明
    let upgraded =
        test_plugin::manifest_text(id, r#""on_demand""#).replace("血量（点）", "血量（点，新版）");
    rig.host
        .add(
            Manifest::from_toml(&upgraded).unwrap(),
            launch(transport, id, r#""on_demand""#),
        )
        .unwrap();
    let fields = store.schema(id).expect("升级后又登记上").fields();
    assert_eq!(
        fields
            .iter()
            .find(|f| f.path == "hp")
            .unwrap()
            .description
            .as_deref(),
        Some("血量（点，新版）")
    );
    assert!(everything.try_recv().is_none());
    rig.close().await;
}
both!(state_goes_into_the_shared_table);

/// 插件停了、崩了、出错了、报数据源不可用：宿主立刻清空它的命名空间（`state.get` 读到空），订阅方收到“已清空”帧。
async fn state_clears_reach_subscribers(transport: Transport) {
    let rig = rig(transport);
    let id = test_plugin::ID;
    let frames = rig.host.state_store().subscribe("test", &[id], 64);
    let ok = |v: &Value| v["ok"] == true;
    let put = |hp: i64| {
        let rig = &rig;
        async move {
            let out = rig
                .call("state", json!({"op": "put", "value": {"hp": hp}}))
                .await;
            assert!(ok(&out), "{out}");
            assert_eq!(read_state(rig, id, Some("hp"))["value"], hp);
        }
    };
    let cleared = |why: &'static str| {
        let (rig, frames) = (&rig, &frames);
        async move {
            assert_eq!(read_state(rig, id, None)["value"], Value::Null, "{why}");
            wait_frame(frames, ChangeKind::Cleared).await;
        }
    };

    // 数据源不可用
    put(1).await;
    let out = rig
        .call("source", json!({"source": "live", "available": false}))
        .await;
    assert!(ok(&out), "{out}");
    cleared("数据源不可用").await;

    // 崩了
    put(2).await;
    rig.call("crash", json!({})).await;
    rig.wait_for(Status::Retrying).await;
    cleared("崩了").await;
    rig.wait_for(Status::Running).await;

    // 停了
    put(3).await;
    rig.host.stop(id).await;
    assert_eq!(rig.status(), Status::Stopped);
    cleared("停了").await;

    // 出错：重启以后再崩够 3 次
    rig.host.restart(id).await.unwrap();
    for n in 0..3 {
        put(10 + n).await;
        rig.call("crash", json!({})).await;
        if n < 2 {
            rig.wait_for(Status::Retrying).await;
            cleared("崩了").await;
            rig.wait_for(Status::Running).await;
        }
    }
    rig.wait_for(Status::Error).await;
    cleared("出错").await;
    rig.close().await;
}
both!(state_clears_reach_subscribers);

/// 写的身份只从连接拿：参数里写别人的命名空间、`kotone`，或者多带“我是谁”的字段，都改不了拥有者；别人的、Kotone 的命名空间
/// 一点没变。
async fn state_owner_comes_from_the_connection(transport: Transport) {
    let rig = rig_with(
        transport,
        &[test_plugin::ID, "bridge-two"],
        r#""on_demand""#,
    );
    let id = test_plugin::ID;
    let store = rig.host.state_store().clone();
    let out = rig
        .call_in(
            "bridge-two",
            "state",
            json!({"op": "put", "value": {"hp": 2}}),
        )
        .await;
    assert_eq!(out["ok"], true, "{out}");
    for ns in ["bridge-two", "kotone"] {
        for op in ["put", "patch"] {
            let out = rig
                .call(
                    "state",
                    json!({"op": op, "namespace": ns, "value": {"hp": 9}}),
                )
                .await;
            assert_eq!(error_of(&out), Some("not_yours"), "{op} {ns}: {out}");
        }
    }
    // 参数里自己报身份：桥不认这些字段（invalid_params），命名空间写别人的照样 not_yours
    for (op, raw, kind) in [
        (
            "put",
            json!({"owner": "bridge-two", "value": {"hp": 9}}),
            "invalid_params",
        ),
        (
            "put",
            json!({"namespace": id, "plugin": "kotone", "value": {"hp": 9}}),
            "invalid_params",
        ),
        (
            "patch",
            json!({"caller": "kotone", "patch": {"hp": 9}}),
            "invalid_params",
        ),
        (
            "put",
            json!({"namespace": "bridge-two", "value": {"hp": 9}}),
            "not_yours",
        ),
        (
            "patch",
            json!({"namespace": "kotone", "patch": {"hp": 9}}),
            "not_yours",
        ),
    ] {
        let out = rig
            .call("state", json!({"op": op, "value": {}, "raw": raw}))
            .await;
        assert_eq!(error_of(&out), Some(kind), "{raw}: {out}");
    }
    assert_eq!(
        store.get("bridge-two", None).unwrap(),
        Some(json!({"hp": 2}))
    );
    assert_eq!(store.get(id, None).unwrap(), None);
    assert_eq!(store.get("kotone", None).unwrap(), None);
    // 自己的照常写（写明了自己的命名空间也行）
    let out = rig
        .call(
            "state",
            json!({"op": "put", "value": {}, "raw": {"namespace": id, "value": {"hp": 1}}}),
        )
        .await;
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(store.get(id, None).unwrap(), Some(json!({"hp": 1})));
    assert_eq!(
        store.get("bridge-two", None).unwrap(),
        Some(json!({"hp": 2}))
    );
    rig.close().await;
}
both!(state_owner_comes_from_the_connection);

/// 写入频率保护：每个插件每秒最多直接写 10 次状态（put、patch 一起算），超了照样回 ok、只留最新一帧（put 替换、patch 合并进
/// 待写的那份），窗口到点写进去——不丢最新态（ADR 075；第 2 期审查：原来超了的回 rate_limited、停在前 10 次写的值，改成断言
/// 最后是最后写的那一份）。订阅方的帧也不多于每秒 10 帧。
async fn state_writes_are_rate_limited(transport: Transport) {
    let rig = rig(transport);
    let id = test_plugin::ID;
    // 先起来（不写状态），再等一个新的一秒
    let out = rig
        .call("source", json!({"source": "live", "available": true}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let burst = rig
        .call(
            "state",
            json!({"op": "put", "value": {"hp": 0}, "count": 30, "vary": true}),
        )
        .await;
    assert_eq!(burst["written"], 30, "{burst}");
    assert_eq!(burst["errors"], json!([]), "{burst}");
    settle(&rig, id, json!({"hp": 29})).await;
    // patch 合并进待写的那份：超了的 hp 和后来的 name 一起写进去
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let burst = rig
        .call(
            "state",
            json!({"op": "patch", "value": {"hp": 0}, "count": 20, "vary": true}),
        )
        .await;
    assert_eq!(burst["written"], 20, "{burst}");
    let out = rig
        .call("state", json!({"op": "patch", "value": {"name": "乙"}}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    settle(&rig, id, json!({"hp": 19, "name": "乙"})).await;
    rig.close().await;
}
both!(state_writes_are_rate_limited);

/// 等到这个插件的状态变成 `want`（尾沿合并的那一份到点写进去）。
async fn settle(rig: &Rig, id: &str, want: Value) {
    let start = Instant::now();
    while rig.host.state_of(id) != Some(want.clone()) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "等 {want} 没等到：{:?}",
            rig.host.state_of(id)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 待写的那份在停了、崩了、报数据源不可用时丢掉：清空以后不会被它写回来（等过了到点的时刻，命名空间还是空的，订阅方在
/// “已清空”之后没再收到帧）。
async fn pending_state_writes_are_dropped_when_cleared(transport: Transport) {
    let rig = rig(transport);
    let id = test_plugin::ID;
    let frames = rig.host.state_store().subscribe("test", &[id], 256);
    let burst = || {
        let rig = &rig;
        async move {
            tokio::time::sleep(Duration::from_millis(1100)).await;
            let out = rig
                .call(
                    "state",
                    json!({"op": "put", "value": {"hp": 0}, "count": 30, "vary": true}),
                )
                .await;
            assert_eq!(out["written"], 30, "{out}");
        }
    };
    let stays_empty = |why: &'static str| {
        let (rig, frames) = (&rig, &frames);
        async move {
            wait_frame(frames, ChangeKind::Cleared).await;
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert_eq!(rig.host.state_of(id), None, "{why}");
            while let Some(change) = frames.try_recv() {
                assert_ne!(
                    change.kind,
                    ChangeKind::Updated,
                    "{why}：清空以后又写回来了"
                );
            }
        }
    };

    // 报数据源不可用
    burst().await;
    let out = rig
        .call("source", json!({"source": "live", "available": false}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    stays_empty("数据源不可用").await;
    let out = rig
        .call("source", json!({"source": "live", "available": true}))
        .await;
    assert_eq!(out["ok"], true, "{out}");

    // 崩了（宿主过一会儿自己重启，新的一次启动不写）
    burst().await;
    rig.call("crash", json!({})).await;
    rig.wait_for(Status::Retrying).await;
    stays_empty("崩了").await;
    rig.wait_for(Status::Running).await;

    // 停了
    burst().await;
    rig.host.stop(id).await;
    stays_empty("停了").await;
    rig.close().await;
}
both!(pending_state_writes_are_dropped_when_cleared);

/// `watches` 是宿主写观察项结果的地方：插件 put / patch 带这个键被拒（not_yours），表里不变。
async fn plugins_cannot_write_watches(transport: Transport) {
    let rig = rig(transport);
    let id = test_plugin::ID;
    let out = rig
        .call("state", json!({"op": "put", "value": {"hp": 1}}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    for op in ["put", "patch"] {
        for value in [
            json!({"watches": {"x.y": 1}}),
            json!({"hp": 2, "watches": null}),
        ] {
            let out = rig.call("state", json!({"op": op, "value": value})).await;
            assert_eq!(error_of(&out), Some("not_yours"), "{op} {value}: {out}");
        }
    }
    assert_eq!(rig.host.state_of(id), Some(json!({"hp": 1})));
    rig.close().await;
}
both!(plugins_cannot_write_watches);

/// 观察项的结果在 `watches.<事件全名>` 下（ADR 075 第 2 期审查）：带点的键用方括号路径读得到，`state.schema` 里有宿主生成的
/// `watches` 子树；插件 put 整份换掉时 `watches` 留着。插件报了有数据源不可用时观察项不写（清空以后不会被它写回来），报回
/// 可用以后照常写。
async fn watches_write_state_only_while_sources_are_up(transport: Transport) {
    const EVENT: &str = "bridge-test.live_ping";
    let watch = format!(
        "
[[watches]]
event = \"{EVENT}\"
tool = \"bridge-test.whoami\"
every_seconds = 1
compare = \"changed\"
field = \"pid\"
"
    );
    let rig = rig_extra(
        transport,
        &[test_plugin::ID],
        r#""on_demand""#,
        &watch,
        Limits {
            watch_second: Duration::from_millis(50),
            watch_floor: Duration::from_millis(20),
            watch_idle: Duration::from_millis(20),
            ..limits()
        },
    );
    let id = test_plugin::ID;
    let pid_path = format!(r#"watches["{EVENT}"].pid"#);
    let pid = |rig: &Rig| read_state(rig, id, Some(&pid_path))["value"].clone();
    let until_pid = |why: &'static str| {
        let rig = &rig;
        let pid = &pid;
        async move {
            let start = Instant::now();
            while !pid(rig).is_number() {
                assert!(start.elapsed() < Duration::from_secs(10), "{why}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    // 宿主按观察项生成的 watches 子树（这个插件有 [state]，合在一起登记）
    let schema = now::schema(
        rig.host.state_store(),
        &now::SchemaArgs {
            namespace: Some(id.into()),
        },
    )
    .unwrap();
    let paths: Vec<&str> = schema["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str())
        .collect();
    assert!(paths.contains(&"hp"), "{paths:?}");
    assert!(
        paths.contains(&format!(r#"watches["{EVENT}"]"#).as_str()),
        "{paths:?}"
    );

    let out = rig
        .call("source", json!({"source": "live", "available": true}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    until_pid("观察项写进来").await;
    // put 整份换掉：watches 留着
    let out = rig
        .call("state", json!({"op": "put", "value": {"hp": 1}}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    let now_state = rig.host.state_of(id).unwrap();
    assert_eq!(now_state["hp"], 1);
    assert!(
        now_state["watches"][EVENT]["pid"].is_number(),
        "{now_state}"
    );

    // 数据源不可用：清空，观察项照样在查，但不写回来
    let out = rig
        .call("source", json!({"source": "live", "available": false}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    tokio::time::sleep(Duration::from_millis(600)).await;
    let runs = rig.host.watch_runs(id);
    assert_eq!(
        runs[0].1.state,
        WatchState::Polling,
        "观察项还在查：{runs:?}"
    );
    assert_eq!(runs[0].1.failures, 0, "{runs:?}");
    assert_eq!(rig.host.state_of(id), None, "数据源不可用时观察项不写");

    // 报回可用：照常写
    let out = rig
        .call("source", json!({"source": "live", "available": true}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    until_pid("报回可用以后照常写").await;
    rig.close().await;
}
both!(watches_write_state_only_while_sources_are_up);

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

/// 审查（第 4 步 6b）：调用方不等了（她这一轮被停下，调用的 future 被丢掉）——宿主给插件发 `notifications/cancelled`，插件里那一次
/// 马上收掉（不会像同传的 read 那样还在等、把后面的句子拿走）。
async fn a_dropped_call_is_cancelled_in_the_plugin(transport: Transport) {
    let rig = rig(transport);
    rig.call("whoami", json!({})).await;
    let count = || async {
        let n = rig
            .call("sleep", json!({"count": true, "tag": "dropped-call"}))
            .await;
        n.as_str().unwrap_or("").to_string()
    };
    assert_eq!(count().await, "0");
    let dropped = tokio::time::timeout(
        Duration::from_millis(200),
        rig.host.call_tool(
            "bridge-test.sleep",
            json!({"ms": 5000, "progress_ms": 100, "tag": "dropped-call"}),
        ),
    )
    .await;
    assert!(dropped.is_err(), "调用方不等了");
    let start = Instant::now();
    loop {
        if count().await == "0" {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "插件里那一次还在睡：宿主没告诉它"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    rig.close().await;
}
both!(a_dropped_call_is_cancelled_in_the_plugin);

// ---------------------------------------------------------------- 改自己的设置、“玩家开的”（第 4 步 4a）

/// 宿主那边的清单接上的设置：第 2 版，一个数、一个 secret。
const SETTINGS_V2: &str = r#"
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
"#;

fn settings_update(values: Value) -> Value {
    json!({"method": "kotone/settings.update", "params": {"values": values}})
}

fn started_clear(key: &str) -> Value {
    json!({"method": "kotone/player_started.clear", "params": {"key": key}})
}

/// `kotone/settings.update`、`kotone/player_started.clear` 和工具结果里声明的“玩家开的”（ADR 065 宿主服务表，第 4 步 4a
/// 审查后）：只给 Kotone 自己带的插件（第三方回 `denied`、声明的不理）；改设置只在工具调用里，照清单校验（secret、没有的字段、
/// Kotone 自己记的 `trusted` 都是 `invalid_params`），存着的格式还没迁成时照旧的版本号存；声明的只认成功的调用；插件停了它的
/// 标记都去掉。
async fn settings_update_and_player_started(transport: Transport) {
    let rig = rig_extra(
        transport,
        &[test_plugin::ID],
        r#""on_demand""#,
        SETTINGS_V2,
        limits(),
    );
    // 存着第 1 版的（清单是第 2 版）：启动时宿主要迁，小插件没注册 on_migrate，迁不成，照旧留着第 1 版
    *rig.services.stored_settings.lock().unwrap() = StoredSettings {
        version: 1,
        values: json!({"volume": 10}).as_object().unwrap().clone(),
    };
    let tool = format!("{}.raw", test_plugin::ID);
    if transport == Transport::Stdio {
        let out = rig
            .call("raw", settings_update(json!({"volume": 30})))
            .await;
        assert_eq!(error_of(&out), Some("denied"), "{out}");
        let out = rig.call("raw", started_clear("playing")).await;
        assert_eq!(error_of(&out), Some("denied"), "{out}");
        let outcome = rig
            .host
            .call_tool(&tool, json!({"started": ["playing"]}))
            .await
            .unwrap();
        assert!(!outcome.is_error, "{}", outcome.text);
        assert!(outcome.player_started.is_empty(), "第三方声明的不理");
        rig.wait_log("只认 Kotone 自己带的插件").await;
        assert_eq!(
            rig.services.stored_settings.lock().unwrap().values["volume"],
            10,
            "没改"
        );
        assert!(rig.services.started_cleared.lock().unwrap().is_empty());
        rig.close().await;
        return;
    }

    // 工具调用之外（插件自己的后台）：改设置不行，去掉标记随时都行
    rig.call(
        "raw",
        json!({"laterMs": 50, "method": "kotone/settings.update", "params": {"values": {"volume": 30}}}),
    )
    .await;
    rig.wait_log("raw later: kotone/settings.update denied")
        .await;
    rig.call(
        "raw",
        json!({"laterMs": 50, "method": "kotone/player_started.clear", "params": {"key": "later"}}),
    )
    .await;
    rig.wait_log("raw later: kotone/player_started.clear ok")
        .await;

    // 照清单校验：secret、没有的字段、Kotone 自己记的 trusted、超出范围的
    for values in [
        json!({"token": "x"}),
        json!({"nope": 1}),
        json!({"trusted": true}),
        json!({"volume": 300}),
    ] {
        let out = rig.call("raw", settings_update(values.clone())).await;
        assert_eq!(error_of(&out), Some("invalid_params"), "{values}: {out}");
    }
    assert_eq!(
        *rig.services.stored_settings.lock().unwrap(),
        StoredSettings {
            version: 1,
            values: json!({"volume": 10}).as_object().unwrap().clone(),
        },
        "拒了的都没写"
    );
    let changed = rig
        .services
        .settings_changed
        .load(std::sync::atomic::Ordering::SeqCst);

    // 存着的格式还没迁成：照旧的版本号存（下次启动再迁）
    let out = rig
        .call("raw", settings_update(json!({"volume": 30})))
        .await;
    assert_eq!(out, json!({"result": {}}), "{out}");
    {
        let stored = rig.services.stored_settings.lock().unwrap();
        assert_eq!(stored.version, 1, "还没迁：留着旧版本号");
        assert_eq!(stored.values["volume"], 30);
    }
    assert_eq!(
        rig.services
            .settings_changed
            .load(std::sync::atomic::Ordering::SeqCst),
        changed + 1,
        "插件页的表单重新读"
    );
    // 没存过（0）：照清单的版本号；null = 恢复默认
    *rig.services.stored_settings.lock().unwrap() = StoredSettings::default();
    let out = rig
        .call("raw", settings_update(json!({"volume": 40})))
        .await;
    assert_eq!(out, json!({"result": {}}), "{out}");
    assert_eq!(rig.services.stored_settings.lock().unwrap().version, 2);
    rig.call("raw", settings_update(json!({"volume": null})))
        .await;
    assert!(rig
        .services
        .stored_settings
        .lock()
        .unwrap()
        .values
        .get("volume")
        .is_none());

    // 工具结果里声明的“玩家开的”：去掉空白、去重、空的不要；没做成的那一次不算
    let outcome = rig
        .host
        .call_tool(
            &tool,
            json!({"started": ["playing", " ", " playing ", "news"]}),
        )
        .await
        .unwrap();
    assert_eq!(outcome.player_started, vec!["playing", "news"]);
    let outcome = rig
        .host
        .call_tool(&tool, json!({"started": ["playing"], "fail": true}))
        .await
        .unwrap();
    assert!(outcome.is_error);
    assert!(outcome.player_started.is_empty(), "没做成的不算");
    let outcome = rig.host.call_tool(&tool, json!({})).await.unwrap();
    assert!(outcome.player_started.is_empty());

    // 去掉：名字要对
    let out = rig.call("raw", started_clear("playing")).await;
    assert_eq!(out, json!({"result": {}}), "{out}");
    let out = rig.call("raw", started_clear("  ")).await;
    assert_eq!(error_of(&out), Some("invalid_params"), "{out}");
    let out = rig.call("raw", started_clear(&"长".repeat(33))).await;
    assert_eq!(error_of(&out), Some("invalid_params"), "{out}");
    assert_eq!(
        *rig.services.started_cleared.lock().unwrap(),
        vec![
            (test_plugin::ID.to_string(), Some("later".to_string())),
            (test_plugin::ID.to_string(), Some("playing".to_string())),
        ]
    );

    // 插件停了：它的标记都去掉
    rig.host.stop(test_plugin::ID).await;
    assert_eq!(
        rig.services.started_cleared.lock().unwrap().last(),
        Some(&(test_plugin::ID.to_string(), None))
    );
    rig.close().await;
}
both!(settings_update_and_player_started);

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
    // 问玩家：第三方（独立进程）插件没在弹窗里点过“好”时拒绝；点过以后（ADR 067 第 3 期：问玩家是第一档）和内置的一样按选择题问
    if transport == Transport::Stdio {
        let out = rig.call("ask", json!({"message": "现在开始吗"})).await;
        assert_eq!(error_of(&out), Some("denied"), "{out}");
        assert!(rig.services.asks.lock().unwrap().is_empty(), "没问玩家");
        *rig.services.first_tier.lock().unwrap() = true;
        *rig.services.answer.lock().unwrap() = Some("下路".into());
        let out = rig
            .call(
                "ask",
                json!({"message": "去哪一路", "choices": ["上路", "下路"]}),
            )
            .await;
        assert_eq!(out, json!({"choice": "下路"}), "点过“好”以后走问玩家");
        let asks = rig.services.asks.lock().unwrap();
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].text, "去哪一路");
        assert_eq!(asks[0].choices, vec!["上路", "下路"]);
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
    // 打开程序、切前台（ADR 069 第 1 期）：这一版只给内置插件（进程内），而且只在工具调用里；内置的交给宿主服务（这里的服务
    // 做不了），第三方的不让；插件自己的后台任务里（工具调用结束以后）发的不让
    for (method, params) in [
        (
            "kotone/desktop.open",
            json!({"command": "steam://open/main"}),
        ),
        ("kotone/window.focus", json!({"window": 1})),
        // 伙伴的模型（ADR 070 第 1 期）：同样只给内置插件、只在工具调用里（这里的服务没有模型）
        (
            "kotone/model.chat",
            json!({"messages": [{"role": "user", "content": "你好"}]}),
        ),
        // 发到游戏聊天（ADR 070 第 2 期，重发）：同样只给内置插件、只在工具调用里，而且那个工具的副作用标了 `input`（这里的
        // 服务没有游戏聊天）
        ("kotone/game_chat.send", json!({"text": "gg"})),
    ] {
        let typing = method == "kotone/game_chat.send";
        if typing {
            // 正在调的工具没标 `input`：内置的也不让
            let out = rig
                .call("raw", json!({"method": method, "params": params}))
                .await;
            assert_eq!(error_of(&out), Some("denied"), "{method}: {out}");
            rig.services
                .input_tools
                .lock()
                .unwrap()
                .push(format!("{}.raw", test_plugin::ID));
        }
        let out = rig
            .call("raw", json!({"method": method, "params": params}))
            .await;
        let want = match transport {
            Transport::InProcess => "unavailable",
            Transport::Stdio => "denied",
        };
        assert_eq!(error_of(&out), Some(want), "{method}: {out}");
        rig.call(
            "raw",
            json!({"method": method, "params": params, "laterMs": 50}),
        )
        .await;
        rig.wait_log(&format!("raw later: {method} denied")).await;
        rig.services.input_tools.lock().unwrap().clear();
    }
    rig.close().await;
}
both!(services);

/// 允不允许自动化输入（`kotone/game_input.allowed`，第 4 步 5a 原神启动 BetterGI 之前查）：只给内置插件（进程内的）、只在工具调用里；
/// 内置的交给宿主服务照权限表判（这里的服务：一个游戏设成不允许），进程名去掉首尾空白再交；参数不对回 `invalid_params`；第三方
/// 回 `denied`、服务没被问到；插件自己的后台任务里（工具调用结束以后）回 `denied`。
async fn game_input(transport: Transport) {
    let rig = rig(transport);
    let ask = |processes: Value| json!({"method": "kotone/game_input.allowed", "params": {"processes": processes}});
    let builtin = matches!(transport, Transport::InProcess);
    let out = rig.call("raw", ask(json!(["YuanShen.exe"]))).await;
    if builtin {
        assert_eq!(out, json!({"result": {"allowed": true}}), "{out}");
        *rig.services.input_blocked.lock().unwrap() =
            Some(("genshin".into(), "原神".into(), "YuanShen.exe".into()));
        let out = rig
            .call("raw", ask(json!(["GenshinImpact.exe", " yuanshen.exe "])))
            .await;
        assert_eq!(
            out,
            json!({"result": {"allowed": false, "game": {"id": "genshin", "name": "原神"}}}),
            "{out}"
        );
        assert_eq!(
            rig.services.input_asked.lock().unwrap().last().unwrap().1,
            ["GenshinImpact.exe", "yuanshen.exe"]
        );
        for bad in [json!([]), json!(["C:\\Games\\YuanShen.exe"]), json!([" "])] {
            let out = rig.call("raw", ask(bad.clone())).await;
            assert_eq!(error_of(&out), Some("invalid_params"), "{bad}: {out}");
        }
    } else {
        assert_eq!(error_of(&out), Some("denied"), "{out}");
        assert!(rig.services.input_asked.lock().unwrap().is_empty());
    }
    let mut later = ask(json!(["YuanShen.exe"]));
    later["laterMs"] = json!(50);
    rig.call("raw", later).await;
    rig.wait_log("raw later: kotone/game_input.allowed denied")
        .await;
    rig.close().await;
}
both!(game_input);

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
    assert_eq!(rig.host.stop_methods("玩家开的不停").notified, 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!rig.log().contains("停下了：玩家开的不停"));
    *rig.services.player_started.lock().unwrap() = false;
    // 没标的收到通知
    assert_eq!(rig.host.stop_methods("测试按了停下").notified, 1);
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

/// 报“游戏开了 / 关了”的内置插件（第 4 步 ADR 069 第 1 期的游戏库那样，清单 `[[events]] signal`）：工具 `games.open` /
/// `games.close` 发信号。只在进程内跑（信号只认 Kotone 自己带的插件的）。
const GAMES: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "games"
name = "游戏"
version = "0.2.0"
activation = "always"

[[tools]]
name = "games.open"
description = "报游戏开了"
effect = "read"
visible_to = ["automation"]
input_schema = { type = "object", properties = { game = { type = "string" } }, required = ["game"] }

[[tools]]
name = "games.close"
description = "报游戏关了"
effect = "read"
visible_to = ["automation"]
input_schema = { type = "object", properties = { game = { type = "string" } }, required = ["game"] }

[[events]]
name = "games.started"
label = "游戏开了"
signal = "game_started"
schema = { type = "object", properties = { game = { type = "string", description = "哪个游戏" } }, required = ["game"] }

[[events]]
name = "games.stopped"
label = "游戏关了"
signal = "game_stopped"
schema = { type = "object", properties = { game = { type = "string", description = "哪个游戏" } }, required = ["game"] }
"#;

fn games_server() -> kotone_plugin::sdk::PluginServer {
    async fn report(
        ctx: kotone_plugin::sdk::Context,
        args: Value,
        event: &'static str,
    ) -> Result<kotone_plugin::sdk::ToolOutput, kotone_plugin::sdk::ToolError> {
        let game = args["game"].as_str().unwrap_or_default().to_string();
        ctx.bridge()
            .emit_with(kotone_plugin::bridge::EmitParams {
                event: event.into(),
                data: json!({ "game": game }),
                game: Some(game),
                match_id: None,
                game_time: None,
            })
            .await?;
        Ok(kotone_plugin::sdk::ToolOutput::text("好"))
    }
    kotone_plugin::sdk::PluginServer::from_toml(GAMES)
        .unwrap()
        .tool("games.open", |ctx, args| report(ctx, args, "games.started"))
        .tool("games.close", |ctx, args| {
            report(ctx, args, "games.stopped")
        })
}

/// 内置插件在清单里声明了游戏信号（ADR 069 第 1 期，游戏库那样）：等游戏的插件从此只认它报的“游戏开了 / 关了”，不再认
/// `game.started`；报信号的插件停了（玩家关了游戏库、它崩了），它报过开着的游戏当关了，等游戏的插件过一会儿停。
async fn on_game_follows_declared_signals(transport: Transport) {
    let home = tempfile::tempdir().unwrap();
    let bus = Arc::new(Bus::default().checking_schema(true));
    let services = Arc::new(TestServices::default());
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits = limits();
    let host = PluginHost::new(config, services.clone(), bus.clone());
    let activation = r#"{ on_game = ["farmsim"] }"#;
    host.add(
        Manifest::from_toml(&test_plugin::manifest_text(test_plugin::ID, activation)).unwrap(),
        launch(transport, test_plugin::ID, activation),
    )
    .unwrap();
    host.add(
        Manifest::from_toml(GAMES).unwrap(),
        Launch::in_process(games_server),
    )
    .unwrap();
    let mut catalog = EventCatalog::generic();
    for entry in host.catalog_entries() {
        catalog.add(entry).unwrap();
    }
    bus.set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
    let rig = Rig {
        host,
        bus,
        services,
        home,
    };
    let _watch = rig.host.start(Vec::new).await;
    assert_eq!(rig.host.status("games").unwrap().status, Status::Running);
    // 游戏中心的 game.started 不算数了
    rig.bus
        .publish(kotone_core::bus::Event::new("game.started", Caller::Kotone).in_game("farmsim"))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.status(), Status::NotStarted);
    // 报信号的插件说开了：起来
    rig.call_in("games", "open", json!({"game": "farmsim"}))
        .await;
    rig.wait_for(Status::Running).await;
    rig.call("whoami", json!({})).await;
    // 它说关了：过一会儿停
    rig.call_in("games", "close", json!({"game": "farmsim"}))
        .await;
    rig.wait_for(Status::NotStarted).await;
    // 又开了、然后报信号的插件被停下（玩家关了它）：它报过开着的当关了
    rig.call_in("games", "open", json!({"game": "farmsim"}))
        .await;
    rig.wait_for(Status::Running).await;
    rig.host.stop("games").await;
    rig.wait_for(Status::NotStarted).await;
    // 报信号的插件关着：game.started 照样不算数，等游戏的插件不起
    rig.bus
        .publish(kotone_core::bus::Event::new("game.started", Caller::Kotone).in_game("farmsim"))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.status(), Status::NotStarted);
    rig.close().await;
}
both!(on_game_follows_declared_signals);

/// 第三方插件声明了信号不算数：`game.started` 照旧管用。
async fn third_party_signals_do_not_count(transport: Transport) {
    let rig = rig_with(
        transport,
        &[test_plugin::ID],
        r#"{ on_game = ["farmsim"] }"#,
    );
    // 同一份清单当第三方装（独立进程那样登记，不起它）
    rig.host
        .add(
            Manifest::from_toml(&GAMES.replace("\"always\"", "\"on_demand\"")).unwrap(),
            Launch::stdio("games.exe", Vec::new()),
        )
        .unwrap();
    let _watch = rig.host.start(Vec::new).await;
    rig.bus
        .publish(kotone_core::bus::Event::new("game.started", Caller::Kotone).in_game("farmsim"))
        .unwrap();
    rig.wait_for(Status::Running).await;
    rig.close().await;
}
both!(third_party_signals_do_not_count);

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

// ---------------------------------------------------------------- 入口回调和共享资源（ADR 065 第 3 期）

use kotone_core::computer::input::{Inject, Input};
use kotone_core::inject::{ForegroundInfo, InjectError, TargetWindow};
use kotone_core::input_lock::{InputHolder, InputLock, InputUse};
use kotone_core::output::method::{
    Method, MethodCall, MethodFailure, Scene, Source, GAME_CHAT_SEND, GAME_VOICE_SAY,
};
use kotone_plugin::host::InputPorts;

/// 假的发键（不发真系统输入）：记下宿主经借出去的原语发了什么。`Nope` 这个键不认识。也记发送窗口（ADR 032）开了几次、
/// 关了几次。
#[derive(Default)]
struct FakeInject(
    Mutex<Vec<Input>>,
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<std::sync::atomic::AtomicUsize>,
);

/// 假的发送窗口：丢掉时记一次“关上”。
struct FakeWindow(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for FakeWindow {
    fn drop(&mut self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Inject for FakeInject {
    fn send(&self, input: &Input) -> Result<(), InjectError> {
        self.0.lock().unwrap().push(input.clone());
        Ok(())
    }
    fn key_known(&self, keys: &str) -> bool {
        keys != "Nope"
    }
}

impl FakeInject {
    fn sent(&self) -> Vec<Input> {
        self.0.lock().unwrap().clone()
    }

    /// 发送窗口（开了几次，关了几次）。
    fn windows(&self) -> (usize, usize) {
        use std::sync::atomic::Ordering::SeqCst;
        (self.1.load(SeqCst), self.2.load(SeqCst))
    }
}

fn key(kind: &str, keys: &str) -> Input {
    let keys = keys.to_string();
    match kind {
        "down" => Input::KeyDown { keys },
        "up" => Input::KeyUp { keys },
        _ => Input::KeyPress { keys },
    }
}

/// 给宿主接上假的电脑操作：一把真的输入锁、假的发键、前台是 farmsim.exe。
fn wire_input(rig: &Rig) -> (Arc<InputLock>, Arc<FakeInject>) {
    let lock = InputLock::new();
    let inject = Arc::new(FakeInject::default());
    let (opened, closed) = (inject.1.clone(), inject.2.clone());
    rig.host.set_input(InputPorts {
        lock: lock.clone(),
        inject: inject.clone(),
        send_window: Arc::new(move || {
            opened.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::new(FakeWindow(closed.clone()))
        }),
        foreground: Arc::new(|| {
            Some(ForegroundInfo {
                window: TargetWindow(1),
                process: Some("farmsim.exe".into()),
                own_process: false,
            })
        }),
    });
    (lock, inject)
}

fn method_named(rig: &Rig, id: &str) -> Method {
    rig.host
        .methods()
        .into_iter()
        .find(|m| m.id == id)
        .unwrap_or_else(|| panic!("没有方法 {id}：{:?}", rig.host.methods()))
}

fn entry_call(method: Method, steps: Value) -> MethodCall {
    MethodCall {
        method,
        caller: Caller::companion(),
        game: Some("farmsim".into()),
        args: json!({"steps": steps}),
        wait_until: Instant::now() + Duration::from_secs(5),
        cancel: kotone_core::inject::CancelToken::default(),
    }
}

/// 说到游戏语音里的那一次：入口给的话是 `text`。
fn voice_call(method: Method, text: &str, steps: Value) -> MethodCall {
    MethodCall {
        args: json!({"text": text, "steps": steps}),
        ..entry_call(method, Value::Null)
    }
}

/// 方法登记接上地基：清单 `[[methods]]` 变成地基的方法（入口 + 游戏 + 场景；按键数据 / 工具），插件停了、被关了就撤掉。
async fn methods_register_and_withdraw(transport: Transport) {
    let rig = rig(transport);
    let ids = |rig: &Rig| {
        let mut ids: Vec<String> = rig.host.methods().into_iter().map(|m| m.id).collect();
        ids.sort();
        ids
    };
    // 按需启动的插件还没起来：方法已经在（第一次被挑中时起）
    assert_eq!(
        ids(&rig),
        [
            "bridge-test/chat_keys",
            "bridge-test/chat_tool",
            "bridge-test/voice"
        ]
    );
    let tool = method_named(&rig, "bridge-test/chat_tool");
    assert_eq!(
        (tool.entry.as_str(), tool.tool.as_deref(), tool.plugin_id()),
        (
            GAME_CHAT_SEND,
            Some("bridge-test.method"),
            Some(test_plugin::ID)
        )
    );
    // 发聊天的方法要写游戏（065 第 3 期审查）
    assert_eq!(tool.games, ["farmsim"]);
    assert!(tool.scene.is_none() && tool.keys.is_none());
    assert_eq!(
        method_named(&rig, "bridge-test/voice").entry,
        GAME_VOICE_SAY
    );
    let keys = method_named(&rig, "bridge-test/chat_keys");
    assert_eq!(keys.tool, None);
    assert_eq!(
        (keys.games.as_slice(), keys.scene),
        (&["farmsim".to_string()][..], Some(Scene::InGame))
    );
    let data = keys.keys.clone().unwrap();
    assert_eq!(
        (data.open.as_str(), data.send.as_str(), data.pre_send_ms),
        ("Shift+Enter", "Enter", 20)
    );
    assert_eq!(data.channels[0].open_chat_key.as_deref(), Some("Y"));
    assert_eq!(data.channels[0].display_name, "队伍");
    // 按键数据照着按：地基照它拼成注入器的一行发法（聊天键、时序、频道是插件给的）
    let wire = data.wire(&kotone_core::output::method::ChatGame {
        id: "farmsim".into(),
        name: "农场".into(),
        process_names: Vec::new(),
    });
    assert_eq!(
        (wire.open_chat_key.as_str(), wire.send_key.as_str()),
        ("Shift+Enter", "Enter")
    );
    assert_eq!(wire.channel_strategy(None).open_chat_key, "Y");
    // 跑起来以后照样在；停了撤掉；重启回来
    rig.call("whoami", json!({})).await;
    assert_eq!(ids(&rig).len(), 3);
    rig.host.stop(test_plugin::ID).await;
    assert!(ids(&rig).is_empty(), "停了就撤掉");
    rig.host.restart(test_plugin::ID).await.unwrap();
    assert_eq!(ids(&rig).len(), 3);
    // 玩家把插件关了：撤掉
    *rig.services.plugin_off.lock().unwrap() = true;
    assert!(ids(&rig).is_empty(), "关了就撤掉");
    *rig.services.plugin_off.lock().unwrap() = false;
    // 撤掉了的方法回调不了（只回执，不换）
    let (_lock, inject) = wire_input(&rig);
    rig.host.stop(test_plugin::ID).await;
    let error = rig
        .host
        .call_method(entry_call(tool, json!([{"op": "press", "keys": "Enter"}])))
        .await
        .unwrap_err();
    assert!(matches!(error, MethodFailure::NotRunning(_)), "{error:?}");
    assert!(error.to_string().contains(NOT_RUNNING), "{error}");
    assert!(inject.sent().is_empty());
    rig.close().await;
}
both!(methods_register_and_withdraw);

/// 状态表里的按键数据（`keys_in_state`）和报“游戏开了”的事件：只有 Kotone 自己带的插件写得了（游戏库那样的）。
const KEYS_IN_STATE: &str = r#"
[[methods]]
name = "bridge-test.chat_state"
entry = "game_chat.send"
keys_in_state = "chat"

[[events]]
name = "bridge-test.game_on"
label = "游戏开了"
signal = "game_started"
schema = { type = "object", properties = { game = { type = "string", description = "游戏 id" } }, required = ["game"] }
"#;

/// 状态表里的按键数据（`keys_in_state`，ADR 069 第 2 期下半）：Kotone 自己带的、声明了游戏信号的插件（游戏库）写了才登记，
/// 每个游戏一个方法、`*` 不限游戏，记成游戏库的方法；按键数据不对、游戏 id 不合规矩的那个游戏不登记；插件改了跟着变，清掉了
/// 就撤掉。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn key_data_in_state_is_registered_per_game() {
    let rig = rig_extra(
        Transport::InProcess,
        &[test_plugin::ID],
        r#""on_demand""#,
        KEYS_IN_STATE,
        limits(),
    );
    let ids = |rig: &Rig| {
        let mut ids: Vec<String> = rig
            .host
            .methods()
            .into_iter()
            .map(|m| m.id)
            .filter(|id| id.contains("chat_state"))
            .collect();
        ids.sort();
        ids
    };
    assert!(ids(&rig).is_empty(), "没写状态：没有");
    let chat = json!({
        "*": {"open": "Enter", "send": "Enter", "pre_send_ms": 100},
        "farmsim": {"open": "U", "send": "Enter", "channels": [
            {"id": "team", "label": "队伍", "default": true, "console": "say_team"}
        ], "console": {"cfg_dir": "game/farm/cfg"}},
        "bad": {"open": "", "send": ""},
        "worse": {"open": "Enter", "send": "Enter", "pre_send_ms": 99999},
        "Not A Game": {"open": "Enter", "send": "Enter"}
    });
    let out = rig
        .call("state", json!({"op": "put", "value": {"chat": chat}}))
        .await;
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(
        ids(&rig),
        ["bridge-test/chat_state:*", "bridge-test/chat_state:farmsim"]
    );
    let any = method_named(&rig, "bridge-test/chat_state:*");
    assert!(any.games.is_empty());
    assert_eq!(any.source, Source::GameLibrary);
    let farm = method_named(&rig, "bridge-test/chat_state:farmsim");
    assert_eq!(farm.games, ["farmsim"]);
    assert_eq!(farm.source, Source::GameLibrary);
    let keys = farm.keys.unwrap();
    assert_eq!(keys.open, "U");
    assert_eq!(
        keys.channels[0].console_command.as_deref(),
        Some("say_team")
    );
    let console = keys.console.unwrap();
    assert_eq!(
        (console.cfg_dir.as_str(), console.trigger_key.as_str()),
        ("game/farm/cfg", "F23")
    );
    // 改了跟着变，清掉了撤掉
    let out = rig
        .call(
            "state",
            json!({"op": "put", "value": {"chat": {"*": {"open": "T", "send": "Enter"}}}}),
        )
        .await;
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(ids(&rig), ["bridge-test/chat_state:*"]);
    assert_eq!(
        method_named(&rig, "bridge-test/chat_state:*")
            .keys
            .unwrap()
            .open,
        "T"
    );
    rig.host.state_store().clear(test_plugin::ID);
    assert!(ids(&rig).is_empty());
    rig.close().await;
}

/// 第三方插件（独立进程）写不了 `keys_in_state`：清单查不过，装不上（`*` 等于接管所有没有专门插件的游戏）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn third_party_plugins_cannot_put_key_data_in_state() {
    let home = tempfile::tempdir().unwrap();
    let services = Arc::new(TestServices::default());
    let host = PluginHost::new(
        HostConfig::new(home.path(), "0.2.0-test"),
        services,
        Arc::new(Bus::default()),
    );
    let text = format!(
        "{}{KEYS_IN_STATE}",
        test_plugin::manifest_text(test_plugin::ID, r#""on_demand""#)
    );
    let error = host
        .add(
            Manifest::from_toml(&text).unwrap(),
            launch(Transport::Stdio, test_plugin::ID, r#""on_demand""#),
        )
        .unwrap_err();
    assert!(error.contains("keys_in_state"), "{error}");
}

/// 热词（清单 `[hotwords]`）：只问正在运行的插件，不为这个起插件；回的词去掉空的、首尾空白，去重。停了就没有。
async fn hotwords_come_from_running_plugins_only(transport: Transport) {
    let rig = rig(transport);
    assert!(
        rig.host.hotwords("farmsim", |_| true).await.is_empty(),
        "按需启动的还没起：不问"
    );
    rig.call("whoami", json!({})).await;
    assert_eq!(
        rig.host.hotwords("farmsim", |_| true).await,
        ["farmsim的词", "补刀"]
    );
    assert_eq!(rig.host.hotwords("*", |_| true).await, ["*的词", "补刀"]);
    // 外壳的 `allow` 会回来读宿主（真外壳问 `host.builtin(id)`）：宿主不能拿着登记表的锁调它（第 4 步 8c 评审）
    assert_eq!(
        rig.host
            .hotwords("farmsim", |id| rig.host.builtin(id).is_some())
            .await,
        ["farmsim的词", "补刀"]
    );
    assert!(
        rig.host
            .hotwords("farmsim", |id| id != test_plugin::ID)
            .await
            .is_empty(),
        "外壳不问的插件：没有"
    );
    rig.host.stop(test_plugin::ID).await;
    assert!(
        rig.host.hotwords("farmsim", |_| true).await.is_empty(),
        "停了：没有"
    );
    rig.close().await;
}
both!(hotwords_come_from_running_plugins_only);

/// 工具方法 = 入口回调：拿到输入锁以后回调，这一次调用期间借按键、打字、等待、检查前台；结束时按着的键松开、锁放开；
/// 回调外、令牌过期一律拒绝，没按出去的不补。
async fn entry_callback_lends_primitives(transport: Transport) {
    let rig = rig(transport);
    let (lock, inject) = wire_input(&rig);
    let chat = method_named(&rig, "bridge-test/chat_tool");
    let reply = rig
        .host
        .call_method(entry_call(
            chat.clone(),
            json!([
                {"op": "fg"},
                {"op": "down", "keys": "Shift"},
                {"op": "press", "keys": "Enter"},
                {"op": "type", "text": "gg"},
                {"op": "wait", "ms": 50},
                {"op": "press", "keys": "Nope"},
                {"op": "down", "keys": "W"},
                {"op": "late", "keys": "Q", "ms": 300},
            ]),
        ))
        .await
        .unwrap();
    let out = reply.structured.unwrap();
    assert_eq!(out["inEntry"], true, "{out}");
    assert_eq!(out["entry"], GAME_CHAT_SEND);
    assert_eq!(out["game"], "farmsim");
    let results = out["results"].as_array().unwrap();
    assert_eq!(
        results[0],
        json!({"ok": true, "process": "farmsim.exe", "isKotone": false})
    );
    for i in [1, 2, 3, 4, 6, 7] {
        assert_eq!(results[i]["ok"], true, "{i}: {out}");
    }
    assert_eq!(results[5]["error"], "invalid_params", "不认识的键：{out}");
    // 发出去的：照顺序；结束时按着的 Shift、W 松开（倒着松）
    assert_eq!(
        inject.sent(),
        [
            key("down", "Shift"),
            key("press", "Enter"),
            Input::Type { text: "gg".into() },
            key("down", "W"),
            key("up", "W"),
            key("up", "Shift"),
        ]
    );
    assert_eq!(lock.holder(), None, "锁放开了");
    // 回调结束以后，后台任务还拿这一次的原语按：拒绝（not_here），没按出去
    rig.wait_log("late: not_here").await;
    // 令牌过期：拿刚才那一次的令牌在回调外按，拒绝
    let token = out["token"].as_str().unwrap().to_string();
    let after = rig
        .call(
            "method",
            json!({"token": token, "steps": [{"op": "press", "keys": "Enter"}, {"op": "fg"}]}),
        )
        .await;
    assert_eq!(after["inEntry"], false);
    assert_eq!(after["results"][0]["error"], "not_here", "{after}");
    assert_eq!(after["results"][1]["error"], "not_here", "{after}");
    // 回调外随便编一个令牌：拒绝
    let outside = rig
        .call("method", json!({"steps": [{"op": "type", "text": "x"}]}))
        .await;
    assert_eq!(outside["results"][0]["error"], "not_here", "{outside}");
    assert_eq!(inject.sent().len(), 6, "回调外一下都没按出去");
    // 权限表不让：拒绝，不按
    *rig.services.deny_input.lock().unwrap() = true;
    let reply = rig
        .host
        .call_method(entry_call(
            chat.clone(),
            json!([{"op": "press", "keys": "Enter"}]),
        ))
        .await
        .unwrap();
    assert_eq!(reply.structured.unwrap()["results"][0]["error"], "denied");
    *rig.services.deny_input.lock().unwrap() = false;
    assert_eq!(inject.sent().len(), 6);
    // 键盘被别人占着：排到时候还没轮到，回执“占着”，不回调插件
    let other = lock
        .acquire_for(InputHolder::new(
            Caller::companion(),
            InputUse::GameAct { actions: 1 },
        ))
        .unwrap();
    let mut busy = entry_call(chat, json!([{"op": "press", "keys": "Enter"}]));
    busy.wait_until = Instant::now() + Duration::from_millis(200);
    let error = rig.host.call_method(busy).await.unwrap_err();
    assert!(matches!(error, MethodFailure::Busy(_)), "{error:?}");
    assert!(error.to_string().contains("她正在操作游戏"), "{error}");
    drop(other);
    assert_eq!(inject.sent().len(), 6);
    rig.close().await;
}
both!(entry_callback_lends_primitives);

/// ADR 065 验收：一个方法故意卡 5 秒——3 秒时锁被收回，回执“插件方法超时”，按着的键松开（假的发键，不发真系统输入）。
async fn a_stalled_method_is_revoked_at_three_seconds(transport: Transport) {
    let rig = rig(transport);
    let (lock, inject) = wire_input(&rig);
    // 先起好插件，计时只算回调
    rig.call("whoami", json!({})).await;
    let chat = method_named(&rig, "bridge-test/chat_tool");
    let start = Instant::now();
    let error = rig
        .host
        .call_method(entry_call(
            chat.clone(),
            json!([{"op": "down", "keys": "W"}, {"op": "stall", "ms": 5000, "keys": "Q"}]),
        ))
        .await
        .unwrap_err();
    let took = start.elapsed();
    assert_eq!(error, MethodFailure::TimedOut);
    assert_eq!(error.to_string(), "插件方法超时");
    // 3.4 秒以内：低于宿主自己垫的闹钟（3.5 秒），测的是输入锁的看守到点收回
    assert!(
        took >= Duration::from_millis(2900) && took < Duration::from_millis(3400),
        "3 秒时收回：{took:?}"
    );
    assert_eq!(
        inject.sent(),
        [key("down", "W"), key("up", "W")],
        "按着的 W 松开了，卡完以后的 Q 没按出去"
    );
    assert_eq!(lock.holder(), None);
    // 插件还在（超时不算崩），下一次照常
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.status(), Status::Running);
    assert_eq!(inject.sent().len(), 2, "插件醒了以后也按不出去");
    // 不理取消、卡满 5 秒的那个任务醒了拿旧令牌按 Q：拒绝
    rig.wait_log("stall: not_here").await;
    assert_eq!(inject.sent().len(), 2);
    rig.host
        .call_method(entry_call(chat, json!([{"op": "press", "keys": "Enter"}])))
        .await
        .unwrap();
    assert_eq!(inject.sent().last(), Some(&key("press", "Enter")));
    rig.close().await;
}
both!(a_stalled_method_is_revoked_at_three_seconds);

/// “停下”时收回：宿主的 `stop_methods`（ADR 062 第 5 件）和地基收回输入锁（第 2 件）都让正在进行的回调马上结束，按着的键松开，
/// 回执“被停下”。
async fn stop_revokes_the_callback(transport: Transport) {
    let rig = rig(transport);
    let (lock, inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let chat = method_named(&rig, "bridge-test/chat_tool");
    for (round, how) in ["stop_methods", "lock.revoke"].into_iter().enumerate() {
        let host = rig.host.clone();
        let call = entry_call(
            chat.clone(),
            json!([{"op": "down", "keys": "W"}, {"op": "sleep", "ms": 5000}]),
        );
        let running = tokio::spawn(async move { host.call_method(call).await });
        let start = Instant::now();
        while inject.sent().len() < round * 2 + 1 {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{how}：等它按下 W"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let stopped_at = Instant::now();
        match how {
            "stop_methods" => {
                rig.host.stop_methods("测试按了停下");
            }
            _ => {
                lock.revoke();
            }
        }
        let error = running.await.unwrap().unwrap_err();
        assert_eq!(error, MethodFailure::Stopped, "{how}");
        assert!(
            stopped_at.elapsed() < Duration::from_secs(1),
            "{how}：马上停"
        );
        assert_eq!(inject.sent().last(), Some(&key("up", "W")), "{how}：松开了");
        assert_eq!(lock.holder(), None);
    }
    rig.close().await;
}
both!(stop_revokes_the_callback);

/// 用她的声音合成：`game_voice.say` 的方法在回调里能用，只合成这一次要说的那一句、只合成一次；别的入口的回调里、回调外都拒绝。
async fn synthesis_only_in_the_voice_callback(transport: Transport) {
    let rig = rig(transport);
    let (_lock, _inject) = wire_input(&rig);
    let voice = method_named(&rig, "bridge-test/voice");
    let reply = rig
        .host
        .call_method(voice_call(
            voice,
            "你好",
            json!([
                {"op": "synth", "text": "你好"},
                {"op": "synth", "text": "你好"},
                {"op": "synth", "text": "说点别的"},
            ]),
        ))
        .await
        .unwrap();
    let out = reply.structured.unwrap();
    assert_eq!(out["entry"], GAME_VOICE_SAY);
    assert_eq!(
        out["results"][0],
        json!({"ok": true, "samples": 20, "rate": 24000})
    );
    // 只放行这一次要说的那一句、只放行一次
    assert_eq!(out["results"][1]["error"], "not_here", "第二次：{out}");
    assert_eq!(out["results"][2]["error"], "not_here", "别的话：{out}");
    let token = out["token"].as_str().unwrap().to_string();
    // 发到游戏聊天的回调里：拒绝
    let chat = method_named(&rig, "bridge-test/chat_tool");
    let reply = rig
        .host
        .call_method(entry_call(chat, json!([{"op": "synth", "text": "你好"}])))
        .await
        .unwrap();
    assert_eq!(reply.structured.unwrap()["results"][0]["error"], "not_here");
    // 回调外、拿过期的令牌：拒绝
    let out = rig.call("synthesize", json!({"text": "你好"})).await;
    assert_eq!(error_of(&out), Some("not_here"), "{out}");
    let out = rig
        .call(
            "method",
            json!({"token": token, "steps": [{"op": "synth", "text": "你好"}]}),
        )
        .await;
    assert_eq!(out["results"][0]["error"], "not_here", "{out}");
    rig.close().await;
}
both!(synthesis_only_in_the_voice_callback);

/// 听（第 4 步 6a，`kotone/listen.start`）：只给内置插件（进程内的）、只在工具调用里；参数照同一份规矩整理（去空白、去重）、
/// 不对的回 `invalid_params`；外壳交回来的句子照先后到插件（`on_heard`）；只能停自己开的；外壳停了一路插件收到
/// `listen_ended`（在它前面的句子交完以后）；同时最多 4 路；权限表不让、插件被关了回 `denied`；插件停了宿主把开着的全停掉。
/// 调的工具要标了这一路的副作用（`listens-to-game-audio` / `listens-to-microphone`）：在没标的工具里开麦克风被拒、外壳没被问到。
/// 第三方回 `denied`、外壳没被问到。
async fn listen(transport: Transport) {
    use kotone_plugin::bridge::ListenSource;
    let rig = rig(transport);
    let raw = format!("{}.raw", test_plugin::ID);
    // 外壳给 raw 标了两路的副作用（Kotone 里是同传的 speaker.start / mic.start）
    *rig.services.listen_tools.lock().unwrap() = vec![
        (raw.clone(), ListenSource::Speaker),
        (raw.clone(), ListenSource::Mic),
    ];
    let start = |params: Value| json!({"method": "kotone/listen.start", "params": params});
    let stop =
        |session: &str| json!({"method": "kotone/listen.stop", "params": {"session": session}});
    // 开始前识别用不用得了（第 4 步 6c，`kotone/listen.status`）：和开始听一样只给内置插件
    let status = rig
        .call(
            "raw",
            json!({"method": "kotone/listen.status", "params": {}}),
        )
        .await;
    if transport == Transport::Stdio {
        assert_eq!(error_of(&status), Some("denied"), "{status}");
    } else {
        assert_eq!(
            status["result"],
            json!({"ready": true, "recognizer": "sensevoice", "online": false}),
            "{status}"
        );
    }
    let out = rig
        .call(
            "raw",
            start(json!({"source": "speaker", "apps": [" Discord.exe ", "discord.exe", "KOOK.exe", "Mumble.exe"], "language": "en"})),
        )
        .await;
    if transport == Transport::Stdio {
        assert_eq!(error_of(&out), Some("denied"), "{out}");
        let out = rig.call("raw", start(json!({"source": "mic"}))).await;
        assert_eq!(error_of(&out), Some("denied"), "{out}");
        assert!(
            rig.services.listens.lock().unwrap().is_empty(),
            "外壳没被问到"
        );
        rig.close().await;
        return;
    }
    let speaker = out["result"]["session"].as_str().unwrap().to_string();
    assert_eq!(
        out["result"],
        json!({"session": speaker, "source": "speaker", "apps": ["Discord.exe", "KOOK.exe"],
               "notRunning": ["Mumble.exe"], "recognizer": "sensevoice", "online": false})
    );
    {
        let listens = rig.services.listens.lock().unwrap();
        let (plugin, request, _) = &listens[&speaker];
        assert_eq!(plugin, test_plugin::ID);
        assert_eq!(request.apps, ["Discord.exe", "KOOK.exe", "Mumble.exe"]);
        assert_eq!(request.language.as_deref(), Some("en"));
    }
    // 外壳听到两句：照先后交给插件
    let sink = rig.services.sink(&speaker);
    sink(Hearing::Heard {
        app: Some("Discord.exe".into()),
        text: "push mid".into(),
        language: Some("en".into()),
    });
    sink(Hearing::Heard {
        app: Some("KOOK.exe".into()),
        text: "back".into(),
        language: None,
    });
    rig.wait_log(&format!("听到 {speaker} speaker Discord.exe en：push mid"))
        .await;
    rig.wait_log(&format!("听到 {speaker} speaker KOOK.exe -：back"))
        .await;
    // 照外壳交的先后交给插件（通知在路上可能乱序，SDK 照 seq 排好）
    let log = rig.log();
    let nth = |text: &str| -> usize {
        let line = log.lines().find(|l| l.contains(text)).unwrap();
        let tail = &line[line.find("（第 ").unwrap() + "（第 ".len()..];
        tail[..tail.find(' ').unwrap()].parse().unwrap()
    };
    assert!(nth("：push mid") < nth("：back"), "{log}");
    // 麦克风
    let out = rig.call("raw", start(json!({"source": "mic"}))).await;
    let mic = out["result"]["session"].as_str().unwrap().to_string();
    assert_eq!(out["result"]["source"], "mic");
    rig.services.sink(&mic)(Hearing::Heard {
        app: None,
        text: "我去拿龙".into(),
        language: Some("zh".into()),
    });
    rig.wait_log(&format!("听到 {mic} mic - zh：我去拿龙"))
        .await;
    // 参数不对
    for bad in [
        json!({"source": "speaker"}),
        json!({"source": "speaker", "apps": [" "]}),
        json!({"source": "speaker", "apps": ["C:\\Games\\x.exe"]}),
        json!({"source": "speaker", "apps": ["1", "2", "3", "4", "5", "6", "7", "8", "9"]}),
        json!({"source": "mic", "apps": ["Discord.exe"]}),
        json!({"source": "mic", "language": "x".repeat(17)}),
        json!({"source": "tv"}),
    ] {
        let out = rig.call("raw", start(bad.clone())).await;
        assert_eq!(error_of(&out), Some("invalid_params"), "{bad}: {out}");
    }
    // 停：只能停自己开的、还在听的；停了以后外壳再交的不到插件
    let out = rig.call("raw", stop("speaker-99")).await;
    assert_eq!(error_of(&out), Some("not_yours"), "{out}");
    let out = rig.call("raw", stop(&speaker)).await;
    assert_eq!(out, json!({"result": {}}), "{out}");
    assert_eq!(
        rig.services.listen_stops.lock().unwrap().as_slice(),
        [(test_plugin::ID.to_string(), speaker.clone())]
    );
    sink(Hearing::Heard {
        app: Some("Discord.exe".into()),
        text: "too late".into(),
        language: None,
    });
    let out = rig.call("raw", stop(&speaker)).await;
    assert_eq!(error_of(&out), Some("not_yours"), "停过了：{out}");
    // 在没标 listens-to-microphone 的工具里开麦克风：denied，外壳没被问到；标了听程序的照样能开听程序
    *rig.services.listen_tools.lock().unwrap() = vec![(raw.clone(), ListenSource::Speaker)];
    let before = rig.services.listens.lock().unwrap().len();
    let out = rig.call("raw", start(json!({"source": "mic"}))).await;
    assert_eq!(error_of(&out), Some("denied"), "{out}");
    assert_eq!(
        rig.services.listens.lock().unwrap().len(),
        before,
        "外壳没被问到"
    );
    // 什么都没标：听程序也开不了
    rig.services.listen_tools.lock().unwrap().clear();
    let out = rig
        .call(
            "raw",
            start(json!({"source": "speaker", "apps": ["Discord.exe"]})),
        )
        .await;
    assert_eq!(error_of(&out), Some("denied"), "{out}");
    assert_eq!(rig.services.listens.lock().unwrap().len(), before);
    *rig.services.listen_tools.lock().unwrap() = vec![
        (raw.clone(), ListenSource::Speaker),
        (raw.clone(), ListenSource::Mic),
    ];
    // 外壳停了麦克风那一路（本地语音识别停了）：插件收到，之后停它回 not_yours
    // （外壳自己停的：先从自己记的里去掉，再告诉宿主）
    // 停之前刚听到的一句先交给插件，再交结束（两条通知在路上可能乱序，SDK 照结束带的最后一句排）
    let ended = rig.services.listens.lock().unwrap().remove(&mic).unwrap().2;
    ended(Hearing::Heard {
        app: None,
        text: "最后一句".into(),
        language: None,
    });
    ended(Hearing::Ended("本地语音识别停了".into()));
    rig.wait_log(&format!("停了一路 {mic}：本地语音识别停了"))
        .await;
    // 比的是交到插件钩子的先后（日志里的“第 n 个交到”）：插件的日志也是通知，宿主每条起一个任务处理，日志里的行序不一定是插件
    // 写的先后（和上面“push mid”“back”一样）
    rig.wait_log(&format!("听到 {mic} mic - -：最后一句")).await;
    let log = rig.log();
    let nth = |text: &str| -> usize {
        let line = log.lines().find(|l| l.contains(text)).unwrap();
        let tail = &line[line.find("（第 ").unwrap() + "（第 ".len()..];
        tail[..tail.find(' ').unwrap()].parse().unwrap()
    };
    let last = nth("：最后一句");
    let end = nth(&format!("停了一路 {mic}"));
    assert!(last < end, "结束在它前面的句子之后：{log}");
    let out = rig.call("raw", stop(&mic)).await;
    assert_eq!(error_of(&out), Some("not_yours"), "{out}");
    assert!(!rig.log().contains("too late"), "停了以后的不交");
    // 同时最多 4 路
    for _ in 0..kotone_plugin::bridge::MAX_LISTEN_SESSIONS {
        let out = rig.call("raw", start(json!({"source": "mic"}))).await;
        assert!(out["result"]["session"].is_string(), "{out}");
    }
    let out = rig.call("raw", start(json!({"source": "mic"}))).await;
    assert_eq!(error_of(&out), Some("denied"), "{out}");
    // 插件自己的后台循环里（工具调用结束以后）开不了
    let mut later = start(json!({"source": "mic"}));
    later["laterMs"] = json!(50);
    rig.call("raw", later).await;
    rig.wait_log("raw later: kotone/listen.start denied").await;
    // 插件停了：开着的 4 路宿主全停掉
    rig.services.listen_stops.lock().unwrap().clear();
    rig.host.stop(test_plugin::ID).await;
    assert_eq!(rig.services.listen_stops.lock().unwrap().len(), 4);
    assert!(rig.services.listens.lock().unwrap().is_empty());
    rig.host.restart(test_plugin::ID).await.unwrap();
    // 权限表不让、插件被玩家关了：denied，外壳没被问到
    *rig.services.deny_reads.lock().unwrap() = true;
    let out = rig.call("raw", start(json!({"source": "mic"}))).await;
    assert_eq!(error_of(&out), Some("denied"), "{out}");
    *rig.services.deny_reads.lock().unwrap() = false;
    *rig.services.plugin_off.lock().unwrap() = true;
    let out = rig
        .call(
            "raw",
            start(json!({"source": "speaker", "apps": ["Discord.exe"]})),
        )
        .await;
    assert_eq!(error_of(&out), Some("denied"), "{out}");
    assert!(rig.services.listens.lock().unwrap().is_empty());
    rig.close().await;
}
both!(listen);

/// 听要声明共享资源：没声明扬声器 / 麦克风的插件开不了（`not_declared`，外壳没被问到）。只看内置插件（第三方先被 `denied`）。
#[tokio::test]
async fn listening_needs_the_declared_resources() {
    let rig = rig_with(
        Transport::InProcess,
        &["bridge-test", "bridge-bare"],
        r#""on_demand""#,
    );
    // 工具标了两路的副作用：拦它的是没声明资源
    *rig.services.listen_tools.lock().unwrap() = vec![
        (
            "bridge-bare.raw".to_string(),
            kotone_plugin::bridge::ListenSource::Speaker,
        ),
        (
            "bridge-bare.raw".to_string(),
            kotone_plugin::bridge::ListenSource::Mic,
        ),
    ];
    for params in [
        json!({"source": "speaker", "apps": ["Discord.exe"]}),
        json!({"source": "mic"}),
    ] {
        let out = rig
            .call_in(
                "bridge-bare",
                "raw",
                json!({"method": "kotone/listen.start", "params": params}),
            )
            .await;
        assert_eq!(error_of(&out), Some("not_declared"), "{params}: {out}");
    }
    assert!(rig.services.listens.lock().unwrap().is_empty());
    rig.close().await;
}

/// 共享资源：清单 `[[resources]]` 声明了的才给——扬声器（伙伴在不在出声）、麦克风（在不在用）、屏幕区域（默认避让区）；
/// 没声明的插件拿不到。
async fn undeclared_resources_are_refused(transport: Transport) {
    let rig = rig_with(transport, &["bridge-test", "bridge-bare"], r#""on_demand""#);
    *rig.services.audible.lock().unwrap() = true;
    *rig.services.mic_in_use.lock().unwrap() = true;
    assert_eq!(
        rig.call_in("bridge-test", "audible", json!({})).await,
        json!({"audible": true})
    );
    assert_eq!(
        rig.call_in("bridge-test", "mic", json!({})).await,
        json!({"inUse": true})
    );
    for tool in ["audible", "mic"] {
        let out = rig.call_in("bridge-bare", tool, json!({})).await;
        assert_eq!(error_of(&out), Some("not_declared"), "{tool}: {out}");
    }
    // 屏幕区域：只有声明了的插件给出默认避让区（只给它那个游戏）
    let zones = rig.host.avoid_zones();
    assert_eq!(zones.len(), 1, "{zones:?}");
    let (game, zone) = &zones[0];
    assert_eq!(game.as_deref(), Some("farmsim"));
    assert_eq!(zone.id, "bridge-test.minimap");
    assert_eq!(zone.space, kotone_core::overlay::Space::Game);
    assert_eq!(zone.rect, [0.82, 0.72, 1.0, 1.0]);
    assert_eq!(zone.label, "小地图");
    assert!(rig.host.resources("bridge-bare").is_empty());
    assert_eq!(rig.host.resources("bridge-test").len(), 3);
    // 插件被玩家关了：避让区也不算
    *rig.services.plugin_off.lock().unwrap() = true;
    assert!(rig.host.avoid_zones().is_empty());
    rig.close().await;
}
both!(undeclared_resources_are_refused);

/// 065 第 3 期审查：调用方自己取消这一次（自动化 `chat()` 跟着程序停，ADR 062 第 7 件）——马上收回，按着的松开，插件马上借不到键，
/// 回执“被停下”。
async fn the_caller_s_cancel_revokes_the_callback(transport: Transport) {
    let rig = rig(transport);
    let (lock, inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let chat = method_named(&rig, "bridge-test/chat_tool");
    let call = entry_call(
        chat,
        json!([
            {"op": "down", "keys": "W"},
            {"op": "late", "keys": "Q", "ms": 300},
            {"op": "sleep", "ms": 5000},
        ]),
    );
    let cancel = call.cancel.clone();
    let host = rig.host.clone();
    let running = tokio::spawn(async move { host.call_method(call).await });
    let start = Instant::now();
    while inject.sent().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10), "等它按下 W");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let cancelled_at = Instant::now();
    cancel.cancel();
    let error = running.await.unwrap().unwrap_err();
    assert_eq!(error, MethodFailure::Stopped);
    assert!(
        cancelled_at.elapsed() < Duration::from_millis(500),
        "马上停"
    );
    assert_eq!(inject.sent(), [key("down", "W"), key("up", "W")]);
    assert_eq!(lock.holder(), None);
    // 后台留的那一下：借不到
    rig.wait_log("late: not_here").await;
    assert_eq!(inject.sent().len(), 2);
    // 排着锁的时候就取消了：不回调插件，回执“被停下”
    let other = lock
        .acquire_for(InputHolder::new(
            Caller::companion(),
            InputUse::GameAct { actions: 1 },
        ))
        .unwrap();
    let call = entry_call(
        method_named(&rig, "bridge-test/chat_tool"),
        json!([{"op": "press", "keys": "Enter"}]),
    );
    call.cancel.cancel();
    let error = rig.host.call_method(call).await.unwrap_err();
    assert_eq!(error, MethodFailure::Stopped);
    drop(other);
    assert_eq!(inject.sent().len(), 2);
    rig.close().await;
}
both!(the_caller_s_cancel_revokes_the_callback);

/// 065 第 3 期审查：发游戏聊天的回调借按键、打字时打开 ADR 032 的发送窗口（挡住玩家的按下），一次回调只开一次、结束时关上；
/// 不按键的回调不开；说到游戏语音里的回调（按住说话键）不开。“停下”的个数里算上取消的回调。
async fn the_send_window_guards_chat_callbacks(transport: Transport) {
    let rig = rig(transport);
    let (_lock, inject) = wire_input(&rig);
    let chat = method_named(&rig, "bridge-test/chat_tool");
    rig.host
        .call_method(entry_call(chat.clone(), json!([{"op": "fg"}])))
        .await
        .unwrap();
    assert_eq!(inject.windows(), (0, 0), "没按键：不开");
    rig.host
        .call_method(entry_call(
            chat.clone(),
            json!([
                {"op": "press", "keys": "Enter"},
                {"op": "type", "text": "gg"},
                {"op": "press", "keys": "Enter"},
            ]),
        ))
        .await
        .unwrap();
    assert_eq!(inject.windows(), (1, 1), "开一次，结束时关上");
    let voice = method_named(&rig, "bridge-test/voice");
    rig.host
        .call_method(voice_call(
            voice,
            "你好",
            json!([{"op": "down", "keys": "V"}, {"op": "up", "keys": "V"}]),
        ))
        .await
        .unwrap();
    assert_eq!(inject.windows(), (1, 1), "游戏语音不开");
    // “停下”数得到正在进行的回调
    let host = rig.host.clone();
    let running = tokio::spawn(async move {
        host.call_method(entry_call(
            chat,
            json!([{"op": "press", "keys": "Enter"}, {"op": "sleep", "ms": 5000}]),
        ))
        .await
    });
    let start = Instant::now();
    while inject.sent().len() < 6 {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let stopped = rig.host.stop_methods("停下");
    assert_eq!(stopped.callbacks, 1, "{stopped:?}");
    assert_eq!(running.await.unwrap().unwrap_err(), MethodFailure::Stopped);
    assert_eq!(inject.windows(), (2, 2), "被停下也关上");
    rig.close().await;
}
both!(the_send_window_guards_chat_callbacks);

// ---------------------------------------------------------------- 游戏语音、读游戏聊天只在借原语那一刻拿锁（ADR 065，玩家 2026-12-02 定）

/// 读游戏聊天的工具方法（宿主那边的清单末尾接上；工具还是那个照 steps 走的 `bridge-test.method`）。
const READ_METHOD: &str = r#"
[[methods]]
name = "bridge-test.read"
entry = "game_chat.read"
games = ["farmsim"]
tool = "bridge-test.method"
"#;

/// 工具时限照 Kotone 的默认（10 秒、总上限 60 秒），装上读聊天的方法：不先拿锁的回调按工具时限算。
fn rig_entries(transport: Transport, limits: Limits) -> Rig {
    rig_extra(
        transport,
        &[test_plugin::ID],
        r#""on_demand""#,
        READ_METHOD,
        limits,
    )
}

fn tool_limits() -> Limits {
    Limits {
        tool_timeout: Duration::from_secs(10),
        tool_max: Duration::from_secs(60),
        ..limits()
    }
}

/// 等假发键发出第 `n` 下。
async fn wait_sent(inject: &FakeInject, n: usize) {
    let start = Instant::now();
    while inject.sent().len() < n {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等第 {n} 下：{:?}",
            inject.sent()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 游戏语音的回调 5 秒不借原语：不报超时、不占锁——同期发游戏聊天的回调（整段拿锁）马上拿到锁。
async fn a_voice_callback_does_not_hold_the_lock(transport: Transport) {
    let rig = rig_entries(transport, tool_limits());
    let (lock, inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let voice = method_named(&rig, "bridge-test/voice");
    let host = rig.host.clone();
    let start = Instant::now();
    let running = tokio::spawn(async move {
        host.call_method(voice_call(
            voice,
            "你好",
            json!([{"op": "sleep", "ms": 5000}]),
        ))
        .await
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(lock.holder(), None, "游戏语音的回调本身不拿锁");
    // 同期另一个拿输入锁的：马上拿到
    let chat = method_named(&rig, "bridge-test/chat_tool");
    let mut call = entry_call(chat, json!([{"op": "press", "keys": "Enter"}]));
    call.wait_until = Instant::now() + Duration::from_millis(200);
    let asked = Instant::now();
    rig.host.call_method(call).await.unwrap();
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );
    assert_eq!(inject.sent(), [key("press", "Enter")]);
    // 5 秒后照常做完，没被 3 秒收回
    let reply = running.await.unwrap().unwrap();
    assert!(start.elapsed() >= Duration::from_millis(4900));
    assert_eq!(reply.structured.unwrap()["results"][0]["ok"], true);
    assert_eq!(lock.holder(), None);
    rig.close().await;
}
both!(a_voice_callback_does_not_hold_the_lock);

/// 游戏语音的回调中途借按键：那一刻拿锁、按完放锁；按下不松的键没松完一直拿着锁（这时别人排不上），松了放；回调结束时还按着的
/// 先松开、再放锁。
async fn a_voice_callback_borrows_the_lock_per_primitive(transport: Transport) {
    let rig = rig_entries(transport, tool_limits());
    let (lock, inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let voice = method_named(&rig, "bridge-test/voice");
    let host = rig.host.clone();
    let running = tokio::spawn(async move {
        host.call_method(voice_call(
            voice,
            "你好",
            json!([
                {"op": "press", "keys": "P"},
                {"op": "sleep", "ms": 400},
                {"op": "down", "keys": "V"},
                {"op": "sleep", "ms": 400},
                {"op": "up", "keys": "V"},
                {"op": "sleep", "ms": 400},
                {"op": "down", "keys": "B"},
                {"op": "sleep", "ms": 800},
            ]),
        ))
        .await
    });
    let plugin_holds = |lock: &InputLock| {
        lock.holder()
            .is_some_and(|h| h.doing == InputUse::PluginMethod)
    };
    wait_sent(&inject, 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(lock.holder(), None, "按一下：按完放锁");
    wait_sent(&inject, 2).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(plugin_holds(&lock), "按着 V：一直拿着锁");
    wait_sent(&inject, 3).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(lock.holder(), None, "V 松了：放锁");
    wait_sent(&inject, 4).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(plugin_holds(&lock), "按着 B：一直拿着锁");
    // 按着的键没松时别人排不上
    let chat = method_named(&rig, "bridge-test/chat_tool");
    let mut call = entry_call(chat, json!([{"op": "press", "keys": "Enter"}]));
    call.wait_until = Instant::now() + Duration::from_millis(150);
    let error = rig.host.call_method(call).await.unwrap_err();
    assert!(matches!(error, MethodFailure::Busy(_)), "{error:?}");
    assert!(error.to_string().contains("插件正在操作游戏"), "{error}");
    let reply = running.await.unwrap().unwrap();
    let out = reply.structured.unwrap();
    for (i, result) in out["results"].as_array().unwrap().iter().enumerate() {
        assert_eq!(result["ok"], true, "{i}: {out}");
    }
    assert_eq!(
        inject.sent(),
        [
            key("press", "P"),
            key("down", "V"),
            key("up", "V"),
            key("down", "B"),
            key("up", "B"),
        ],
        "结束时还按着的 B 松开了"
    );
    assert_eq!(lock.holder(), None, "松完键放锁");
    rig.close().await;
}
both!(a_voice_callback_borrows_the_lock_per_primitive);

/// 读游戏聊天的回调也不受 3 秒上限（3.5 秒照常做完）；过了工具时限照样收回：回执“插件方法超时”、给插件发取消、按着的键松开、
/// 令牌作废。
async fn a_chat_read_callback_follows_the_tool_timeout(transport: Transport) {
    let rig = rig_entries(
        transport,
        Limits {
            tool_timeout: Duration::from_secs(4),
            tool_max: Duration::from_secs(60),
            ..limits()
        },
    );
    let (lock, inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let read = method_named(&rig, "bridge-test/read");
    assert_eq!(read.entry, kotone_core::output::method::GAME_CHAT_READ);
    let reply = rig
        .host
        .call_method(entry_call(
            read.clone(),
            json!([{"op": "sleep", "ms": 3500}]),
        ))
        .await
        .unwrap();
    assert_eq!(reply.structured.unwrap()["results"][0]["ok"], true);
    let start = Instant::now();
    let error = rig
        .host
        .call_method(entry_call(
            read,
            json!([{"op": "down", "keys": "W"}, {"op": "stall", "ms": 6000, "keys": "Q"}]),
        ))
        .await
        .unwrap_err();
    let took = start.elapsed();
    assert_eq!(error, MethodFailure::TimedOut);
    assert_eq!(error.to_string(), "插件方法超时");
    assert!(
        took >= Duration::from_millis(3900) && took < Duration::from_millis(5000),
        "工具时限（4 秒）到了收回：{took:?}"
    );
    assert_eq!(
        inject.sent(),
        [key("down", "W"), key("up", "W")],
        "按着的 W 松开了"
    );
    assert_eq!(lock.holder(), None);
    // 不理取消的那个任务醒了拿旧令牌按 Q：拒绝
    rig.wait_log("stall: not_here").await;
    assert_eq!(inject.sent().len(), 2);
    assert_eq!(rig.status(), Status::Running);
    rig.close().await;
}
both!(a_chat_read_callback_follows_the_tool_timeout);

/// 借原语时锁被别人占着：排队（每次借都按 `INPUT_LOCK_WAIT`，5 秒，不看入口的 `wait_until`），排上了照按；排不上回
/// `unavailable`“键盘被占着”，没按出去；不用锁的原语照用。
async fn a_borrow_queues_for_the_lock(transport: Transport) {
    let rig = rig_entries(transport, tool_limits());
    let (lock, inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let voice = method_named(&rig, "bridge-test/voice");
    let other = lock
        .acquire_for(InputHolder::new(
            Caller::companion(),
            InputUse::GameAct { actions: 1 },
        ))
        .unwrap();
    // 排不上
    let mut call = voice_call(
        voice.clone(),
        "你好",
        json!([{"op": "press", "keys": "V"}, {"op": "fg"}]),
    );
    // 入口给的排锁期限早就过了，每次借照样排满 5 秒
    call.wait_until = Instant::now();
    let start = Instant::now();
    let reply = rig.host.call_method(call).await.unwrap();
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(4900) && took < Duration::from_secs(7),
        "{took:?}"
    );
    let out = reply.structured.unwrap();
    assert_eq!(out["results"][0]["error"], "unavailable", "{out}");
    let message = out["results"][0]["message"].as_str().unwrap();
    assert!(message.contains("键盘被占着"), "{message}");
    assert!(message.contains("她正在操作游戏"), "{message}");
    assert_eq!(out["results"][1]["ok"], true, "看前台不用锁：{out}");
    assert!(inject.sent().is_empty(), "没按出去");
    // 排着的时候别人放了：轮到就按
    let call = voice_call(voice, "你好", json!([{"op": "press", "keys": "V"}]));
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(other);
    });
    let reply = rig.host.call_method(call).await.unwrap();
    release.await.unwrap();
    assert_eq!(reply.structured.unwrap()["results"][0]["ok"], true);
    assert_eq!(inject.sent(), [key("press", "V")]);
    assert_eq!(lock.holder(), None);
    rig.close().await;
}
both!(a_borrow_queues_for_the_lock);

/// 不先拿锁的回调照样能马上收回：“停下”（宿主的 `stop_methods`）、地基收回输入锁（按着键、借着锁时）、调用方自己取消——回执
/// “被停下”，按着的键先松开、再放锁，令牌作废。
async fn stop_revokes_a_lockless_callback(transport: Transport) {
    let rig = rig_entries(transport, tool_limits());
    let (lock, inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let voice = method_named(&rig, "bridge-test/voice");
    for (round, how) in ["stop_methods", "lock.revoke", "cancel"]
        .into_iter()
        .enumerate()
    {
        let call = voice_call(
            voice.clone(),
            "你好",
            json!([{"op": "down", "keys": "V"}, {"op": "sleep", "ms": 5000}]),
        );
        let cancel = call.cancel.clone();
        let host = rig.host.clone();
        let running = tokio::spawn(async move { host.call_method(call).await });
        wait_sent(&inject, round * 2 + 1).await;
        let stopped_at = Instant::now();
        match how {
            "stop_methods" => {
                rig.host.stop_methods("测试按了停下");
            }
            "lock.revoke" => {
                lock.revoke();
            }
            _ => cancel.cancel(),
        }
        let error = running.await.unwrap().unwrap_err();
        assert_eq!(error, MethodFailure::Stopped, "{how}");
        assert!(
            stopped_at.elapsed() < Duration::from_secs(1),
            "{how}：马上停"
        );
        assert_eq!(inject.sent().last(), Some(&key("up", "V")), "{how}：松开了");
        assert_eq!(lock.holder(), None, "{how}");
    }
    // 没借着锁的时候停下：一样马上收回，留在后台的那一下借不到
    let call = voice_call(
        voice,
        "你好",
        json!([{"op": "late", "keys": "Q", "ms": 300}, {"op": "sleep", "ms": 5000}]),
    );
    let cancel = call.cancel.clone();
    let host = rig.host.clone();
    let running = tokio::spawn(async move { host.call_method(call).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let cancelled_at = Instant::now();
    cancel.cancel();
    assert_eq!(running.await.unwrap().unwrap_err(), MethodFailure::Stopped);
    assert!(cancelled_at.elapsed() < Duration::from_millis(500));
    rig.wait_log("late: not_here").await;
    assert_eq!(inject.sent().len(), 6);
    rig.close().await;
}
both!(stop_revokes_a_lockless_callback);

/// 065 第 3a 期审查：拿着锁的是另一个入口回调（守卫在阻塞线程池里拿、跨 await 留着），借按键照样排队——不会因为分到同一条池
/// 线程被当成重入、马上回“占着”。持有者 300 毫秒后放，借的那一下约 300 毫秒后按出去。持有者两种：正在进行的发聊天回调（整段
/// 拿锁）、按着键的游戏语音回调（借的锁）。
async fn a_borrow_queues_behind_another_callback(transport: Transport) {
    let rig = rig_entries(transport, tool_limits());
    let (lock, inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let chat = method_named(&rig, "bridge-test/chat_tool");
    let voice = method_named(&rig, "bridge-test/voice");
    let read = method_named(&rig, "bridge-test/read");
    for holder in ["chat_tool", "voice"] {
        let before = inject.sent().len();
        let host = rig.host.clone();
        let holding = match holder {
            "chat_tool" => entry_call(
                chat.clone(),
                json!([{"op": "press", "keys": "Enter"}, {"op": "sleep", "ms": 300}]),
            ),
            _ => voice_call(
                voice.clone(),
                "你好",
                json!([{"op": "down", "keys": "V"}, {"op": "sleep", "ms": 300}]),
            ),
        };
        let running = tokio::spawn(async move { host.call_method(holding).await });
        wait_sent(&inject, before + 1).await;
        assert!(lock.holder().is_some(), "{holder}：拿着锁");
        let start = Instant::now();
        let reply = rig
            .host
            .call_method(entry_call(
                read.clone(),
                json!([{"op": "press", "keys": "R"}]),
            ))
            .await
            .unwrap();
        let took = start.elapsed();
        let out = reply.structured.unwrap();
        assert_eq!(out["results"][0]["ok"], true, "{holder}：排上了：{out}");
        assert!(
            took >= Duration::from_millis(200) && took < Duration::from_secs(2),
            "{holder}：约 300 毫秒后按出去：{took:?}"
        );
        running.await.unwrap().unwrap();
        let sent = inject.sent();
        assert_eq!(sent.last(), Some(&key("press", "R")), "{holder}：{sent:?}");
        assert_eq!(lock.holder(), None);
    }
    rig.close().await;
}
both!(a_borrow_queues_behind_another_callback);

/// 同一个插件的游戏语音回调一个一个来（两句话不同时进虚拟麦克风），别的入口不受影响；排着的时间算进这一次的时限——排得比工具
/// 默认时限还久就回“插件方法超时”，不回调插件。
async fn lockless_callbacks_take_turns_per_entry(transport: Transport) {
    let rig = rig_entries(
        transport,
        Limits {
            tool_timeout: Duration::from_millis(1000),
            tool_max: Duration::from_secs(60),
            ..limits()
        },
    );
    let (_lock, _inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    let voice = method_named(&rig, "bridge-test/voice");
    let read = method_named(&rig, "bridge-test/read");
    let say = |text: &str| {
        let host = rig.host.clone();
        let call = voice_call(voice.clone(), text, json!([{"op": "sleep", "ms": 400}]));
        tokio::spawn(async move {
            let reply = host.call_method(call).await;
            (reply, Instant::now())
        })
    };
    let start = Instant::now();
    let first = say("一");
    tokio::time::sleep(Duration::from_millis(50)).await;
    let second = say("二");
    // 别的入口不排在它们后面
    let reply = rig
        .host
        .call_method(entry_call(
            read.clone(),
            json!([{"op": "sleep", "ms": 100}]),
        ))
        .await
        .unwrap();
    assert!(
        start.elapsed() < Duration::from_millis(350),
        "读聊天不等游戏语音：{:?}",
        start.elapsed()
    );
    assert_eq!(reply.structured.unwrap()["results"][0]["ok"], true);
    let (first, first_at) = first.await.unwrap();
    let (second, second_at) = second.await.unwrap();
    first.unwrap();
    second.unwrap();
    assert!(
        second_at.duration_since(start) >= Duration::from_millis(780),
        "第二句等第一句说完：{:?}",
        second_at.duration_since(start)
    );
    assert!(second_at >= first_at);
    // 排得比工具默认时限（1 秒）久：超时，不回调插件
    let host = rig.host.clone();
    let long = voice_call(
        voice.clone(),
        "长",
        json!([{"op": "busy", "ms": 1600, "every": 200}]),
    );
    let running = tokio::spawn(async move { host.call_method(long).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let queued = Instant::now();
    let error = rig
        .host
        .call_method(voice_call(
            voice,
            "等不及",
            json!([{"op": "press", "keys": "X"}]),
        ))
        .await
        .unwrap_err();
    assert_eq!(error, MethodFailure::TimedOut);
    let took = queued.elapsed();
    assert!(
        took >= Duration::from_millis(950) && took < Duration::from_millis(1500),
        "{took:?}"
    );
    running.await.unwrap().unwrap();
    rig.close().await;
}
both!(lockless_callbacks_take_turns_per_entry);

/// 这两个入口的回调时限按工具时限算：默认时限 1 秒、插件每 300 毫秒报一次进度，跑 2 秒照常做完；总上限 1.5 秒时回“插件方法
/// 超时”。
async fn lockless_callbacks_extend_on_progress(transport: Transport) {
    let busy = json!([{"op": "busy", "ms": 2000, "every": 300}]);
    let rig = rig_entries(
        transport,
        Limits {
            tool_timeout: Duration::from_millis(1000),
            tool_max: Duration::from_secs(60),
            ..limits()
        },
    );
    let (_lock, _inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    for id in ["bridge-test/voice", "bridge-test/read"] {
        let method = method_named(&rig, id);
        let start = Instant::now();
        let reply = rig
            .host
            .call_method(voice_call(method, "你好", busy.clone()))
            .await
            .unwrap_or_else(|e| panic!("{id}：{e}"));
        assert!(start.elapsed() >= Duration::from_millis(1900), "{id}");
        assert_eq!(reply.structured.unwrap()["results"][0]["ok"], true, "{id}");
    }
    rig.close().await;
    let rig = rig_entries(
        transport,
        Limits {
            tool_timeout: Duration::from_millis(1000),
            tool_max: Duration::from_millis(1500),
            ..limits()
        },
    );
    let (_lock, _inject) = wire_input(&rig);
    rig.call("whoami", json!({})).await;
    for id in ["bridge-test/voice", "bridge-test/read"] {
        let method = method_named(&rig, id);
        let start = Instant::now();
        let error = rig
            .host
            .call_method(voice_call(method, "你好", busy.clone()))
            .await
            .unwrap_err();
        let took = start.elapsed();
        assert_eq!(error, MethodFailure::TimedOut, "{id}");
        assert!(
            took >= Duration::from_millis(1400) && took < Duration::from_millis(2000),
            "{id}：{took:?}"
        );
    }
    rig.close().await;
}
both!(lockless_callbacks_extend_on_progress);

/// 下载本地文字识别模型（`kotone/ocr.download_local`，第 4 步 8c）只给 Kotone 自己带的插件：第三方（独立进程）回 denied、不问
/// 外壳；内置的过了关卡交给外壳（这里的外壳不能下载：回 unavailable、原因写着）。
async fn local_ocr_download_is_for_built_in_plugins(transport: Transport) {
    let rig = rig(transport);
    let out = rig
        .call(
            "raw",
            json!({"method": kotone_plugin::bridge::method::OCR_DOWNLOAD_LOCAL, "params": {}}),
        )
        .await;
    match transport {
        Transport::Stdio => {
            assert_eq!(error_of(&out), Some("denied"), "{out}");
            assert!(out["message"]
                .as_str()
                .unwrap()
                .contains("只给 Kotone 自己带的插件"));
        }
        Transport::InProcess => {
            assert_eq!(error_of(&out), Some("unavailable"), "{out}");
            assert!(
                out["message"]
                    .as_str()
                    .unwrap()
                    .contains("这里不能下载文字识别模型"),
                "{out}"
            );
            // 插件被玩家关了：不下
            *rig.services.plugin_off.lock().unwrap() = true;
            let out = rig
                .call_in(
                    test_plugin::ID,
                    "raw",
                    json!({"method": kotone_plugin::bridge::method::OCR_DOWNLOAD_LOCAL, "params": {}}),
                )
                .await;
            assert_eq!(error_of(&out), Some("denied"), "{out}");
            assert!(out["message"].as_str().unwrap().contains("关了"), "{out}");
        }
    }
    rig.close().await;
}
both!(local_ocr_download_is_for_built_in_plugins);
