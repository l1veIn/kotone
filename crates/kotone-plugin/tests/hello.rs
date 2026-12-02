//! ADR 065 第 4 期验收“`hello` 插件以第三方进程和内置两种方式各跑一遍，行为一样（同一份测试）”：真宿主（`host` 特性）
//! 装上 `hello`——内置那样进程内（`Launch::in_process(hello::server)`）、第三方那样独立进程（`examples/hello/src/main.rs`
//! 编成的 example `hello_plugin`，`cargo test -p kotone-plugin` 会先编译它）——跑同一份场景：工具调用、发事件上总线、方法经
//! 入口回调、卡片资源可读、状态快照、停 / 崩 / 重启。
#![cfg(feature = "host")]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::bus::{Bus, Filter};
use kotone_core::catalog::{Caller, EventCatalog};
use kotone_core::computer::input::{Inject, Input};
use kotone_core::inject::{ForegroundInfo, InjectError, TargetWindow};
use kotone_core::input_lock::InputLock;
use kotone_core::output::method::{MethodCall, GAME_CHAT_SEND};
use kotone_plugin::host::{
    CallError, HostConfig, InputPorts, Launch, Limits, NoServices, PluginHost, Status,
};
use kotone_plugin::Manifest;
use serde_json::json;

#[derive(Clone, Copy, Debug)]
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

/// `target/debug/examples/hello_plugin(.exe)`。
fn hello_exe() -> PathBuf {
    let name = format!("hello_plugin{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap();
    for dir in exe.ancestors().skip(1) {
        let path = dir.join("examples").join(&name);
        if path.is_file() {
            return path;
        }
    }
    panic!("找不到 {name}：先 `cargo test -p kotone-plugin --features host`（会编译 examples）");
}

fn launch(transport: Transport) -> Launch {
    match transport {
        Transport::InProcess => Launch::in_process(hello::server),
        Transport::Stdio => Launch::stdio(hello_exe().to_string_lossy(), Vec::new()),
    }
}

/// 假的发键：只记下来，不发系统输入。
#[derive(Default)]
struct FakeInject(Mutex<Vec<Input>>);

impl Inject for FakeInject {
    fn send(&self, input: &Input) -> Result<(), InjectError> {
        self.0.lock().unwrap().push(input.clone());
        Ok(())
    }
    fn key_known(&self, _keys: &str) -> bool {
        true
    }
}

struct Rig {
    host: PluginHost,
    bus: Arc<Bus>,
    inject: Arc<FakeInject>,
    _home: tempfile::TempDir,
}

fn rig(transport: Transport) -> Rig {
    let home = tempfile::tempdir().unwrap();
    let bus = Arc::new(Bus::default().checking_schema(true));
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits = Limits {
        // 调试构建起进程可能慢
        startup: Duration::from_secs(30),
        backoff: vec![Duration::from_millis(50); 3],
        shutdown_grace: Duration::from_secs(1),
        ..Limits::default()
    };
    let host = PluginHost::new(config, Arc::new(NoServices), bus.clone());
    let manifest = Manifest::from_toml(hello::MANIFEST).unwrap();
    host.add(manifest, launch(transport)).unwrap();
    let mut catalog = EventCatalog::generic();
    for entry in host.catalog_entries() {
        catalog.add(entry).unwrap();
    }
    bus.set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
    let inject = Arc::new(FakeInject::default());
    host.set_input(InputPorts {
        lock: InputLock::new(),
        inject: inject.clone(),
        foreground: Arc::new(|| {
            Some(ForegroundInfo {
                window: TargetWindow(1),
                process: Some("hello-game.exe".into()),
                own_process: false,
            })
        }),
        send_window: Arc::new(|| Box::new(()) as Box<dyn std::any::Any + Send>),
    });
    Rig {
        host,
        bus,
        inject,
        _home: home,
    }
}

impl Rig {
    fn status(&self) -> Status {
        self.host.status(hello::ID).unwrap().status
    }

    async fn wait_for(&self, want: Status) {
        let start = Instant::now();
        while self.status() != want {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "等 {want:?}，现在是 {:?}",
                self.host.status(hello::ID)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// 同一份场景：两种方式行为一样。
async fn hello_runs_the_same(transport: Transport) {
    let rig = rig(transport);
    let seen = rig.bus.subscribe("test", Filter::triggerable(), 16);
    // 一直开着的：Kotone 启动时起来
    let _games = rig.host.start(Vec::new).await;
    assert_eq!(rig.status(), Status::Running);
    let status = rig.host.status(hello::ID).unwrap();
    assert_eq!(
        status.transport,
        match transport {
            Transport::InProcess => "in_process",
            Transport::Stdio => "stdio",
        }
    );

    // 工具调用 → 事件上总线（来源是这个插件、能触发自动化）、状态快照
    let out = rig
        .host
        .call_tool("hello.greet", json!({"name": "琴音"}))
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.text, "你好，琴音！");
    assert_eq!(out.structured.as_ref().unwrap()["count"], 1);
    let event = seen.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(event.kind, "hello.greeted");
    assert_eq!(event.data, json!({"name": "琴音", "count": 1}));
    assert_eq!(event.source, Caller::plugin(hello::ID));
    assert_eq!(
        rig.host.state_of(hello::ID),
        Some(json!({"greetings": 1, "last": "琴音"}))
    );
    // 状态在地基共享状态表里 hello 的命名空间（ADR 075 第 2 期）：state.get 读得到、state.schema 查得到清单 [state] 的说明
    let store = rig.host.state_store().clone();
    let got = kotone_core::catalog::state::get(
        &store,
        &kotone_core::catalog::state::GetArgs {
            namespace: hello::ID.into(),
            path: Some("greetings".into()),
        },
    )
    .unwrap();
    assert_eq!(got["value"], 1, "{got}");
    let schema = kotone_core::catalog::state::schema(
        &store,
        &kotone_core::catalog::state::SchemaArgs {
            namespace: Some(hello::ID.into()),
        },
    )
    .unwrap();
    assert!(
        schema["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "greetings"),
        "{schema}"
    );
    let frames = store.subscribe("test", &[hello::ID], 16);

    // 卡片资源可读；不是它的读不到
    let card = rig
        .host
        .read_resource(hello::ID, hello::CARD)
        .await
        .unwrap();
    assert_eq!(card.mime_type.as_deref(), Some("text/html;profile=mcp-app"));
    assert!(card.text.contains("<p id=\"text\">"));
    assert!(rig
        .host
        .read_resource(hello::ID, "ui://other/x")
        .await
        .is_err());

    // 方法经入口回调：登记进地基（只给 hello-game），拿锁、借原语打字按键
    let method = rig
        .host
        .methods()
        .into_iter()
        .find(|m| m.id == "hello/chat")
        .expect("hello.chat 登记进了方法");
    assert_eq!(method.entry, GAME_CHAT_SEND);
    assert_eq!(method.games, ["hello-game"]);
    let reply = rig
        .host
        .call_method(MethodCall {
            method,
            caller: Caller::companion(),
            game: Some("hello-game".into()),
            args: json!({"text": "gg", "lines": ["gg"], "channel": "all", "send": true}),
            wait_until: Instant::now() + Duration::from_secs(5),
            cancel: kotone_core::inject::CancelToken::default(),
        })
        .await
        .unwrap();
    assert_eq!(reply.structured.as_ref().unwrap()["sentLines"], 1);
    assert_eq!(
        reply.structured.as_ref().unwrap()["foreground"],
        "hello-game.exe"
    );
    assert_eq!(
        *rig.inject.0.lock().unwrap(),
        [
            Input::KeyPress {
                keys: "Enter".into()
            },
            Input::Type { text: "gg".into() },
            Input::KeyPress {
                keys: "Enter".into()
            },
        ]
    );

    // 崩：状态清空、退避重启、计数从头（新的一份进程 / 服务）
    rig.host.call_tool("hello.quit", json!({})).await.unwrap();
    rig.wait_for(Status::Retrying).await;
    assert_eq!(rig.host.state_of(hello::ID), None, "崩了清空状态");
    assert!(
        std::iter::from_fn(|| frames.try_recv())
            .any(|c| c.kind == kotone_core::state::ChangeKind::Cleared),
        "订阅方收到“已清空”"
    );
    rig.wait_for(Status::Running).await;
    assert_eq!(rig.host.status(hello::ID).unwrap().crashes, 1);
    let again = rig
        .host
        .call_tool("hello.greet", json!({"name": "玩家"}))
        .await
        .unwrap();
    assert_eq!(again.structured.as_ref().unwrap()["count"], 1);

    // 停：工具立刻“插件没在运行”，方法撤掉；重启回来
    rig.host.stop(hello::ID).await;
    assert_eq!(rig.status(), Status::Stopped);
    assert_eq!(rig.host.state_of(hello::ID), None);
    let start = Instant::now();
    let error = rig
        .host
        .call_tool("hello.greet", json!({"name": "x"}))
        .await
        .unwrap_err();
    assert!(matches!(error, CallError::NotRunning { .. }), "{error:?}");
    assert!(start.elapsed() < Duration::from_secs(1), "立刻返回");
    assert!(rig.host.methods().is_empty());
    rig.host.restart(hello::ID).await.unwrap();
    assert_eq!(rig.status(), Status::Running);
    assert_eq!(rig.host.status(hello::ID).unwrap().crashes, 0);
    assert!(
        !rig.host
            .call_tool("hello.greet", json!({"name": "x"}))
            .await
            .unwrap()
            .is_error
    );
    rig.host.shutdown().await;
}
both!(hello_runs_the_same);
