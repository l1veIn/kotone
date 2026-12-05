//! ADR 066 第 2 期验收（设置由清单声明）：真宿主（`host` 特性）装上 `hello`（清单里一个 `enum`、一个 `secret`、一个文字，
//! `[settings.test]`，设置格式第 2 版），进程内和独立进程各跑一遍：
//!
//! - 表单照清单出来（字段是 Kotone 的 `FieldSpec`，键 `plugin.hello.<短名>`）；
//! - `secret` 的值只进凭据库：`config.json`（外壳存设置的那个文件，这里照外壳的样子用 `kotone_core::settings::Settings` 写）、
//!   诊断（`PluginHost::diagnostics`，诊断包里的 `plugin-host.json`）、插件日志里都找不到；
//! - 存了以后插件收到 `settings_changed`，读到的是新值；
//! - `[settings.test]` 不过：什么都不存（设置、凭据都不动），插件也收不到 `settings_changed`；
//! - 设置格式升了版本：宿主启动插件时先迁、迁完才算起来了（存新版本在“运行中”之前）；
//! - 插件报凭据失效：表单上标出来，玩家重新填了就不标了。
#![cfg(feature = "host")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::bus::Bus;
use kotone_plugin::host::settings::{SaveError, SettingsChange, StoredSettings};
use kotone_plugin::host::{HostConfig, Launch, Limits, PluginHost, PluginStatus, Services, Status};
use kotone_plugin::Manifest;
use serde_json::{json, Value};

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

/// 外壳那样存设置：一份 `kotone_core::settings::Settings`，每次存都整份写进 `<home>/config.json`；凭据在内存里（测试的
/// 凭据库，不碰真实的 Keyring）。`timeline` 记下存设置和状态变化的先后。
/// 插件读凭据时（保存前测试的那一刻）顺手改一下设置：模拟保存期间别处改了 `plugins.<id>.settings`。
type OnSecretGet = Box<dyn FnOnce(&mut kotone_core::settings::Settings) + Send>;

struct Store {
    config: PathBuf,
    settings: Mutex<kotone_core::settings::Settings>,
    secrets: Mutex<BTreeMap<String, String>>,
    timeline: Mutex<Vec<String>>,
    on_secret_get: Mutex<Option<OnSecretGet>>,
    /// 写设置文件失败（磁盘满了之类）。
    fail_settings: std::sync::atomic::AtomicBool,
    /// 存凭据失败（凭据库读不了之类）。
    fail_secrets: std::sync::atomic::AtomicBool,
    /// 宿主叫外壳让哪几个插件的表单重新读（[`Services::settings_changed`]）。
    forms: Mutex<Vec<String>>,
    /// 读了几次凭据（读出明文）。
    gets: std::sync::atomic::AtomicUsize,
}

impl Store {
    fn new(home: &Path) -> Self {
        Self {
            config: home.join("config.json"),
            settings: Mutex::default(),
            secrets: Mutex::default(),
            timeline: Mutex::default(),
            on_secret_get: Mutex::default(),
            fail_settings: Default::default(),
            fail_secrets: Default::default(),
            forms: Mutex::default(),
            gets: Default::default(),
        }
    }

    fn gets(&self) -> usize {
        self.gets.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn stored(&self) -> StoredSettings {
        self.plugin_settings(hello::ID)
    }

    fn put(&self, version: u32, values: Value) {
        let mut settings = self.settings.lock().unwrap();
        let entry = settings.plugins.entry(hello::ID.into()).or_default();
        entry.settings = values.as_object().cloned().unwrap();
        entry.settings_version = version;
    }

    fn config_text(&self) -> String {
        std::fs::read_to_string(&self.config).unwrap_or_default()
    }

    fn timeline(&self) -> Vec<String> {
        self.timeline.lock().unwrap().clone()
    }
}

impl Services for Store {
    fn secret_get(&self, key: &str) -> Result<Option<String>, String> {
        self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(hook) = self.on_secret_get.lock().unwrap().take() {
            hook(&mut self.settings.lock().unwrap());
        }
        Ok(self.secrets.lock().unwrap().get(key).cloned())
    }

    fn secret_set(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        if self.fail_secrets.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("凭据库读不了".into());
        }
        let mut secrets = self.secrets.lock().unwrap();
        match value {
            Some(value) => secrets.insert(key.to_string(), value.to_string()),
            None => secrets.remove(key),
        };
        Ok(())
    }

    fn plugin_settings(&self, plugin: &str) -> StoredSettings {
        let settings = self.settings.lock().unwrap();
        settings
            .plugins
            .get(plugin)
            .map(|p| StoredSettings {
                version: p.settings_version,
                values: p.settings.clone(),
            })
            .unwrap_or_default()
    }

    fn save_plugin_settings(&self, plugin: &str, stored: &StoredSettings) -> Result<(), String> {
        if self.fail_settings.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("磁盘满了".into());
        }
        let mut settings = self.settings.lock().unwrap();
        let entry = settings.plugins.entry(plugin.to_string()).or_default();
        entry.settings = stored.values.clone();
        entry.settings_version = stored.version;
        let text = serde_json::to_string_pretty(&*settings).map_err(|e| e.to_string())?;
        std::fs::write(&self.config, text).map_err(|e| e.to_string())?;
        self.timeline
            .lock()
            .unwrap()
            .push(format!("save v{}", stored.version));
        Ok(())
    }

    fn settings_changed(&self, plugin: &str) {
        self.forms.lock().unwrap().push(plugin.to_string());
    }

    fn status_changed(&self, status: &PluginStatus) {
        self.timeline
            .lock()
            .unwrap()
            .push(format!("status {:?}", status.status));
    }
}

struct Rig {
    host: PluginHost,
    store: Arc<Store>,
    home: tempfile::TempDir,
}

fn rig_with(transport: Transport, prepare: impl FnOnce(&Store)) -> Rig {
    rig_manifest(transport, hello::MANIFEST, prepare)
}

/// 换一份清单装 hello（例如改成按游戏启动）。
fn rig_manifest(transport: Transport, manifest: &str, prepare: impl FnOnce(&Store)) -> Rig {
    let home = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::new(home.path()));
    prepare(&store);
    let mut config = HostConfig::new(home.path(), "0.2.0-test");
    config.limits = Limits {
        startup: Duration::from_secs(30),
        backoff: vec![Duration::from_millis(50); 3],
        shutdown_grace: Duration::from_secs(1),
        ..Limits::default()
    };
    let bus = Arc::new(Bus::default());
    let host = PluginHost::new(config, store.clone(), bus.clone());
    host.add(Manifest::from_toml(manifest).unwrap(), launch(transport))
        .unwrap();
    // hello.greet 发的事件要在事件目录里（外壳是 foundation::bus::refresh_catalog）
    let mut catalog = kotone_core::catalog::EventCatalog::generic();
    for entry in host.catalog_entries() {
        catalog.add(entry).unwrap();
    }
    bus.set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
    Rig { host, store, home }
}

fn rig(transport: Transport) -> Rig {
    rig_with(transport, |_| {})
}

impl Rig {
    async fn running(&self) {
        let _games = self.host.start(Vec::new).await;
        let start = Instant::now();
        while self.host.status(hello::ID).unwrap().status != Status::Running {
            assert!(start.elapsed() < Duration::from_secs(30), "起不来");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// 插件的日志（`<home>/plugins/hello/logs/` 下面所有文件连起来）。
    fn plugin_logs(&self) -> String {
        let dir = self
            .home
            .path()
            .join("plugins")
            .join(hello::ID)
            .join("logs");
        let mut text = String::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            text.push_str(&std::fs::read_to_string(entry.path()).unwrap_or_default());
        }
        text
    }

    /// 等插件把收到的“设置改了”记进状态。
    async fn settings_seen(&self) -> Option<Value> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Some(seen) = self
                .host
                .state_of(hello::ID)
                .and_then(|s| s.get("settings").cloned())
            {
                return Some(seen);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        None
    }
}

fn change(values: Value, secrets: &[(&str, Option<&str>)]) -> SettingsChange {
    SettingsChange {
        values: values.as_object().cloned().unwrap(),
        secrets: secrets
            .iter()
            .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
            .collect(),
    }
}

const SECRET: &str = "s3cret-口令-4242";

/// 表单照清单出来；`secret` 存进凭据库（`plugin:hello:token`），`config.json`、诊断、插件日志里都找不到。
async fn the_form_comes_from_the_manifest_and_the_secret_stays_out(transport: Transport) {
    let rig = rig(transport);
    let form = rig.host.settings_form(hello::ID).expect("hello 有设置");
    let keys: Vec<&str> = form.fields.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "plugin.hello.greeting",
            "plugin.hello.tone",
            "plugin.hello.token"
        ]
    );
    let tone = &form.fields[1];
    assert_eq!(tone.kind, kotone_core::config::FieldKind::Enum);
    assert_eq!(tone.options, ["随意", "正式"]);
    assert!(!tone.description.is_empty());
    assert_eq!(form.fields[2].kind, kotone_core::config::FieldKind::Secret);
    assert_eq!(form.fields[2].group.as_deref(), Some("account"));
    assert_eq!(form.groups[0].id, "account");
    assert_eq!(
        form.values,
        *json!({"greeting": "你好", "tone": "随意"})
            .as_object()
            .unwrap()
    );
    assert!(!form.secrets["token"].set);
    assert_eq!(form.test.as_deref(), Some("hello.check_token"));

    let saved = rig
        .host
        .save_settings(
            hello::ID,
            change(json!({"tone": "正式"}), &[("token", Some(SECRET))]),
        )
        .await
        .unwrap();
    assert_eq!(saved.values["tone"], "正式");
    assert!(saved.secrets["token"].set);
    // 凭据库里有
    assert_eq!(
        rig.store
            .secrets
            .lock()
            .unwrap()
            .get("plugin:hello:token")
            .map(String::as_str),
        Some(SECRET)
    );
    // config.json：存了语气、版本，没有口令
    let config = rig.store.config_text();
    assert!(
        config.contains("正式") && config.contains("\"settingsVersion\": 2"),
        "{config}"
    );
    assert!(!config.contains(SECRET), "{config}");
    let parsed: Value = serde_json::from_str(&config).unwrap();
    assert_eq!(
        parsed["plugins"]["hello"]["settings"],
        json!({"tone": "正式"}),
        "设置里只有语气，没有 token"
    );
    // 表单（给界面的）里也没有值
    assert!(!serde_json::to_string(&saved).unwrap().contains(SECRET));
    // 插件读得到（经凭据），用得上新的语气
    let out = rig
        .host
        .call_tool("hello.greet", json!({"name": "琴音"}))
        .await
        .unwrap();
    assert_eq!(out.text, "你好，琴音。");
    // 诊断（诊断包里的 plugin-host.json）、插件日志里都没有
    let diagnostics = rig.host.diagnostics(None).to_string();
    assert!(diagnostics.contains("hello"), "{diagnostics}");
    assert!(!diagnostics.contains(SECRET), "{diagnostics}");
    assert!(!rig.plugin_logs().contains(SECRET));
    rig.host.shutdown().await;
}
both!(the_form_comes_from_the_manifest_and_the_secret_stays_out);

/// 存了以后插件收到 `settings_changed`（改了哪几项），读到的是新值。
async fn settings_changed_reaches_the_plugin(transport: Transport) {
    let rig = rig(transport);
    rig.running().await;
    assert_eq!(rig.host.state_of(hello::ID), None);
    rig.host
        .save_settings(hello::ID, change(json!({"greeting": "嗨"}), &[]))
        .await
        .unwrap();
    let seen = rig
        .settings_seen()
        .await
        .expect("插件收到了 settings_changed");
    assert_eq!(
        seen,
        json!({"changed": ["greeting"], "greeting": "嗨", "tone": "随意"})
    );
    rig.host.shutdown().await;
}
both!(settings_changed_reaches_the_plugin);

/// `[settings.test]` 不过：回插件说的话，设置、凭据都不动，插件也收不到 `settings_changed`。
async fn a_failing_settings_test_saves_nothing(transport: Transport) {
    let rig = rig(transport);
    rig.running().await;
    let failed = rig
        .host
        .save_settings(
            hello::ID,
            change(json!({"tone": "正式"}), &[("token", Some("wrong"))]),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&failed, SaveError::Test { message } if message.contains("口令不对")),
        "{failed:?}"
    );
    assert_eq!(rig.store.config_text(), "", "什么都没存");
    assert!(rig.store.secrets.lock().unwrap().is_empty());
    assert_eq!(
        rig.host.settings_form(hello::ID).unwrap().values["tone"],
        "随意"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.host.state_of(hello::ID), None, "没发 settings_changed");
    // 换一个能用的就存上了
    rig.host
        .save_settings(
            hello::ID,
            change(json!({"tone": "正式"}), &[("token", Some("right"))]),
        )
        .await
        .unwrap();
    assert!(rig.store.config_text().contains("正式"));
    rig.host.shutdown().await;
}
both!(a_failing_settings_test_saves_nothing);

/// 设置格式第 1 版（布尔 `formal`）存着、清单是第 2 版：宿主启动 hello 时先发 migrate，迁完存成第 2 版，然后才“运行中”；
/// Kotone 自己记的（`trusted`）照旧留着。
async fn migrate_runs_before_the_plugin_starts(transport: Transport) {
    let rig = rig_with(transport, |store| {
        let mut settings = store.settings.lock().unwrap();
        let entry = settings.plugins.entry(hello::ID.into()).or_default();
        entry.settings = json!({"formal": true, "greeting": "嗨", "trusted": "指纹"})
            .as_object()
            .cloned()
            .unwrap();
        entry.settings_version = 1;
    });
    rig.running().await;
    let stored = rig.store.plugin_settings(hello::ID);
    assert_eq!(stored.version, 2);
    assert_eq!(
        stored.values,
        *json!({"tone": "正式", "greeting": "嗨", "trusted": "指纹"})
            .as_object()
            .unwrap()
    );
    let timeline = rig.store.timeline();
    let saved = timeline
        .iter()
        .position(|t| t == "save v2")
        .expect("迁完存了");
    let running = timeline
        .iter()
        .position(|t| t == "status Running")
        .expect("起来了");
    assert!(saved < running, "先迁再起：{timeline:?}");
    let out = rig
        .host
        .call_tool("hello.greet", json!({"name": "琴音"}))
        .await
        .unwrap();
    assert_eq!(out.text, "嗨，琴音。");
    // 再起一次不再迁
    rig.host.restart(hello::ID).await.unwrap();
    assert_eq!(
        rig.store
            .timeline()
            .iter()
            .filter(|t| *t == "save v2")
            .count(),
        1
    );
    rig.host.shutdown().await;
}
both!(migrate_runs_before_the_plugin_starts);

/// 插件报凭据失效（`kotone/settings.invalid`）：表单上标出来（插件页显示“重新登录”）；玩家重新填了就不标了。
async fn an_invalid_secret_asks_to_log_in_again(transport: Transport) {
    let rig = rig_with(transport, |store| {
        store
            .secrets
            .lock()
            .unwrap()
            .insert("plugin:hello:token".into(), "expired".into());
    });
    rig.running().await;
    let out = rig
        .host
        .call_tool("hello.check_token", json!({}))
        .await
        .unwrap();
    assert!(out.is_error);
    let form = rig.host.settings_form(hello::ID).unwrap();
    assert!(form.secrets["token"].set);
    assert_eq!(form.secrets["token"].invalid.as_deref(), Some("口令过期了"));
    let saved = rig
        .host
        .save_settings(hello::ID, change(json!({}), &[("token", Some("fresh"))]))
        .await
        .unwrap();
    assert_eq!(saved.secrets["token"].invalid, None);
    rig.host.shutdown().await;
}
both!(an_invalid_secret_asks_to_log_in_again);

/// 不对的值、不是设置的名字、`secret` 当普通值存：都不收，什么都不存。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_values_are_refused() {
    let rig = rig(Transport::InProcess);
    for bad in [
        change(json!({"tone": "大声"}), &[]),
        change(json!({"nope": 1}), &[]),
        change(json!({"token": "x"}), &[]),
        change(json!({}), &[("tone", Some("x"))]),
    ] {
        let failed = rig.host.save_settings(hello::ID, bad).await.unwrap_err();
        assert!(matches!(failed, SaveError::Invalid { .. }), "{failed:?}");
    }
    assert_eq!(rig.store.config_text(), "");
    rig.host.shutdown().await;
}

/// 审查第 1 条：存着的是第 1 版、插件还没起（一直开着的，起得来），这时存一次表单——先起插件、迁格式，再把这次改的合上去：
/// 迁出来的 `tone` 还在，版本是第 2 版，不会把旧格式的值直接标成新版本。
async fn saving_migrates_first(transport: Transport) {
    let rig = rig_with(transport, |store| {
        store.put(
            1,
            json!({"formal": true, "greeting": "嗨", "trusted": "指纹"}),
        );
    });
    assert_eq!(
        rig.host.status(hello::ID).unwrap().status,
        Status::NotStarted
    );
    let saved = rig
        .host
        .save_settings(hello::ID, change(json!({"greeting": "哈"}), &[]))
        .await
        .unwrap();
    assert!(!saved.untested);
    let stored = rig.store.stored();
    assert_eq!(stored.version, 2);
    assert_eq!(
        stored.values,
        *json!({"tone": "正式", "greeting": "哈", "trusted": "指纹"})
            .as_object()
            .unwrap()
    );
    assert_eq!(saved.values["tone"], "正式");
    rig.host.shutdown().await;
}
both!(saving_migrates_first);

/// 把 hello 改成按游戏启动（只等假游戏 hello-game）。
const ON_GAME: &str = "activation = { on_game = [\"hello-game\"] }";

/// 审查第 1、2 条：插件这时起不来（按游戏启动、游戏没开）：不为了测试、迁格式去起它；直接存（表单标 `untested`），
/// 存着的版本号不动；游戏开了插件起来时照常迁。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_on_game_plugin_without_its_game_saves_untested_and_migrates_later() {
    let manifest = hello::MANIFEST.replace("activation = \"always\"", ON_GAME);
    assert_ne!(manifest, hello::MANIFEST);
    let rig = rig_manifest(Transport::InProcess, &manifest, |store| {
        store.put(
            1,
            json!({"formal": true, "greeting": "嗨", "trusted": "指纹"}),
        );
    });
    let _games = rig.host.start(Vec::new).await;
    assert_eq!(
        rig.host.status(hello::ID).unwrap().status,
        Status::NotStarted
    );
    // 口令 wrong 在测试里过不了，但这次没试：存下了，标 untested
    let saved = rig
        .host
        .save_settings(
            hello::ID,
            change(json!({"greeting": "哈"}), &[("token", Some("wrong"))]),
        )
        .await
        .unwrap();
    assert!(saved.untested);
    assert!(saved.secrets["token"].set);
    assert_eq!(
        rig.host.status(hello::ID).unwrap().status,
        Status::NotStarted,
        "没为了存设置去起它"
    );
    let stored = rig.store.stored();
    assert_eq!(stored.version, 1, "没迁成，版本号不动");
    assert_eq!(
        stored.values,
        *json!({"formal": true, "greeting": "哈", "trusted": "指纹"})
            .as_object()
            .unwrap()
    );
    // 表单序列化里带着 untested（界面据此说“没法先试，已经存下”）
    assert_eq!(serde_json::to_value(&saved).unwrap()["untested"], true);
    // 游戏开了：插件起来，先迁
    drop(_games);
    let _games = rig.host.start(|| vec!["hello-game".to_string()]).await;
    let start = Instant::now();
    while rig.host.status(hello::ID).unwrap().status != Status::Running {
        assert!(start.elapsed() < Duration::from_secs(30), "游戏开了没起来");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let stored = rig.store.stored();
    assert_eq!(stored.version, 2);
    assert_eq!(
        stored.values,
        *json!({"tone": "正式", "greeting": "哈", "trusted": "指纹"})
            .as_object()
            .unwrap()
    );
    rig.host.shutdown().await;
}

/// ADR 073 第 3 期审查第 1 条：按原样写回（`restore_settings`，`config.set` 存到一半失败往回退用）不跑保存前测试——这时候测试
/// 就是过不了（存着的口令是 `wrong`，照插件页那条路存会被拦下）也写得回去；写回以后插件照样收到 `settings_changed`（值真变了的
/// 那几个），插件页开着的表单也重新读。
async fn restoring_skips_the_settings_test(transport: Transport) {
    let rig = rig_with(transport, |store| {
        store.put(2, json!({"tone": "正式", "greeting": "嗨"}));
        store
            .secrets
            .lock()
            .unwrap()
            .insert("plugin:hello:token".into(), "wrong".into());
    });
    rig.running().await;
    // 照插件页那条路：测试不过
    let failed = rig
        .host
        .save_settings(hello::ID, change(json!({"tone": "随意"}), &[]))
        .await
        .unwrap_err();
    assert!(matches!(failed, SaveError::Test { .. }), "{failed:?}");
    assert_eq!(rig.host.state_of(hello::ID), None, "没发 settings_changed");
    // 按原样写回：不跑测试，写得进去
    let mut back = rig.host.stored_settings(hello::ID);
    assert_eq!(back.version, 2);
    back.values.remove("tone");
    rig.host.restore_settings(hello::ID, back).await.unwrap();
    assert_eq!(
        rig.store.stored(),
        StoredSettings {
            version: 2,
            values: json!({"greeting": "嗨"}).as_object().cloned().unwrap(),
        }
    );
    let seen = rig
        .settings_seen()
        .await
        .expect("插件收到了 settings_changed");
    assert_eq!(
        seen,
        json!({"changed": ["tone"], "greeting": "嗨", "tone": "随意"})
    );
    assert_eq!(*rig.store.forms.lock().unwrap(), [hello::ID]);
    assert_eq!(
        rig.store.secrets.lock().unwrap()["plugin:hello:token"],
        "wrong",
        "凭据不碰"
    );
    rig.host.shutdown().await;
}
both!(restoring_skips_the_settings_test);

/// 审查第 3 条：写回时重新读最新的 `plugins.<id>.settings`，只合进这次改的：保存期间（保存前测试那一刻）别处改了 `trusted`，
/// 不会被冲掉。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saving_merges_into_the_latest_settings() {
    let rig = rig_with(Transport::InProcess, |store| {
        store.put(2, json!({"trusted": "旧指纹"}));
        store
            .secrets
            .lock()
            .unwrap()
            .insert("plugin:hello:token".into(), "ok".into());
    });
    rig.running().await;
    // hello.check_token 读口令的那一刻，别处把信任换了
    *rig.store.on_secret_get.lock().unwrap() = Some(Box::new(|settings| {
        let entry = settings.plugins.get_mut(hello::ID).unwrap();
        entry.settings.insert("trusted".into(), json!("新指纹"));
    }));
    rig.host
        .save_settings(hello::ID, change(json!({"tone": "正式"}), &[]))
        .await
        .unwrap();
    assert!(
        rig.store.on_secret_get.lock().unwrap().is_none(),
        "测试那一刻读了口令"
    );
    assert_eq!(
        rig.store.stored().values,
        *json!({"trusted": "新指纹", "tone": "正式"})
            .as_object()
            .unwrap()
    );
    rig.host.shutdown().await;
}

/// 审查第 4 条：凭据失效只算这一次运行报的，插件重启以后清掉（要插件再报）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_secrets_are_forgotten_when_the_plugin_restarts() {
    let rig = rig_with(Transport::InProcess, |store| {
        store
            .secrets
            .lock()
            .unwrap()
            .insert("plugin:hello:token".into(), "expired".into());
    });
    rig.running().await;
    rig.host
        .call_tool("hello.check_token", json!({}))
        .await
        .unwrap();
    assert!(rig.host.settings_form(hello::ID).unwrap().secrets["token"]
        .invalid
        .is_some());
    rig.host.restart(hello::ID).await.unwrap();
    assert_eq!(
        rig.host.settings_form(hello::ID).unwrap().secrets["token"].invalid,
        None
    );
    rig.host.shutdown().await;
}

/// 审查第 7 条：先写设置文件，再存凭据。写设置失败：凭据不碰；存凭据失败：设置恢复原样。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_are_written_before_secrets_and_rolled_back() {
    use std::sync::atomic::Ordering;
    let rig = rig_with(Transport::InProcess, |store| {
        store.put(2, json!({"greeting": "嗨", "trusted": "指纹"}));
        store
            .secrets
            .lock()
            .unwrap()
            .insert("plugin:hello:token".into(), "旧口令".into());
    });
    rig.running().await;
    let before = rig.store.stored();
    let attempt = || change(json!({"tone": "正式"}), &[("token", Some("新口令"))]);

    // 写设置失败：凭据还是旧的
    rig.store.fail_settings.store(true, Ordering::SeqCst);
    let failed = rig
        .host
        .save_settings(hello::ID, attempt())
        .await
        .unwrap_err();
    assert!(matches!(failed, SaveError::Store { .. }), "{failed:?}");
    assert_eq!(
        rig.store
            .secrets
            .lock()
            .unwrap()
            .get("plugin:hello:token")
            .map(String::as_str),
        Some("旧口令")
    );
    assert_eq!(rig.store.stored(), before);
    rig.store.fail_settings.store(false, Ordering::SeqCst);

    // 存凭据失败：设置恢复原样
    rig.store.fail_secrets.store(true, Ordering::SeqCst);
    let failed = rig
        .host
        .save_settings(hello::ID, attempt())
        .await
        .unwrap_err();
    assert!(matches!(failed, SaveError::Store { .. }), "{failed:?}");
    assert_eq!(rig.store.stored(), before, "设置恢复原样");
    assert_eq!(
        rig.store
            .secrets
            .lock()
            .unwrap()
            .get("plugin:hello:token")
            .map(String::as_str),
        Some("旧口令")
    );
    rig.store.fail_secrets.store(false, Ordering::SeqCst);

    // 都好了就存上
    rig.host.save_settings(hello::ID, attempt()).await.unwrap();
    assert_eq!(rig.store.stored().values["tone"], "正式");
    rig.host.shutdown().await;
}

/// 审查第 6 条：`settings_form("hello")` 序列化出来的样子和样本一样；Playwright 的 `plugin-settings-form.spec.ts` 读同一份
/// 样本（`examples/hello/settings-form.json`），不手抄。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hello_form_matches_the_sample() {
    let rig = rig(Transport::InProcess);
    let form = serde_json::to_value(rig.host.settings_form(hello::ID).unwrap()).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/hello/settings-form.json");
    let sample: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        form,
        sample,
        "样本过时了：照下面这份更新 {}\n{}",
        path.display(),
        serde_json::to_string_pretty(&form).unwrap()
    );
    rig.host.shutdown().await;
}

/// ADR 073 第 3 期：配置目录拿到的插件设置和表单是同一份字段（键 `plugin.hello.<短名>`，位置是插件页的「设置」）；凭据库里存着的
/// `secret` 只交出键，没有值。
async fn the_config_catalog_gets_the_form_fields(transport: Transport) {
    let rig = rig(transport);
    rig.running().await;
    let form = rig.host.settings_form(hello::ID).unwrap();
    let entries = rig.host.config_entries();
    let keys: Vec<&str> = entries.iter().map(|e| e.key()).collect();
    let form_keys: Vec<&str> = form.fields.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, form_keys);
    assert!(entries
        .iter()
        .all(|e| e.page.as_deref() == Some("插件 → 你好 → 设置")));
    assert_eq!(
        entries.iter().map(|e| &e.spec).collect::<Vec<_>>(),
        form.fields.iter().collect::<Vec<_>>()
    );
    assert!(rig.host.secrets_set().is_empty());
    rig.host
        .save_settings(hello::ID, change(json!({}), &[("token", Some(SECRET))]))
        .await
        .unwrap();
    let set = rig.host.secrets_set();
    assert_eq!(set, ["plugin.hello.token"]);
    assert!(!format!("{set:?}").contains(SECRET));
    rig.host.shutdown().await;
}
both!(the_config_catalog_gets_the_form_fields);

/// ADR 073 第 3 期审查第 4 条：宿主记着哪些 `secret` 存着，配置目录、表单问“存了没有”不再每次读明文：第一次问到读一次，之后经
/// 宿主存、删（表单保存、插件经桥存、删插件时 `forget_secrets`）跟着改。
async fn the_host_remembers_which_secrets_are_set(transport: Transport) {
    let rig = rig_with(transport, |store| {
        store
            .secrets
            .lock()
            .unwrap()
            .insert("plugin:hello:token".into(), "ok".into());
    });
    rig.running().await;
    let first = rig.store.gets();
    assert_eq!(rig.host.secrets_set(), ["plugin.hello.token"]);
    let read = rig.store.gets();
    assert!(read - first <= 1, "第一次问到最多读一次");
    for _ in 0..3 {
        assert_eq!(rig.host.secrets_set(), ["plugin.hello.token"]);
        assert!(rig.host.settings_form(hello::ID).unwrap().secrets["token"].set);
    }
    assert_eq!(rig.store.gets(), read, "之后不再读");
    // 表单里删掉：跟着改
    rig.host
        .save_settings(hello::ID, change(json!({}), &[("token", None)]))
        .await
        .unwrap();
    let after_delete = rig.store.gets();
    assert!(rig.host.secrets_set().is_empty());
    assert!(!rig.host.settings_form(hello::ID).unwrap().secrets["token"].set);
    // 表单里存上：跟着改
    rig.host
        .save_settings(hello::ID, change(json!({}), &[("token", Some(SECRET))]))
        .await
        .unwrap();
    let after_save = rig.store.gets();
    assert_eq!(rig.host.secrets_set(), ["plugin.hello.token"]);
    assert_eq!(rig.store.gets(), after_save, "问存没存没读");
    assert!(after_save >= after_delete);
    // 删插件时删掉它的凭据：跟着改
    assert_eq!(rig.host.forget_secrets(hello::ID), 1);
    assert!(rig.store.secrets.lock().unwrap().is_empty());
    let after_forget = rig.store.gets();
    assert!(rig.host.secrets_set().is_empty());
    assert_eq!(rig.store.gets(), after_forget);
    // 存凭据失败：拿不准，下次问到重新读
    rig.store
        .fail_secrets
        .store(true, std::sync::atomic::Ordering::SeqCst);
    rig.host
        .save_settings(hello::ID, change(json!({}), &[("token", Some(SECRET))]))
        .await
        .unwrap_err();
    rig.store
        .fail_secrets
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let before_ask = rig.store.gets();
    assert!(rig.host.secrets_set().is_empty());
    assert_eq!(rig.store.gets(), before_ask + 1, "拿不准的重新读了一次");
    rig.host.shutdown().await;
}
both!(the_host_remembers_which_secrets_are_set);

// ---------------------------------------------------------------- 收尾小修 11f：自带自动化开关通知

/// 等插件把收到的自带自动化开关记进状态，等到是 `want` 为止（`hello` 的 `on_automations_changed`）。
async fn switches_seen(rig: &Rig, want: &Value) -> Option<Value> {
    let start = Instant::now();
    let mut last = None;
    while start.elapsed() < Duration::from_secs(5) {
        last = rig
            .host
            .state_of(hello::ID)
            .and_then(|s| s.get("automations").cloned());
        if last.as_ref() == Some(want) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    last
}

fn switches(pairs: &[(&str, bool)]) -> BTreeMap<String, bool> {
    pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

/// 外壳先交了开关、插件后起来：接上桥时收到一份全量；之后一条变了再收到一份全量；交一样的什么都不发（返回 false）；
/// 插件停了再起来，又收到宿主记着的最新那份。
async fn automation_switches_reach_the_plugin_at_start_and_on_change(transport: Transport) {
    let rig = rig(transport);
    assert_eq!(rig.host.automation_switches(hello::ID), None);
    let first = switches(&[("greet-aloud", true), ("greet-card", true)]);
    assert!(rig.host.set_automation_switches(hello::ID, first.clone()));
    rig.running().await;
    let want = json!({"greet-aloud": true, "greet-card": true});
    assert_eq!(
        switches_seen(&rig, &want).await,
        Some(want),
        "接上桥时给一份全量"
    );

    let second = switches(&[("greet-aloud", true), ("greet-card", false)]);
    assert!(rig.host.set_automation_switches(hello::ID, second.clone()));
    let want = json!({"greet-aloud": true, "greet-card": false});
    assert_eq!(switches_seen(&rig, &want).await, Some(want.clone()));
    assert!(
        !rig.host.set_automation_switches(hello::ID, second.clone()),
        "一样的不再发"
    );
    assert_eq!(rig.host.automation_switches(hello::ID), Some(second));

    // 停了以后变了：不发（没在跑），记着；再起来时给最新的
    rig.host.stop(hello::ID).await;
    let third = switches(&[("greet-aloud", false), ("greet-card", false)]);
    assert!(rig.host.set_automation_switches(hello::ID, third));
    rig.host.restart(hello::ID).await.unwrap();
    rig.running().await;
    let want = json!({"greet-aloud": false, "greet-card": false});
    assert_eq!(switches_seen(&rig, &want).await, Some(want));
    // 工具照旧能用
    let out = rig
        .host
        .call_tool("hello.greet", json!({"name": "琴音"}))
        .await
        .unwrap();
    assert!(!out.is_error, "{out:?}");
    rig.host.shutdown().await;
}
both!(automation_switches_reach_the_plugin_at_start_and_on_change);

/// 宿主还不知道（外壳没交过）：起来时不发，插件照旧（当都开着）。
async fn no_switches_no_notification(transport: Transport) {
    let rig = rig(transport);
    rig.running().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        rig.host
            .state_of(hello::ID)
            .and_then(|s| s.get("automations").cloned()),
        None
    );
    rig.host.shutdown().await;
}
both!(no_switches_no_notification);
