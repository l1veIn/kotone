//! ADR 065 第 5 期：玩家在 `mcp.json` 里加的第三方插件全部由新宿主起（[`Server`]），三种第三方各一条：
//!
//! - 0.2 清单（`hello`，独立进程）：第一次连上才知道它给了 0.2 清单，换成完整走桥——事件上总线、状态写进快照；
//! - 0.1 清单（`tests/old-plugins/0.1-minimal`）：工具能用、插件页提示升级（详细的在 `tests/old_plugins.rs`）；
//! - 没有清单的普通 MCP：只给工具（原则 5）、不声明桥。
//!
//! 另外：观察项（`[[watches]]`）由宿主定时调、变了发事件、写进状态、插件停了清掉，走 Streamable HTTP；玩家已有的 `mcp.json`
//! 和 0.1 时记在磁盘上的工具清单升级以后照样能用。
#![cfg(feature = "host")]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::bus::{Bus, Filter};
use kotone_core::catalog::{Caller, EventCatalog};
use kotone_plugin::host::third_party::{Kind, McpFile, Server, ServerSpec, Status, CACHE_FILE};
use kotone_plugin::host::{HostConfig, Limits, NoServices, PluginHost, WATCH_STATE_KEY};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListResourcesResult,
    ListToolsResult, PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse,
    ReadResourceResult, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{json, Value};

fn example(name: &str) -> PathBuf {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap();
    for dir in exe.ancestors().skip(1) {
        let path = dir.join("examples").join(&name);
        if path.is_file() {
            return path;
        }
    }
    panic!(
        "找不到 {name}：用 `cargo test -p kotone-plugin --features host` 跑（会先编译 examples）"
    );
}

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(path)
}

async fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "等太久了：{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct Rig {
    host: PluginHost,
    bus: Arc<Bus>,
    _home: tempfile::TempDir,
}

/// 一个宿主：总线的事件目录每次现算（第三方插件换成接桥以后事件才进目录，外壳是刷新事件目录）。
fn rig_in(home: tempfile::TempDir) -> Rig {
    let bus = Arc::new(Bus::default().checking_schema(true));
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits = Limits {
        startup: Duration::from_secs(30),
        backoff: vec![Duration::from_millis(50); 3],
        shutdown_grace: Duration::from_secs(1),
        watch_second: Duration::from_millis(20),
        watch_floor: Duration::from_millis(20),
        watch_idle: Duration::from_millis(20),
        watch_game_grace: Duration::from_millis(1500),
        ..Limits::default()
    };
    let host = PluginHost::new(config, Arc::new(NoServices), bus.clone());
    let lookup = host.clone();
    bus.set_lookup(Arc::new(move |kind: &str| {
        let mut catalog = EventCatalog::generic();
        for entry in lookup.catalog_entries() {
            let _ = catalog.add(entry);
        }
        catalog.info(kind)
    }));
    Rig {
        host,
        bus,
        _home: home,
    }
}

fn rig() -> Rig {
    rig_in(tempfile::tempdir().unwrap())
}

fn no_keys() -> kotone_plugin::host::third_party::SecretFn {
    Arc::new(|_: &str| None)
}

/// 0.2 清单（`hello`，用 SDK 写的，独立进程）：玩家在 `mcp.json` 里加了它，第一次连上读到 0.2 清单，换成完整走桥（同一个 id）：
/// 工具名照清单、调工具发的事件上了总线（来源是这个插件）、状态写进快照、事件进目录。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_0_2_plugin_from_mcp_json_gets_the_full_bridge() {
    let rig = rig();
    let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
    let _tap = rig.bus.tap(
        Filter::types(["hello.greeted"]),
        Box::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    let spec =
        ServerSpec::parse(&json!({"command": example("hello_plugin").to_string_lossy()})).unwrap();
    let server = Server::attach(&rig.host, "hello", Ok(spec), no_keys());
    assert_eq!(server.kind(), Kind::Plain, "没连过：还不知道它有清单");
    let mut changes = server.manifest_changes();
    server.connect(false).await.unwrap();
    until("换成完整走桥", || {
        (server.kind() == Kind::Bridge).then_some(())
    })
    .await;
    let _ = tokio::time::timeout(Duration::from_secs(5), changes.changed()).await;
    until("完整走桥的连上了", || {
        (server.status() == Status::Connected).then_some(())
    })
    .await;
    assert_eq!(rig.host.tools_only("hello"), Some(false));
    assert!(!server.needs_upgrade());
    let names: Vec<String> = server.tool_list().into_iter().map(|t| t.name).collect();
    assert!(names.contains(&"hello.greet".to_string()), "{names:?}");
    assert!(
        rig.host
            .catalog_entries()
            .iter()
            .any(|e| e.spec.kind == "hello.greeted" && e.spec.untrusted),
        "第三方的事件进目录（不可信）"
    );
    let view = server.manifest_view();
    assert_eq!(view["bridge"], true);
    assert_eq!(view["manifest"]["events"][0]["name"], "greeted");
    let result = server
        .call("hello.greet", &json!({"name": "琴音"}))
        .await
        .unwrap();
    assert!(!result.is_error);
    let event = tokio::time::timeout(Duration::from_secs(10), seen.recv())
        .await
        .ok()
        .flatten()
        .expect("hello.greeted 上了总线");
    assert_eq!(event.source, Caller::plugin("hello"));
    assert_eq!(event.field("name"), Some(&json!("琴音")));
    let state = rig.host.state_of("hello").expect("状态写进快照");
    assert_eq!(state["last"], "琴音");
    // 记在磁盘上：下次启动直接按完整走桥登记
    let cache: Value =
        serde_json::from_str(&std::fs::read_to_string(server.dir().join(CACHE_FILE)).unwrap())
            .unwrap();
    assert!(cache["manifest"]
        .as_str()
        .unwrap()
        .contains("manifest_version"));
    rig.host.shutdown().await;
}

/// ADR 066 第 3 期、“国际化”：0.2 清单的 `[sidebar]` 交给界面（地址和回环代理里的那一段），侧栏小页面和别的页面一样
/// 归这个插件、读得到；装进来的包里的 `messages/<BCP47>.json` 和清单默认语言也交给界面（界面按玩家的语言挑）。
/// 没接桥以前（还不知道有清单）两样都没有。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sidebar_page_and_the_messages_reach_the_ui() {
    let rig = rig();
    let spec =
        ServerSpec::parse(&json!({"command": example("hello_plugin").to_string_lossy()})).unwrap();
    let server = Server::attach(&rig.host, "hello", Ok(spec), no_keys());
    let before = server.describe();
    assert_eq!(
        before["sidebar"],
        Value::Null,
        "没连过：还不知道有侧栏小页面"
    );
    assert_eq!(before["i18n"], Value::Null);
    // 装进来的包里的文字（这里直接放进包的文件夹；`plugin install` 整个文件夹拷进来）
    let messages = server.dir().join("package").join("messages");
    std::fs::create_dir_all(&messages).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/hello/messages/en.json"),
        messages.join("en.json"),
    )
    .unwrap();
    server.connect(false).await.unwrap();
    until("换成完整走桥", || {
        (server.kind() == Kind::Bridge).then_some(())
    })
    .await;
    until("完整走桥的连上了", || {
        (server.status() == Status::Connected).then_some(())
    })
    .await;
    let card = server.describe();
    assert_eq!(card["sidebar"]["uri"], hello::SIDEBAR, "{card:#}");
    assert_eq!(
        card["sidebar"]["slug"],
        kotone_plugin::host::third_party::page_slug(hello::SIDEBAR)
    );
    assert!(server.owns_uri(hello::SIDEBAR));
    assert_eq!(
        server
            .uri_for_slug(card["sidebar"]["slug"].as_str().unwrap())
            .as_deref(),
        Some(hello::SIDEBAR)
    );
    let page = server.read_app(hello::SIDEBAR).await.unwrap();
    assert!(page.text.contains("ui/initialize"), "侧栏小页面是 MCP App");
    // 文字：语言标签存成小写；没写默认语言
    assert_eq!(card["i18n"]["default"], Value::Null);
    assert_eq!(card["i18n"]["messages"]["en"]["你好"], "Hello");
    let (default, loaded) = server.messages();
    assert_eq!(default, None);
    assert_eq!(
        kotone_plugin::i18n::resolve(&loaded, default.as_deref(), "en", "招呼语"),
        "Greeting word"
    );
    assert_eq!(
        kotone_plugin::i18n::resolve(&loaded, default.as_deref(), "zh-CN", "招呼语"),
        "招呼语"
    );
    // 读一次记着：给界面时不再读文件（下次连上才重读）
    std::fs::remove_file(messages.join("en.json")).unwrap();
    assert_eq!(server.describe()["i18n"]["messages"]["en"]["你好"], "Hello");
    rig.host.shutdown().await;
}

/// 0.1 清单：工具照常能用，事件和观察项不加载，插件页提示升级；不给它桥（握手里没有 `experimental.kotone`）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_0_1_plugin_keeps_its_tools_and_is_told_to_upgrade() {
    let rig = rig();
    let snapshot = fixture("old-plugins/0.1-minimal/snapshot.json");
    let spec = ServerSpec::parse(&json!({
        "command": example("old_plugin_server").to_string_lossy(),
        "args": [snapshot.to_string_lossy()],
    }))
    .unwrap();
    let server = Server::attach(&rig.host, "farm", Ok(spec), no_keys());
    server.connect(false).await.unwrap();
    until("认出是 0.1", || {
        (server.kind() == Kind::Legacy).then_some(())
    })
    .await;
    assert!(server.needs_upgrade());
    assert_eq!(rig.host.tools_only("farm"), Some(true));
    assert_eq!(
        server.manifest_view()["legacyEvents"][0]["name"],
        "farm_finished"
    );
    assert_eq!(server.games(), ["genshin"], "0.1 清单的游戏照旧");
    let result = server.call("farm.farm_status", &json!({})).await.unwrap();
    assert!(result.structured_content.is_some());
    assert!(rig.host.catalog_entries().is_empty(), "事件不加载");
    rig.host.shutdown().await;
}

/// 没有清单的普通 MCP：只给工具（`<id>.<原名>`；服务器说的只读、给谁照旧），没有事件、状态。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_mcp_server_only_gives_tools() {
    let rig = rig();
    let spec = ServerSpec::parse(&json!({
        "command": example("old_plugin_server").to_string_lossy(),
        "args": [fixture("fixtures/plain-mcp.json").to_string_lossy()],
    }))
    .unwrap();
    let server = Server::attach(&rig.host, "everything", Ok(spec), no_keys());
    assert_eq!(server.status(), Status::NotConnected, "按需：还没起");
    server.connect(false).await.unwrap();
    until("列出工具", || server.has_tools().then_some(())).await;
    assert_eq!(server.kind(), Kind::Plain);
    assert!(!server.needs_upgrade());
    let tools = server.tool_list();
    let echo = tools.iter().find(|t| t.name == "everything.echo").unwrap();
    assert!(echo.read_only);
    let page_only = tools
        .iter()
        .find(|t| t.name == "everything.refresh")
        .unwrap();
    assert_eq!(
        page_only.visibility,
        [kotone_plugin::host::third_party::tools::Visible::App]
    );
    assert!(
        !tools.iter().any(|t| t.name.contains("bad name")),
        "名字不合规矩的不要"
    );
    let result = server
        .call("everything.echo", &json!({"text": "hi"}))
        .await
        .unwrap();
    assert_eq!(result.structured_content, Some(json!({"echo": "hi"})));
    assert_eq!(server.manifest_view()["source"], "none");
    assert!(rig.host.catalog_entries().is_empty());
    assert_eq!(rig.host.state_of("everything"), None);
    // 停了以后再用：自己再起
    server.disconnect().await;
    assert_eq!(server.status(), Status::NotConnected);
    assert!(server
        .call("everything.echo", &json!({"text": "again"}))
        .await
        .is_ok());
    rig.host.shutdown().await;
}

// ---------- Streamable HTTP 的 0.2 插件（带观察项） ----------

/// 一块“农田”：`farm.status` 回现在的状态（`structuredContent`），`kotone://manifest` 是 0.2 清单，带一个观察项。
#[derive(Clone)]
struct Farm {
    status: Arc<Mutex<String>>,
    /// `kotone://manifest` 的原文（None = 不给）。
    manifest: Option<&'static str>,
    /// 握手时自报的名字（适配清单按它认）。
    name: &'static str,
    /// 那个只读工具叫什么。
    tool: &'static str,
    /// 只读工具被调了几次。
    calls: Arc<AtomicUsize>,
    /// 工具回“出错了”。
    fail: Arc<AtomicBool>,
}

impl Farm {
    fn new(manifest: Option<&'static str>) -> Self {
        Self {
            status: Arc::new(Mutex::new("growing".into())),
            manifest,
            name: "farm",
            tool: "farm.status",
            calls: Arc::default(),
            fail: Arc::default(),
        }
    }
}

const FARM_MANIFEST: &str = r#"{
  "manifest_version": 2, "kotone": ">=0.2", "bridge_api": 1,
  "id": "farm", "name": "农田", "version": "0.2.0", "activation": "always",
  "tools": [{"name": "farm.status", "description": "现在的状态", "effect": "read",
             "visible_to": ["companion", "automation"]}],
  "events": [{"name": "farm.ripe", "label": "熟了",
              "schema": {"type": "object", "properties": {
                  "from": {"description": "之前"}, "to": {"description": "现在"},
                  "plot": {"type": "integer", "description": "哪块地"}}}}],
  "watches": [{"event": "farm.ripe", "tool": "farm.status", "every_seconds": 1,
               "compare": "changed", "field": "status", "to": ["ripe"]}]
}"#;

impl ServerHandler for Farm {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new(self.name, "0.2.0"))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tool = serde_json::from_value(json!({"name": self.tool, "description": "现在的状态",
            "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": true}}))
        .unwrap();
        // probe：看握手里有没有 experimental.kotone，再试着发一个桥的请求（没接桥的应该被拒）
        let probe = serde_json::from_value(json!({"name": "probe", "description": "试桥",
            "inputSchema": {"type": "object"}}))
        .unwrap();
        Ok(ListToolsResult::with_all_items(vec![tool, probe]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.name == "probe" {
            let experimental = context
                .peer
                .peer_info()
                .and_then(|info| serde_json::to_value(&info.capabilities).ok())
                .is_some_and(|caps| caps.pointer("/experimental/kotone").is_some());
            let ask = rmcp::model::ServerRequest::CustomRequest(rmcp::model::CustomRequest::new(
                "kotone/event.emit",
                Some(json!({"event": "x.y", "data": {}})),
            ));
            let error = match context.peer.send_request(ask).await {
                Ok(_) => String::new(),
                Err(e) => e.to_string(),
            };
            let result: CallToolResult = serde_json::from_value(json!({
                "content": [{"type": "text", "text": "probe"}],
                "structuredContent": {"experimental": experimental, "error": error},
            }))
            .unwrap();
            return Ok(result.into());
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            let result: CallToolResult = serde_json::from_value(json!({
                "content": [{"type": "text", "text": "后端未就绪"}], "isError": true}))
            .unwrap();
            return Ok(result.into());
        }
        let status = self.status.lock().unwrap().clone();
        let result: CallToolResult = serde_json::from_value(json!({
            "content": [{"type": "text", "text": status}],
            "structuredContent": {"status": status, "state": status, "plot": 3},
        }))
        .unwrap();
        Ok(result.into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(Vec::new()))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let (true, Some(text)) = (request.uri == kotone_plugin::MANIFEST_URI, self.manifest) else {
            return Err(ErrorData::resource_not_found(request.uri.clone(), None));
        };
        let result: ReadResourceResult = serde_json::from_value(json!({"contents": [{
            "uri": kotone_plugin::MANIFEST_URI, "mimeType": "application/json", "text": text}]}))
        .unwrap();
        Ok(result.into())
    }
}

/// 每个请求里 `x-` 开头的头（最后一个请求的）。
type Headers = Arc<Mutex<std::collections::BTreeMap<String, String>>>;

/// 在 `127.0.0.1` 的随机端口上起 Streamable HTTP 的服务器（丢掉把手就停）。
async fn serve_http(farm: Farm) -> (String, tokio::task::JoinHandle<()>) {
    let (url, task, _) = serve_http_logged(farm).await;
    (url, task)
}

async fn serve_http_logged(farm: Farm) -> (String, tokio::task::JoinHandle<()>, Headers) {
    use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService,
    };
    let service: StreamableHttpService<Farm, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(farm.clone()),
        Default::default(),
        StreamableHttpServerConfig::default(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let headers: Headers = Arc::default();
    let seen = headers.clone();
    let task = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        while let Ok((stream, _)) = listener.accept().await {
            while connections.try_join_next().is_some() {}
            let service = service.clone();
            let seen = seen.clone();
            connections.spawn(async move {
                let svc = hyper::service::service_fn(
                    move |request: http::Request<hyper::body::Incoming>| {
                        {
                            let mut seen = seen.lock().unwrap();
                            for (name, value) in request.headers() {
                                if name.as_str().starts_with("x-") {
                                    seen.insert(
                                        name.to_string(),
                                        value.to_str().unwrap_or_default().to_string(),
                                    );
                                }
                            }
                        }
                        let mut service = service.clone();
                        async move { tower_service::Service::call(&mut service, request).await }
                    },
                );
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (url, task, headers)
}

/// 观察项进桥（ADR 065 第 5 期），走 Streamable HTTP：宿主定时调只读工具，第一次只记底；变成 `to` 里的值时发事件（带
/// from / to 和登记过的字段），结果写进状态快照（`watches.<事件>`）；插件停了，状态清掉、不再调。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn watches_over_http_send_events_and_write_state() {
    let rig = rig();
    let farm = Farm::new(Some(FARM_MANIFEST));
    let (url, server_task) = serve_http(farm.clone()).await;
    let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
    let _tap = rig.bus.tap(
        Filter::types(["farm.ripe"]),
        Box::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    let spec = ServerSpec::parse(&json!({"type": "http", "url": url})).unwrap();
    let server = Server::attach(&rig.host, "farm", Ok(spec), no_keys());
    server.connect(false).await.unwrap();
    until("换成完整走桥", || {
        (server.kind() == Kind::Bridge).then_some(())
    })
    .await;
    assert_eq!(rig.host.transport("farm"), Some("http"));
    // 保守做法：没信任这个插件之前观察项不查（不调工具、不写状态）
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(farm.calls.load(Ordering::SeqCst), 0, "没信任不查");
    assert_eq!(rig.host.state_of("farm"), None);
    assert_eq!(server.watches_view()[0]["status"]["state"], "blocked");
    server.set_trusted(true);
    // 观察项跑起来：先记底、写状态
    let state = until("状态里有观察项的结果", || {
        rig.host
            .state_of("farm")
            .filter(|s| s[WATCH_STATE_KEY]["farm.ripe"]["status"] == "growing")
    })
    .await;
    assert_eq!(state[WATCH_STATE_KEY]["farm.ripe"]["plot"], 3);
    // 观察项的结果就在地基共享状态表里这个插件的命名空间（ADR 075 第 2 期，和 state.put 同一份）：state.get 读得到；
    // 第三方插件写的，这一次的结果标不可信。事件全名里有点：点分路径走不进 `farm.ripe` 这个键，方括号带引号的走得进（第 2 期
    // 审查）。没有 [state]、只有观察项的插件也登记了 Schema（宿主生成的 watches 子树），state.schema 查得到、标不可信。
    let store = rig.host.state_store().clone();
    let frames = store.subscribe("test", &["farm"], 16);
    let read = |path: &str| {
        kotone_core::catalog::state::get_with(
            &store,
            &kotone_core::catalog::state::GetArgs {
                namespace: "farm".into(),
                path: Some(path.into()),
            },
            |p| rig.host.builtin(p).unwrap_or(false),
        )
        .unwrap()
    };
    let got = read(WATCH_STATE_KEY);
    assert_eq!(got["value"]["farm.ripe"]["plot"], 3, "{got}");
    assert_eq!(got["untrusted"], true, "{got}");
    let got = read(r#"watches["farm.ripe"].plot"#);
    assert_eq!(got["value"], 3, "{got}");
    assert_eq!(read("watches.farm.ripe.plot")["value"], Value::Null);
    let schema = kotone_core::catalog::state::schema_with(
        &store,
        &kotone_core::catalog::state::SchemaArgs {
            namespace: Some("farm".into()),
        },
        |p| rig.host.builtin(p).unwrap_or(false),
    )
    .unwrap();
    assert_eq!(schema["untrusted"], true, "{schema}");
    let field = schema["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == r#"watches["farm.ripe"].plot"#)
        .unwrap_or_else(|| panic!("{schema}"));
    assert_eq!(field["description"], "哪块地");
    assert!(
        tokio::time::timeout(Duration::from_millis(300), seen.recv())
            .await
            .is_err(),
        "第一次只记底，没变不发"
    );
    *farm.status.lock().unwrap() = "ripe".into();
    let event = tokio::time::timeout(Duration::from_secs(10), seen.recv())
        .await
        .ok()
        .flatten()
        .expect("变了发事件");
    assert_eq!(event.source, Caller::plugin("farm"));
    assert_eq!(event.field("from"), Some(&json!("growing")));
    assert_eq!(event.field("to"), Some(&json!("ripe")));
    assert_eq!(event.field("plot"), Some(&json!(3)));
    assert_eq!(server.watches_view()[0]["status"]["state"], "polling");
    // 插件停了：状态清掉（订阅方收到“已清空”），不再调
    server.disconnect().await;
    assert_eq!(rig.host.state_of("farm"), None);
    until("订阅方收到已清空", || {
        std::iter::from_fn(|| frames.try_recv())
            .find(|c| c.kind == kotone_core::state::ChangeKind::Cleared)
    })
    .await;
    *farm.status.lock().unwrap() = "growing".into();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.host.state_of("farm"), None, "停了以后不再写");
    rig.host.shutdown().await;
    server_task.abort();
}

/// 玩家已有的第三方配置升级以后照样能用：0.1 时写的 `mcp.json`（Key 写成 `${input:名字}`）、记在磁盘上的工具清单
/// （`remote-cache.json`，0.1 时的格式）——启动时不用连就知道它有哪些工具、是 0.1 的（提示升级），用的时候照样起、照样调。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn existing_third_party_config_keeps_working() {
    let home = tempfile::tempdir().unwrap();
    let snapshot_path = fixture("old-plugins/0.1-minimal/snapshot.json");
    let snapshot: Value =
        serde_json::from_str(&std::fs::read_to_string(&snapshot_path).unwrap()).unwrap();
    let exe = example("old_plugin_server");
    // 0.1 时的 mcp.json（带一个认不出的字段，原样留着）
    let mcp = json!({"mcpServers": {"farm": {
        "command": exe.to_string_lossy(), "args": [snapshot_path.to_string_lossy()],
        "env": {"FARM_TOKEN": "${input:token}"}, "x-note": "玩家自己写的"}}});
    std::fs::write(McpFile::path(home.path()), mcp.to_string()).unwrap();
    let file = McpFile::load(&McpFile::path(home.path())).unwrap();
    let spec = ServerSpec::parse(file.entry("farm").unwrap()).unwrap();
    // 0.1 时记在磁盘上的工具清单（同一份配置的指纹）
    let dir = home.path().join("plugins").join("farm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(CACHE_FILE),
        json!({
            "fingerprint": spec.fingerprint(),
            "tools": snapshot["tools"],
            "resources": [],
            "server": snapshot["serverInfo"],
            "manifest": snapshot["reads"]["kotone://manifest"][0]["text"],
        })
        .to_string(),
    )
    .unwrap();
    let rig = rig_in(home);
    let token = Arc::new(|name: &str| (name == "token").then(|| "t-123456".to_string()));
    let server = Server::attach(&rig.host, "farm", Ok(spec), token);
    // 不用连就知道
    assert!(server.has_tools());
    assert_eq!(server.kind(), Kind::Legacy);
    assert_eq!(server.status(), Status::NotConnected);
    let names: Vec<String> = server.tool_list().into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["farm.farm_status", "farm.start_farm"]);
    // 用的时候起来，照样调（Key 从凭据库填进去）
    let result = server.call("farm.farm_status", &json!({})).await.unwrap();
    assert!(result.structured_content.is_some());
    assert_eq!(server.status(), Status::Connected);
    assert_eq!(server.kind(), Kind::Legacy, "连上以后还是 0.1");
    // mcp.json 原样（没被改写）
    let after = McpFile::load(&McpFile::path(rig._home.path())).unwrap();
    assert_eq!(after.entry("farm").unwrap()["x-note"], "玩家自己写的");
    rig.host.shutdown().await;
}

/// 没填 Key：卡片上说要填哪个，不去起。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_keys_are_reported_without_starting() {
    let rig = rig();
    let spec =
        ServerSpec::parse(&json!({"url": "http://127.0.0.1:9/mcp?token=${input:token}"})).unwrap();
    let server = Server::attach(&rig.host, "needs-key", Ok(spec), no_keys());
    let error = server.connect(false).await.unwrap_err();
    assert!(error.contains("token"), "{error}");
    assert_eq!(server.status(), Status::Failed);
    assert_eq!(
        rig.host.status("needs-key").unwrap().status,
        kotone_plugin::host::Status::NotStarted,
        "没去起"
    );
}

// ---------- 原来 kotone-remote-plugin 的整条路（stdio 的“别人写的”服务器、HTTP 的 Key、掉线） ----------

/// stdio 的整条路（`examples/remote_test_server.rs`，它给的是 0.1 清单：只给工具、提示升级）：开着就连、工具名、名字不合规矩的
/// 不要、只给页面的、参数说明里藏的字剥掉、服务器说的自己、它的 MCP App 页面（归属按哪个服务器给的、CSP 声明原样交给外壳）、
/// `tools/list_changed`、工具清单记在磁盘上（配置变了不认）、掉线后再用自己起来、停了断开。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stdio_server_is_a_plugin() {
    let rig = rig();
    let spec =
        ServerSpec::parse(&json!({"command": example("remote_test_server").to_string_lossy()}))
            .unwrap();
    let fingerprint = spec.fingerprint();
    let server = Server::attach(&rig.host, "rt", Ok(spec.clone()), no_keys());
    assert!(server.tool_list().is_empty(), "还没连过");
    server.connect(false).await.unwrap();
    until("连上并列出工具", || server.has_tools().then_some(())).await;
    until("认出 0.1 清单", || {
        (server.kind() == Kind::Legacy).then_some(())
    })
    .await;
    let names = |server: &Server| {
        let mut names: Vec<String> = server.tool_list().into_iter().map(|t| t.name).collect();
        names.sort();
        names
    };
    assert_eq!(
        names(&server),
        [
            "rt.add",
            "rt.change_tools",
            "rt.echo",
            "rt.exit",
            "rt.hidden",
            "rt.refresh"
        ],
        "名字不合规矩的（bad name）不要"
    );
    let describe = server.describe();
    assert_eq!(describe["skippedTools"], json!(["bad name"]));
    assert_eq!(
        describe["server"]["title"], "Remote Test Server",
        "{describe}"
    );
    assert_eq!(
        describe["server"]["icons"].as_array().unwrap().len(),
        1,
        "javascript: 的图标不要"
    );
    let tool = |name: &str| {
        server
            .tool_list()
            .into_iter()
            .find(|t| t.name == name)
            .unwrap()
    };
    assert_eq!(
        tool("rt.refresh").visibility,
        [kotone_plugin::host::third_party::tools::Visible::App]
    );
    assert!(tool("rt.echo").read_only && !tool("rt.add").read_only);
    assert!(
        !tool("rt.echo").parameters.to_string().contains('\u{E0041}'),
        "参数说明里藏的字剥掉"
    );
    assert_eq!(
        tool("rt.echo").page.as_deref(),
        Some("ui://remote-test/page")
    );
    let echo = server
        .call("rt.echo", &json!({"text": "你好"}))
        .await
        .unwrap();
    assert_eq!(echo.structured_content, Some(json!({"echo": "你好"})));
    assert!(server.call("lol.scout", &json!({})).await.is_err());

    // 它的 MCP App：归属按“哪个服务器给的”，CSP 声明原样交给外壳（外壳丢掉本机、局域网的地址）
    assert!(server.owns_uri("ui://remote-test/page"));
    assert!(!server.owns_uri("ui://kotone/lol/tier"));
    let page = server.read_app("ui://remote-test/page").await.unwrap();
    assert!(page.text.contains("remote test page"));
    assert!(page.meta.unwrap()["ui"]["csp"].is_object());
    assert!(server.read_app("ui://other/page").await.is_err());
    let slug = kotone_plugin::host::third_party::page_slug("ui://remote-test/page");
    assert_eq!(
        server.uri_for_slug(&slug).as_deref(),
        Some("ui://remote-test/page")
    );

    // 服务器说工具变了：重新列
    server.call("rt.change_tools", &json!({})).await.unwrap();
    until("tools/list_changed 之后多了 extra", || {
        names(&server)
            .contains(&"rt.extra".to_string())
            .then_some(())
    })
    .await;

    // 掉线：进程退出了，这一次回答“没连上”；宿主把它重新起来以后照样能用
    let lost = server.call("rt.exit", &json!({})).await.unwrap_err();
    assert!(lost.contains("现在没连上"), "{lost}");
    assert!(names(&server).contains(&"rt.echo".to_string()), "工具还在");
    // 宿主发现进程没了、按退避重新起（测试里 50 毫秒）：之后的调用照样能用
    let deadline = Instant::now() + Duration::from_secs(30);
    let again = loop {
        match server.call("rt.echo", &json!({"text": "again"})).await {
            Ok(result) => break result,
            Err(e) => {
                assert!(e.contains("现在没连上"), "{e}");
                assert!(Instant::now() < deadline, "宿主没把它重新起来：{e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    assert_eq!(again.structured_content, Some(json!({"echo": "again"})));

    // 停了：断开
    server.disconnect().await;
    assert_eq!(server.status(), Status::NotConnected);
    rig.host.shutdown().await;

    // 工具清单记在磁盘上：Kotone 重开以后不用先连就知道有哪些工具；配置变了不认，认得出上次是哪份配置
    let reopened_rig = rig_in(tempfile::tempdir().unwrap());
    let cache = std::fs::read_to_string(server.dir().join(CACHE_FILE)).unwrap();
    let reopen_dir = reopened_rig.host.plugin_dir("rt");
    std::fs::create_dir_all(&reopen_dir).unwrap();
    std::fs::write(reopen_dir.join(CACHE_FILE), &cache).unwrap();
    let reopened = Server::attach(&reopened_rig.host, "rt", Ok(spec), no_keys());
    // 记的是最后一次列出来的（重新起来的进程又没有 extra 了）
    assert_eq!(names(&reopened), names(&server));
    assert!(names(&reopened).contains(&"rt.echo".to_string()));
    assert_eq!(
        reopened.status(),
        Status::NotConnected,
        "{:?}",
        reopened.error()
    );
    assert_eq!(reopened.replaced_fingerprint(), None);
    assert_eq!(reopened.kind(), Kind::Legacy);
    let other = ServerSpec::parse(
        &json!({"command": example("remote_test_server").to_string_lossy(), "args": ["--x"]}),
    )
    .unwrap();
    reopened.detach().await;
    let changed = Server::attach(&reopened_rig.host, "rt", Ok(other), no_keys());
    assert!(changed.tool_list().is_empty());
    assert_eq!(changed.replaced_fingerprint(), Some(fingerprint.as_str()));
}

/// HTTP：Key 不在配置里，起的时候从凭据库填进请求头；没填时说清缺哪个 Key、在哪填。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_http_server_gets_its_key_from_the_credential_store() {
    let rig = rig();
    let (url, task, headers) = serve_http_logged(Farm::new(None)).await;
    let spec = ServerSpec::parse(&json!({
        "type": "http", "url": url, "headers": {"X-Test-Key": "${input:token}"}
    }))
    .unwrap();
    assert_eq!(spec.keys(), vec!["token"]);
    let keys: Arc<Mutex<Option<String>>> = Arc::default();
    let lookup = keys.clone();
    let server = Server::attach(
        &rig.host,
        "weather",
        Ok(spec),
        Arc::new(move |name: &str| {
            (name == "token")
                .then(|| lookup.lock().unwrap().clone())
                .flatten()
        }),
    );
    let missing = server.connect(true).await.unwrap_err();
    assert!(missing.contains("还没填 Key：token"), "{missing}");
    assert_eq!(server.status(), Status::Failed);
    *keys.lock().unwrap() = Some("k-123".into());
    server.connect(true).await.unwrap();
    let result = server
        .call("weather.farm.status", &json!({}))
        .await
        .unwrap();
    assert!(result.structured_content.is_some());
    assert_eq!(
        headers
            .lock()
            .unwrap()
            .get("x-test-key")
            .map(String::as_str),
        Some("k-123")
    );
    rig.host.shutdown().await;
    task.abort();
}

/// 一个肯定没人听的端口：占着但不 listen（拿着它的时候别的测试也绑不上）。
fn nobody_listening() -> (tokio::net::TcpSocket, u16) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = socket.local_addr().unwrap().port();
    (socket, port)
}

/// 服务器连不上：工具还在（记着的），调用回答“这个插件现在没连上”、说下一步；地址和请求头里的 Key 不出现在给模型的话和卡片里。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offline_server_says_it_is_not_connected_without_leaking_keys() {
    let home = tempfile::tempdir().unwrap();
    let (held, port) = nobody_listening();
    let spec = ServerSpec::parse(&json!({
        "url": format!("http://127.0.0.1:{port}/mcp?token=${{input:token}}"),
        "headers": {"X-Key": "${input:header}"}
    }))
    .unwrap();
    let dir = home.path().join("plugins").join("gone");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(CACHE_FILE),
        json!({"fingerprint": spec.fingerprint(), "tools": [{"name": "ping", "inputSchema": {}}]})
            .to_string(),
    )
    .unwrap();
    let rig = rig_in(home);
    let secrets = Arc::new(|name: &str| match name {
        "token" => Some("sk-url-secret-1".to_string()),
        "header" => Some("hdr-secret-22".to_string()),
        _ => None,
    });
    let server = Server::attach(&rig.host, "gone", Ok(spec), secrets);
    let names: Vec<String> = server.tool_list().into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["gone.ping"], "记着的工具还在");
    let error = server.call("gone.ping", &json!({})).await.unwrap_err();
    assert!(error.starts_with("「gone」插件现在没连上"), "{error}");
    assert!(error.contains("「插件」里重新连接"), "说下一步：{error}");
    let card = server.describe().to_string();
    for text in [&error, &card] {
        assert!(
            !text.contains("sk-url-secret-1") && !text.contains("hdr-secret-22"),
            "{text}"
        );
    }
    drop(held);
    rig.host.shutdown().await;
}

/// 写错的配置也是一张卡片（说清哪里不对），不登记、不连、没有工具。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_entry_explains_itself() {
    let rig = rig();
    let server = Server::attach(&rig.host, "broken", Err("要写 command".into()), no_keys());
    assert!(server.tool_list().is_empty());
    assert_eq!(server.status(), Status::Failed);
    assert!(server.error().unwrap().contains("要写 command"));
    assert!(rig.host.status("broken").is_none(), "没在宿主里登记");
    assert!(server.connect(false).await.is_err());
}

/// 服务器给的清单读不进来（不是对象）：按只给工具接，插件页说一句为什么。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_server_manifest_counts_as_none() {
    let rig = rig();
    let (url, task) = serve_http(Farm::new(Some("[1, 2]"))).await;
    let server = Server::attach(
        &rig.host,
        "broken",
        Ok(ServerSpec::parse(&json!({"url": url})).unwrap()),
        no_keys(),
    );
    server.connect(true).await.unwrap();
    let view = until("读到清单", || {
        let view = server.manifest_view();
        (view["source"] == "server").then_some(view)
    })
    .await;
    assert_eq!(server.kind(), Kind::Plain);
    assert!(
        view["problems"][0]["text"]
            .as_str()
            .unwrap()
            .contains("JSON 对象"),
        "{view}"
    );
    rig.host.shutdown().await;
    task.abort();
}

/// MCP 2026-07-28（无状态、没有握手，先 `server/discover`）：rmcp 3.11 的客户端用 `Discover` 连同一种服务器，
/// `resources/read kotone://manifest` 照样读得到——清单不靠握手。（Kotone 的插件桥固定在 2025-11-25，见插件标准 5.2。）
#[tokio::test]
async fn the_manifest_reads_the_same_over_2026_07_28() {
    use rmcp::model::ProtocolVersion;
    use rmcp::service::{ClientLifecycleMode, ClientServiceExt};
    use rmcp::ServiceExt;

    #[derive(Clone, Default)]
    struct Modern {
        seen: Arc<Mutex<Vec<String>>>,
    }
    impl ServerHandler for Modern {
        fn get_info(&self) -> ServerConfig {
            ServerConfig::new(ServerCapabilities::builder().enable_resources().build())
        }
        async fn read_resource(
            &self,
            request: ReadResourceRequestParams,
            context: RequestContext<RoleServer>,
        ) -> Result<ReadResourceResponse, ErrorData> {
            self.seen.lock().unwrap().push(
                context
                    .protocol_version()
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            );
            if request.uri != "kotone://manifest" {
                return Err(ErrorData::resource_not_found(request.uri.clone(), None));
            }
            let result: ReadResourceResult = serde_json::from_value(json!({"contents": [{
                "uri": "kotone://manifest", "mimeType": "application/json",
                "text": "{\"games\": [\"lol\"]}"
            }]}))
            .unwrap();
            Ok(result.into())
        }
    }

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let handler = Modern::default();
    let seen = handler.seen.clone();
    tokio::spawn(async move {
        if let Ok(running) = handler.serve(tokio::io::split(server_io)).await {
            let _ = running.waiting().await;
        }
    });
    let client = ()
        .serve_with_lifecycle(
            tokio::io::split(client_io),
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .expect("2026-07-28 的 server/discover 连得上");
    let result = client
        .peer()
        .read_resource(ReadResourceRequestParams::new(
            kotone_plugin::MANIFEST_URI.to_string(),
        ))
        .await
        .unwrap();
    let text = serde_json::to_value(&result.contents[0]).unwrap()["text"]
        .as_str()
        .unwrap()
        .to_string();
    let kotone_plugin::host::third_party::Given::Legacy(legacy) =
        kotone_plugin::host::third_party::manifest::read(&text, false)
    else {
        panic!("0.1 的清单")
    };
    assert_eq!(legacy.games, ["lol"]);
    assert_eq!(seen.lock().unwrap().as_slice(), ["2026-07-28"]);
    let _ = client.cancel().await;
}

// ---------- 065 第 5 期审查补的 ----------

/// Key 不进状态原因、插件日志、诊断：地址里的 `?token=${input:token}` 起不来时，宿主写的原因、`logs/plugin.log`、
/// `diagnostics()` 里都只有 `***`。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keys_stay_out_of_reasons_logs_and_diagnostics() {
    let rig = rig();
    let (held, port) = nobody_listening();
    let spec = ServerSpec::parse(&json!({
        "url": format!("http://127.0.0.1:{port}/mcp?token=${{input:token}}"),
        "headers": {"X-Key": "${input:header}"}
    }))
    .unwrap();
    let secrets = Arc::new(|name: &str| match name {
        "token" => Some("sk-url-secret-1".to_string()),
        "header" => Some("hdr-secret-22".to_string()),
        _ => None,
    });
    let server = Server::attach(&rig.host, "leaky", Ok(spec), secrets);
    assert!(server.connect(true).await.is_err());
    let status = until("起不来、记了原因", || {
        rig.host.status("leaky").filter(|s| s.reason.is_some())
    })
    .await;
    let reason = status.reason.unwrap();
    assert!(reason.contains("***"), "{reason}");
    let diagnostics = rig.host.diagnostics(None).to_string();
    let log = std::fs::read_to_string(
        rig.host
            .plugin_dir("leaky")
            .join("logs")
            .join(kotone_plugin::host::log::FILE),
    )
    .unwrap_or_default();
    assert!(!log.is_empty(), "日志里记了起不来");
    for text in [&reason, &diagnostics, &log, &server.describe().to_string()] {
        assert!(
            !text.contains("sk-url-secret-1") && !text.contains("hdr-secret-22"),
            "{text}"
        );
    }
    drop(held);
    rig.host.shutdown().await;
}

/// 绝区零一条龙的适配清单：插件按需启动——游戏没开时工具照样能调；观察项只在绝区零开着、或者关了不到宽限时查；没信任不查。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_onedragon_adapter_runs_tools_any_time_and_watches_only_with_the_game() {
    let rig = rig();
    let mut farm = Farm::new(None);
    farm.name = "zzz_od";
    farm.tool = "get_run_status";
    let calls = farm.calls.clone();
    let (url, task) = serve_http(farm.clone()).await;
    let _games = rig.host.start(Vec::new).await;
    let spec = ServerSpec::parse(&json!({"url": url})).unwrap();
    let server = Server::attach(&rig.host, "zzz-od", Ok(spec), no_keys());
    server.set_trusted(true);
    // 游戏没开：工具照样能调（第一次连上才认出是一条龙，换上适配清单）
    let first = server
        .call("zzz-od.get_run_status", &json!({}))
        .await
        .unwrap();
    assert!(first.structured_content.is_some());
    until("认出一条龙", || {
        (server.manifest_view()["preset"] == "zzz-onedragon").then_some(())
    })
    .await;
    assert_eq!(server.games(), ["zzz"]);
    let again = server
        .call("zzz-od.get_run_status", &json!({}))
        .await
        .unwrap();
    assert!(again.structured_content.is_some(), "游戏没开工具也能用");
    let before = calls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(calls.load(Ordering::SeqCst), before, "游戏没开不查");
    assert_eq!(server.watches_view()[0]["status"]["state"], "waiting");
    // 绝区零开了：查起来
    rig.bus
        .publish(kotone_core::bus::Event::new("game.started", Caller::Kotone).in_game("zzz"))
        .unwrap();
    until("游戏开了就查", || {
        (calls.load(Ordering::SeqCst) > before + 1).then_some(())
    })
    .await;
    assert_eq!(server.watches_view()[0]["status"]["state"], "polling");
    // 关了：宽限里还查，过了宽限不查
    let mut stopped = serde_json::Map::new();
    stopped.insert("elapsedSeconds".into(), json!(60));
    rig.bus
        .publish(
            kotone_core::bus::Event::new("game.stopped", Caller::Kotone)
                .in_game("zzz")
                .with_data(stopped),
        )
        .unwrap();
    let at_stop = calls.load(Ordering::SeqCst);
    until("宽限里还查", || {
        (calls.load(Ordering::SeqCst) > at_stop).then_some(())
    })
    .await;
    // 适配清单的观察项每 30 秒（测试里 30 × 20 毫秒）查一次，宽限 1.5 秒：过了宽限以后再看 1 秒，不该再调
    tokio::time::sleep(Duration::from_millis(1600)).await;
    let after_grace = calls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(calls.load(Ordering::SeqCst), after_grace, "过了宽限不查");
    rig.host.shutdown().await;
    task.abort();
}

/// 第 4 步 9e-2（满负载偶发的根因）：换登记（第一次连上认出清单、换上适配清单，同一个 id 重新登记）拿掉旧登记以后、登记上新的
/// 以前调工具，以前直接回“「zzz-od」插件现在没连上（没在插件桥里登记上）”——`the_onedragon_adapter_runs_tools_any_time_and_watches_only_with_the_game`
/// 满负载下在“认出一条龙”之后紧接着调工具时挂过，玩家在那一刻调也会撞上。现在调的等换完再调。这里把换登记停在那一段里，每次都
/// 逼出这一段。
#[cfg(feature = "testing")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_during_reregistration_waits_for_it() {
    let rig = rig();
    let farm = Farm::new(None);
    let calls = farm.calls.clone();
    let (url, task) = serve_http(farm).await;
    let spec = ServerSpec::parse(&json!({"url": url})).unwrap();
    let server = Server::attach(&rig.host, "farm", Ok(spec), no_keys());
    let first = server.call("farm.farm.status", &json!({})).await.unwrap();
    assert!(first.structured_content.is_some());
    let (entered, in_gap) = tokio::sync::oneshot::channel::<()>();
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let switching = {
        let server = server.clone();
        tokio::spawn(async move {
            server
                .reregister_pausing(async move {
                    let _ = entered.send(());
                    let _ = released.await;
                })
                .await
        })
    };
    in_gap.await.unwrap();
    // 旧登记拿掉了、新的还没登记上：这时调
    let before = calls.load(Ordering::SeqCst);
    let calling = {
        let server = server.clone();
        tokio::spawn(async move { server.call("farm.farm.status", &json!({})).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !calling.is_finished(),
        "换登记的半路调：等换完，不回“没登记上”"
    );
    assert_eq!(calls.load(Ordering::SeqCst), before);
    release.send(()).unwrap();
    assert!(switching.await.unwrap(), "换了登记");
    let again = calling.await.unwrap().unwrap();
    assert!(again.structured_content.is_some());
    assert_eq!(calls.load(Ordering::SeqCst), before + 1);
    rig.host.shutdown().await;
    task.abort();
}

/// 9e-2 审查：开头那次等换登记时还没在换，连插件时换登记开始了（拿掉了旧登记）——连不上，等换完再连一次、调成。这里让调用停在
/// 开头那次等待之后（[`Server::pause_next_call`]），再把换登记停在拿掉以后、登记以前，每次都走到“连不上 → 等换完 → 再连”。
#[cfg(feature = "testing")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_that_meets_a_reregistration_while_connecting_waits_and_connects_again() {
    let rig = rig();
    let farm = Farm::new(None);
    let calls = farm.calls.clone();
    let (url, task) = serve_http(farm).await;
    let spec = ServerSpec::parse(&json!({"url": url})).unwrap();
    let server = Server::attach(&rig.host, "farm", Ok(spec), no_keys());
    let first = server.call("farm.farm.status", &json!({})).await.unwrap();
    assert!(first.structured_content.is_some());
    // 调用：过了开头那次等待以后停住
    let (at_gate, reached_gate) = tokio::sync::oneshot::channel::<()>();
    let (open_gate, gate_opened) = tokio::sync::oneshot::channel::<()>();
    server.pause_next_call(async move {
        let _ = at_gate.send(());
        let _ = gate_opened.await;
    });
    let before = calls.load(Ordering::SeqCst);
    let calling = {
        let server = server.clone();
        tokio::spawn(async move { server.call("farm.farm.status", &json!({})).await })
    };
    reached_gate.await.unwrap();
    // 换登记：拿掉旧登记以后停住
    let (entered, in_gap) = tokio::sync::oneshot::channel::<()>();
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let switching = {
        let server = server.clone();
        tokio::spawn(async move {
            server
                .reregister_pausing(async move {
                    let _ = entered.send(());
                    let _ = released.await;
                })
                .await
        })
    };
    in_gap.await.unwrap();
    assert_ne!(server.status(), Status::Connected, "旧登记拿掉了");
    // 放开调用：它去连，连不上（没登记），等换完
    open_gate.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !calling.is_finished(),
        "连的时候撞上换登记：等换完再连，不回“没连上”"
    );
    assert_eq!(calls.load(Ordering::SeqCst), before);
    release.send(()).unwrap();
    assert!(switching.await.unwrap(), "换了登记");
    let again = calling.await.unwrap().unwrap();
    assert!(again.structured_content.is_some());
    assert_eq!(calls.load(Ordering::SeqCst), before + 1);
    rig.host.shutdown().await;
    task.abort();
}

/// 观察项的保守做法：连续失败 5 次就停下（卡片上说），点“重试”重新查；同一个工具一轮只调一次；连的不是本机网址时间隔不低于 60 秒。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn watches_stop_after_five_failures_and_share_one_call_per_tool() {
    const TWO: &str = r#"{
      "manifest_version": 2, "kotone": ">=0.2", "bridge_api": 1,
      "id": "farm", "name": "农田", "version": "0.2.0", "activation": "always",
      "tools": [{"name": "farm.status", "description": "现在的状态", "effect": "read",
                 "visible_to": ["companion", "automation"]}],
      "events": [{"name": "farm.ripe", "label": "熟了", "schema": {"type": "object", "properties": {
                      "from": {"description": "之前"}, "to": {"description": "现在"}}}},
                 {"name": "farm.dry", "label": "干了", "schema": {"type": "object", "properties": {
                      "from": {"description": "之前"}, "to": {"description": "现在"}}}}],
      "watches": [{"event": "farm.ripe", "tool": "farm.status", "every_seconds": 5,
                   "compare": "changed", "field": "status", "to": ["ripe"]},
                  {"event": "farm.dry", "tool": "farm.status", "every_seconds": 5,
                   "compare": "changed", "field": "status", "to": ["dry"]}]
    }"#;
    let rig = rig();
    let farm = Farm::new(Some(TWO));
    let calls = farm.calls.clone();
    let (url, task) = serve_http(farm.clone()).await;
    let server = Server::attach(
        &rig.host,
        "farm",
        Ok(ServerSpec::parse(&json!({"url": url})).unwrap()),
        no_keys(),
    );
    server.set_trusted(true);
    server.connect(false).await.unwrap();
    until("换成完整走桥、查起来", || {
        (server.kind() == Kind::Bridge && calls.load(Ordering::SeqCst) >= 3).then_some(())
    })
    .await;
    // 两个观察项调同一个工具、同样的参数：一轮只调一次（各写一份状态）
    let state = rig.host.state_of("farm").unwrap();
    assert!(
        state[WATCH_STATE_KEY]["farm.ripe"].is_object()
            && state[WATCH_STATE_KEY]["farm.dry"].is_object()
    );
    let rounds_runs = rig.host.watch_runs("farm");
    assert_eq!(rounds_runs.len(), 2);
    let n = calls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let m = calls.load(Ordering::SeqCst);
    // 间隔 5 × 20 毫秒 = 100 毫秒：500 毫秒里大约 5 轮；两个观察项各调的话会是 10 次
    assert!(m - n <= 7, "一轮只调一次：{n} → {m}");
    // 工具一直出错：连续 5 次停下，卡片上说；点重试重新查
    farm.fail.store(true, Ordering::SeqCst);
    let stopped = until("连续失败停下", || server.watch_stopped()).await;
    assert!(stopped.1.contains("连续 5 次"), "{stopped:?}");
    assert_eq!(server.watches_view()[0]["status"]["state"], "stopped");
    let at_stop = calls.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(calls.load(Ordering::SeqCst), at_stop, "停下了不再调");
    farm.fail.store(false, Ordering::SeqCst);
    server.retry_watch("ripe");
    server.retry_watch("farm.dry");
    until("重试以后接着查", || {
        server.watch_stopped().is_none().then_some(())
    })
    .await;
    assert!(calls.load(Ordering::SeqCst) > at_stop);
    rig.host.shutdown().await;
    task.abort();
    // 连的不是本机的网址：间隔不低于 60 秒（插件页上的间隔照这个算；本机的照清单写的）
    let far_spec = ServerSpec::parse(&json!({"url": "https://far.example.com/mcp"})).unwrap();
    let far_dir = rig.host.plugin_dir("farm-far");
    std::fs::create_dir_all(&far_dir).unwrap();
    let manifest = TWO.replace("\"farm", "\"farm-far");
    std::fs::write(
        far_dir.join(CACHE_FILE),
        json!({"fingerprint": far_spec.fingerprint(), "tools": [], "manifest": manifest})
            .to_string(),
    )
    .unwrap();
    let far = Server::attach(&rig.host, "farm-far", Ok(far_spec), no_keys());
    assert_eq!(far.kind(), Kind::Bridge);
    let view = far.watches_view();
    assert_eq!(view[0]["intervalSeconds"], 60, "{view:?}");
    assert_eq!(view[0]["status"]["state"], "blocked", "没信任");
}

/// 没接桥的第三方（没有清单的普通 MCP、0.1 清单的）：握手里没有 `experimental.kotone`，发桥的请求一律被拒。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tools_only_servers_get_no_bridge() {
    let rig = rig();
    let farm = Farm::new(None);
    let (url, task) = serve_http(farm).await;
    let server = Server::attach(
        &rig.host,
        "plain-farm",
        Ok(ServerSpec::parse(&json!({"url": url})).unwrap()),
        no_keys(),
    );
    server.connect(false).await.unwrap();
    assert_eq!(server.kind(), Kind::Plain);
    let probe = server.call("plain-farm.probe", &json!({})).await.unwrap();
    let out = probe.structured_content.unwrap();
    assert_eq!(out["experimental"], false, "握手里没有 experimental.kotone");
    assert!(
        out["error"].as_str().unwrap().contains("没有接插件桥"),
        "{out}"
    );
    rig.host.shutdown().await;
    task.abort();
    // 0.1 的也一样（握手里没有 experimental.kotone：用 0.1-minimal 的老插件快照，它不发请求，只看登记的是只给工具）
    let rig = self::rig();
    let spec = ServerSpec::parse(&json!({
        "command": example("old_plugin_server").to_string_lossy(),
        "args": [fixture("old-plugins/0.1-minimal/snapshot.json").to_string_lossy()],
    }))
    .unwrap();
    let old = Server::attach(&rig.host, "farm", Ok(spec), no_keys());
    old.connect(false).await.unwrap();
    until("认出 0.1", || (old.kind() == Kind::Legacy).then_some(())).await;
    assert_eq!(rig.host.tools_only("farm"), Some(true));
    rig.host.shutdown().await;
}

/// 删插件清干净：装进来的包、记着的工具清单、经桥存的凭据（`plugin:<id>:*`）；`data/` 留着。同名再加时不会用到旧包。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_plugin_forgets_its_package_cache_and_bridge_secrets() {
    #[derive(Default)]
    struct Vault(Mutex<std::collections::BTreeMap<String, String>>);
    impl kotone_plugin::host::Services for Vault {
        fn secret_get(&self, key: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn secret_set(&self, key: &str, value: Option<&str>) -> Result<(), String> {
            let mut map = self.0.lock().unwrap();
            match value {
                Some(v) => map.insert(key.to_string(), v.to_string()),
                None => map.remove(key),
            };
            Ok(())
        }
    }
    let home = tempfile::tempdir().unwrap();
    let vault = Arc::new(Vault::default());
    let host = PluginHost::new(
        HostConfig::new(home.path(), "0.2.0-test"),
        vault.clone(),
        Arc::new(Bus::default()),
    );
    use kotone_plugin::host::Services;
    let dir = host.plugin_dir("packed");
    // 装进来的包（里面有清单和程序）、记着的工具清单、数据、经桥存过的凭据
    std::fs::create_dir_all(dir.join("package")).unwrap();
    std::fs::write(
        dir.join("package").join("plugin.toml"),
        "manifest_version = 2\nkotone = \">=0.2\"\nbridge_api = 1\nid = \"packed\"\nname = \"包\"\nversion = \"0.2.0\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("package").join("server.exe"), "x").unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("data").join("mine.txt"), "留着").unwrap();
    std::fs::write(dir.join(CACHE_FILE), "{}").unwrap();
    for name in ["token", "cookie"] {
        vault
            .secret_set(
                &kotone_plugin::host::secret_entry("packed", name),
                Some("v"),
            )
            .unwrap();
    }
    vault
        .secret_set(
            &kotone_plugin::host::secret_entry("other", "token"),
            Some("v"),
        )
        .unwrap();
    std::fs::write(
        dir.join(kotone_plugin::host::SECRET_NAMES_FILE),
        r#"["token", "cookie"]"#,
    )
    .unwrap();
    let spec = ServerSpec::parse(&json!({"command": "server.exe"})).unwrap();
    let server = Server::attach(&host, "packed", Ok(spec.clone()), no_keys());
    assert_eq!(
        server.manifest_view()["source"],
        "local",
        "装进来的包里的清单"
    );
    server.detach().await;
    server.purge();
    assert!(!dir.join("package").exists(), "包删了");
    assert!(!dir.join(CACHE_FILE).exists(), "工具清单删了");
    assert!(
        dir.join("data").join("mine.txt").is_file(),
        "data/ 留着（待玩家定）"
    );
    let left: Vec<String> = vault.0.lock().unwrap().keys().cloned().collect();
    assert_eq!(left, ["plugin:other:token"], "只删它自己的");
    // 同名再加：不会用到旧包里的清单和程序
    let again = Server::attach(&host, "packed", Ok(spec), no_keys());
    assert_eq!(again.manifest_view()["source"], "none");
    assert_eq!(again.kind(), Kind::Plain);
}

/// `detach` 以后，正在换登记的不会把它登记回去；旧的 Server 拿掉登记时不会拿掉同名新加的那一份。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detaching_wins_over_a_pending_switch_and_never_removes_a_newer_registration() {
    let rig = rig();
    let spec = ServerSpec::parse(&json!({
        "command": example("old_plugin_server").to_string_lossy(),
        "args": [fixture("fixtures/plain-mcp.json").to_string_lossy()],
    }))
    .unwrap();
    let old = Server::attach(&rig.host, "twin", Ok(spec.clone()), no_keys());
    assert!(!old.is_detached());
    let old_serial = rig.host.serial("twin").unwrap();
    old.detach().await;
    assert!(old.is_detached());
    assert!(rig.host.status("twin").is_none(), "拆掉了");
    // 同名新加一份；旧的再拆、再“换登记”都碰不到它
    let new = Server::attach(&rig.host, "twin", Ok(spec), no_keys());
    assert!(!new.is_detached());
    let new_serial = rig.host.serial("twin").unwrap();
    assert_ne!(old_serial, new_serial);
    old.detach().await;
    assert!(!rig.host.remove_registration("twin", old_serial).await);
    assert_eq!(rig.host.serial("twin"), Some(new_serial), "新的那份还在");
    // 旧的连上不了也不会登记回去（拆掉以后 connect 回错误）
    assert!(old.connect(false).await.is_err());
    assert_eq!(rig.host.serial("twin"), Some(new_serial));
    new.connect(false).await.unwrap();
    rig.host.shutdown().await;
}

/// 0.2 清单里只给自动化的工具（`visible_to = ["automation"]`）：自动化调得到，她看不到。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn automation_only_tools_are_not_for_the_companion() {
    const AUTO: &str = r#"{
      "manifest_version": 2, "kotone": ">=0.2", "bridge_api": 1,
      "id": "farm", "name": "农田", "version": "0.2.0",
      "tools": [{"name": "farm.status", "description": "现在的状态", "effect": "read",
                 "visible_to": ["automation"]}]
    }"#;
    let rig = rig();
    let (url, task) = serve_http(Farm::new(Some(AUTO))).await;
    let server = Server::attach(
        &rig.host,
        "farm",
        Ok(ServerSpec::parse(&json!({"url": url})).unwrap()),
        no_keys(),
    );
    server.connect(false).await.unwrap();
    until("完整走桥", || {
        (server.kind() == Kind::Bridge).then_some(())
    })
    .await;
    let tool = server
        .tool_list()
        .into_iter()
        .find(|t| t.name == "farm.status")
        .unwrap();
    assert!(!tool.companion, "她看不到");
    assert_eq!(
        tool.visibility,
        [kotone_plugin::host::third_party::tools::Visible::Model],
        "自动化调工具走给“模型”的那条路"
    );
    rig.host.shutdown().await;
    task.abort();
}

/// 0.1 时玩家自己写的 `manifest.json` 还留着、写了东西：插件页提示一句这些事件不再生效；空的不提示。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leftover_local_manifest_is_noticed() {
    let rig = rig();
    let dir = rig.host.plugin_dir("leftover");
    std::fs::create_dir_all(&dir).unwrap();
    let spec = ServerSpec::parse(&json!({"command": "x.exe"})).unwrap();
    let server = Server::attach(&rig.host, "leftover", Ok(spec), no_keys());
    assert_eq!(server.manifest_view()["staleLocal"], false);
    std::fs::write(dir.join("manifest.json"), "{}").unwrap();
    assert_eq!(server.manifest_view()["staleLocal"], false, "空的不算");
    std::fs::write(
        dir.join("manifest.json"),
        r#"{"events": [{"name": "mine", "label": "我加的"}]}"#,
    )
    .unwrap();
    assert_eq!(server.manifest_view()["staleLocal"], true);
}

/// 后登记的、等游戏的插件：它等的游戏已经开着（总线上看到过），登记时补上游戏、照开关起来；玩家关了的不起。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plugin_added_while_its_game_runs_starts() {
    struct Off;
    impl kotone_plugin::host::Services for Off {
        fn plugin_enabled(&self, _plugin: &str) -> bool {
            false
        }
    }
    for enabled in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let bus = Arc::new(Bus::default());
        let services: Arc<dyn kotone_plugin::host::Services> = if enabled {
            Arc::new(NoServices)
        } else {
            Arc::new(Off)
        };
        let host = PluginHost::new(
            HostConfig::new(home.path(), "0.2.0-test"),
            services,
            bus.clone(),
        );
        let _games = host.start(Vec::new).await;
        bus.publish(
            kotone_core::bus::Event::new("game.started", Caller::Kotone).in_game("hello-game"),
        )
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut manifest = kotone_plugin::Manifest::from_toml(hello::MANIFEST).unwrap();
        manifest.activation = Some(kotone_plugin::Activation::Table(
            kotone_plugin::ActivationTable {
                on_game: Some(vec!["hello-game".into()]),
                ..Default::default()
            },
        ));
        host.add(
            manifest,
            kotone_plugin::host::Launch::in_process(hello::server),
        )
        .unwrap();
        if enabled {
            until("游戏开着：登记了就起来", || {
                (host.status("hello").unwrap().status == kotone_plugin::host::Status::Running)
                    .then_some(())
            })
            .await;
        } else {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(
                host.status("hello").unwrap().status,
                kotone_plugin::host::Status::NotStarted,
                "玩家关了的不起"
            );
        }
        host.shutdown().await;
    }
}
