//! 第 4 步 8c 的插件桥小扩展在真宿主里（进程内 = Kotone 自己带的；第三方按独立进程登记，不起它）：
//!
//! - 页面素材经桥读（`[ui] assets`、`PluginHost::read_asset`）：路径、扩展名、大小、类型照 `kotone_plugin::assets` 查；
//! - 选人阶段经客户端发的方法（`[[methods]]` 的 `windows` / `needs`）：宿主照开关带上用不了的原因；
//! - 下载本地文字识别模型（`kotone/ocr.download_local`）：只给内置插件，下好、没下成回得对（假下载）。
#![cfg(feature = "host")]

use std::sync::{Arc, Mutex};

use kotone_core::output::method::{Scene, GAME_CHAT_SEND};
use kotone_plugin::assets::{Asset, MAX_ASSET_BYTES};
use kotone_plugin::bridge::LocalOcr;
use kotone_plugin::host::{CancellationToken, HostConfig, Launch, PluginHost, Services};
use kotone_plugin::sdk::{BoxFuture, Context, PluginServer, ToolError, ToolOutput};
use kotone_plugin::Manifest;
use serde_json::{json, Value};

const MANIFEST: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "ext"
name = "扩展测试"
version = "0.1.0"
activation = "on_demand"

[[tools]]
name = "ext.chat_send"
description = "经客户端发"
effect = "game"
visible_to = []

[[tools]]
name = "ext.download_ocr"
description = "下本地文字识别模型，把结果或错误交回去"
effect = "local"
visible_to = ["automation"]

[[methods]]
name = "ext.client"
entry = "game_chat.send"
games = ["farmsim"]
scene = "champSelect"
tool = "ext.chat_send"
windows = ["FarmClient.exe"]
needs = ["client"]

[[pages]]
uri = "ui://ext/main"
title = "扩展"

[[sources]]
id = "client"
name = "读客户端"
description = "测试用"

[ui]
assets = true
"#;

/// 外壳那一侧：可以关的插件和数据开关，假的“下载本地文字识别模型”。
#[derive(Default)]
struct Shell {
    plugin_off: Mutex<bool>,
    sources_off: Mutex<Vec<String>>,
    /// None = 下好了；Some(原因) = 没下成
    download_fails: Mutex<Option<String>>,
    downloaded: Mutex<bool>,
    downloads: Mutex<usize>,
    /// 权限表不让的（能力名 → 原因）；问过的能力名记下来。
    denied: Mutex<Option<(String, String)>>,
    permits: Mutex<Vec<String>>,
    /// 别的模型正在下载（下载名额被占着）。
    busy: Mutex<bool>,
    /// 下载一直不完，等宿主不等了（插件停了）：看到宿主不等了记一下。
    hang: Mutex<bool>,
    gave_up: Arc<std::sync::atomic::AtomicBool>,
    /// 外壳的回调回来读宿主（真外壳就是这样：数据开关的默认值在清单里、热词问 `host.builtin(id)`）：`source_enabled`、
    /// `plugin_enabled`、`player_started` 都回来读一下，宿主拿着登记表的锁问外壳就会卡死（第 4 步 8c 评审）。
    host: std::sync::OnceLock<PluginHost>,
}

impl Shell {
    fn read_back(&self, plugin: &str) {
        if let Some(host) = self.host.get() {
            assert!(host.manifest(plugin).is_some());
            assert!(!host.ids().is_empty());
        }
    }
}

impl Services for Shell {
    fn plugin_enabled(&self, plugin: &str) -> bool {
        self.read_back(plugin);
        !*self.plugin_off.lock().unwrap()
    }
    fn player_started(&self, plugin: &str) -> bool {
        self.read_back(plugin);
        false
    }
    fn source_enabled(&self, plugin: &str, source: &str) -> bool {
        self.read_back(plugin);
        !self.sources_off.lock().unwrap().iter().any(|s| s == source)
    }
    fn permit_read(&self, _plugin: &str, capability: &str) -> Result<(), String> {
        self.permits.lock().unwrap().push(capability.to_string());
        match &*self.denied.lock().unwrap() {
            Some((name, why)) if name == capability => Err(why.clone()),
            _ => Ok(()),
        }
    }
    fn model_download_busy(&self) -> bool {
        *self.busy.lock().unwrap()
    }
    fn local_ocr(&self, _plugin: &str) -> LocalOcr {
        if *self.downloaded.lock().unwrap() {
            LocalOcr::Ready {
                model: "ppocr".into(),
                name: "本地识别".into(),
            }
        } else {
            LocalOcr::Missing {
                model: "ppocr".into(),
                name: "本地识别".into(),
                bytes: 100,
            }
        }
    }
    fn download_local_ocr(
        &self,
        _plugin: &str,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<(), String>> {
        *self.downloads.lock().unwrap() += 1;
        if *self.hang.lock().unwrap() {
            let gave_up = self.gave_up.clone();
            return Box::pin(async move {
                cancel.cancelled().await;
                gave_up.store(true, std::sync::atomic::Ordering::SeqCst);
                Err("插件停了，不等了".into())
            });
        }
        let outcome = match self.download_fails.lock().unwrap().clone() {
            Some(why) => Err(why),
            None => {
                *self.downloaded.lock().unwrap() = true;
                Ok(())
            }
        };
        Box::pin(async move { outcome })
    }
}

/// 插件被问到的素材路径。
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// 一段 png 文件头开头的“图片”（内容要和扩展名对得上）。
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake";

async fn download_ocr(ctx: Context, _args: Value) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::json(
        match ctx.bridge().download_local_ocr().await {
            Ok(state) => json!({"ok": state}),
            Err(e) => json!({"error": e.kind.map(|k| k.name()), "message": e.message}),
        },
    ))
}

fn server() -> PluginServer {
    PluginServer::from_toml(MANIFEST)
        .unwrap()
        .app("ui://ext/main", "<img src=\"assets/a.png\">")
        .tool("ext.chat_send", |_ctx: Context, _args| async move {
            Ok(ToolOutput::text("发了"))
        })
        .tool("ext.download_ocr", download_ocr)
        .assets(|_bridge, path: String| async move {
            ASKED.lock().unwrap().push(path.clone());
            let png = |bytes: Vec<u8>| Asset {
                mime_type: "image/png".into(),
                bytes,
            };
            match path.as_str() {
                "a.png" => Some(png(PNG.to_vec())),
                "icons/b.svg" => Some(Asset {
                    mime_type: "image/svg+xml".into(),
                    bytes: b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
                }),
                "big.png" => Some(png(vec![0; MAX_ASSET_BYTES + 1])),
                "edge.png" => {
                    let mut bytes = PNG.to_vec();
                    bytes.resize(MAX_ASSET_BYTES, 7);
                    Some(png(bytes))
                }
                // 第 4 步 8c 评审：内容也要和扩展名对得上
                "fake.png" => Some(png(b"<html><script>alert(1)</script></html>".to_vec())),
                "evil.svg" => Some(Asset {
                    mime_type: "image/svg+xml".into(),
                    bytes: b"<svg><image href=\"https://example.com/x.png\"/></svg>".to_vec(),
                }),
                "lie.png" => Some(Asset {
                    mime_type: "text/html".into(),
                    bytes: b"<script>".to_vec(),
                }),
                _ => None,
            }
        })
}

fn host(shell: Arc<Shell>) -> (PluginHost, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let host = PluginHost::new(
        HostConfig::new(home.path(), "0.2.0-test"),
        shell,
        Arc::new(kotone_core::bus::Bus::default()),
    );
    host.add(
        Manifest::from_toml(MANIFEST).unwrap(),
        Launch::in_process(server),
    )
    .unwrap();
    (host, home)
}

/// 素材经桥读：认的扩展名、不超过上限的照插件给的回（类型照扩展名）；`..`、绝对路径、反斜杠、不认的扩展名在宿主那里就拦掉，
/// 不问插件；超过上限、类型和扩展名对不上、插件说没有的读不到；插件被关了不读。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn assets_are_read_from_built_in_plugins_within_the_limits() {
    let shell = Arc::new(Shell::default());
    let (host, _home) = host(shell.clone());
    let a = host.read_asset("ext", "a.png").await.unwrap();
    assert_eq!(a.mime_type, "image/png");
    assert_eq!(a.bytes, PNG);
    let svg = host.read_asset("ext", "icons/b.svg").await.unwrap();
    assert_eq!(svg.mime_type, "image/svg+xml");
    let edge = host.read_asset("ext", "edge.png").await.unwrap();
    assert_eq!(edge.bytes.len(), MAX_ASSET_BYTES, "正好 8 MiB 的照给");
    ASKED.lock().unwrap().clear();
    for bad in [
        "../a.png",
        "icons/../../a.png",
        "/a.png",
        "C:/a.png",
        "C:\\a.png",
        "a.png?x=1",
        "a.html",
        "a.exe",
        "a",
        "",
    ] {
        let err = host.read_asset("ext", bad).await.unwrap_err();
        assert!(err.to_string().contains("素材"), "{bad}: {err}");
    }
    assert!(ASKED.lock().unwrap().is_empty(), "不合规矩的路径不交给插件");
    for refused in ["big.png", "lie.png", "none.png", "fake.png", "evil.svg"] {
        assert!(host.read_asset("ext", refused).await.is_err(), "{refused}");
    }
    *shell.plugin_off.lock().unwrap() = true;
    let err = host.read_asset("ext", "a.png").await.unwrap_err();
    assert!(err.to_string().contains("关了"), "{err}");
    host.shutdown().await;
}

/// 第三方插件：清单写了 `[ui] assets` 或者 `windows` 装不上；没写的读不了素材（不起它）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn third_party_plugins_get_no_assets_and_no_client_windows() {
    let (host, _home) = host(Arc::new(Shell::default()));
    let third = |text: &str| {
        Manifest::from_toml(
            &text
                .replace("id = \"ext\"", "id = \"other\"")
                .replace("\"ext.", "\"other.")
                .replace("ui://ext/", "ui://other/"),
        )
        .unwrap()
    };
    let err = host
        .add(third(MANIFEST), Launch::stdio("other.exe", Vec::new()))
        .unwrap_err();
    assert!(
        err.contains("ui.assets") && err.contains("windows"),
        "{err}"
    );
    let plain = MANIFEST
        .replace("[ui]\nassets = true\n", "")
        .replace("windows = [\"FarmClient.exe\"]\nneeds = [\"client\"]\n", "");
    host.add(third(&plain), Launch::stdio("other.exe", Vec::new()))
        .unwrap();
    let err = host.read_asset("other", "a.png").await.unwrap_err();
    assert!(err.to_string().contains("内置插件"), "{err}");
    host.shutdown().await;
}

/// 登记了窗口的选人阶段方法：照清单带上窗口；要的数据开关关着、插件被关了照样登记，带着原因（挑方法时不算它，入口照“开关关着”
/// 回）；都开着时没有原因。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_window_methods_carry_why_they_are_off() {
    let shell = Arc::new(Shell::default());
    let (host, _home) = host(shell.clone());
    // 外壳看数据开关时回来读宿主（拿着宿主的锁问它会卡死）
    let _ = shell.host.set(host.clone());
    let client = |host: &PluginHost| {
        host.methods()
            .into_iter()
            .find(|m| m.id == "ext/client")
            .expect("登记着")
    };
    let method = client(&host);
    assert_eq!(method.entry, GAME_CHAT_SEND);
    assert_eq!(method.scene, Some(Scene::ChampSelect));
    assert_eq!(method.tool.as_deref(), Some("ext.chat_send"));
    assert_eq!(method.games, ["farmsim"]);
    assert_eq!(method.windows, ["FarmClient.exe"]);
    assert!(method.covers_window("farmclient.EXE"));
    assert_eq!(method.off, None);
    shell.sources_off.lock().unwrap().push("client".into());
    assert_eq!(
        client(&host).off.as_deref(),
        Some("扩展测试插件的“读客户端”关着")
    );
    *shell.plugin_off.lock().unwrap() = true;
    assert_eq!(client(&host).off.as_deref(), Some("扩展测试插件关着"));
    assert_eq!(host.methods().len(), 1, "关着的插件只留带窗口的方法");
    // 玩家停了它
    *shell.plugin_off.lock().unwrap() = false;
    shell.sources_off.lock().unwrap().clear();
    host.stop("ext").await;
    assert_eq!(client(&host).off.as_deref(), Some("扩展测试插件没在运行"));
    host.shutdown().await;
}

/// 下载本地文字识别模型：内置插件下好了回 ready（假下载），没下成回 unavailable、原因写着；插件被关了回 denied，不下。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_local_ocr_download_reports_what_happened() {
    let shell = Arc::new(Shell::default());
    *shell.download_fails.lock().unwrap() = Some("磁盘满了".into());
    let (host, _home) = host(shell.clone());
    let call = || async {
        host.call_tool("ext.download_ocr", json!({}))
            .await
            .unwrap()
            .structured
            .unwrap()
    };
    let out = call().await;
    assert_eq!(out["error"], "unavailable", "{out}");
    assert!(
        out["message"].as_str().unwrap().contains("磁盘满了"),
        "{out}"
    );
    *shell.download_fails.lock().unwrap() = None;
    let out = call().await;
    assert_eq!(out["ok"]["state"], "ready", "{out}");
    assert_eq!(out["ok"]["model"], "ppocr", "{out}");
    assert_eq!(*shell.downloads.lock().unwrap(), 2);
    *shell.plugin_off.lock().unwrap() = true;
    let out = call().await;
    assert_eq!(out["error"], "denied", "{out}");
    assert_eq!(*shell.downloads.lock().unwrap(), 2, "关着的不下");
    host.shutdown().await;
}

/// 第 4 步 8c 评审：下载本地文字识别模型照权限表里 `models.download` 那一条判（不让的回 denied，不下）；别的模型正在下载
/// 回 busy（不下、不排队）；下着的时候插件停了，宿主不等了（交给外壳的取消令牌作废）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_local_ocr_download_asks_the_permission_table_and_says_when_busy() {
    use std::sync::atomic::Ordering;
    let shell = Arc::new(Shell::default());
    let (host, _home) = host(shell.clone());
    let call = |host: PluginHost| async move {
        host.call_tool("ext.download_ocr", json!({}))
            .await
            .unwrap()
            .structured
            .unwrap()
    };
    *shell.denied.lock().unwrap() = Some(("models.download".into(), "当前是只读模式".into()));
    let out = call(host.clone()).await;
    assert_eq!(out["error"], "denied", "{out}");
    assert!(
        out["message"].as_str().unwrap().contains("只读模式"),
        "{out}"
    );
    assert_eq!(*shell.permits.lock().unwrap(), ["models.download"]);
    assert_eq!(*shell.downloads.lock().unwrap(), 0, "不让的不下");

    *shell.denied.lock().unwrap() = None;
    *shell.busy.lock().unwrap() = true;
    let out = call(host.clone()).await;
    assert_eq!(out["error"], "busy", "{out}");
    assert!(
        out["message"].as_str().unwrap().contains("正在下载"),
        "{out}"
    );
    assert_eq!(*shell.downloads.lock().unwrap(), 0, "忙的时候不下");

    // 下着的时候插件停了：宿主不等了
    *shell.busy.lock().unwrap() = false;
    *shell.hang.lock().unwrap() = true;
    let pending = {
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.call_tool("ext.download_ocr", json!({})).await;
        })
    };
    for _ in 0..200 {
        if *shell.downloads.lock().unwrap() == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(*shell.downloads.lock().unwrap(), 1);
    assert!(!shell.gave_up.load(Ordering::SeqCst));
    host.stop("ext").await;
    for _ in 0..200 {
        if shell.gave_up.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        shell.gave_up.load(Ordering::SeqCst),
        "插件停了，宿主还在等下载"
    );
    pending.abort();
    host.shutdown().await;
}

/// 第 4 步 8c 评审：宿主问外壳（`plugin_enabled`、`player_started`、`source_enabled`）、调外面给的回调（热词的 `allow`）时
/// 不拿着登记表的锁——外壳会回来读宿主。拿着锁问的话这里会卡死。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_callbacks_can_read_back_into_the_host() {
    let shell = Arc::new(Shell::default());
    let (host, _home) = host(shell.clone());
    assert!(shell.host.set(host.clone()).is_ok());
    let check = async {
        // 起来（`start` 里看“一直开着”的插件开没开）、登记的方法（看开关）、避让区、热词（`allow` 回来问宿主）、停下
        let _tap = host.start(Vec::new).await;
        assert!(host.read_asset("ext", "a.png").await.is_ok());
        assert_eq!(host.methods().len(), 1);
        assert!(host.avoid_zones().is_empty());
        let words = host
            .hotwords("farmsim", |id| host.builtin(id) == Some(true))
            .await;
        assert!(words.is_empty(), "这个插件没声明 [hotwords]");
        assert_eq!(host.stop_methods("测试按了停下").notified, 1);
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), check)
        .await
        .expect("宿主拿着锁问外壳：卡住了");
    host.shutdown().await;
}
