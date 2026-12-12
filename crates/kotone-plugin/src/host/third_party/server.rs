//! `mcp.json` 里的一项在 Kotone 里的样子（[`Server`]）：在新宿主里登记、起、停；它告诉过 Kotone 的东西（工具、资源、名字、
//! 图标、清单）记在磁盘上；三种第三方怎么接（[`Kind`]）。
//!
//! - **由新宿主起**：`Launch::Resolve`（起的时候才把 `${input:名字}` 换成凭据库里的 Key）；只给工具的插件按需启动（第一次
//!   用它的工具时），接桥的照它清单的 `activation`。生命周期、降权、日志、崩了重启都是宿主的。
//! - **工具清单记在磁盘上**（`<KOTONE_HOME>/plugins/<id>/remote-cache.json`，格式和 0.1 时一样）：Kotone 重开以后不用先把
//!   每个服务器都起一遍就知道它有哪些工具；配置变了（指纹不同）就不认旧的。
//! - **换接法**：宿主每次连上都列一遍（[`crate::host::Listing`]）；清单变了（第一次连上才知道它给了 0.2 清单、升级了、降回去了），
//!   就在宿主里换一种登记（同一个 id），[`Server::manifest_changes`] 的计数加一（外壳据此更新事件目录、插件卡片）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kotone_mcp::{Resource, Tool, ToolCallResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::config::ServerSpec;
use super::icon;
use super::manifest::{self as m, Given, Legacy};
use super::sanitize::{clean, clean_json};
use super::tools::{self, short_text, Visible};
use crate::host::{CallError, Launch, Listing, PluginHost, Status as HostStatus};
use crate::{Audience, Effect, Manifest};

/// 记工具清单的文件（在插件自己的目录里）。
pub const CACHE_FILE: &str = "remote-cache.json";
/// 0.1 时玩家自己写的清单（插件页“事件”一块里自己加的观察项写在这里）：0.2 起不再读，留着的提示一句。
pub const LOCAL_FILE: &str = "manifest.json";

/// 这次调用断在半路（连接断了、插件没在跑）。
fn lost(error: &CallError) -> bool {
    matches!(error, CallError::NotRunning { .. })
        || matches!(error, CallError::Failed(why) if why.starts_with("插件断开了"))
}

/// 读凭据库里这个插件的一个 Key（`${input:名字}` 的名字 → 值）。
pub type SecretFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// 服务器说的自己（握手时的 `serverInfo`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub icons: Vec<Value>,
    #[serde(default)]
    pub website_url: Option<String>,
}

/// 服务器告诉过 Kotone 的东西（记在磁盘上）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Known {
    /// 这份清单是哪一份配置连出来的（[`ServerSpec::fingerprint`]）。
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub tools: Vec<Tool>,
    #[serde(default)]
    pub resources: Vec<Resource>,
    #[serde(default)]
    pub server: Option<About>,
    /// 服务器给的清单的原文（`kotone://manifest`；没给 = None）。存原文：以后的 Kotone 认识更多字段时照样从原文读。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    /// 服务器给了、但用不了的原因（太大、不是文字），原文不存。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_error: Option<String>,
}

impl Known {
    fn from_listing(listing: &Listing, fingerprint: &str) -> Self {
        Self {
            fingerprint: fingerprint.to_string(),
            tools: listing
                .tools
                .iter()
                .filter_map(|t| serde_json::from_value(t.clone()).ok())
                .collect(),
            resources: listing
                .resources
                .iter()
                .filter_map(|r| serde_json::from_value(r.clone()).ok())
                .collect(),
            server: listing
                .server
                .as_ref()
                .and_then(|s| serde_json::from_value(s.clone()).ok()),
            manifest: listing.manifest.clone(),
            manifest_error: listing.manifest_error.clone(),
        }
    }
}

/// 连接的状态（插件卡片上显示；从宿主的六种状态换过来）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// 还没连（按需启动：第一次用时才连）、停了。
    NotConnected,
    /// 启动中、崩了等着重启。
    Connecting,
    Connected,
    /// 配置不对、没填 Key、出错了（等玩家点“重新连接”）。
    Failed,
}

/// 三种第三方（ADR 065 第 5 期）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// 0.2 清单：完整走桥。
    Bridge,
    /// 0.1 清单：只给工具，插件页提示升级。
    Legacy,
    /// 没有清单（或者清单读不进来、接不上桥）：只给工具。
    Plain,
}

/// 一个工具在 Kotone 里的样子（外壳再变成伙伴的工具清单）。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolInfo {
    /// Kotone 里的全名。
    pub name: String,
    /// 服务器说的说明（剥过看不见的字符、限过长）。
    pub description: String,
    /// 参数的 JSON Schema（剥过看不见的字符，顶层是 object）。
    pub parameters: Value,
    pub read_only: bool,
    /// 给谁：`Model` = 伙伴或自动化能调（0.2 清单 `visible_to` 有 `companion` 或 `automation`），`App` = 它自己的页面。
    pub visibility: Vec<Visible>,
    /// 伙伴看得到（进她的工具清单）。只写了 `visible_to = ["automation"]` 的只给自动化，她看不到、也调不了。
    pub companion: bool,
    /// 自动化看得到（进自动化的 `tool()` 和热键的目录）。只写了 `visible_to = ["companion"]` 的只给她。
    pub automation: bool,
    /// 结果用哪个页面显示（`_meta.ui.resourceUri`）。
    pub page: Option<String>,
}

/// 读出来的一个 MCP App 页面。
#[derive(Debug, Clone, PartialEq)]
pub struct AppPage {
    pub uri: String,
    pub text: String,
    /// 页面的 `_meta`（内容里的优先，没有就用 `resources/list` 里那一项的）：外壳从里面读 CSP、边框。
    pub meta: Option<Value>,
}

/// 宿主里登记成什么样（从磁盘上记着的、包里的、Kotone 带的清单算出来）。
#[derive(Debug, Clone, PartialEq)]
struct Plan {
    kind: Kind,
    /// 宿主里登记的清单：接桥的是插件自己的；只给工具的是合成的或者适配清单。
    manifest: Manifest,
    tools_only: bool,
    /// 清单从哪来：`local`（装进来的包）、`server`、`preset`、`none`。
    source: &'static str,
    preset: Option<String>,
    legacy: Option<Legacy>,
    /// 给了清单但接不上桥的原因。
    problem: Option<String>,
    /// 清单格式比这一版新（读不进来）：格式是几。
    newer: Option<String>,
    /// 清单里 Kotone 不认识的字段（读不进来）。
    unknown: Vec<String>,
    /// 适配清单的观察项挂在哪些游戏上。
    watch_games: Vec<String>,
}

impl Plan {
    fn tools_only(
        id: &str,
        source: &'static str,
        legacy: Option<Legacy>,
        broken: Option<m::Broken>,
    ) -> Self {
        let broken = broken.unwrap_or_default();
        Plan {
            kind: if legacy.is_some() {
                Kind::Legacy
            } else {
                Kind::Plain
            },
            manifest: m::stub_manifest(id),
            tools_only: true,
            source,
            preset: None,
            legacy,
            problem: (!broken.text.is_empty()).then_some(broken.text),
            newer: broken.newer,
            unknown: broken.unknown,
            watch_games: Vec::new(),
        }
    }
}

struct State {
    known: Known,
    trusted: bool,
    /// 配置不对、没填 Key（不是宿主的错，宿主里可能没登记它）。
    config_error: Option<String>,
    /// 这次起的时候填进去的 Key：出错的话里出现了就换成 `***`（[`Server::scrub`]）。
    secrets: Vec<String>,
    /// 本机存着的头像（ADR 049 D7）：`(下载的地址, data: 地址)`。
    icon: Option<(String, String)>,
    /// 这次运行里已经试过下载的地址。
    icon_tried: Option<String>,
    plan: Plan,
    /// 装进来的包里的 `messages/<BCP47>.json`（ADR 066“国际化”）：接桥时读进来，每次连上（列出工具、清单）时重读一次，
    /// 包换了也跟着变；给界面时不再读文件（[`Server::messages`]）。不接桥的是空的。
    messages: crate::i18n::Messages,
    /// 在宿主里登记上了（没登记上的原因在 `config_error`）。
    registered: bool,
    /// 宿主里那一份登记的编号（拿掉时只拿掉自己那一份）。
    serial: Option<u64>,
    /// 拆掉了（`mcp.json` 里删了、配置变了换一个）：之后不再换登记、不再登记。
    detached: bool,
}

/// `mcp.json` 里的一项（一个第三方插件）。
pub struct Server {
    id: String,
    spec: Result<ServerSpec, String>,
    fingerprint: String,
    dir: PathBuf,
    cache: PathBuf,
    replaced: Option<String>,
    host: PluginHost,
    secret: SecretFn,
    state: Mutex<State>,
    manifest_changed: tokio::sync::watch::Sender<u64>,
    /// 换登记时拿着：同一时间只换一次。
    switching: tokio::sync::Mutex<()>,
    /// 测试用：下一次 [`Server::call`] 过了开头那次等换登记以后先等它（[`Server::pause_next_call`]）。
    #[cfg(feature = "testing")]
    call_gate: Mutex<Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>>>,
}

/// `ui://` 地址 → 回环代理路径里的一段（`r` + 16 位十六进制，FNV-1a 64）：别人的 `ui://` 地址什么字都可能有，
/// 代理的路径只认小写字母、数字和连字符。
pub fn page_slug(uri: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in uri.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("r{hash:016x}")
}

/// 一个服务器的 MCP App 页面：`(ui:// 地址, 标题)`，来自 `resources/list` 里的 `ui://` 资源和工具的 `_meta.ui.resourceUri`。
pub fn app_pages(resources: &[Resource], tools: &[Tool]) -> Vec<(String, String)> {
    let mut pages: Vec<(String, String)> = Vec::new();
    for resource in resources {
        if resource.uri.starts_with("ui://") && !pages.iter().any(|(u, _)| *u == resource.uri) {
            let title = resource.title.as_deref().unwrap_or(&resource.name);
            pages.push((resource.uri.clone(), short_text(title, 40)));
        }
    }
    for tool in tools {
        if let Some(uri) = tools::ui_meta(tool).1 {
            if !pages.iter().any(|(u, _)| *u == uri) {
                let title = tool.title.as_deref().unwrap_or(&tool.name);
                pages.push((uri, short_text(title, 40)));
            }
        }
    }
    pages
}

impl Server {
    /// 登记一个第三方插件：读磁盘上记着的、算出怎么接，在宿主里登记（不启动）。配置写错了的不登记（卡片上说哪里不对）。
    /// `secret`：凭据库里这个插件的 Key（`${input:名字}`）。要在 tokio 运行时里调。
    pub fn attach(
        host: &PluginHost,
        id: &str,
        spec: Result<ServerSpec, String>,
        secret: SecretFn,
    ) -> Arc<Self> {
        let fingerprint = spec
            .as_ref()
            .map(ServerSpec::fingerprint)
            .unwrap_or_default();
        let dir = host.plugin_dir(id);
        let cache = dir.join(CACHE_FILE);
        let stored = std::fs::read_to_string(&cache)
            .ok()
            .and_then(|text| serde_json::from_str::<Known>(&text).ok());
        let replaced = stored
            .as_ref()
            .map(|k| k.fingerprint.clone())
            .filter(|old| !old.is_empty() && !fingerprint.is_empty() && *old != fingerprint);
        let known = stored
            .filter(|k| !fingerprint.is_empty() && k.fingerprint == fingerprint)
            .unwrap_or_default();
        let config_error = spec.as_ref().err().map(|e| format!("配置不对：{e}"));
        let server = Arc::new(Self {
            id: id.to_string(),
            fingerprint,
            dir,
            cache,
            replaced,
            host: host.clone(),
            secret,
            state: Mutex::new(State {
                known,
                trusted: false,
                config_error,
                secrets: Vec::new(),
                icon: None,
                icon_tried: None,
                plan: Plan::tools_only(id, "none", None, None),
                messages: crate::i18n::Messages::new(),
                registered: false,
                serial: None,
                detached: false,
            }),
            spec,
            manifest_changed: tokio::sync::watch::channel(0).0,
            switching: tokio::sync::Mutex::new(()),
            #[cfg(feature = "testing")]
            call_gate: Mutex::new(None),
        });
        let plan = server.plan();
        server.lock().plan = plan.clone();
        server.reload_messages(&plan);
        if server.spec.is_ok() {
            server.register(&plan);
        }
        server
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn spec(&self) -> &Result<ServerSpec, String> {
        &self.spec
    }

    /// 配置的指纹（配置写错了是空的）。
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// 这个插件上次连上时用的是另一份配置：那份配置的指纹（外壳据此清掉“总是允许”）。
    pub fn replaced_fingerprint(&self) -> Option<&str> {
        self.replaced.as_deref()
    }

    /// 记下玩家信任没信任这一份配置（信任以后它的观察项才查：ADR 065 第 5 期的保守做法，待玩家定）。
    pub fn set_trusted(&self, trusted: bool) {
        let changed = {
            let mut state = self.lock();
            let changed = state.trusted != trusted;
            state.trusted = trusted;
            changed
        };
        if changed {
            self.apply_watch_policy();
        }
    }

    /// 观察项什么时候能查（交给宿主）：信任过才查；连的不是本机的网址，间隔不低于 60 秒；适配清单的挂在它的游戏上。
    fn apply_watch_policy(&self) {
        let (trusted, games, registered) = {
            let state = self.lock();
            (
                state.trusted,
                state.plan.watch_games.clone(),
                state.registered,
            )
        };
        if !registered {
            return;
        }
        let remote = self
            .spec
            .as_ref()
            .ok()
            .and_then(ServerSpec::url)
            .is_some_and(|url| !super::url_host(url).is_some_and(|h| super::local_host(&h)));
        self.host.set_watch_policy(
            &self.id,
            crate::host::WatchPolicy {
                blocked: (!trusted)
                    .then(|| "还没信任这个插件：在它的设置里信任以后才查".to_string()),
                floor: remote.then(|| {
                    std::time::Duration::from_secs(crate::host::WATCH_REMOTE_FLOOR_SECONDS)
                }),
                games,
            },
        );
    }

    pub fn trusted(&self) -> bool {
        self.lock().trusted
    }

    pub fn known(&self) -> Known {
        self.lock().known.clone()
    }

    /// 插件自己的目录。
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// 三种第三方的哪一种。
    pub fn kind(&self) -> Kind {
        self.lock().plan.kind
    }

    /// 0.1 清单：插件页写“这个插件要升级到新标准”。
    pub fn needs_upgrade(&self) -> bool {
        self.kind() == Kind::Legacy
    }

    /// 宿主里登记的清单（接桥的是插件自己的）。
    pub fn manifest(&self) -> Manifest {
        self.lock().plan.manifest.clone()
    }

    /// 挂在哪些游戏上（接桥的：`activation.on_game` 加上 0.2 清单可选的 `games`（第 4 步 9e-1，[`m::games_of`]）；适配清单：观察项挂的
    /// 游戏；0.1 清单的 `games` 照旧）。
    pub fn games(&self) -> Vec<String> {
        let state = self.lock();
        match &state.plan.legacy {
            Some(legacy) => legacy.games.clone(),
            None if !state.plan.watch_games.is_empty() => state.plan.watch_games.clone(),
            None if state.plan.source != "none" => m::games_of(&state.plan.manifest),
            None => Vec::new(),
        }
    }

    /// 0.1 清单登记的事件（升级以后才收得到；事件目录里照样列着、标着为什么不会发生）。
    pub fn legacy_events(&self) -> Vec<m::LegacyEvent> {
        self.lock()
            .plan
            .legacy
            .as_ref()
            .map(|l| l.events.clone())
            .unwrap_or_default()
    }

    /// 清单（接桥的 0.2 清单）里的数据开关和许可说明：外壳拿去画开关、放进“风险和许可”。别的种类没有。
    pub fn sources_and_notices(&self) -> (Vec<crate::Source>, Vec<crate::Notice>) {
        let state = self.lock();
        if state.plan.kind == Kind::Bridge {
            (
                state.plan.manifest.sources.clone(),
                state.plan.manifest.notices.clone(),
            )
        } else {
            (Vec::new(), Vec::new())
        }
    }

    /// 是一直开着的（接桥的、`activation = "always"`）：开关开着就起。
    pub fn starts_always(&self) -> bool {
        self.lock().plan.manifest.start() == Some(crate::Start::Always)
    }

    /// 服务器给的清单（或者它自报的名字、接法）每变一次，这里的数加一。
    pub fn manifest_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.manifest_changed.subscribe()
    }

    /// 知道它有哪些工具了（连上过，或者磁盘上记着；接桥的看清单）。
    pub fn has_tools(&self) -> bool {
        let state = self.lock();
        if state.plan.tools_only {
            !state.known.tools.is_empty()
        } else {
            true
        }
    }

    // ---------- 怎么接 ----------

    fn url(&self) -> Option<String> {
        self.spec
            .as_ref()
            .ok()
            .and_then(ServerSpec::url)
            .map(str::to_string)
    }

    /// 照现在记着的算出怎么接：装进来的包 → 服务器给的清单 → Kotone 带的适配清单 → 只给工具。
    fn plan(&self) -> Plan {
        let version = self.host.config().kotone_version.clone();
        let known = self.known();
        let id = self.id.as_str();
        let bridged = |manifest: Manifest, source: &'static str| -> Plan {
            match m::bridge_problem(&manifest, id, &version) {
                None => Plan {
                    kind: Kind::Bridge,
                    manifest,
                    tools_only: false,
                    source,
                    preset: None,
                    legacy: None,
                    problem: None,
                    newer: None,
                    unknown: Vec::new(),
                    watch_games: Vec::new(),
                },
                Some(problem) => Plan::tools_only(
                    id,
                    source,
                    None,
                    Some(m::Broken {
                        text: problem,
                        ..m::Broken::default()
                    }),
                ),
            }
        };
        if let Some(text) = m::package_manifest(&self.dir) {
            return match m::read(&text, true) {
                Given::Current(manifest) => bridged(*manifest, "local"),
                Given::Broken(why) => Plan::tools_only(id, "local", None, Some(why)),
                Given::Legacy(legacy) => Plan::tools_only(id, "local", Some(legacy), None),
                Given::None => Plan::tools_only(id, "none", None, None),
            };
        }
        let given = match (&known.manifest, &known.manifest_error) {
            (Some(text), _) => m::read(text, false),
            (None, Some(error)) => Given::broken(error.clone()),
            (None, None) => Given::None,
        };
        match given {
            Given::Current(manifest) => bridged(*manifest, "server"),
            Given::Legacy(legacy) => Plan::tools_only(id, "server", Some(legacy), None),
            Given::Broken(why) => Plan::tools_only(id, "server", None, Some(why)),
            Given::None => {
                let name = known.server.as_ref().map(|s| s.name.as_str());
                match m::preset_for(self.url().as_deref(), name, id) {
                    Some(preset) => Plan {
                        kind: Kind::Plain,
                        manifest: preset.manifest,
                        tools_only: true,
                        source: "preset",
                        preset: Some(preset.id),
                        legacy: None,
                        problem: None,
                        newer: None,
                        unknown: Vec::new(),
                        watch_games: preset.games,
                    },
                    None => Plan::tools_only(id, "none", None, None),
                }
            }
        }
    }

    /// 宿主起它用的：起的时候才把 Key 填进去；装进来的包，程序在包里找、工作目录是包。
    fn launch(&self) -> Launch {
        let spec = self.spec.clone();
        let id = self.id.clone();
        let home = self.host.config().home.clone();
        let secret = self.secret.clone();
        let package = self.dir.join(crate::host::package::PACKAGE_DIR);
        let kind = match &spec {
            Ok(spec) if !spec.is_stdio() => "http",
            _ => "stdio",
        };
        Launch::Resolve {
            kind,
            resolve: Arc::new(move || {
                let spec = spec.as_ref().map_err(|e| format!("配置不对：{e}"))?;
                if crate::host::market::is_migrated_plugin(&id) {
                    crate::host::market::verify_migrated_install(&home, &id, spec)?;
                }
                let mut launch = spec.resolve(&|name| secret(name)).map_err(|missing| {
                    format!(
                        "还没填 Key：{}（在左侧栏「插件」里这个插件的卡片上填）",
                        missing.join("、")
                    )
                })?;
                if let Launch::Stdio {
                    command, cwd, env, ..
                } = &mut launch
                {
                    // 保留隔离实例的语义，不让测试进程找到玩家的真实游戏目录。
                    for key in crate::host::market::migration_for(&id)
                        .into_iter()
                        .flat_map(|m| &m.env)
                    {
                        if let Ok(value) = std::env::var(key) {
                            env.insert(key.clone(), value);
                        }
                    }
                    if package.join(crate::MANIFEST_FILE).is_file() {
                        let local = package.join(command.as_str());
                        if local.is_file() {
                            *command = local.to_string_lossy().into_owned();
                        }
                        if cwd.is_none() {
                            *cwd = Some(package.clone());
                        }
                    }
                }
                // 这次填进去的 Key：宿主写原因、日志、诊断前换成 ***
                let secrets = spec.keys().iter().filter_map(|n| secret(n)).collect();
                Ok(crate::host::Resolved { launch, secrets })
            }),
        }
    }

    /// 在宿主里登记（同一个 id 只登记一份），开始听它连上时列出来的东西。
    fn register(self: &Arc<Self>, plan: &Plan) {
        if self.lock().detached {
            return;
        }
        let added = if plan.tools_only {
            self.host
                .add_tools_only(plan.manifest.clone(), self.launch())
        } else {
            let migrated = crate::host::market::is_migrated_plugin(&self.id);
            let verify = if migrated {
                self.spec.as_ref().map_err(Clone::clone).and_then(|spec| {
                    crate::host::market::verify_migrated_install(
                        &self.host.config().home,
                        &self.id,
                        spec,
                    )
                })
            } else {
                Ok(())
            };
            verify.and_then(|()| {
                self.host
                    .add_checked(plan.manifest.clone(), self.launch(), migrated)
            })
        };
        let mut state = self.lock();
        match added {
            Ok(()) => {
                state.registered = true;
                state.serial = self.host.serial(&self.id);
                drop(state);
                self.apply_watch_policy();
                self.listen();
            }
            Err(why) => {
                state.registered = false;
                state.serial = None;
                state.config_error = Some(why);
            }
        }
    }

    /// 宿主每列一次（连上、工具变了），记下来；清单变了就换登记。
    fn listen(self: &Arc<Self>) {
        let Some(mut changes) = self.host.listing_changes(&self.id) else {
            return;
        };
        let server = Arc::downgrade(self);
        self.host.runtime().spawn(async move {
            while changes.changed().await.is_ok() {
                let Some(server) = server.upgrade() else {
                    break;
                };
                if server.on_listing().await {
                    // 换了登记：新的那份另有人听
                    break;
                }
            }
        });
    }

    /// 宿主列出来了：记下来，接法变了就换。返回换了没有。
    async fn on_listing(self: &Arc<Self>) -> bool {
        let Some(listing) = self.host.listing(&self.id) else {
            return false;
        };
        let known = Known::from_listing(&listing, &self.fingerprint);
        let before = self.known();
        let changed = before.manifest != known.manifest
            || before.manifest_error != known.manifest_error
            || before.server.as_ref().map(|s| &s.name) != known.server.as_ref().map(|s| &s.name);
        self.remember(known);
        self.ensure_icon();
        let switched = self.switch_if_needed().await;
        if changed || switched {
            self.manifest_changed
                .send_modify(|n| *n = n.wrapping_add(1));
        }
        switched
    }

    /// 照现在记着的重新算怎么接；和宿主里登记的不一样就换（同一个 id：先停、拿掉，再登记；原来在跑的接着起）。
    async fn switch_if_needed(self: &Arc<Self>) -> bool {
        let _switching = self.switching.lock().await;
        let plan = self.plan();
        // 连上了（刚列出工具和清单）：包里的文字重读一次（包可能换过）
        self.reload_messages(&plan);
        {
            let mut state = self.lock();
            // 已经拆掉了（删了、配置变了换一个）：不再换登记，免得把拆掉的又登记回去
            if state.detached || plan == state.plan || self.spec.is_err() {
                return false;
            }
            // 宿主里登记的一样（只给工具、同一份合成的清单）：只换插件页看的那些，不用重新登记
            if plan.tools_only == state.plan.tools_only && plan.manifest == state.plan.manifest {
                state.plan = plan;
                return false;
            }
        }
        // 列出来是在起插件的半路（握手完、还没标“运行中”）：等它起完再换，免得把正在起的那一次停掉
        let deadline = std::time::Instant::now() + self.host.config().limits.startup;
        while self.host.status(&self.id).map(|s| s.status) == Some(HostStatus::Starting)
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        self.reregister(plan, std::future::ready(())).await
    }

    /// 换登记（调的人拿着 `switching`）：拿掉自己那一份、照 `plan` 再登记，原来在跑的接着起。拿掉以后、登记上以前这一段里
    /// `registered` 是 false：[`Server::call`] 碰上了等换完再调（第 4 步 9e-2）。`between`：拿掉以后、登记以前等它完（正式的
    /// 马上完；测试用它逼出这一段，[`Server::reregister_pausing`]）。
    async fn reregister(
        self: &Arc<Self>,
        plan: Plan,
        between: impl std::future::Future<Output = ()>,
    ) -> bool {
        let was_running = self.host.status(&self.id).map(|s| s.status) == Some(HostStatus::Running);
        // 只拿掉自己那一份登记（等的时候别人可能已经换上了新的）
        let serial = self.lock().serial;
        if let Some(serial) = serial {
            self.host.remove_registration(&self.id, serial).await;
        }
        {
            let mut state = self.lock();
            if state.detached {
                return false;
            }
            state.plan = plan.clone();
            state.registered = false;
            state.serial = None;
        }
        between.await;
        self.register(&plan);
        if was_running {
            let _ = self.host.ensure_started(&self.id).await;
        }
        true
    }

    /// 测试用：照现在的接法重新登记一次（和认出清单时换登记走同一段），拿掉旧的以后、登记新的以前等 `between` 完——逼出换登记的
    /// 那一段空窗（第 4 步 9e-2）。
    #[cfg(feature = "testing")]
    pub async fn reregister_pausing(
        self: &Arc<Self>,
        between: impl std::future::Future<Output = ()>,
    ) -> bool {
        let _switching = self.switching.lock().await;
        let plan = self.lock().plan.clone();
        self.reregister(plan, between).await
    }

    /// 测试用：下一次 [`Server::call`] 过了开头那次等换登记以后、连插件以前先等 `gate` 完——逼出“开头没在换，连的时候
    /// 换上了”那一段（第 4 步 9e-2 审查）。
    #[cfg(feature = "testing")]
    pub fn pause_next_call(&self, gate: impl std::future::Future<Output = ()> + Send + 'static) {
        *self.call_gate.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::pin(gate));
    }

    fn remember(&self, known: Known) {
        if let Some(dir) = self.cache.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string(&known) {
            let _ = std::fs::write(&self.cache, text);
        }
        self.lock().known = known;
    }

    // ---------- 连接 ----------

    /// 配置不对、没填 Key：记下来，回原因。
    fn precheck(&self) -> Result<(), String> {
        let spec = match &self.spec {
            Ok(spec) => spec,
            Err(e) => return Err(format!("配置不对：{e}")),
        };
        let secrets: Vec<String> = spec
            .keys()
            .iter()
            .filter_map(|n| (self.secret)(n))
            .collect();
        if let Err(missing) = spec.resolve(&|name| (self.secret)(name)) {
            let why = format!(
                "还没填 Key：{}（在左侧栏「插件」里这个插件的卡片上填）",
                missing.join("、")
            );
            self.lock().config_error = Some(why.clone());
            return Err(why);
        }
        let mut state = self.lock();
        state.secrets = secrets;
        if !state.registered {
            return Err(state
                .config_error
                .clone()
                .unwrap_or_else(|| "没在插件桥里登记上".into()));
        }
        state.config_error = None;
        Ok(())
    }

    /// 连上（已经在跑就不动）。`force`：重新连接（玩家点“重新连接”、刚打开开关）：停掉现在的、清掉崩溃记录再起。
    pub async fn connect(&self, force: bool) -> Result<(), String> {
        self.precheck()?;
        let result = if force {
            self.host.restart(&self.id).await
        } else {
            self.host
                .ensure_started(&self.id)
                .await
                .map_err(|e| e.to_string())
        };
        result.map_err(|e| self.scrub(&e))
    }

    /// 断开（开关关了、删掉了、换了 Key）：子进程连同它启动的进程一起结束。下一次用时再起。
    pub async fn disconnect(&self) {
        self.host.stop(&self.id).await;
    }

    /// 从宿主里拿掉（`mcp.json` 里删了、配置变了换一个）：先打上“拆掉了”，正在换登记的不会再登记回去；只拿掉自己那一份登记
    /// （同一个 id 新的那份不动）。
    pub async fn detach(&self) {
        let _switching = self.switching.lock().await;
        let serial = {
            let mut state = self.lock();
            state.detached = true;
            state.registered = false;
            state.serial.take()
        };
        if let Some(serial) = serial {
            self.host.remove_registration(&self.id, serial).await;
        }
    }

    /// 是否已经从宿主里拆掉（[`Server::detach`] 后不可再复用，重载时必须重新 [`Server::attach`]）。
    pub fn is_detached(&self) -> bool {
        self.lock().detached
    }

    /// 删掉这个插件时清干净（[`super::forget`]）：装进来的包、记着的工具清单、它经桥存的凭据。数据目录 `data/` 不动（ADR 065
    /// 没写删插件时删不删，待玩家定）。要先 [`Server::detach`]。
    pub fn purge(&self) {
        super::forget(&self.host, &self.id);
    }

    /// 连续失败停下的观察项再试（玩家点了“重试”）。`event` 是短名或全名。
    pub fn retry_watch(&self, event: &str) {
        let full = if event.starts_with(&format!("{}.", self.id)) {
            event.to_string()
        } else {
            format!("{}.{event}", self.id)
        };
        self.host.retry_watch(&self.id, &full);
    }

    pub fn status(&self) -> Status {
        let state = self.lock();
        if state.config_error.is_some() {
            return Status::Failed;
        }
        drop(state);
        match self.host.status(&self.id).map(|s| s.status) {
            None => Status::Failed,
            Some(HostStatus::NotStarted | HostStatus::Stopped) => Status::NotConnected,
            Some(HostStatus::Starting | HostStatus::Retrying) => Status::Connecting,
            Some(HostStatus::Running) => Status::Connected,
            Some(HostStatus::Error) => Status::Failed,
        }
    }

    /// 出错的原因（配置、Key、宿主说的：崩了、起不来）。
    pub fn error(&self) -> Option<String> {
        if let Some(error) = self.lock().config_error.clone() {
            return Some(error);
        }
        let status = self.host.status(&self.id)?;
        match status.status {
            HostStatus::Error | HostStatus::Retrying => status.reason.map(|r| self.scrub(&r)),
            _ => None,
        }
    }

    /// 出错的话里去掉填进去的 Key（这些话会进插件卡片，也会经“没连上”发给模型）。
    pub fn scrub(&self, text: &str) -> String {
        crate::host::log::scrub_secrets(text, &self.lock().secrets)
    }

    /// “这个插件现在没连上”的说法（伙伴照着跟玩家说：说下一步）。
    pub fn offline(&self, reason: &str) -> String {
        format!(
            "「{}」插件现在没连上（{}）。玩家可以在左侧栏的「插件」里重新连接",
            self.id,
            self.scrub(reason)
        )
    }

    // ---------- 工具 ----------

    /// 全部工具在 Kotone 里的样子（给伙伴的和只给页面的；名字不合规矩的、重名的不要）。
    pub fn tool_list(&self) -> Vec<ToolInfo> {
        let state = self.lock();
        let page_of = |name: &str| {
            state
                .known
                .tools
                .iter()
                .find(|t| t.name == name)
                .and_then(|t| tools::ui_meta(t).1)
        };
        if !state.plan.tools_only {
            return state
                .plan
                .manifest
                .tools
                .iter()
                .map(|t| {
                    let mut visibility = Vec::new();
                    // 伙伴、自动化调工具走同一条路（给“模型”的）；只给自动化的另记 companion = false，她的清单里没有、她也调不了
                    if t.visible_to
                        .iter()
                        .any(|a| matches!(a, Audience::Companion | Audience::Automation))
                    {
                        visibility.push(Visible::Model);
                    }
                    let companion = t.visible_to.contains(&Audience::Companion);
                    let automation = t.visible_to.contains(&Audience::Automation);
                    if t.visible_to.contains(&Audience::Page) {
                        visibility.push(Visible::App);
                    }
                    ToolInfo {
                        name: t.name.clone(),
                        description: clean(t.description.trim(), tools::MAX_DESCRIPTION),
                        parameters: object_schema(&t.input_schema),
                        read_only: t.effect == Effect::Read,
                        visibility,
                        companion,
                        automation,
                        page: t.result_card.clone().or_else(|| page_of(&t.name)),
                    }
                })
                .collect();
        }
        let mut seen = std::collections::HashSet::new();
        state
            .known
            .tools
            .iter()
            .filter(|t| tools::valid_tool_name(&t.name) && seen.insert(t.name.clone()))
            .map(|t| {
                let said = t
                    .description
                    .as_deref()
                    .filter(|d| !d.trim().is_empty())
                    .or(t.title.as_deref())
                    .unwrap_or("");
                let (visibility, page) = tools::ui_meta(t);
                let companion = visibility.contains(&Visible::Model);
                ToolInfo {
                    name: tools::kotone_name(&self.id, &t.name),
                    description: clean(said.trim(), tools::MAX_DESCRIPTION),
                    parameters: object_schema(&t.input_schema),
                    read_only: tools::read_only(t),
                    visibility,
                    companion,
                    automation: companion,
                    page,
                }
            })
            .collect()
    }

    /// 调一个工具（`tool` 是 Kotone 里的全名），结果原样交回（外壳变成伙伴看的样子）。连不上、掉线、服务器报错都变成一句
    /// 给人看的话（Key 换成 `***`）。
    pub async fn call(&self, tool: &str, arguments: &Value) -> Result<ToolCallResult, String> {
        // 正在换登记（第一次连上才认出清单、同一个 id 重新登记）：等换完再调。第 4 步 9e-2：以前在拿掉旧登记、还没登记上新的
        // 那一段里调，直接回“没在插件桥里登记上”（玩家在认出一条龙的那一刻调工具也会撞上）。
        // 最长等多久：一次换登记 = 等正在起的那一次起完（最多起插件的时限 `limits.startup`，默认 10 秒）+ 拿掉旧登记（停进程，
        // 最多关闭宽限 `limits.shutdown_grace`，默认 3 秒，到时强杀）+ 原来在跑的重新起（最多 `limits.startup`）——默认合计
        // 约 23 秒；下面“连不上再等一次”最多再等一次换登记。换登记卡住（起插件超时）时照这些时限放开，调用跟着回“没连上”。
        self.wait_switch().await;
        #[cfg(feature = "testing")]
        {
            let gate = self
                .call_gate
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            if let Some(gate) = gate {
                gate.await;
            }
        }
        if !self.tool_list().iter().any(|t| t.name == tool) {
            let mine = tools::server_name(&self.id, tool).is_some();
            if !mine || !self.lock().plan.tools_only {
                return Err(format!("{tool} 不是「{}」插件的工具", self.id));
            }
        }
        let arguments = match arguments {
            Value::Null | Value::Object(_) => arguments.clone(),
            _ => return Err("参数要是一个 JSON 对象".into()),
        };
        // 停了的（换了 Key、开关关过又开）先起；按需的宿主自己会起
        if self.status() != Status::Connected {
            if let Err(error) = self.connect(false).await {
                // 等完以后才开始换的登记（这一段里 `registered` 是 false，只在拿着 `switching` 时改）：换完再连一次
                let switching = {
                    let state = self.lock();
                    !state.registered && !state.detached && state.config_error.is_none()
                };
                if !switching {
                    return Err(self.offline(&error));
                }
                self.wait_switch().await;
                self.connect(false).await.map_err(|e| self.offline(&e))?;
            }
        }
        let serial = self.lock().serial;
        let mut result = self.host.call_tool(tool, arguments.clone()).await;
        // 第一次连上才认出它的清单、换了登记（同一个 id 重新起）：在路上的这一次断了，换好以后再调一次
        if result.as_ref().is_err_and(lost) {
            self.wait_switch().await;
            if self.lock().serial != serial {
                if self.status() != Status::Connected {
                    self.connect(false).await.map_err(|e| self.offline(&e))?;
                }
                result = self.host.call_tool(tool, arguments).await;
            }
        }
        match result {
            Ok(outcome) => serde_json::from_value(outcome.raw)
                .map_err(|e| format!("「{}」插件的 {tool} 回的不是工具结果：{e}", self.id)),
            Err(error @ CallError::NotRunning { .. }) => Err(self.offline(&error.to_string())),
            // 调的时候进程退出了、连接断了（宿主会按退避把它重新起来）
            Err(CallError::Failed(why)) if why.starts_with("插件断开了") => {
                Err(self.offline(&why))
            }
            Err(error) => Err(format!(
                "「{}」插件的 {tool} 出错：{}",
                self.id,
                short_text(&self.scrub(&error.to_string()), 500)
            )),
        }
    }

    /// 等正在换的登记换完。
    async fn wait_switch(&self) {
        drop(self.switching.lock().await);
    }

    // ---------- 页面 ----------

    /// 它的 MCP App 页面：`(ui:// 地址, 标题)`（[`app_pages`]，接桥的再加清单里的整页）。
    pub fn app_pages(&self) -> Vec<(String, String)> {
        let state = self.lock();
        let mut pages = app_pages(&state.known.resources, &state.known.tools);
        if !state.plan.tools_only {
            for page in &state.plan.manifest.pages {
                if !pages.iter().any(|(u, _)| *u == page.uri) {
                    pages.push((page.uri.clone(), short_text(&page.title, 40)));
                }
            }
            // resources/list 尚未刷新时，历史卡片也能按清单 URI 读取。
            for card in &state.plan.manifest.cards {
                if !pages.iter().any(|(u, _)| *u == card.uri) {
                    pages.push((card.uri.clone(), short_text(&card.title, 40)));
                }
            }
            // 侧栏底部的小页面（ADR 066 第 3 期）：也是它给的页面（归属、读资源照别的页面）
            if let Some(sidebar) = &state.plan.manifest.sidebar {
                if !pages.iter().any(|(u, _)| *u == sidebar.uri) {
                    pages.push((
                        sidebar.uri.clone(),
                        short_text(&state.plan.manifest.name, 40),
                    ));
                }
            }
        }
        pages
    }

    /// 清单 `[sidebar]` 声明的侧栏小页面（只有接桥的 0.2 清单有；ADR 066 第 3 期）。
    pub fn sidebar_uri(&self) -> Option<String> {
        let state = self.lock();
        if state.plan.kind != Kind::Bridge {
            return None;
        }
        state.plan.manifest.sidebar.as_ref().map(|s| s.uri.clone())
    }

    /// 给玩家看的字（ADR 066“国际化”）：装进来的包里的 `messages/<BCP47>.json` 和清单的默认语言。界面按玩家的语言挑
    /// （`crate::i18n::resolve`）。只有接桥的 0.2 清单有；没有包、没有文件时是空的。读的是记着的那份（[`Self::reload_messages`]）。
    pub fn messages(&self) -> (Option<String>, crate::i18n::Messages) {
        let state = self.lock();
        if state.plan.kind != Kind::Bridge {
            return (None, crate::i18n::Messages::new());
        }
        let default = state.plan.manifest.i18n.as_ref().map(|i| i.default.clone());
        (default, state.messages.clone())
    }

    /// 读包里的文字记下来（登记时、每次连上时）：照这份 `plan` 接桥才读，不接桥的清空。
    fn reload_messages(&self, plan: &Plan) {
        let messages = if plan.kind == Kind::Bridge {
            crate::i18n::load(&self.dir.join(crate::host::package::PACKAGE_DIR))
        } else {
            crate::i18n::Messages::new()
        };
        self.lock().messages = messages;
    }

    /// 这个 `ui://` 地址是不是这个服务器给的（归属按“哪个服务器给的”记，不按地址的写法）。
    pub fn owns_uri(&self, uri: &str) -> bool {
        self.app_pages().iter().any(|(u, _)| u == uri)
    }

    /// 回环代理路径里的一段 → 页面地址。
    pub fn uri_for_slug(&self, slug: &str) -> Option<String> {
        self.app_pages()
            .into_iter()
            .map(|(uri, _)| uri)
            .find(|uri| page_slug(uri) == slug)
    }

    /// 读它的一个 MCP App 页面（`resources/read`）。
    pub async fn read_app(&self, uri: &str) -> Result<AppPage, String> {
        if !self.owns_uri(uri) {
            return Err(format!("「{}」插件没有页面 {uri}", self.id));
        }
        if self.status() != Status::Connected {
            self.connect(false).await.map_err(|e| self.offline(&e))?;
        }
        let read = self
            .host
            .read_resource(&self.id, uri)
            .await
            .map_err(|e| self.scrub(&format!("读不了 {uri}：{e}")))?;
        let mime = read
            .mime_type
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase()
            .replace(' ', "");
        if !mime.starts_with("text/html") {
            return Err(format!("{uri} 不是 MCP App 的网页（类型是 {mime}）"));
        }
        let listed = self
            .known()
            .resources
            .into_iter()
            .find(|r| r.uri == uri)
            .and_then(|r| r.meta);
        let meta = read.meta.filter(|m| m.get("ui").is_some()).or(listed);
        Ok(AppPage {
            uri: uri.to_string(),
            text: read.text,
            meta,
        })
    }

    // ---------- 头像 ----------

    /// 头像（ADR 049 D7 第 2 条）：服务器只给了 `https://` 的图标时，本机存着就读进来；没存过就在后台下载一次存到插件自己的
    /// 目录。下不来就算了（界面用首字块），这次运行里不再试同一个地址。
    pub fn ensure_icon(self: &Arc<Self>) {
        let Some(src) = self.icon_to_fetch() else {
            return;
        };
        let dir = self.dir.clone();
        let server = Arc::downgrade(self);
        self.host.runtime().spawn(async move {
            let Ok(fetched) = kotone_mcp::fetch_icon(&src).await else {
                return;
            };
            if let (Ok(data), Some(server)) = (icon::save(&dir, &src, &fetched), server.upgrade()) {
                server.lock().icon = Some((src, data));
            }
        });
    }

    fn icon_to_fetch(&self) -> Option<String> {
        let src = {
            let mut state = self.lock();
            let icons = state
                .known
                .server
                .as_ref()
                .map(|s| s.icons.as_slice())
                .unwrap_or(&[]);
            let Some(src) = icon::wanted(icons) else {
                state.icon = None;
                return None;
            };
            if state.icon.as_ref().is_some_and(|(s, _)| *s == src)
                || state.icon_tried.as_deref() == Some(src.as_str())
            {
                return None;
            }
            state.icon_tried = Some(src.clone());
            src
        };
        if let Some(data) = icon::load(&self.dir, &src) {
            self.lock().icon = Some((src, data));
            return None;
        }
        Some(src)
    }

    // ---------- 给界面 ----------

    /// 给界面的样子（插件卡片）：连接状态、错误、服务器说的自己、页面、工具数、三种第三方的哪一种。
    pub fn describe(&self) -> Value {
        let status = self.status();
        let error = self.error();
        // MCP 资源还包含卡片、侧栏。已声明完整页面时，导航只按清单的顺序展示。
        let manifest = self.manifest();
        let pages: Vec<Value> = if manifest.pages.is_empty() {
            self.app_pages()
                .into_iter()
                .map(|(uri, title)| json!({"uri": uri, "title": title, "slug": page_slug(&uri)}))
                .collect()
        } else {
            manifest.pages.iter().map(|p| json!({"uri": p.uri, "title": short_text(&p.title, 40), "slug": page_slug(&p.uri)})).collect()
        };
        let cards: Vec<Value> = manifest
            .cards
            .iter()
            .map(|card| json!({"uri":card.uri,"title":short_text(&card.title,40)}))
            .collect();
        let tool_count = self.tool_list().len();
        let sidebar = self
            .sidebar_uri()
            .map(|uri| json!({"uri": uri, "slug": page_slug(&uri)}));
        let (default, messages) = self.messages();
        let i18n = (default.is_some() || !messages.is_empty())
            .then(|| json!({"default": default, "messages": messages}));
        let state = self.lock();
        let server = state.known.server.as_ref().map(|about| {
            let local = state.icon.as_ref().map(|(_, data)| json!({"src": data}));
            let icons: Vec<Value> = local
                .into_iter()
                .chain(about.icons.iter().filter(|i| icon_ok(i)).cloned())
                .collect();
            json!({
                "name": short_text(&about.name, 60),
                "title": about.title.as_deref().map(|t| short_text(t, 60)),
                "version": short_text(&about.version, 30),
                "description": about.description.as_deref().map(|d| short_text(d, 300)),
                "icons": icons,
                "websiteUrl": about.website_url.as_deref().filter(|u| u.starts_with("https://") || u.starts_with("http://")),
            })
        });
        let skipped: Vec<String> = if state.plan.tools_only {
            state
                .known
                .tools
                .iter()
                .map(|t| t.name.clone())
                .filter(|n| !tools::valid_tool_name(n))
                .collect()
        } else {
            Vec::new()
        };
        json!({
            "status": status,
            "error": error,
            "trusted": state.trusted,
            "server": server,
            "pages": pages,
            "cards": cards,
            "toolCount": tool_count,
            "skippedTools": skipped,
            "kind": state.plan.kind,
            "needsUpgrade": state.plan.kind == Kind::Legacy,
            "sidebar": sidebar,
            "i18n": i18n,
        })
    }

    /// 连续失败停下了的观察项（第一个）：`(事件说明, 原因)`，插件卡片上说。
    pub fn watch_stopped(&self) -> Option<(String, String)> {
        let runs = self.host.watch_runs(&self.id);
        let state = self.lock();
        runs.into_iter().find_map(|(event, run)| match run.state {
            crate::host::WatchState::Stopped(reason) => {
                let label = state
                    .plan
                    .manifest
                    .event(&event)
                    .map(|e| e.label.clone())
                    .unwrap_or(event);
                Some((label, reason))
            }
            _ => None,
        })
    }

    /// 插件目录里还留着 0.1 时玩家自己写的 `manifest.json`（插件页“事件”一块里玩家自己加的观察项写在那里），而且写了东西：
    /// 0.2 起不再读它，插件页提示一句这些事件不再生效。
    pub fn stale_local_manifest(&self) -> bool {
        let Ok(text) = std::fs::read_to_string(self.dir.join(LOCAL_FILE)) else {
            return false;
        };
        match serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}')) {
            Ok(Value::Object(map)) => map.values().any(|v| match v {
                Value::Array(items) => !items.is_empty(),
                Value::Object(o) => !o.is_empty(),
                Value::Null => false,
                Value::String(s) => !s.trim().is_empty(),
                _ => true,
            }),
            Ok(_) => false,
            // 写坏了也算写了东西
            Err(_) => !text.trim().is_empty(),
        }
    }

    /// 插件页要的清单（字段照 0.1 时的样子，界面不用大改）：从哪来、标准、游戏、事件（短名）、观察项、风险说明、问题；
    /// 0.1 的另给 `needsUpgrade`、`legacyEvents`（升级以后才收得到的事件）。
    pub fn manifest_view(&self) -> Value {
        let running = self.status() == Status::Connected;
        let state = self.lock();
        let plan = &state.plan;
        let short = |full: &str| {
            full.strip_prefix(&format!("{}.", self.id))
                .unwrap_or(full)
                .to_string()
        };
        let loaded = plan.source != "none" && plan.legacy.is_none() && plan.problem.is_none();
        let (standard, games, risk) = match &plan.legacy {
            Some(legacy) => (
                legacy.standard.clone(),
                legacy.games.clone(),
                legacy.risk.clone(),
            ),
            None => (
                crate::STANDARD.to_string(),
                if loaded {
                    m::games_of(&plan.manifest)
                } else {
                    Vec::new()
                },
                plan.manifest
                    .notices
                    .iter()
                    .find(|n| n.id == "risk")
                    .map(|n| n.body.clone()),
            ),
        };
        let events: Vec<Value> = if loaded {
            plan.manifest
                .events
                .iter()
                .map(|e| {
                    json!({"name": short(&e.name), "label": e.label, "data": m::event_fields(&e.schema)})
                })
                .collect()
        } else {
            Vec::new()
        };
        let watches: Vec<Value> = if loaded {
            plan.manifest
                .watches
                .iter()
                .map(|w| {
                    json!({"event": short(&w.event), "tool": w.tool, "arguments": w.arguments,
                           "everySeconds": w.every_seconds, "compare": w.compare, "field": w.field,
                           "to": w.to, "list": w.list, "id": w.id})
                })
                .collect()
        } else {
            Vec::new()
        };
        // 不认识的字段、格式更新的清单：读不进来的原因里已经说了，这里另列给作者看的小字，问题里就不重复了
        let problems: Vec<Value> = plan
            .problem
            .iter()
            .filter(|_| plan.unknown.is_empty() && plan.newer.is_none())
            .map(|text| json!({"from": plan.source, "text": text}))
            .collect();
        let unknown: Vec<Value> = plan
            .unknown
            .iter()
            .map(|field| json!({"from": plan.source, "text": field}))
            .collect();
        let legacy_events: Vec<Value> = plan
            .legacy
            .iter()
            .flat_map(|l| l.events.iter())
            .map(|e| json!({"name": e.name, "label": e.label, "data": e.data}))
            .collect();
        let standard = match (&plan.newer, plan.legacy.is_some()) {
            (Some(newer), _) => newer.clone(),
            _ => standard,
        };
        json!({
            "source": plan.source,
            "manifest": {
                "standard": standard,
                "games": games,
                "events": events,
                "watches": watches,
                "risk": risk,
            },
            "preset": plan.preset,
            "local": plan.source == "local",
            "newerStandard": plan.newer.is_some(),
            "unknown": unknown,
            "problems": problems,
            "hostStandard": crate::STANDARD,
            "needsUpgrade": plan.kind == Kind::Legacy,
            "bridge": plan.kind == Kind::Bridge,
            "legacyEvents": legacy_events,
            "legacyWatches": plan.legacy.as_ref().map_or(0, |l| l.watches),
            "staleLocal": self.stale_local_manifest(),
            "running": running,
        })
    }

    /// 观察项的样子（插件页“事件”一块）：宿主替插件跑的（接桥的、适配清单的）。样子照宿主的（在查 / 等着 / 不能查 / 停了）；
    /// 插件没在跑是等着。
    pub fn watches_view(&self) -> Vec<Value> {
        let runs: std::collections::BTreeMap<String, crate::host::WatchRun> =
            self.host.watch_runs(&self.id).into_iter().collect();
        let blocked =
            (!self.trusted()).then(|| "还没信任这个插件：在它的设置里信任以后才查".to_string());
        let state = self.lock();
        let plan = &state.plan;
        if plan.legacy.is_some() || plan.problem.is_some() {
            return Vec::new();
        }
        let remote = self
            .spec
            .as_ref()
            .ok()
            .and_then(ServerSpec::url)
            .is_some_and(|url| !super::url_host(url).is_some_and(|h| super::local_host(&h)));
        let floor = if remote {
            std::time::Duration::from_secs(crate::host::WATCH_REMOTE_FLOOR_SECONDS)
        } else {
            self.host.config().limits.watch_floor
        };
        let second = self.host.config().limits.watch_second;
        plan.manifest
            .watches
            .iter()
            .map(|w| {
                let short = w
                    .event
                    .strip_prefix(&format!("{}.", self.id))
                    .unwrap_or(&w.event)
                    .to_string();
                let label = plan
                    .manifest
                    .event(&w.event)
                    .map(|e| e.label.clone())
                    .unwrap_or_else(|| short.clone());
                let interval = crate::host::watch_interval(w, second, floor);
                let run = runs.get(&w.event);
                let status = match run.map(|r| &r.state) {
                    Some(crate::host::WatchState::Polling) => json!({"state": "polling"}),
                    Some(crate::host::WatchState::Stopped(reason)) => {
                        json!({"state": "stopped", "reason": reason})
                    }
                    Some(crate::host::WatchState::Blocked(reason)) => {
                        json!({"state": "blocked", "reason": reason})
                    }
                    _ => match &blocked {
                        Some(reason) => json!({"state": "blocked", "reason": reason}),
                        None => json!({"state": "waiting"}),
                    },
                };
                json!({
                    "event": short, "type": w.event, "label": label, "tool": w.tool,
                    "arguments": w.arguments, "everySeconds": w.every_seconds,
                    "intervalSeconds": interval.as_secs(), "compare": w.compare,
                    "field": w.field, "to": w.to, "list": w.list, "id": w.id,
                    "from": plan.source, "readOnly": true, "digest": "", "on": true,
                    "confirmed": true, "allowUnmarked": false,
                    "status": status,
                    "lastError": run.and_then(|r| r.last_error.clone()),
                    "failures": run.map_or(0, |r| r.failures), "sent": run.map_or(0, |r| r.sent),
                })
            })
            .collect()
    }
}

/// 参数的 Schema：剥掉看不见的字符，顶层一定是 object、有 `properties`。
fn object_schema(schema: &Value) -> Value {
    let mut parameters = match clean_json(schema) {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    parameters.insert("type".into(), json!("object"));
    parameters.entry("properties").or_insert_with(|| json!({}));
    Value::Object(parameters)
}

/// 图标只认 `https:` 和 `data:image/` 的地址（规范：宿主应拒绝别的协议）。
fn icon_ok(icon: &Value) -> bool {
    icon.get("src").and_then(Value::as_str).is_some_and(|src| {
        src.len() <= 200_000 && (src.starts_with("https://") || src.starts_with("data:image/"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_proxy_safe_and_stable() {
        let a = page_slug("ui://everything/app.html?x=中文");
        assert_eq!(a.len(), 17);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
        assert_eq!(a, page_slug("ui://everything/app.html?x=中文"));
        assert_ne!(a, page_slug("ui://everything/other.html"));
        assert!(icon_ok(&json!({"src": "https://x.example.com/i.png"})));
        assert!(icon_ok(&json!({"src": "data:image/png;base64,AAAA"})));
        assert!(!icon_ok(&json!({"src": "javascript:alert(1)"})));
        assert!(!icon_ok(&json!({"src": "file:///c:/x.png"})));
    }

    /// 出错的话里的 Key 换掉（会进卡片、经“没连上”发给模型）；太短的不换。
    #[test]
    fn keys_are_scrubbed_from_errors() {
        let secrets = vec![
            "sk-live-123456".to_string(),
            "Bearer abc123".to_string(),
            "ab".to_string(),
        ];
        assert_eq!(
            crate::host::log::scrub_secrets(
                "连不上 http://x.example.com/mcp?token=sk-live-123456：Bearer abc123 不对，ab",
                &secrets
            ),
            "连不上 http://x.example.com/mcp?token=***：*** 不对，ab"
        );
    }

    /// 头像（ADR 049 D7）：只给了 https:// 图标的，本机存着就读进来、放在 `icons` 最前面（界面用第一张 data: 的），不再下载；
    /// 没存过的要下一次，同一次运行里只试一次。
    #[tokio::test]
    async fn stored_icons_are_used_and_fetched_once() {
        let home = tempfile::tempdir().unwrap();
        let host = PluginHost::new(
            crate::host::HostConfig::new(home.path(), "test"),
            Arc::new(crate::host::NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
        );
        let secret: SecretFn = Arc::new(|_: &str| None);
        let server = Server::attach(&host, "x", Err("坏了".into()), secret.clone());
        let src = "https://x.example.com/icon.png";
        server.lock().known.server = Some(About {
            name: "x".into(),
            icons: vec![json!({"src": src})],
            ..About::default()
        });
        assert_eq!(server.icon_to_fetch().as_deref(), Some(src), "没存过：要下");
        assert_eq!(server.icon_to_fetch(), None, "这次运行里试过了：不再试");
        assert_eq!(server.describe()["server"]["icons"], json!([{"src": src}]));
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        let data = icon::save(
            server.dir(),
            src,
            &kotone_mcp::Icon {
                bytes: png,
                mime: "image/png",
            },
        )
        .unwrap();
        // 下次启动：本机有了，直接读
        let again = Server::attach(&host, "x", Err("坏了".into()), secret);
        again.lock().known = server.known();
        assert_eq!(again.icon_to_fetch(), None, "本机存着：不下载");
        let icons = again.describe()["server"]["icons"].clone();
        assert_eq!(icons[0]["src"], json!(data));
        assert_eq!(icons[1]["src"], src);
        // 服务器改成直接给 data: 的：不用本机那张
        again.lock().known.server.as_mut().unwrap().icons =
            vec![json!({"src": "data:image/png;base64,AAAA"})];
        assert_eq!(again.icon_to_fetch(), None);
        assert_eq!(
            again.describe()["server"]["icons"],
            json!([{"src": "data:image/png;base64,AAAA"}])
        );
    }

    /// 参数的 Schema 顶层一定是 object（服务器给了奇怪的也能用）。
    #[test]
    fn schemas_are_objects() {
        assert_eq!(
            object_schema(&json!(null)),
            json!({"type": "object", "properties": {}})
        );
        assert_eq!(
            object_schema(&json!({"type": "x", "properties": {"a": {"description": "a\u{200b}"}}})),
            json!({"type": "object", "properties": {"a": {"description": "a"}}})
        );
    }
}
