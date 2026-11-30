//! 第三方插件的宿主那一半（MCP 方案第 2 期；插件本身在 `kotone-remote-plugin`）：
//!
//! - **插件表加锁、运行时加入**：内置的还是编译进来的静态表（`plugins::registry`），第三方的在这里，
//!   读 `KOTONE_HOME/mcp.json` 时对一遍（配置没变的留着、连接不断；变了的、删掉的断开）。
//!   `plugins::owner`、`offers`、`list`、`call` 两张表一起看。
//! - **给第三方的宿主更窄**（[`RemoteHost`]，ADR 038“不做”、ADR 039 D3）：只有开关、自己的设置（信任记在这里）、
//!   凭据库（`<插件 id>:<名字>`）和后台任务；替玩家说话、出声、截图识别、本地文字识别的下载、网页窗口、推送（ADR 043）、
//!   改设置都用 `Host` 的默认实现（一律拒绝）。
//! - **不进工具服务**（方案第七节第 2 条，隐私）：工具服务、`kotone.exe mcp` 只列内置插件的工具和资源
//!   （`plugins::service_specs`、`plugin_apps::list` 只看静态表），外部 Agent 调它们被拒（`plugins::call`）。
//! - id 不能和内置插件、本体工具的前缀撞（`<id>.<工具>` 要唯一）：撞了的、写法不对的那一项**不进插件表**
//!   （进了的话 `is_remote("lol")` 就成真，真的英雄联盟插件会拿到第三方那份窄的宿主；审查后改的，2026-11-25），
//!   另列成“有问题的配置”（[`status`]），插件页上说清原因。`mcp.json` 读不出来时也在那里说一句。
//! - 配置变了（指纹不同）或删掉了：“总是允许”的规则（`agent.permissions.rules` 里 `<id>.*`）跟着清掉，
//!   和信任一样不留给换上来的那份配置（[`forget_rules`]）。
//! - **Kotone 清单**（插件标准 0.1，`kotone_remote_plugin::manifest`）：插件卡片要的 [`describe`] 带上生效的清单、
//!   从哪来、不认识的字段和问题；`games` 进插件的 `Manifest`（游戏页靠它）。清单是连上以后才到的：服务器给的
//!   清单变了（[`watch_manifest`]）或者玩家点“重新读 mcp.json”时，`games` 对不上的插件换一个（同一个连接，
//!   `RemotePlugin::refreshed`）。
//! - **观察项和第三方事件**（ADR 047 D5，`kotone_remote_plugin::watch`）：插件定时调只读工具、比较，产生的事件经
//!   [`RemoteHost`] 的 `game_event` 发到事件总线上（只收清单里登记过的，[`accepts_event`]；ADR 057，
//!   `games::publish_third_party`：不进她看的最近几件事、不推送、不进对局复盘），来源是这个插件。
//!   插件页“事件”一块的开关、确认、重试、玩家自己加的观察项是这里的命令（`remote_watch_*`）；开着哪些游戏由游戏中心告诉它。
//!   事件目录（自动化保存校验、界面的选择）里的第三方事件由 [`catalog_entries`] 给。

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

use kotone_core::catalog::{CatalogEntry, EventSpec};
use kotone_core::games::Observation;
use kotone_plugin_api::{BoxFuture, Host, Offer, Plugin};
use kotone_remote_plugin::manifest::{Effective, Source};
use kotone_remote_plugin::{McpFile, RemotePlugin, ServerSpec};
use serde_json::{json, Map, Value};
use tauri::AppHandle;

fn table() -> &'static RwLock<Vec<Arc<RemotePlugin>>> {
    static TABLE: OnceLock<RwLock<Vec<Arc<RemotePlugin>>>> = OnceLock::new();
    TABLE.get_or_init(RwLock::default)
}

/// `mcp.json` 里没加进来的项（名字和 Kotone 的撞了、不能当 id）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    /// `mcp.json` 里的键。
    pub id: String,
    /// `taken`（和内置插件、本体的工具撞了，或者是 Kotone 自己用的名字）、`invalid`（不能当插件 id）。
    pub kind: &'static str,
    /// 后端的原话。
    pub error: String,
}

/// 上一次读 `mcp.json` 的结果：读不出来的原因（读不出来时插件表不动）、没加进来的项。
#[derive(Debug, Clone, Default)]
struct FileState {
    error: Option<String>,
    problems: Vec<Problem>,
}

fn file_state() -> &'static RwLock<FileState> {
    static STATE: OnceLock<RwLock<FileState>> = OnceLock::new();
    STATE.get_or_init(RwLock::default)
}

/// 插件页要的：`mcp.json` 在哪、读不出来的原因、没加进来的项（`mcp_servers_status`）。
pub fn status() -> Value {
    let state = file_state().read().unwrap().clone();
    json!({
        "path": mcp_path().display().to_string(),
        "fileError": state.error,
        "problems": state.problems,
    })
}

/// 现在的第三方插件（`mcp.json` 里的顺序）。
pub fn plugins() -> Vec<Arc<RemotePlugin>> {
    table().read().unwrap().clone()
}

/// 同上，当成一般的插件。
pub fn as_plugins() -> Vec<Arc<dyn Plugin>> {
    plugins()
        .into_iter()
        .map(|p| p as Arc<dyn Plugin>)
        .collect()
}

pub fn find(id: &str) -> Option<Arc<RemotePlugin>> {
    plugins().into_iter().find(|p| p.manifest().id == id)
}

/// 内置插件的 id（编译进来的静态表）。
fn builtin(id: &str) -> bool {
    super::plugins::registry()
        .iter()
        .any(|p| p.manifest().id == id)
}

/// 这个 id 是第三方插件。**先看内置表**：内置插件的 id 永远不算第三方（插件表本来就不收撞名的，这里再挡一道）。
pub fn is_remote(id: &str) -> bool {
    !builtin(id) && find(id).is_some()
}

/// `KOTONE_HOME/mcp.json`。
pub fn mcp_path() -> PathBuf {
    McpFile::path(&kotone_core::settings::kotone_dir())
}

fn data_dir(id: &str) -> PathBuf {
    kotone_core::settings::kotone_dir().join("plugins").join(id)
}

/// 本体和内置插件已经用了的名字：内置插件的 id、全部工具名的第一段（`settings`、`game`、`lol`、`voice_chat`……）。
/// 内置插件的 id 里这一版没编进来、但要重写回来的（插件 id 发布后不能改，第三方不能占用内置插件的前缀）。
const RESERVED_BUILTIN_IDS: &[&str] = &["voice-input"];

fn builtin_names() -> &'static HashSet<String> {
    static NAMES: OnceLock<HashSet<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names = HashSet::new();
        let mut add = |tool: &str| {
            names.insert(tool.split('.').next().unwrap_or(tool).to_string());
        };
        // 能力目录里的（工具服务的、地基的、她的、本体的，ADR 058；出口都关着的电脑操作原语不算，[`catalog_names`]）
        for name in catalog_names(crate::foundation::catalog::catalog().entries()) {
            add(name);
        }
        for plugin in super::plugins::registry() {
            add(&plugin.manifest().id);
            for tool in plugin.tools() {
                add(&tool.name);
            }
        }
        // 暂时删掉、要重写回来的内置插件（语音输入，ADR 056 第 2 期删、ADR 070 重写）：名字照旧留给它
        for id in RESERVED_BUILTIN_IDS {
            add(id);
        }
        names
    })
}

/// 能力目录里占名字的那些：出口都关着的电脑操作原语（ADR 060 的 `input.*` / `screen.*`，只是 Lua 函数的登记）不占——
/// 哪天给某个出口开了再保留。（`input`、`screen` 这两个前缀本来就被 `input.check`、`screen.capture` 占着。）
fn catalog_names(entries: &[kotone_core::catalog::Capability]) -> impl Iterator<Item = &str> {
    entries
        .iter()
        .filter(|c| !closed_primitive(c))
        .map(|c| c.name.as_str())
}

/// 出口都关着的电脑操作原语（[`Route::Computer`](kotone_core::catalog::Route::Computer)，ADR 060）：只是 Lua 函数的登记，
/// 不占第三方插件的名字。
fn closed_primitive(capability: &kotone_core::catalog::Capability) -> bool {
    capability.route == kotone_core::catalog::Route::Computer
        && capability.exits == kotone_core::catalog::Exits::NONE
}

/// 本体登记的事件的范围（`game`、`automation`、`user`、`model`、`hearing`……，ADR 057）：第三方插件的事件是
/// `<插件 id>.<名字>`，**新加**的插件用这些 id 会和本体的事撞名、混进 `model.*` 这种前缀里（[`check_new_id`]）。
fn event_scopes() -> &'static HashSet<String> {
    static SCOPES: OnceLock<HashSet<String>> = OnceLock::new();
    SCOPES.get_or_init(|| {
        kotone_core::catalog::EventCatalog::generic()
            .entries()
            .iter()
            .filter_map(|e| e.spec.kind.split('.').next())
            .map(str::to_string)
            .collect()
    })
}

/// 已经在 `mcp.json` 里的 id 能不能读进来（写法、和本体 / 内置插件撞不撞）。不看已有的第三方插件，也不看本体事件的
/// 范围（ADR 057 以前加的、正好叫 `voice` 的插件照旧能用，只是和本体撞名的那种事件不登记，[`catalog_entries`]）。
pub fn check_existing_id(id: &str) -> Result<(), String> {
    kotone_remote_plugin::check_id(id)?;
    if builtin_names().contains(id) {
        return Err(format!(
            "名字“{id}”和 Kotone 里已有的插件或工具撞了，换一个"
        ));
    }
    Ok(())
}

/// 这个 id 能不能给**新加**的第三方插件用：[`check_existing_id`] 之外，也不能是本体事件的范围（[`event_scopes`]）。
/// 不看已有的第三方插件。
pub fn check_new_id(id: &str) -> Result<(), String> {
    check_existing_id(id)?;
    if event_scopes().contains(id) {
        return Err(format!("名字“{id}”是 Kotone 自己的事件用的，换一个"));
    }
    Ok(())
}

/// 是不是本体登记的事件（`game.*`、`automation.*`、`voice.heard`……）：第三方插件登记了同名的，那一种不进目录、
/// 报了也不收（只说一次）。
fn body_event(kind: &str) -> bool {
    static BODY: OnceLock<HashSet<String>> = OnceLock::new();
    BODY.get_or_init(|| {
        kotone_core::catalog::EventCatalog::generic()
            .entries()
            .iter()
            .map(|e| e.spec.kind.clone())
            .collect()
    })
    .contains(kind)
}

/// 第三方插件登记的事和本体的撞名了：这一种跳过，日志里说一次。
fn skip_body_event(plugin: &str, kind: &str) -> bool {
    if !body_event(kind) {
        return false;
    }
    static SAID: OnceLock<std::sync::Mutex<HashSet<String>>> = OnceLock::new();
    if SAID
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(kind.to_string())
    {
        kotone_core::log::log(&format!(
            "第三方插件 {plugin} 登记的事件 {kind} 和 Kotone 自己的撞名了，这一种不登记、不收；别的照常"
        ));
    }
    true
}

/// 第三方插件拿到的那份宿主能力（更窄，见模块说明）。
struct RemoteHost {
    app: AppHandle,
    id: String,
}

fn settings(app: &AppHandle) -> kotone_core::settings::Settings {
    use tauri::Manager;
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone()
}

/// 凭据库里的名字：`<插件 id>:<名字>`（和内置插件一样）。
fn secret_id(id: &str, name: &str) -> String {
    format!("{id}:{name}")
}

pub fn secret(id: &str, name: &str) -> Option<String> {
    use kotone_core::connection::SecretStore;
    kotone_ai::secrets::KeyringSecretStore
        .get(&secret_id(id, name))
        .ok()
        .flatten()
}

pub fn set_secret(id: &str, name: &str, value: &str) -> Result<(), String> {
    use kotone_core::connection::SecretStore;
    kotone_ai::secrets::KeyringSecretStore.set(&secret_id(id, name), value)
}

pub fn delete_secret(id: &str, name: &str) {
    use kotone_core::connection::SecretStore;
    let _ = kotone_ai::secrets::KeyringSecretStore.delete(&secret_id(id, name));
}

impl Host for RemoteHost {
    fn plugin(&self) -> &str {
        &self.id
    }

    fn enabled(&self) -> bool {
        settings(&self.app).plugin_enabled(&self.id, true)
    }

    /// 第三方插件没有数据开关。
    fn source_enabled(&self, _source: &str) -> bool {
        false
    }

    fn app_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    fn settings(&self) -> Value {
        settings(&self.app)
            .plugins
            .get(&self.id)
            .map(|p| Value::Object(p.settings.clone()))
            .unwrap_or_else(|| json!({}))
    }

    fn data_dir(&self) -> PathBuf {
        data_dir(&self.id)
    }

    fn spawn(&self, task: BoxFuture<'static, ()>) {
        tauri::async_runtime::spawn(task);
    }

    /// 不给第三方看别的进程。
    fn process_ids(&self, _exe: &str) -> Vec<u32> {
        Vec::new()
    }

    fn process_command_line(&self, _pid: u32) -> Option<String> {
        None
    }

    /// 不给第三方报游戏的阶段（以后要给也是单向门，先不开）。
    fn game_observe(&self, _game: &str, _observation: Observation) {}

    fn game_claim(&self, _game: &str, _claimed: bool) {}

    /// 观察项产生的事（ADR 047 D5）：只收它清单里登记过的 `<插件 id>.<名字>`，来源一律记成这个插件，发到总线上
    /// （ADR 057，`games::publish_third_party`；不进她看的最近几件事）。游戏没开也收（`games` 为空的插件、游戏刚退出的宽限期）。
    fn game_event(
        &self,
        game: &str,
        kind: &str,
        _source: &str,
        data: Map<String, Value>,
        _game_time: Option<f64>,
    ) {
        let Some(plugin) = find(&self.id).filter(|_| !builtin(&self.id)) else {
            return;
        };
        if !accepts_event(&plugin.kotone_manifest(), &self.id, kind)
            || skip_body_event(&self.id, kind)
        {
            kotone_core::log::log(&format!(
                "第三方插件 {} 报了没登记的事件 {kind}，没收",
                self.id
            ));
            return;
        }
        crate::plugins::game_library::games::publish_third_party(&self.id, game, kind, data);
    }

    fn secret(&self, name: &str) -> Option<String> {
        secret(&self.id, name)
    }

    fn set_secret(&self, name: &str, value: &str) -> Result<(), String> {
        set_secret(&self.id, name, value)
    }

    fn delete_secret(&self, name: &str) {
        delete_secret(&self.id, name)
    }
}

/// 第三方插件报的这件事是它清单里登记过的（`<插件 id>.<名字>`，照内置插件的 `declares_event`）。
pub fn accepts_event(effective: &Effective, id: &str, kind: &str) -> bool {
    kind.strip_prefix(id)
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|name| effective.manifest.events.iter().any(|e| e.name == name))
}

/// 事件目录里的第三方事件（ADR 047 D5）：每个第三方插件清单里登记的事件，`<插件 id>.<名字>`，挂在清单的 `games` 上
/// （空 = 不挂在哪个游戏上）。第三方插件没有适配器，范围就是插件 id（和语音输入一样，ADR 043 D10）。
/// 现在为什么不会发生（插件关着、观察项没打开、要重新确认、没信任、没有观察项）照 `Watcher::event_off`。
pub fn catalog_entries(settings: &kotone_core::settings::Settings) -> Vec<CatalogEntry> {
    plugins()
        .iter()
        .flat_map(|plugin| {
            let id = plugin.manifest().id.clone();
            let effective = plugin.kotone_manifest();
            let enabled = settings.plugin_enabled(&id, true);
            let plugin_settings = settings
                .plugins
                .get(&id)
                .map(|p| Value::Object(p.settings.clone()))
                .unwrap_or_else(|| json!({}));
            effective
                .manifest
                .events
                .iter()
                .filter(|event| {
                    !skip_body_event(
                        &id,
                        &kotone_remote_plugin::manifest::event_type(&id, &event.name),
                    )
                })
                .map(|event| {
                    let off = plugin
                        .watcher()
                        .event_off(&plugin_settings, enabled, &event.name);
                    catalog_entry(&id, &effective.manifest, event, off)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// 第三方插件登记的一个事件在事件目录里的样子：`<插件 id>.<名字>`；`changed` 型观察项总带的 `from` / `to` 补上说明
/// （[`kotone_remote_plugin::manifest::KotoneManifest::event_data`]，总线在开发模式下按这份 Schema 查）。
fn catalog_entry(
    id: &str,
    manifest: &kotone_remote_plugin::manifest::KotoneManifest,
    event: &kotone_remote_plugin::manifest::EventDecl,
    off: Option<String>,
) -> CatalogEntry {
    CatalogEntry {
        spec: EventSpec {
            kind: kotone_remote_plugin::manifest::event_type(id, &event.name),
            label: event.label.clone(),
            data: manifest.event_data(event),
            needs: Vec::new(),
            // 第三方插件给的东西一律不可信（它的工具结果也是）：交给她时包成数据（ADR 057 第 4 期）
            untrusted: true,
            external: true,
        },
        adapter: id.to_string(),
        plugin: Some((id.to_string(), id.to_string())),
        games: manifest.games.clone(),
        off,
        version: kotone_core::catalog::FIRST_VERSION,
        // ADR 057 第 2 期：外部 Agent 也读得到第三方插件的事
        external: true,
        triggers: true,
    }
}

/// 第三方插件的宿主。
pub fn host(app: &AppHandle, id: &str) -> Arc<dyn Host> {
    Arc::new(RemoteHost {
        app: app.clone(),
        id: id.to_string(),
    })
}

/// 能加进插件表的一项：id 和读出来的配置（配置写错了也算，是一张说清哪里不对的卡片）。
type Entry = (String, Result<ServerSpec, String>);

/// `mcp.json` 的每一项：能加进来的和没加进来的（名字和 Kotone 的撞了、不能当 id）。
fn split_entries(file: &McpFile) -> (Vec<Entry>, Vec<Problem>) {
    let mut entries = Vec::new();
    let mut problems = Vec::new();
    for id in file.ids() {
        // 已经在文件里的：不看本体事件的范围（ADR 057 以前加的 `voice` 照旧读得进来）
        if let Err(error) = check_existing_id(&id) {
            let kind = if kotone_plugin_api::valid_id(&id) {
                "taken"
            } else {
                "invalid"
            };
            problems.push(Problem { id, kind, error });
            continue;
        }
        let spec = file
            .entry(&id)
            .ok_or_else(|| "没有这一项".to_string())
            .and_then(ServerSpec::parse);
        entries.push((id, spec));
    }
    (entries, problems)
}

/// 读 `mcp.json`，对一遍插件表：配置没变的留着（连接不断）；变了的、删掉的断开；新的加进来并开始（开着、
/// 还不知道有哪些工具的会去连）。名字和 Kotone 撞了、不能当 id 的不进表（[`status`] 里说原因）。
/// 文件坏了不动现在的表（报错，[`status`] 里也有）。
pub fn reload(app: &AppHandle) -> Result<(), String> {
    let file = match McpFile::load(&mcp_path()) {
        Ok(file) => file,
        Err(error) => {
            file_state().write().unwrap().error = Some(error.clone());
            return Err(error);
        }
    };
    let (entries, problems) = split_entries(&file);
    for problem in &problems {
        kotone_core::log::log(&format!(
            "mcp.json 里的「{}」没加进来：{}",
            problem.id, problem.error
        ));
    }
    *file_state().write().unwrap() = FileState {
        error: None,
        problems,
    };
    let version = app.package_info().version.to_string();
    let old = plugins();
    let mut next: Vec<Arc<RemotePlugin>> = Vec::new();
    let mut started: Vec<Arc<RemotePlugin>> = Vec::new();
    for (id, spec) in entries {
        let same = old.iter().find(|p| {
            p.manifest().id == id
                && match (p.server().spec(), &spec) {
                    (Ok(a), Ok(b)) => a == b,
                    (Err(a), Err(b)) => a == b,
                    _ => false,
                }
        });
        match same {
            // 清单里的 games 变了：换一个插件（同一个连接，不断开）
            Some(plugin) if plugin.games_stale() => {
                kotone_core::log::log(&format!(
                    "第三方插件 {id} 的清单变了，重新登记它挂在哪个游戏上"
                ));
                next.push(Arc::new(plugin.refreshed()));
            }
            Some(plugin) => next.push(plugin.clone()),
            None => {
                let plugin = Arc::new(RemotePlugin::new(&id, spec, Some(data_dir(&id)), &version));
                // 挂在游戏上的观察项只在游戏开着时查：开着哪些游戏看游戏中心
                plugin.set_games_probe(Arc::new(|| {
                    crate::plugins::game_library::games::states()
                        .into_iter()
                        .map(|s| s.game)
                        .collect()
                }));
                started.push(plugin.clone());
                next.push(plugin);
            }
        }
    }
    // 换过的插件和原来的用同一个连接：按连接看谁真的不要了
    let gone: Vec<Arc<RemotePlugin>> = old
        .into_iter()
        .filter(|p| !next.iter().any(|n| Arc::ptr_eq(n.server(), p.server())))
        .collect();
    *table().write().unwrap() = next;
    // 插件表变了：总线用的事件目录跟着换（ADR 057）
    crate::foundation::bus::refresh_catalog(app);
    for plugin in gone {
        let server = plugin.server().clone();
        tauri::async_runtime::spawn(async move { server.disconnect().await });
    }
    // 配置和上次连过的不一样了（这次运行里改的，或者 Kotone 关着时改的、删了又加了同名的）：
    // “总是允许”的规则不留给新的那份配置
    for plugin in &started {
        if let Some(before) = plugin.server().replaced_fingerprint() {
            let id = &plugin.manifest().id;
            kotone_core::log::log(&format!(
                "第三方插件 {id} 的配置变了（{before} → {}），清掉它的“总是允许”",
                plugin.server().fingerprint()
            ));
            forget_rules(app, id);
            let _ = std::fs::remove_file(data_dir(id).join(kotone_remote_plugin::CACHE_FILE));
        }
    }
    for plugin in started {
        let id = plugin.manifest().id.clone();
        kotone_core::log::log(&format!("第三方插件 {id} 登记了"));
        watch_manifest(app, &plugin);
        plugin.start(host(app, &id));
    }
    Ok(())
}

/// 服务器给的清单变了（连上以后才知道）：`games` 和插件表里那个对不上就重新读一遍（[`reload`] 换掉它）。
/// 连接（`Server`）没了这个任务就结束。
fn watch_manifest(app: &AppHandle, plugin: &Arc<RemotePlugin>) {
    let mut changes = plugin.server().manifest_changes();
    let server = Arc::downgrade(plugin.server());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while changes.changed().await.is_ok() {
            let Some(server) = server.upgrade() else {
                break;
            };
            let Some(current) = plugins()
                .into_iter()
                .find(|p| Arc::ptr_eq(p.server(), &server))
            else {
                break;
            };
            // 清单里登记的事件可能变了：总线用的事件目录跟着换（ADR 057）
            crate::foundation::bus::refresh_catalog(&app);
            if current.games_stale() {
                if let Err(error) = reload(&app) {
                    kotone_core::log::log(&format!(
                        "第三方插件 {} 的清单变了，但 mcp.json 读不出来：{error}",
                        current.manifest().id
                    ));
                }
            }
        }
    });
}

/// 给插件页的 Kotone 清单：生效的清单（`standard`、`games`、`events`、`watches`、`risk`）、从哪来、本地文件加了没有、
/// 标准比这一版新、不认识的字段、问题，再加上这台电脑上没有的游戏（`unknownGames`，插件页提示）和本地文件在哪。
fn describe_manifest(plugin: &RemotePlugin) -> Value {
    let games: Vec<String> = kotone_core::profile::list()
        .into_iter()
        .map(|p| p.id)
        .collect();
    let local = data_dir(&plugin.manifest().id).join(kotone_remote_plugin::manifest::LOCAL_FILE);
    manifest_view(&plugin.kotone_manifest(), &games, &local)
}

/// [`describe_manifest`] 的样子（`games`：这台电脑上有的游戏 id）。
fn manifest_view(
    effective: &kotone_remote_plugin::manifest::Effective,
    games: &[String],
    local: &std::path::Path,
) -> Value {
    let unknown_games: Vec<&String> = effective
        .manifest
        .games
        .iter()
        .filter(|game| !games.contains(game))
        .collect();
    let mut out = serde_json::to_value(effective).unwrap_or_else(|_| json!({}));
    out["unknownGames"] = json!(unknown_games);
    out["hostStandard"] = json!(kotone_remote_plugin::manifest::HOST_STANDARD);
    out["localPath"] = json!(local.display().to_string());
    out
}

/// 权限里这个第三方插件的工具的规则（`<id>.<工具>`，“总是允许这个工具”记在这里）、绑热键时的确认（ADR 040 D9）和
/// 自动化上的确认（ADR 046 D3）全部清掉：删掉插件、配置变了的时候（信任记的是指纹，配置一变就失效；规则和确认也一样，
/// 不留给换上来的那份配置）。
/// 只对真的第三方插件用：id 和内置插件、本体工具的前缀不会撞（`check_new_id`），清不到别人的规则。
pub fn forget_rules(app: &AppHandle, id: &str) {
    use tauri::Manager;
    let prefix = format!("{id}.");
    // 自动化上“这段程序可以调它的工具”的确认（ADR 046 D3）也一样作废，存在自动化的文件里，和设置分开清
    crate::automation::forget_confirmations(app, &prefix);
    let current = settings(app);
    let has_rule = current
        .agent
        .permissions
        .rules
        .keys()
        .any(|tool| tool.starts_with(&prefix));
    // 绑热键时的确认（ADR 040 D9）也一样作废：配置换了，确认的就不是现在这个服务器的工具了
    let has_confirmation = current.clone().forget_confirmations(&prefix);
    if !has_rule && !has_confirmation {
        return;
    }
    let updated = app
        .state::<crate::SharedState>()
        .settings_repository
        .update(|next| {
            next.agent
                .permissions
                .rules
                .retain(|tool, _| !tool.starts_with(&prefix));
            next.forget_confirmations(&prefix);
            Ok(())
        });
    match updated {
        Ok(next) => {
            // 这些热键从“能按”变成“要先确认”：重新算谁登记（它们随应用登记）
            if has_confirmation {
                if let Some(manager) = app.try_state::<crate::foundation::hotkey::HotkeyManager>() {
                    manager.apply_app_hotkeys(&next);
                }
            }
            crate::foundation::host_tools::notify_settings_changed(app)
        }
        Err(error) => {
            kotone_core::log::log(&format!("第三方插件 {id} 的“总是允许”没清掉：{error}"))
        }
    }
}

/// 启动时：读 `mcp.json`、登记第三方插件。
pub fn init(app: &AppHandle) {
    if let Err(error) = reload(app) {
        kotone_core::log::log(&format!("第三方插件没登记上：{error}"));
    }
}

/// 设置保存了：每个第三方插件对一下开关和信任。
pub fn settings_changed(app: &AppHandle) {
    for plugin in plugins() {
        let id = plugin.manifest().id.clone();
        plugin.settings_changed(host(app, &id));
    }
}

/// 给她的（开着的第三方插件）：工具全部加起来不超过上限时主会话也拿（第 1.5 期：慢了自动转后台），
/// 超过了都只给后台、后台按关键词找（`tools.find`）。只给页面用的不进她的清单。
pub fn offers(
    settings: &kotone_core::settings::Settings,
    plugins: &[Arc<dyn Plugin>],
) -> Vec<Offer> {
    let mut offers: Vec<Offer> = plugins
        .iter()
        .filter(|p| settings.plugin_enabled(&p.manifest().id, true))
        .map(|p| {
            let m = p.manifest();
            Offer {
                plugin: m.id.clone(),
                name: m.name.clone(),
                text: m.agent.clone(),
                tools: p.tools().into_iter().filter(|t| t.for_model()).collect(),
            }
        })
        .collect();
    let count: usize = offers.iter().map(|o| o.tools.len()).sum();
    let main = kotone_remote_plugin::fits_main(count);
    for tool in offers.iter_mut().flat_map(|o| o.tools.iter_mut()) {
        tool.instant = main;
    }
    offers
}

/// 插件卡片要的（`plugins_list` 每项的 `remote`）：怎么连、要哪些 Key（填了没有）、信任没有、连接状态、
/// 服务器说的自己（剥掉看不见的字符）、它的 MCP App 页面、Kotone 清单（`kotoneManifest`，[`describe_manifest`]）。
pub fn describe(plugin: &RemotePlugin) -> Value {
    let id = &plugin.manifest().id;
    let server = plugin.server();
    let mut out = server.describe();
    match server.spec() {
        Ok(spec) => {
            out["config"] = spec.trust_facts();
            out["keys"] = Value::Array(
                spec.keys()
                    .into_iter()
                    .map(|name| json!({"name": name, "filled": secret(id, &name).is_some()}))
                    .collect(),
            );
        }
        Err(error) => {
            out["configError"] = json!(error);
            out["keys"] = json!([]);
        }
    }
    out["fingerprint"] = json!(server.fingerprint());
    out["kotoneManifest"] = describe_manifest(plugin);
    // 插件页“事件”一块：每个观察项的样子（开关、确认要的指纹、在查 / 停了……）；停下的那个另给卡片上用
    out["watches"] = Value::Array(plugin.watcher().view());
    out["watchStopped"] = match plugin.watcher().stopped() {
        Some((label, reason)) => json!({"label": label, "reason": reason}),
        None => Value::Null,
    };
    // 一页工具列表（没有 MCP App 的第三方插件，点卡片看到的就是它）：服务器说的名字、说明（剥过字、限长）、
    // 标没标只读、给谁
    let known = server.known();
    out["toolList"] = Value::Array(
        known
            .tools
            .iter()
            .filter(|t| kotone_remote_plugin::tools::valid_tool_name(&t.name))
            .map(|t| {
                let (visibility, page) = kotone_remote_plugin::tools::ui_meta(t);
                json!({
                    "name": kotone_remote_plugin::tools::kotone_name(id, &t.name),
                    "title": t.title.as_deref().map(|s| kotone_remote_plugin::tools::short_text(s, 60)),
                    "description": t.description.as_deref().map(|s| kotone_remote_plugin::tools::short_text(s, 300)),
                    "readOnly": kotone_remote_plugin::tools::read_only(t),
                    "visibility": visibility,
                    "page": page,
                })
            })
            .collect(),
    );
    out
}

/// 给界面看的一个候选（粘贴的、导入的）：建议的 id、信任提示要的事实、会搬进凭据库的 Key 的名字、提醒。
pub fn preview(
    name: &str,
    entry: &Value,
    warnings: &[String],
    taken: &dyn Fn(&str) -> bool,
) -> Value {
    let name = if name.trim().is_empty() {
        kotone_remote_plugin::import::suggest_name(entry)
    } else {
        name.to_string()
    };
    // Kotone 带了预设的服务器（绝区零一条龙）：建议用预设的 id（自动化模板按它找插件；原来的名字照样显示）
    let url = entry.get("url").and_then(Value::as_str);
    let preferred =
        kotone_remote_plugin::manifest::preset_id(url, None).unwrap_or_else(|| name.clone());
    let id = kotone_remote_plugin::import::suggest_id(&preferred, &|id| {
        taken(id) || check_new_id(id).is_err()
    });
    let (clean, secrets) = kotone_remote_plugin::import::split_secrets(entry);
    let spec = ServerSpec::parse(&clean);
    let mut out = json!({
        "name": name,
        "id": id,
        "entry": entry,
        "warnings": warnings,
        "movedKeys": secrets.iter().map(|(k, _)| k).collect::<Vec<_>>(),
    });
    match spec {
        Ok(spec) => {
            out["facts"] = spec.trust_facts();
            // 已经加过同一份配置（不管叫什么名字）
            out["alreadyAdded"] = json!(plugins()
                .iter()
                .find(|p| p.server().spec().as_ref().is_ok_and(|s| *s == spec))
                .map(|p| p.manifest().id.clone()));
        }
        Err(error) => out["error"] = json!(error),
    }
    out
}

// ---------- 插件页“事件”一块（ADR 047 D5） ----------

fn remote(id: &str) -> Result<Arc<RemotePlugin>, String> {
    find(id)
        .filter(|_| !builtin(id))
        .ok_or_else(|| format!("没有第三方插件 {id}"))
}

fn watch_view(plugin: &RemotePlugin, event: &str) -> Result<Value, String> {
    plugin
        .watcher()
        .view()
        .into_iter()
        .find(|w| w["event"] == event)
        .ok_or_else(|| format!("没有观察项 {event}（清单刚变过：刷新一下）"))
}

/// 写进插件设置 `watches.<事件名>`（和信任一样经设置保存；保存后插件对一遍设置、观察项马上看一遍）。
fn save_choice(app: &AppHandle, id: &str, event: &str, value: Value) -> Result<(), String> {
    crate::foundation::settings_cmd::update_settings_from_backend(
        app,
        json!({"plugins": {id: {"settings": {kotone_remote_plugin::watch::SETTINGS_KEY: {event: value}}}}}),
    )?;
    Ok(())
}

fn item(id: &str) -> Result<Value, String> {
    let plugin = remote(id)?;
    Ok(json!({"id": id, "remote": describe(&plugin)}))
}

/// 观察项的开关。打开：已经确认过这份内容（工具标了只读，或者确认时同意过）的直接开；没确认过的要带上玩家在确认里
/// 看到的那份内容的指纹（`digest`，和现在的不一样就不认：期间清单变了），工具没标只读的还要 `allowUnmarked`（玩家在确认里
/// 明确同意定时调它）。关掉：只记“关”，确认留着（再开不用再确认）。
#[tauri::command]
pub fn remote_watch_set(
    app: AppHandle,
    id: String,
    event: String,
    on: bool,
    digest: Option<String>,
    allow_unmarked: Option<bool>,
) -> Result<Value, String> {
    let plugin = remote(&id)?;
    let view = watch_view(&plugin, &event)?;
    if !on {
        save_choice(&app, &id, &event, json!({"on": false}))?;
        return item(&id);
    }
    let current = view["digest"].as_str().unwrap_or_default().to_string();
    let read_only = view["readOnly"] == true;
    let confirmed = view["confirmed"] == true && (read_only || view["allowUnmarked"] == true);
    if confirmed && digest.as_deref().map_or(true, |d| d == current) {
        save_choice(&app, &id, &event, json!({"on": true}))?;
        return item(&id);
    }
    let Some(seen) = digest else {
        return Err("第一次打开要先确认".into());
    };
    if seen != current {
        return Err("这个观察项刚变过：刷新一下，看过现在的内容再打开".into());
    }
    let allow = allow_unmarked.unwrap_or(false);
    if view["readOnly"] == false && !allow {
        return Err(format!(
            "工具 {} 没标只读：要在确认里勾上“我同意定时调它”",
            view["tool"].as_str().unwrap_or_default()
        ));
    }
    save_choice(
        &app,
        &id,
        &event,
        json!({"on": true, "confirmed": current, "allowUnmarked": allow}),
    )?;
    item(&id)
}

/// 停下的观察项再试（连续失败停下以后，玩家点“重试”）。
#[tauri::command]
pub fn remote_watch_retry(id: String, event: String) -> Result<Value, String> {
    let plugin = remote(&id)?;
    plugin.watcher().retry(&event);
    item(&id)
}

/// 玩家自己加一个观察项：事件和观察项写进本地的 `manifest.json`（插件标准的同一个格式，只加），加完就开
/// （加的时候确认过：说清楚会每 N 秒调它的哪个工具；工具没标只读的要 `allowUnmarked`）。
/// `spec`：`{name, label, tool, arguments, everySeconds, compare, field, to, list, idField, data}`。
#[tauri::command]
pub fn remote_watch_add(app: AppHandle, id: String, spec: Value) -> Result<Value, String> {
    let plugin = remote(&id)?;
    let effective = plugin.kotone_manifest();
    let text = |key: &str| {
        spec.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let name = text("name");
    let tool = text("tool");
    let tools = plugin.server().known().tools;
    let found = tools.iter().find(|t| t.name == tool);
    if !tools.is_empty() && found.is_none() {
        return Err(format!("服务器上没有工具 {tool}"));
    }
    let allow = spec.get("allowUnmarked").and_then(Value::as_bool) == Some(true);
    if found.is_some_and(|t| !kotone_remote_plugin::tools::read_only(t)) && !allow {
        return Err(format!("工具 {tool} 没标只读：要勾上“我同意定时调它”"));
    }
    let compare = text("compare");
    let mut data = spec
        .get("data")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut watch = json!({
        "event": name,
        "tool": tool,
        "arguments": spec.get("arguments").cloned().unwrap_or_else(|| json!({})),
        "everySeconds": spec.get("everySeconds").cloned().unwrap_or(json!(kotone_remote_plugin::manifest::DEFAULT_EVERY)),
        "compare": compare,
    });
    if compare == "changed" {
        watch["field"] = json!(text("field"));
        let to: Vec<String> = text("to")
            .split([',', '，', '、'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if !to.is_empty() {
            watch["to"] = json!(to);
        }
        data.entry("from").or_insert_with(|| json!("之前的值"));
        data.entry("to").or_insert_with(|| json!("现在的值"));
    } else {
        if !text("list").is_empty() {
            watch["list"] = json!(text("list"));
        }
        if !text("idField").is_empty() {
            watch["id"] = json!(text("idField"));
        }
    }
    let event = json!({"name": name, "label": text("label"), "data": data});
    let taken: Vec<String> = effective
        .manifest
        .events
        .iter()
        .map(|e| e.name.clone())
        .collect();
    let dir = data_dir(&id);
    let (decl, parsed) = kotone_remote_plugin::manifest::add_local(&dir, event, watch, &taken)?;
    crate::foundation::bus::refresh_catalog(&app);
    let digest = kotone_remote_plugin::watch::digest(plugin.server().fingerprint(), &parsed);
    save_choice(
        &app,
        &id,
        &decl.name,
        json!({"on": true, "confirmed": digest, "allowUnmarked": allow}),
    )?;
    item(&id)
}

/// 删掉玩家自己加的观察项（连同它的事件；服务器给的、预设的删不了，只能关）。
#[tauri::command]
pub fn remote_watch_remove(app: AppHandle, id: String, event: String) -> Result<Value, String> {
    let plugin = remote(&id)?;
    if plugin.kotone_manifest().watch_from.get(&event) != Some(&Source::Local) {
        return Err("只能删你自己加的观察项；服务器给的、Kotone 带的可以关掉".into());
    }
    kotone_remote_plugin::manifest::remove_local(&data_dir(&id), &event)?;
    crate::foundation::bus::refresh_catalog(&app);
    save_choice(&app, &id, &event, Value::Null)?;
    item(&id)
}

/// 测试用：一个记着 `count` 个给她的工具（`t0`…）和一个只给页面的工具（它的页面是 `ui://<id>/app`）的
/// 第三方插件（连不上的地址，不会去连）。
#[cfg(test)]
pub(crate) fn test_plugin(id: &str, count: usize) -> Arc<RemotePlugin> {
    let tools: Vec<Value> = (0..count)
        .map(|i| json!({"name": format!("t{i}"), "inputSchema": {"type": "object"}}))
        .chain(std::iter::once(
            json!({"name": "page_only", "inputSchema": {},
            "_meta": {"ui": {"visibility": ["app"], "resourceUri": format!("ui://{id}/app")}}}),
        ))
        .collect();
    let spec = ServerSpec::parse(&json!({"url": "http://127.0.0.1:9/mcp"})).unwrap();
    let dir =
        std::env::temp_dir().join(format!("kotone-remote-offers-{id}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let known = kotone_remote_plugin::Known {
        fingerprint: spec.fingerprint(),
        tools: tools
            .into_iter()
            .map(|t| serde_json::from_value(t).unwrap())
            .collect(),
        ..Default::default()
    };
    std::fs::write(
        dir.join(kotone_remote_plugin::CACHE_FILE),
        serde_json::to_string(&known).unwrap(),
    )
    .unwrap();
    let plugin = Arc::new(RemotePlugin::new(id, Ok(spec), Some(dir.clone()), "test"));
    let _ = std::fs::remove_dir_all(&dir);
    plugin
}

#[cfg(test)]
pub(crate) fn insert_for_test(plugin: Arc<RemotePlugin>) {
    table().write().unwrap().push(plugin);
}

#[cfg(test)]
pub(crate) fn remove_for_test(id: &str) {
    table().write().unwrap().retain(|p| p.manifest().id != id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_remote_plugin::tools;

    fn remote(id: &str, count: usize) -> Arc<dyn Plugin> {
        test_plugin(id, count)
    }

    /// ADR 060：电脑操作的原语登记进目录、出口都关着时不占第三方插件的名字（出口开了再保留）。`input`、`screen` 两个前缀
    /// 在 060 以前就被 `input.check`、`screen.capture` 占着，照旧挡着（玩家看到的不变）。
    #[test]
    fn closed_computer_primitives_do_not_reserve_plugin_names() {
        use kotone_core::catalog::{Capability, Exits, Route};
        let primitive = Capability::new(
            "zzprim.key",
            "试",
            serde_json::json!({}),
            &[],
            Route::Computer,
        )
        .exits(Exits::NONE);
        let mut opened = primitive.clone();
        opened.exits.automation = true;
        let tool = Capability::new("zzprim.tool", "试", serde_json::json!({}), &[], Route::Host);
        let names =
            |caps: Vec<Capability>| catalog_names(&caps).map(str::to_string).collect::<Vec<_>>();
        assert!(names(vec![primitive.clone()]).is_empty(), "关着的不占");
        assert_eq!(names(vec![opened]), ["zzprim.key"], "出口开了就保留");
        assert_eq!(
            names(vec![primitive, tool]),
            ["zzprim.tool"],
            "别的能力照旧占"
        );
        let catalog = crate::foundation::catalog::catalog();
        for cap in catalog
            .entries()
            .iter()
            .filter(|c| c.route == Route::Computer)
        {
            assert!(closed_primitive(cap), "{}", cap.name);
        }
        assert!(check_existing_id("input").is_err(), "input.check 占着");
        assert!(check_existing_id("screen").is_err(), "screen.capture 占着");
    }

    /// ADR 057：已经在玩家 `mcp.json` 里、正好叫 `user` / `model`（本体事件 `user.request`、`model.download.*` 的范围，
    /// ADR 057 才变成保留名；别的范围原来就是本体工具的前缀）的第三方插件照旧读得进来、插件列表里看得到；只是新加的不能
    /// 再叫这个，它登记的和本体撞名的那种事件不进目录、报了也不收。`voice` 原来就挡着（本体有 `voice.*` 工具）。
    #[test]
    fn an_existing_plugin_named_like_a_body_event_scope_still_loads() {
        let file = McpFile::parse(
            r#"{"mcpServers": {
                "model": {"url": "https://model.example.com/mcp"},
                "user": {"command": "npx", "args": ["-y", "user-mcp"]},
                "voice": {"url": "https://voice.example.com/mcp"}
            }}"#,
        )
        .unwrap();
        let (entries, problems) = split_entries(&file);
        assert_eq!(
            entries
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["model", "user"]
        );
        assert_eq!(
            problems.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["voice"],
            "voice 在 ADR 057 以前就是本体工具的前缀"
        );
        for id in ["model", "user"] {
            assert!(check_existing_id(id).is_ok(), "{id}");
            assert!(check_new_id(id).unwrap_err().contains("事件"), "{id}");
        }
        insert_for_test(test_plugin("model", 1));
        assert!(is_remote("model"));
        assert!(
            as_plugins().iter().any(|p| p.manifest().id == "model"),
            "插件列表里有它"
        );
        assert!(
            skip_body_event("model", "model.download.finished"),
            "撞名的那种跳过"
        );
        assert!(!skip_body_event("model", "model.loaded"), "别的照常");
        remove_for_test("model");
    }

    /// ADR 057：本体登记的每种事件的第一段（`game`、`automation`、`user`、`model`……）都是保留名，**新加**的第三方插件
    /// 不能用它当 id（否则它的 `<插件 id>.<名字>` 会和本体的事撞名或混进同一个前缀）。
    #[test]
    fn third_party_ids_never_take_a_body_event_scope() {
        for entry in kotone_core::catalog::EventCatalog::generic().entries() {
            let scope = entry.spec.kind.split('.').next().unwrap();
            assert!(
                check_new_id(scope).is_err(),
                "{scope}（{}）要是保留名",
                entry.spec.kind
            );
        }
        assert!(check_new_id("zzz-od").is_ok());
    }

    /// ADR 057：`changed` 型观察项发的事总带 `from` / `to`（`watch::changed`），清单里没登记也补进事件目录，开发模式下
    /// 总线照目录查 Schema 时照样发得出去。清单照 `examples/remote_test_server.rs` 那一份。
    #[test]
    fn changed_watch_events_pass_the_bus_schema() {
        use kotone_remote_plugin::manifest::{self, Compare};
        let parsed = manifest::parse_value(&json!({
            "standard": "0.1",
            "games": ["lol"],
            "events": [{"name": "echoed", "label": "回了一句", "data": {"echo": "回的话"}}],
            "watches": [{"event": "echoed", "tool": "echo", "arguments": {"text": "hi"},
                         "compare": "changed", "field": "echo"}],
            "risk": "测试用的风险说明",
        }))
        .unwrap();
        let m = parsed.manifest;
        let entry = catalog_entry("echo-test", &m, &m.events[0], None);
        assert_eq!(
            entry.spec.data.keys().collect::<Vec<_>>(),
            ["echo", "from", "to"]
        );
        assert_eq!(entry.spec.data["from"], "之前的值");
        assert!(entry.external && entry.triggers);
        assert!(entry.spec.untrusted, "第三方插件的事一律不可信");
        let mut catalog = kotone_core::catalog::EventCatalog::generic();
        catalog.add(entry).unwrap();
        let bus = kotone_core::bus::Bus::default().checking_schema(true);
        bus.set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
        // 观察项真算出来的那份 data：第一次只记底，变了才发
        let Compare::Changed { field, to } = &m.watches[0].compare else {
            panic!("changed 型")
        };
        let mut last = None;
        let first = kotone_remote_plugin::watch::changed(
            &mut last,
            &json!({"echo": "hi"}),
            field,
            to,
            &m.events[0].data,
        )
        .unwrap();
        assert!(first.is_none());
        let data = kotone_remote_plugin::watch::changed(
            &mut last,
            &json!({"echo": "hello"}),
            field,
            to,
            &m.events[0].data,
        )
        .unwrap()
        .unwrap();
        let sent = bus
            .publish(
                kotone_core::bus::Event::new(
                    "echo-test.echoed",
                    kotone_core::catalog::Caller::plugin("echo-test"),
                )
                .with_data(data),
            )
            .unwrap();
        assert_eq!(sent.field("to"), Some(&json!("hello")));
        assert_eq!(sent.field("from"), Some(&json!("hi")));
        // `new` 型的不补
        let parsed = manifest::parse_value(&json!({
            "events": [{"name": "done", "label": "跑完了", "data": {"id": "编号"}}],
            "watches": [{"event": "done", "tool": "list", "compare": "new", "id": "id"}],
        }))
        .unwrap();
        let m = parsed.manifest;
        assert_eq!(
            m.event_data(&m.events[0]).keys().collect::<Vec<_>>(),
            ["id"]
        );
    }

    /// 她的清单：只给页面的不进；全部第三方工具不超过上限时主会话也拿，超过了都只给后台；关着的不给。
    #[test]
    fn offers_follow_the_cap_and_the_switch() {
        let mut settings = kotone_core::settings::Settings::default();
        let few = [remote("aa", 5), remote("bb", 10)];
        let offers = offers(&settings, &few);
        assert_eq!(offers.len(), 2);
        assert!(offers
            .iter()
            .all(|o| o.tools.iter().all(|t| t.for_model() && t.instant)));
        assert_eq!(offers[0].tools.len(), 5, "只给页面的不进她的清单");
        let many = [remote("aa", 5), remote("bb", tools::MAX_MAIN_TOOLS)];
        let offers_many = super::offers(&settings, &many);
        assert!(
            offers_many
                .iter()
                .all(|o| o.tools.iter().all(|t| !t.instant)),
            "超过上限都只给后台"
        );
        settings.plugins.entry("bb".into()).or_default().enabled = Some(false);
        let offers_off = super::offers(&settings, &many);
        assert_eq!(offers_off.len(), 1);
        assert!(
            offers_off[0].tools.iter().all(|t| t.instant),
            "关掉的不算数"
        );
    }

    /// 插件卡片带上 Kotone 清单：生效的字段（camelCase，和标准一样）、从哪来、不认识的字段、这台电脑上没有的游戏。
    #[test]
    fn describe_carries_the_kotone_manifest() {
        use kotone_remote_plugin::manifest::{self, Source};
        let server = manifest::parse_text(
            &json!({"standard": "0.2", "games": ["lol", "zzz"], "colour": 1, "risk": "会改游戏文件",
                    "events": [{"name": "done", "label": "跑完了", "data": {"status": "状态"}}],
                    "watches": [{"event": "done", "tool": "status", "everySeconds": 5,
                                 "compare": "changed", "field": "status", "to": "finished"}]})
            .to_string(),
        );
        let effective = manifest::merge(Some(server), None, None);
        let view = manifest_view(
            &effective,
            &["lol".to_string(), "cs2".to_string()],
            std::path::Path::new("C:/k/plugins/x/manifest.json"),
        );
        assert_eq!(view["source"], "server");
        assert_eq!(effective.source, Source::Server);
        assert_eq!(view["newerStandard"], true);
        assert_eq!(view["hostStandard"], "0.1");
        assert_eq!(view["manifest"]["standard"], "0.2");
        assert_eq!(view["manifest"]["risk"], "会改游戏文件");
        assert_eq!(view["manifest"]["events"][0]["data"]["status"], "状态");
        assert_eq!(
            view["manifest"]["watches"][0],
            json!({"event": "done", "tool": "status", "arguments": {}, "everySeconds": 5,
                   "compare": "changed", "field": "status", "to": ["finished"]})
        );
        assert_eq!(
            view["unknown"],
            json!([{"from": "server", "text": "colour"}])
        );
        assert_eq!(view["unknownGames"], json!(["zzz"]));
        assert_eq!(view["local"], false);
        // 没有清单的第三方插件：来源是 none，什么提示都没有
        let none = manifest_view(
            &manifest::merge(None, None, None),
            &[],
            std::path::Path::new("x"),
        );
        assert_eq!(none["source"], "none");
        assert_eq!(none["unknown"], json!([]));
        assert_eq!(none["problems"], json!([]));
        assert!(none["manifest"].get("risk").is_none());
        // 卡片本身也带上它
        let plugin = test_plugin("described", 1);
        assert_eq!(describe(&plugin)["kotoneManifest"]["source"], "none");
        assert!(plugin.manifest().games.is_empty());
    }

    /// ADR 047 D5：事件目录里有第三方插件清单登记的事件（`<插件 id>.<名字>`，games 跟清单）；观察项没打开时标着为什么不会发生，
    /// 打开、确认、信任了就会发生；`game.state` 里那一组标着是第三方的。
    #[test]
    fn the_event_catalog_lists_third_party_events() {
        use kotone_core::settings::Settings;
        let id = "catalog-zzz";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(kotone_remote_plugin::manifest::LOCAL_FILE),
            json!({"games": ["zzz"], "events": [{"name": "run_finished", "label": "一条龙跑完了", "data": {"to": "状态"}},
                                                 {"name": "no_watch", "label": "没有观察项"}],
                   "watches": [{"event": "run_finished", "tool": "get_run_status", "compare": "changed", "field": "state"}]})
            .to_string(),
        )
        .unwrap();
        let spec = ServerSpec::parse(&json!({"url": "http://127.0.0.1:9/mcp"})).unwrap();
        let fp = spec.fingerprint();
        let plugin = Arc::new(RemotePlugin::new(
            id,
            Ok(spec),
            Some(dir.path().to_path_buf()),
            "test",
        ));
        insert_for_test(plugin.clone());
        let mut settings = Settings::default();
        let catalog = crate::plugins::game_library::games::event_catalog(&settings);
        let entry = catalog
            .get("catalog-zzz.run_finished")
            .expect("目录里有第三方事件");
        assert_eq!(entry.games, ["zzz"]);
        assert_eq!(entry.plugin.as_ref().unwrap().0, id);
        assert!(
            entry.off.as_deref().unwrap().contains("没打开"),
            "{:?}",
            entry.off
        );
        assert!(catalog
            .get("catalog-zzz.no_watch")
            .unwrap()
            .off
            .as_deref()
            .unwrap()
            .contains("没有观察项"));
        // 打开、确认了这份内容、信任了：会发生
        let watch = plugin.kotone_manifest().manifest.watches[0].clone();
        let digest = kotone_remote_plugin::watch::digest(&fp, &watch);
        let p = settings.plugins.entry(id.into()).or_default();
        p.settings
            .insert(kotone_remote_plugin::TRUST_KEY.into(), json!(fp));
        p.settings.insert(
            "watches".into(),
            json!({"run_finished": {"on": true, "confirmed": digest}}),
        );
        let on = crate::plugins::game_library::games::event_catalog(&settings);
        assert_eq!(on.get("catalog-zzz.run_finished").unwrap().off, None);
        // 插件关着
        settings.plugins.entry(id.into()).or_default().enabled = Some(false);
        let closed = crate::plugins::game_library::games::event_catalog(&settings);
        assert!(closed
            .get("catalog-zzz.run_finished")
            .unwrap()
            .off
            .as_deref()
            .unwrap()
            .contains("插件关着"));
        remove_for_test(id);
    }

    /// ADR 047 D5：只收清单里登记过的第三方事件（`<插件 id>.<名字>`），别的插件的前缀、没登记的名字都不收。
    #[test]
    fn only_declared_third_party_events_are_accepted() {
        use kotone_remote_plugin::manifest;
        let effective = manifest::merge(
            Some(manifest::parse_text(
                &json!({"events": [{"name": "run_finished", "label": "跑完了"}]}).to_string(),
            )),
            None,
            None,
        );
        assert!(accepts_event(&effective, "zzz-od", "zzz-od.run_finished"));
        assert!(
            !accepts_event(&effective, "zzz-od", "zzz-od.run_failed"),
            "没登记"
        );
        assert!(
            !accepts_event(&effective, "zzz-od", "lol.run_finished"),
            "别人的前缀"
        );
        assert!(!accepts_event(&effective, "zzz-od", "zzz-odrun_finished"));
        assert!(!accepts_event(&effective, "zzz", "zzz-od.run_finished"));
    }

    /// 导入一条龙（默认地址）时建议用预设的 id：自动化模板按它找插件。
    #[test]
    fn importing_onedragon_suggests_the_preset_id() {
        let p = preview(
            "zzz_od",
            &json!({"type": "http", "url": "http://127.0.0.1:23001/mcp"}),
            &[],
            &|_| false,
        );
        assert_eq!(p["id"], "zzz-onedragon");
        assert_eq!(p["name"], "zzz_od", "原来的名字照样显示");
        let other = preview(
            "zzz_od",
            &json!({"url": "http://127.0.0.1:23002/mcp"}),
            &[],
            &|_| false,
        );
        assert_eq!(other["id"], "zzz-od");
    }

    #[test]
    fn ids_cannot_take_kotone_names() {
        for taken in [
            "lol",
            "music",
            "game",
            "settings",
            "browser",
            "voice-input",
            "reply",
            "memory",
            "web",
            "saved",
        ] {
            assert!(check_new_id(taken).is_err(), "{taken}");
        }
        assert!(check_new_id("everything").is_ok());
        assert!(check_new_id("Everything").is_err());
    }

    /// 审查后改的（2026-11-25）：`mcp.json` 里和内置插件撞名（手抄 Claude Desktop 的配置，键名正好是 `lol` /
    /// `music`）、不能当 id 的项不进插件表，另列成“有问题的配置”；配置写错了但名字没问题的照旧是一张卡片。
    #[test]
    fn colliding_entries_stay_out_of_the_plugin_table() {
        let file = McpFile::parse(
            r#"{"mcpServers": {
                "lol": {"command": "npx", "args": ["-y", "lol-mcp"]},
                "music": {"url": "https://music.example.com/mcp"},
                "saved": {"command": "x"},
                "Bad_Name": {"command": "x"},
                "everything": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-everything"]},
                "old": {"type": "sse", "url": "https://x.example.com/sse"}
            }}"#,
        )
        .unwrap();
        let (entries, problems) = split_entries(&file);
        let ids: Vec<&str> = entries.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["everything", "old"]);
        assert!(
            entries[0].1.is_ok() && entries[1].1.is_err(),
            "写错了的还是一张卡片"
        );
        let by_id: std::collections::BTreeMap<&str, &Problem> =
            problems.iter().map(|p| (p.id.as_str(), p)).collect();
        assert_eq!(by_id.len(), 4);
        for id in ["lol", "music", "saved"] {
            assert_eq!(by_id[id].kind, "taken", "{id}");
            assert!(by_id[id].error.contains("换一个"), "{}", by_id[id].error);
        }
        assert_eq!(by_id["Bad_Name"].kind, "invalid");
        // 内置插件的 id 永远不算第三方
        assert!(!is_remote("lol") && !is_remote("music"));
    }

    #[test]
    fn previews_suggest_ids_and_move_keys() {
        let entry = json!({"command": "npx", "args": ["-y", "@modelcontextprotocol/server-everything"],
                           "env": {"API_TOKEN": "t-123"}});
        let p = preview("", &entry, &[], &|id| id == "everything");
        assert_eq!(p["name"], "everything");
        assert_eq!(p["id"], "everything-2");
        assert_eq!(p["movedKeys"], json!(["API_TOKEN"]));
        assert_eq!(
            p["facts"]["package"],
            "@modelcontextprotocol/server-everything"
        );
        assert_eq!(p["facts"]["keys"], json!(["API_TOKEN"]));
        assert!(
            !p["facts"].to_string().contains("t-123"),
            "信任提示里不出现 Key"
        );
        let lol = preview(
            "LoL",
            &json!({"url": "https://x.example.com/mcp"}),
            &[],
            &|_| false,
        );
        assert_eq!(lol["id"], "lol-2", "和内置插件撞名");
        let bad = preview(
            "x",
            &json!({"type": "sse", "url": "https://x/sse"}),
            &[],
            &|_| false,
        );
        assert!(bad["error"].as_str().unwrap().contains("SSE"));
    }
}
