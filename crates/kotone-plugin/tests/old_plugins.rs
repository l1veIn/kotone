//! 兼容测试：“老插件”（插件标准 0.1：ADR 047 D4 第 7 条；0.1 标准见 git tag docs-before-reset 的 docs/plugin-standard.md）。
//! ADR 065 第 5 期起测的是**“提示升级”**：0.1 清单的插件工具照常能用，事件和观察项不加载，插件页写“这个插件要升级到新标准”。
//!
//! **规矩**
//!
//! 1. `tests/old-plugins/<名字>/snapshot.json` 是插件**原样**的回答（握手、`tools/list`、`resources/read`、工具调用的结果），
//!    `expected.json` 是那时候宿主该有的样子。**这些快照不许为了让测试过而改**（它们代表已经发出去的插件）：测试红了，是宿主
//!    改坏了：改宿主，不改快照。新宿主下没有意义的字段，改测试的读法、不改快照文件：`expected.json` 的 `events` 是 0.1 时
//!    观察项发出的事件，现在用来核对“这些事件升级以前收不到”；`unknown` / `problems` 是 0.1 宿主读清单的提示，新宿主不再读 0.1
//!    清单的细节，不看了。
//! 2. 每个标准版本一份最小插件（`0.1-minimal/`，手写，照 0.1 标准文档的例子），加真实插件的快照（`steam-snapshot/`：
//!    `l1veIn/kotone-plugin-steam` 0.1，出处和提交写在快照的 `about` 里）。只录假数据，不录玩家的东西。
//!
//! 每份老插件过三关：宿主读清单认出是 0.1（要升级）→ 在新宿主里以第三方方式起（假服务器 `examples/old_plugin_server.rs` 照快照
//! 回答）：插件页提示升级、工具能用、事件不进目录也不上总线 → `plugin validate --run`（[`probe`]）报 0.1 要升级、工具能用。
#![cfg(feature = "host")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_core::bus::{Bus, Filter};
use kotone_plugin::bundle::Level;
use kotone_plugin::host::third_party::{manifest, probe, Given, Kind, Server, ServerSpec, Status};
use kotone_plugin::host::{HostConfig, Limits, NoServices, PluginHost};
use serde_json::{json, Value};

/// `target/debug/examples/old_plugin_server.exe`（`cargo test -p kotone-plugin` 会先编译 examples）。
fn server_exe() -> PathBuf {
    let name = format!("old_plugin_server{}", std::env::consts::EXE_SUFFIX);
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

async fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "等太久了：{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}：{e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}：{e}", path.display()))
}

/// 全部老插件（`tests/old-plugins/` 下每个目录一份）。
fn old_plugins() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("old-plugins");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("snapshot.json").is_file())
        .collect();
    dirs.sort();
    dirs
}

/// `expected.json` 里那时候观察项发出的事件（`<插件 id>.<名字>`）。
fn expected_events(expected: &Value) -> Vec<String> {
    expected["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["type"].as_str().map(str::to_string))
        .collect()
}

/// 第一关：服务器给的清单原文读出来是 0.1（要升级），0.1 时登记的事件都在“升级以后才收得到”里。
fn manifest_is_old(name: &str, id: &str, snapshot: &Value, expected: &Value) {
    let text = snapshot["reads"][kotone_plugin::MANIFEST_URI][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{name}：快照里没有 kotone://manifest 的原文"));
    let Given::Legacy(legacy) = manifest::read(text, false) else {
        panic!("{name}：0.1 的清单要认成老的（提示升级）")
    };
    assert_eq!(legacy.standard, "0.1", "{name}");
    let names: Vec<String> = legacy
        .events
        .iter()
        .map(|e| format!("{id}.{}", e.name))
        .collect();
    for event in expected_events(expected) {
        assert!(
            names.contains(&event),
            "{name}：{event} 要在 0.1 登记的事件里"
        );
    }
}

/// 第二关：在新宿主里以第三方方式起，工具能用、插件页提示升级、事件不加载。
async fn tools_work_and_upgrade_is_shown(
    name: &str,
    id: &str,
    snapshot: &Value,
    expected: &Value,
    spec: ServerSpec,
) {
    let home = tempfile::tempdir().unwrap();
    let bus = Arc::new(Bus::default());
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits = Limits {
        startup: Duration::from_secs(30),
        shutdown_grace: Duration::from_secs(1),
        watch_second: Duration::from_millis(1),
        watch_floor: Duration::from_millis(20),
        ..Limits::default()
    };
    let host = PluginHost::new(config, Arc::new(NoServices), bus.clone());
    let (tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
    let _tap = bus.tap(
        Filter::all(),
        Box::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    let server = Server::attach(&host, id, Ok(spec), Arc::new(|_: &str| None));
    server.connect(false).await.unwrap();
    until(&format!("{name}：连上、读到清单"), || {
        (server.kind() == Kind::Legacy).then_some(())
    })
    .await;
    assert_eq!(server.status(), Status::Connected, "{name}");
    assert!(server.needs_upgrade(), "{name}");
    assert_eq!(server.describe()["needsUpgrade"], true, "{name}");
    let view = server.manifest_view();
    assert_eq!(view["needsUpgrade"], true, "{name}");
    assert_eq!(view["manifest"]["events"], json!([]), "{name}：事件不加载");
    assert_eq!(
        view["manifest"]["watches"],
        json!([]),
        "{name}：观察项不加载"
    );
    assert!(server.watches_view().is_empty(), "{name}");
    // 工具照常能用：名字是 <id>.<原名>
    let listed: Vec<String> = server.tool_list().into_iter().map(|t| t.name).collect();
    for tool in snapshot["tools"].as_array().unwrap() {
        let full = format!("{id}.{}", tool["name"].as_str().unwrap());
        assert!(listed.contains(&full), "{name}：{full} 不在 {listed:?}");
    }
    for call in snapshot["calls"].as_array().unwrap() {
        let tool = format!("{id}.{}", call["tool"].as_str().unwrap());
        let arguments = call.get("arguments").cloned().unwrap_or(json!({}));
        let result = server.call(&tool, &arguments).await.unwrap();
        let want = &call["results"][0];
        assert_eq!(
            result.structured_content.as_ref(),
            want.get("structuredContent"),
            "{name}：{tool} 的结果和快照一样"
        );
    }
    // 事件：不进目录、不上总线
    let types: Vec<String> = host
        .catalog_entries()
        .into_iter()
        .map(|e| e.spec.kind)
        .collect();
    for event in expected_events(expected) {
        assert!(!types.contains(&event), "{name}：{event} 不该进事件目录");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(event) = seen.try_recv() {
        assert_ne!(
            event.source,
            kotone_core::catalog::Caller::plugin(id),
            "{name}：0.1 插件不发事件"
        );
    }
    assert_eq!(host.state_of(id), None, "{name}：没有观察项、不写状态");
    host.shutdown().await;
}

/// 第三关：`plugin validate --run`（同一份宿主代码）报 0.1 要升级（✗），工具能用（✓）。
async fn validate_run_reports_the_upgrade(name: &str, id: &str, spec: ServerSpec) {
    let report = probe::run(&probe::Options {
        id: Some(id.to_string()),
        spec,
        secret: Arc::new(|_: &str| None),
        kotone_version: "0.2.0-test".into(),
    })
    .await;
    let lines: Vec<(Level, String)> = report
        .sections
        .iter()
        .flat_map(|s| s.lines.iter().map(|l| (l.level, l.text.clone())))
        .collect();
    assert!(
        lines
            .iter()
            .any(|(level, text)| *level == Level::Fail && text.contains("要升级到新标准")),
        "{name}：{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|(level, text)| *level == Level::Ok && text.contains("个工具")),
        "{name}：{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|(level, text)| *level == Level::Ok && text.contains("连上了")),
        "{name}：{lines:?}"
    );
    assert_eq!(report.exit_code(false), 1, "{name}：0.1 的要先升级");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn old_plugins_keep_their_tools_and_are_told_to_upgrade() {
    let dirs = old_plugins();
    let names: Vec<String> = dirs
        .iter()
        .map(|d| d.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    for required in ["0.1-minimal", "steam-snapshot"] {
        assert!(
            names.iter().any(|n| n == required),
            "少了老插件 {required}：{names:?}"
        );
    }
    let exe = server_exe();
    for (dir, name) in dirs.iter().zip(&names) {
        let snapshot = read_json(&dir.join("snapshot.json"));
        let expected = read_json(&dir.join("expected.json"));
        let id = expected["plugin"].as_str().unwrap_or("plugin").to_string();
        manifest_is_old(name, &id, &snapshot, &expected);
        let spec = ServerSpec::parse(&json!({
            "command": exe.to_string_lossy(),
            "args": [dir.join("snapshot.json").to_string_lossy()],
        }))
        .unwrap();
        tools_work_and_upgrade_is_shown(name, &id, &snapshot, &expected, spec.clone()).await;
        validate_run_reports_the_upgrade(name, &id, spec).await;
    }
}
