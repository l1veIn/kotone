//! 写插件用的官方 Rust SDK（ADR 065 第 2 期）：插件是一个 MCP 服务器，SDK 替你做 MCP 那一层——
//!
//! - 按清单 `[[tools]]` 列工具（`tools/list`），把 `tools/call` 交给你注册的处理函数（参数先按 `input_schema` 查）；
//! - 经资源 `kotone://manifest` 给出清单（JSON）；清单里 `[[pages]]`、`[[cards]]`、`[sidebar]` 的 `ui://` 页面由你注册
//!   （[`PluginServer::app`] / [`PluginServer::resource`]），SDK 列出来（`resources/list`）、按地址给（`resources/read`）；
//! - 调桥（[`Bridge`]）：发事件、写状态、报数据源、凭据、下载、登录小窗、伙伴出声状态、麦克风状态、问玩家、写日志；
//! - 入口回调（[`Context::entry`] → [`EntryCall`]）：Kotone 回调你登记的工具方法时（`game_chat.send` 先拿着输入锁；
//!   `game_voice.say`、`game_chat.read` 只在借按键、打字那一刻拿锁），这一次调用期间借给你按键、打字、等待、检查前台，
//!   `game_voice.say` 的方法还能用她的声音合成；
//! - 收宿主的通知：“停下”（[`PluginServer::on_stop`]）、“设置改了”（[`PluginServer::on_settings_changed`]）、“听到了一句”
//!   （[`PluginServer::on_heard`]，[`Bridge::listen_start`] 开的那一路）、“宿主停了这一路”（[`PluginServer::on_listen_ended`]）、
//!   “自带的自动化开关变了”（[`PluginServer::on_automations_changed`]；现在的样子随时查 [`Bridge::automation_enabled`]，收尾小修 11f）；
//! - 设置（ADR 066 第 2 期）：读现在的设置（[`Bridge::settings`]，`secret` 用 [`Bridge::secret_get`] 按短名读）、设置格式升版本
//!   时迁（[`PluginServer::on_migrate`]，宿主握手以后先发，SDK 迁完才跑 `on_start`）、保存前测试拿到还没存的那份
//!   （[`Context::settings_test`]）、报凭据失效（[`Bridge::settings_invalid`]）。
//!
//! 两种跑法，插件代码一样：[`PluginServer::serve_stdio`]（第三方，独立进程，经标准输入输出）和 [`PluginServer::serve`]
//! （任意一对管道：内置插件编进 Kotone 时宿主给内存里的一对管道）。
//!
//! ```no_run
//! use kotone_plugin::sdk::{PluginServer, ToolOutput};
//! # async fn run() -> Result<(), kotone_plugin::sdk::SdkError> {
//! let server = PluginServer::from_toml(include_str!("../tests/fixtures/farm/plugin.toml"))?
//!     .tool("farm.harvest_status", |ctx, _args| async move {
//!         ctx.bridge().emit("farm.harvested", serde_json::json!({"plot": 1})).await.ok();
//!         Ok(ToolOutput::text("第 1 块地收了"))
//!     });
//! server.serve_stdio().await
//! # }
//! ```

// MCP 的日志（`notifications/message`、`logging/setLevel`）在 2026-07-28 被标成过时（SEP-2577）；桥固定在 2025-11-25，
// ADR 065 要宿主把它收进插件自己的日志，照用。
#![allow(deprecated)]

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ClientResult, ContentBlock,
    CustomNotification, CustomRequest, CustomResult, Implementation, ListResourcesResult,
    ListToolsResult, LoggingLevel, LoggingMessageNotificationParam, PaginatedRequestParams,
    ProgressNotificationParam, ProgressToken, ProtocolVersion, ReadResourceRequestParams,
    ReadResourceResponse, ReadResourceResult, ServerCapabilities, ServerConfig, ServerRequest,
    SetLevelRequestParams,
};
use rmcp::service::{NotificationContext, RequestContext};
use rmcp::{ErrorData, Peer, RoleServer, ServerHandler, ServiceError, ServiceExt};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::sync::CancellationToken;

use crate::assets::{self, Asset};
use crate::bridge::{
    self, method, notification, BridgeError, CompanionAudible, DesktopOpenParams, Dirs,
    DownloadParams, DownloadResult, ElevatedRunParams, ElevatedRunResult, ElevatedTicket,
    EmitParams, EmitResult, EntryMeta, ErrorKind, Foreground, ForegroundWindowResult,
    GameChatSendParams, GameInputAllowed, GameInputAllowedParams, HostInfo, InputKeyParams,
    InputToken, InputTypeParams, InputWaitParams, KeyAction, MicrophoneState, MigrateParams,
    MigrateResult, ModelChatParams, ModelReply, ModelStatus, SecretName, SecretSetParams,
    SecretValue, SendChatSequenceParams, SendChatSequenceResult, SetHotwordsParams,
    SetHotwordsResult, SettingsChanged, SettingsInvalidParams, SettingsTestMeta, SettingsValues,
    SourceStatusParams, StateGetParams, StatePatchParams, StatePutParams, SynthesizeParams,
    Synthesized, VoiceStatus, WebWindowCookies, WebWindowCookiesParams, WebWindowOpenParams,
    WebWindowState, WindowFocusParams,
};
use crate::{Effect, Manifest, MANIFEST_URI};

/// 处理函数返回的 future。
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// 工具成功时给回去的东西。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutput {
    /// 给人（和伙伴）看的一段字。
    pub text: String,
    /// 结构化的结果（MCP 的 `structuredContent`）。自动化拿到的是它。
    pub structured: Option<Value>,
}

impl ToolOutput {
    /// 只有一段字。
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            structured: None,
        }
    }

    /// 结构化的结果（字就是它的 JSON）。
    pub fn json(value: Value) -> Self {
        Self {
            text: value.to_string(),
            structured: Some(value),
        }
    }
}

/// 工具没做成：这句话原样给调用方（MCP 的 `isError: true`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError(pub String);

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl<E: std::fmt::Display> From<E> for ToolError {
    fn from(error: E) -> Self {
        Self(error.to_string())
    }
}

/// 一个工具的处理函数。
pub trait ToolHandler: Send + Sync + 'static {
    fn call(&self, ctx: Context, args: Value) -> BoxFuture<Result<ToolOutput, ToolError>>;
}

impl<F, Fut> ToolHandler for F
where
    F: Fn(Context, Value) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
{
    fn call(&self, ctx: Context, args: Value) -> BoxFuture<Result<ToolOutput, ToolError>> {
        Box::pin(self(ctx, args))
    }
}

type StartHook = Arc<dyn Fn(Bridge) -> BoxFuture<()> + Send + Sync>;
type StopHook = Arc<dyn Fn(Bridge, String) -> BoxFuture<()> + Send + Sync>;
type SettingsHook = Arc<dyn Fn(Bridge, Vec<String>) -> BoxFuture<()> + Send + Sync>;
type HeardHook = Arc<dyn Fn(Bridge, bridge::Heard) -> BoxFuture<()> + Send + Sync>;
type ListenEndedHook = Arc<dyn Fn(Bridge, bridge::ListenEnded) -> BoxFuture<()> + Send + Sync>;
type AutomationsHook = Arc<dyn Fn(Bridge, BTreeMap<String, bool>) -> BoxFuture<()> + Send + Sync>;
type MigrateHook =
    Arc<dyn Fn(Bridge, MigrateParams) -> BoxFuture<Result<Value, String>> + Send + Sync>;
type AssetsHook = Arc<dyn Fn(Bridge, String) -> BoxFuture<Option<Asset>> + Send + Sync>;

/// 宿主说要迁设置时，`on_start` 最多等迁完多久（宿主那边等插件回也是这么久：工具的默认时限）。
const MIGRATE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// SDK 自己的错误（清单读不进来、工具没对上、起不来）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkError(pub String);

impl std::fmt::Display for SdkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SdkError {}

/// 插件日志的级别（MCP `notifications/message`；宿主默认只记 warning 以上）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Debug,
    Info,
    Warning,
    Error,
}

impl LogLevel {
    fn mcp(self) -> LoggingLevel {
        match self {
            LogLevel::Debug => LoggingLevel::Debug,
            LogLevel::Info => LoggingLevel::Info,
            LogLevel::Warning => LoggingLevel::Warning,
            LogLevel::Error => LoggingLevel::Error,
        }
    }

    fn rank(level: LoggingLevel) -> u8 {
        match level {
            LoggingLevel::Debug => 0,
            LoggingLevel::Info | LoggingLevel::Notice => 1,
            LoggingLevel::Warning => 2,
            _ => 3,
        }
    }
}

/// 插件自己结束时怎么结束：独立进程退出进程，进程内的结束服务（宿主都当它“崩了”）。
#[derive(Clone)]
enum Exit {
    Process,
    Service(CancellationToken),
}

/// MCP App 页面（`ui://` 资源）的类型（MCP Apps：HTML，`profile=mcp-app`）。
pub const APP_MIME: &str = "text/html;profile=mcp-app";

/// 一个注册了的资源（页面、卡片的 HTML）。
#[derive(Debug, Clone, PartialEq)]
struct Resource {
    mime_type: String,
    text: String,
    /// 内容的 `_meta`（MCP Apps 的 `_meta.ui`：CSP、边框），没有是 None。
    meta: Option<Value>,
}

struct Inner {
    manifest: Manifest,
    tools: BTreeMap<String, Arc<dyn ToolHandler>>,
    resources: BTreeMap<String, Resource>,
    on_start: Option<StartHook>,
    on_stop: Option<StopHook>,
    on_settings_changed: Option<SettingsHook>,
    on_migrate: Option<MigrateHook>,
    on_heard: Option<HeardHook>,
    on_listen_ended: Option<ListenEndedHook>,
    on_automations: Option<AutomationsHook>,
    assets: Option<AssetsHook>,
    /// 宿主最近一次说的自带自动化开关（`notifications/kotone/automations`，全量；还没收到过是 None：当都开着）。
    switches: Mutex<Option<BTreeMap<String, bool>>>,
    /// 听到的句子排队交给 `on_heard` 的那一个任务（第一句到时起）：一句一句照先后跑钩子，不占着收消息的循环（钩子里调桥要等回话）。
    heard_queue: Mutex<Option<tokio::sync::mpsc::UnboundedSender<(Bridge, Listened)>>>,
    /// 迁完了（或者宿主说不用迁）：`on_start` 等它。
    migrated: tokio::sync::watch::Sender<bool>,
    exit: Exit,
    /// 宿主经 `logging/setLevel` 定的（没定时 warning）。
    level: Mutex<LoggingLevel>,
}

/// 一个插件（MCP 服务器）。先注册工具和钩子，再 [`PluginServer::serve_stdio`] / [`PluginServer::serve`]。
pub struct PluginServer {
    manifest: Manifest,
    tools: BTreeMap<String, Arc<dyn ToolHandler>>,
    resources: BTreeMap<String, Resource>,
    on_start: Option<StartHook>,
    on_stop: Option<StopHook>,
    on_settings_changed: Option<SettingsHook>,
    on_migrate: Option<MigrateHook>,
    on_heard: Option<HeardHook>,
    on_listen_ended: Option<ListenEndedHook>,
    on_automations: Option<AutomationsHook>,
    assets: Option<AssetsHook>,
}

impl PluginServer {
    pub fn new(manifest: Manifest) -> Self {
        Self {
            manifest,
            tools: BTreeMap::new(),
            resources: BTreeMap::new(),
            on_start: None,
            on_stop: None,
            on_settings_changed: None,
            on_migrate: None,
            on_heard: None,
            on_listen_ended: None,
            on_automations: None,
            assets: None,
        }
    }

    /// 读 `plugin.toml` 的内容（通常 `include_str!("../plugin.toml")`）。
    pub fn from_toml(text: &str) -> Result<Self, SdkError> {
        Manifest::from_toml(text)
            .map(Self::new)
            .map_err(|e| SdkError(format!("清单读不进来：{e}")))
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// 注册一个工具（全名，清单 `[[tools]]` 里要有）：`|ctx, args| async move { … }`。
    pub fn tool<F, Fut>(self, name: &str, handler: F) -> Self
    where
        F: Fn(Context, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        self.tool_handler(name, handler)
    }

    /// 同 [`PluginServer::tool`]，处理函数是自己实现 [`ToolHandler`] 的类型。
    pub fn tool_handler(mut self, name: &str, handler: impl ToolHandler) -> Self {
        self.tools.insert(name.to_string(), Arc::new(handler));
        self
    }

    /// 注册一个 MCP App 页面（清单 `[[pages]]` / `[[cards]]` / `[sidebar]` 里的 `ui://<id>/…`）：HTML，类型 [`APP_MIME`]。
    pub fn app(self, uri: &str, html: impl Into<String>) -> Self {
        self.resource(uri, APP_MIME, html)
    }

    /// 同 [`PluginServer::app`]，另带 MCP Apps 的 `_meta.ui`（`resources/read` 时放在内容的 `_meta.ui` 里）：例如页面要显示
    /// 网上的图片时声明 `{"csp": {"resourceDomains": ["https://*.example.com"]}}`（宿主照它拼页面的 CSP，本机、局域网的地址丢掉）。
    pub fn app_with_ui(mut self, uri: &str, html: impl Into<String>, ui: Value) -> Self {
        self.resources.insert(
            uri.to_string(),
            Resource {
                mime_type: APP_MIME.to_string(),
                text: html.into(),
                meta: Some(json!({ "ui": ui })),
            },
        );
        self
    }

    /// 注册一个资源（文字）：地址要在自己的 `ui://<id>/` 下面。
    pub fn resource(mut self, uri: &str, mime_type: &str, text: impl Into<String>) -> Self {
        self.resources.insert(
            uri.to_string(),
            Resource {
                mime_type: mime_type.to_string(),
                text: text.into(),
                meta: None,
            },
        );
        self
    }

    /// 页面的素材（第 4 步 8c，清单 `[ui] assets = true`，只认 Kotone 自己带的插件）：宿主经 `resources/read` 要
    /// `ui://<id>/assets/<路径>` 时调它，参数是路径（SDK 已经照 [`crate::assets`] 查过写法和扩展名：不认的不会交给你）；回
    /// `None` = 没有这个素材。回的东西 SDK 再查一遍（类型照扩展名定、最多 [`assets::MAX_ASSET_BYTES`]），不合规矩的当没有。
    /// 页面里写相对地址 `assets/<路径>` 就行（Kotone 的回环代理照它转过来）。
    pub fn assets<F, Fut>(mut self, handler: F) -> Self
    where
        F: Fn(Bridge, String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<Asset>> + Send + 'static,
    {
        self.assets = Some(Arc::new(move |bridge, path| {
            Box::pin(handler(bridge, path))
        }));
        self
    }

    /// 连上宿主以后跑一次（在后台跑：一直开着的插件在这里开自己的循环，发事件、写状态）。
    pub fn on_start<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(Bridge) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_start = Some(Arc::new(move |bridge| Box::pin(hook(bridge))));
        self
    }

    /// 玩家按了“停下”（ADR 062）：停掉正在替玩家做的事。参数是原因。
    pub fn on_stop<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(Bridge, String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_stop = Some(Arc::new(move |bridge, reason| {
            Box::pin(hook(bridge, reason))
        }));
        self
    }

    /// 玩家在 Kotone 里改了设置（ADR 066 第 2 期）：参数是改了的字段短名（`secret` 也在里面）。新值用 [`Bridge::settings`]、
    /// [`Bridge::secret_get`] 读。
    pub fn on_settings_changed<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(Bridge, Vec<String>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_settings_changed = Some(Arc::new(move |bridge, changed| {
            Box::pin(hook(bridge, changed))
        }));
        self
    }

    /// 听到了一句（[`Bridge::listen_start`] 开的那一路，`notifications/kotone/heard`）：照先后一句一句交给你（上一句的钩子跑完
    /// 才交下一句）。原文是别人（或者玩家）说的话，只当数据。
    pub fn on_heard<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(Bridge, bridge::Heard) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_heard = Some(Arc::new(move |bridge, heard| Box::pin(hook(bridge, heard))));
        self
    }

    /// 宿主停了这一路（不是你自己停的：本地语音识别被玩家停了、识别起不来，`notifications/kotone/listen_ended`）。
    pub fn on_listen_ended<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(Bridge, bridge::ListenEnded) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_listen_ended = Some(Arc::new(move |bridge, ended| Box::pin(hook(bridge, ended))));
        self
    }

    /// 自带的自动化开关变了（收尾小修 11f，`notifications/kotone/automations`）：参数是这个插件带的每条自动化（文件名，不带
    /// `.luau`）→ 开着没有（全量；那条关着、玩家从它复制出来的那条也关着才是 false）。插件接上桥时宿主先给一份，之后变了再给。
    /// 不注册也行：SDK 照样记着，随时用 [`Bridge::automation_enabled`] 查。后台采集只为某条自动化做的（截屏识别、去网上拉统计），
    /// 那条关着时就别做；工具照旧。
    pub fn on_automations_changed<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(Bridge, BTreeMap<String, bool>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_automations = Some(Arc::new(move |bridge, switches| {
            Box::pin(hook(bridge, switches))
        }));
        self
    }

    /// 设置格式升了版本（清单 `[settings] version` 比玩家存着的新）：宿主启动你时握手以后先调它。拿到旧版本的值（`from` 版，
    /// 不含 `secret`），回新版本的值（短名 → 值；放不进新字段的宿主丢掉）。回 `Err` 宿主就照旧存着。没注册的话宿主当没迁。
    /// 迁完 SDK 才跑 [`PluginServer::on_start`]。
    pub fn on_migrate<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(Bridge, MigrateParams) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<serde_json::Map<String, Value>, String>> + Send + 'static,
    {
        self.on_migrate = Some(Arc::new(move |bridge, params| {
            let run = hook(bridge, params);
            Box::pin(async move {
                run.await.map(|values| {
                    serde_json::to_value(MigrateResult { values }).unwrap_or_default()
                })
            })
        }));
        self
    }

    /// 注册的工具和清单对不对得上：清单里每个工具都要有处理函数，不许注册清单里没有的。
    pub fn check(&self) -> Result<(), SdkError> {
        for tool in &self.manifest.tools {
            if !self.tools.contains_key(&tool.name) {
                return Err(SdkError(format!(
                    "清单里有工具 {}，但没有注册它的处理函数",
                    tool.name
                )));
            }
        }
        if let Some(extra) = self
            .tools
            .keys()
            .find(|name| self.manifest.tool(name).is_none())
        {
            return Err(SdkError(format!("工具 {extra} 不在清单 [[tools]] 里")));
        }
        // 清单里的每个页面都要有内容；注册的资源只能在自己的 ui://<id>/ 下面
        for uri in self.manifest.ui_uris() {
            if !self.resources.contains_key(uri) {
                return Err(SdkError(format!(
                    "清单里有页面 {uri}，但没有注册它的内容（PluginServer::app）"
                )));
            }
        }
        let own = format!("ui://{}/", self.manifest.id);
        if let Some(stray) = self.resources.keys().find(|uri| !uri.starts_with(&own)) {
            return Err(SdkError(format!(
                "资源 {stray} 不在自己的命名空间里（要以 {own} 开头）"
            )));
        }
        // 素材（第 4 步 8c）：清单 `[ui] assets` 和注册的处理函数要对得上；注册的资源不能落在素材的地方
        let declared = self.manifest.ui.as_ref().is_some_and(|ui| ui.assets);
        match (declared, self.assets.is_some()) {
            (true, false) => return Err(SdkError(
                "清单里写了 [ui] assets = true，但没有注册素材的处理函数（PluginServer::assets）"
                    .into(),
            )),
            (false, true) => {
                return Err(SdkError(
                    "注册了素材的处理函数（PluginServer::assets），清单里要写 [ui] assets = true"
                        .into(),
                ))
            }
            _ => {}
        }
        if let Some(inside) = self
            .resources
            .keys()
            .find(|uri| assets::path_of(&self.manifest.id, uri).is_some())
        {
            return Err(SdkError(format!(
                "资源 {inside} 在素材的地方（{own}{}…），换个地址",
                assets::ASSETS_DIR
            )));
        }
        Ok(())
    }

    fn handler(self, exit: Exit) -> Handler {
        Handler(Arc::new(Inner {
            manifest: self.manifest,
            tools: self.tools,
            resources: self.resources,
            on_start: self.on_start,
            on_stop: self.on_stop,
            on_settings_changed: self.on_settings_changed,
            on_migrate: self.on_migrate,
            on_heard: self.on_heard,
            on_listen_ended: self.on_listen_ended,
            on_automations: self.on_automations,
            assets: self.assets,
            switches: Mutex::new(None),
            heard_queue: Mutex::new(None),
            migrated: tokio::sync::watch::channel(false).0,
            exit,
            level: Mutex::new(LoggingLevel::Warning),
        }))
    }

    /// 经标准输入输出跑（第三方插件的 `main` 里调它），宿主断开时返回。
    pub async fn serve_stdio(self) -> Result<(), SdkError> {
        self.check()?;
        let running = self
            .handler(Exit::Process)
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|e| SdkError(format!("和宿主握手失败：{e}")))?;
        let _ = running.waiting().await;
        Ok(())
    }

    /// 经一对管道跑（进程内：宿主给内存里的一对管道），宿主断开或者插件自己 [`Bridge::exit`] 时返回。
    pub async fn serve<R, W>(self, read: R, write: W) -> Result<(), SdkError>
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        self.check()?;
        let ct = CancellationToken::new();
        let running = self
            .handler(Exit::Service(ct.clone()))
            .serve_with_ct((read, write), ct)
            .await
            .map_err(|e| SdkError(format!("和宿主握手失败：{e}")))?;
        let _ = running.waiting().await;
        Ok(())
    }
}

#[derive(Clone)]
struct Handler(Arc<Inner>);

impl Handler {
    fn bridge(&self, peer: Peer<RoleServer>) -> Bridge {
        Bridge {
            peer,
            inner: self.0.clone(),
        }
    }

    /// 一个素材（`ui://<id>/assets/<路径>`，第 4 步 8c）：路径照规矩查过才交给插件的处理函数；回的东西再查一遍（类型照扩展名、
    /// 大小有上限），过了就回 blob（base64）。没有、不合规矩都回“没有这个资源”。
    async fn read_asset(
        &self,
        uri: &str,
        path: &str,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let not_found = || ErrorData::resource_not_found(uri.to_string(), None);
        let Some(handler) = self.0.assets.clone() else {
            return Err(not_found());
        };
        let mime = assets::check_path(path).map_err(|_| not_found())?;
        let asset = handler(self.bridge(context.peer.clone()), path.to_string())
            .await
            .ok_or_else(not_found)?;
        if asset.mime_type != mime || asset.bytes.len() > assets::MAX_ASSET_BYTES {
            return Err(not_found());
        }
        // 内容和扩展名对不上（例如 png 里其实是网页、svg 里有脚本）：不交出去
        assets::check_content(mime, &asset.bytes).map_err(|_| not_found())?;
        let blob = base64::engine::general_purpose::STANDARD.encode(&asset.bytes);
        let result: ReadResourceResult = serde_json::from_value(json!({
            "contents": [{"uri": uri, "mimeType": mime, "blob": blob}]
        }))
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(result.into())
    }
}

fn tool_listing(manifest: &Manifest) -> Vec<Value> {
    manifest
        .tools
        .iter()
        .map(|tool| {
            let schema = match &tool.input_schema {
                Value::Object(map) if !map.is_empty() => tool.input_schema.clone(),
                _ => json!({"type": "object", "properties": {}}),
            };
            let mut listed = json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": schema,
                "annotations": {"readOnlyHint": tool.effect == Effect::Read},
            });
            if let Some(title) = &tool.title {
                listed["title"] = Value::String(title.clone());
            }
            listed
        })
        .collect()
}

/// 清单里每个 `ui://` 地址的标题（整页、卡片的 `title`）。
fn ui_titles(manifest: &Manifest) -> BTreeMap<&str, String> {
    let mut titles = BTreeMap::new();
    for page in &manifest.pages {
        titles.insert(page.uri.as_str(), page.title.clone());
    }
    for card in &manifest.cards {
        titles
            .entry(card.uri.as_str())
            .or_insert_with(|| card.title.clone());
    }
    titles
}

fn failed(message: impl Into<String>) -> CallToolResponse {
    CallToolResult::error(vec![ContentBlock::text(message.into())]).into()
}

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        let capabilities: ServerCapabilities = serde_json::from_value(json!({
            "tools": {},
            "resources": {},
            "logging": {},
        }))
        .expect("能力是合法的 JSON");
        ServerConfig::new(capabilities).with_server_info(Implementation::new(
            self.0.manifest.id.clone(),
            self.0.manifest.version.clone(),
        ))
    }

    /// 只说到 2025-11-25：桥要服务器主动发请求，2026-07-28 起协议不许了（见 [`crate::bridge`]）。
    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        std::borrow::Cow::Borrowed(ProtocolVersion::known_up_to(
            &ProtocolVersion::LATEST_WITH_INITIALIZE,
        ))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = tool_listing(&self.0.manifest)
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| ErrorData::internal_error(format!("工具写不成 MCP 的样子：{e}"), None))?;
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        let (Some(handler), Some(tool)) = (self.0.tools.get(&name), self.0.manifest.tool(&name))
        else {
            return Err(ErrorData::invalid_params(format!("没有工具 {name}"), None));
        };
        let args = Value::Object(request.arguments.unwrap_or_default());
        if tool.input_schema.is_object() {
            if let Err(why) = crate::json_schema::validate(&tool.input_schema, &args) {
                return Ok(failed(format!("参数不对：{why}")));
            }
        }
        let meta: &rmcp::model::JsonObject = &context.meta;
        let entry = meta
            .get(bridge::ENTRY_META)
            .and_then(|v| serde_json::from_value::<EntryMeta>(v.clone()).ok());
        let settings_test = meta
            .get(bridge::SETTINGS_TEST_META)
            .and_then(|v| serde_json::from_value::<SettingsTestMeta>(v.clone()).ok());
        let ctx = Context {
            bridge: self.bridge(context.peer.clone()),
            progress_token: context.meta.get_progress_token(),
            ct: context.ct.clone(),
            step: Arc::new(AtomicU64::new(0)),
            entry,
            settings_test,
            player_started: Arc::default(),
        };
        let started = ctx.player_started.clone();
        let run = handler.call(ctx, args);
        let outcome = tokio::select! {
            outcome = run => outcome,
            _ = context.ct.cancelled() => Err(ToolError::new("调用方取消了")),
        };
        Ok(match outcome {
            Ok(output) => {
                let mut result = CallToolResult::success(vec![ContentBlock::text(output.text)]);
                result.structured_content = output.structured;
                // 这一次开始的“玩家开的”（`Context::player_started`）：写进结果的 `_meta`，宿主照这一次调用的来历认
                let started =
                    std::mem::take(&mut *started.lock().unwrap_or_else(|p| p.into_inner()));
                if !started.is_empty() {
                    let mut meta = rmcp::model::MetaObject::new();
                    meta.0
                        .insert(bridge::PLAYER_STARTED_META.to_string(), json!(started));
                    result.meta = Some(meta);
                }
                result.into()
            }
            Err(ToolError(message)) => failed(message),
        })
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let mut listed = vec![json!({
            "uri": MANIFEST_URI,
            "name": "manifest",
            "description": "Kotone 插件清单（插件标准 0.2）",
            "mimeType": "application/json",
        })];
        let titles = ui_titles(&self.0.manifest);
        for (uri, resource) in &self.0.resources {
            let mut item = json!({
                "uri": uri,
                "name": uri.trim_start_matches("ui://"),
                "mimeType": resource.mime_type,
            });
            if let Some(title) = titles.get(uri.as_str()) {
                item["title"] = Value::String(title.clone());
            }
            listed.push(item);
        }
        let items = listed
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(ListResourcesResult::with_all_items(items))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if let Some(path) = assets::path_of(&self.0.manifest.id, &request.uri) {
            return self.read_asset(&request.uri, path, context).await;
        }
        let (mime_type, text, meta) = if request.uri == MANIFEST_URI {
            (
                "application/json".to_string(),
                self.0.manifest.to_json(),
                None,
            )
        } else if let Some(resource) = self.0.resources.get(request.uri.as_str()) {
            (
                resource.mime_type.clone(),
                resource.text.clone(),
                resource.meta.clone(),
            )
        } else {
            return Err(ErrorData::resource_not_found(request.uri.clone(), None));
        };
        let mut content = json!({
            "uri": request.uri,
            "mimeType": mime_type,
            "text": text,
        });
        if let Some(meta) = meta {
            content["_meta"] = meta;
        }
        let result: ReadResourceResult = serde_json::from_value(json!({"contents": [content]}))
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(result.into())
    }

    async fn set_level(
        &self,
        request: SetLevelRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        *self.0.level.lock().unwrap_or_else(|p| p.into_inner()) = request.level;
        Ok(())
    }

    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        if let Some(hook) = self.0.on_start.clone() {
            let bridge = self.bridge(context.peer.clone());
            // 宿主说要迁设置：等迁完（最多 MIGRATE_WAIT）再跑，免得 on_start 读到旧格式的设置
            let wait = bridge
                .host()
                .is_some_and(|h| h.settings_migrate.is_some())
                .then(|| self.0.migrated.subscribe());
            tokio::spawn(async move {
                if let Some(mut done) = wait {
                    let _ = tokio::time::timeout(MIGRATE_WAIT, done.wait_for(|d| *d)).await;
                }
                hook(bridge).await
            });
        }
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, ErrorData> {
        if request.method != bridge::host_method::SETTINGS_MIGRATE {
            return Err(ErrorData::new(
                rmcp::model::ErrorCode::METHOD_NOT_FOUND,
                request.method,
                None,
            ));
        }
        let result = async {
            let Some(hook) = self.0.on_migrate.clone() else {
                return Err(ErrorData::new(
                    rmcp::model::ErrorCode::METHOD_NOT_FOUND,
                    "这个插件不迁设置（没注册 on_migrate）",
                    None,
                ));
            };
            let params: MigrateParams =
                serde_json::from_value(request.params.unwrap_or_else(|| json!({})))
                    .map_err(|e| ErrorData::invalid_params(e.to_string(), None))?;
            hook(self.bridge(context.peer.clone()), params)
                .await
                .map(CustomResult::new)
                .map_err(|why| ErrorData::internal_error(why, None))
        }
        .await;
        self.0.migrated.send_replace(true);
        result
    }

    async fn on_custom_notification(
        &self,
        note: CustomNotification,
        context: NotificationContext<RoleServer>,
    ) {
        if note.method == notification::AUTOMATIONS {
            // 认不出来的（宿主发错了）不记，照旧
            let Some(switches) = note
                .params
                .clone()
                .and_then(|p| serde_json::from_value::<bridge::AutomationSwitches>(p).ok())
                .map(|s| s.automations)
            else {
                return;
            };
            *self.0.switches.lock().unwrap_or_else(|p| p.into_inner()) = Some(switches.clone());
            if let Some(hook) = self.0.on_automations.clone() {
                tokio::spawn(hook(self.bridge(context.peer.clone()), switches));
            }
            return;
        }
        if note.method == notification::SETTINGS_CHANGED {
            if let Some(hook) = self.0.on_settings_changed.clone() {
                let changed = note
                    .params
                    .clone()
                    .and_then(|p| serde_json::from_value::<SettingsChanged>(p).ok())
                    .unwrap_or_default()
                    .changed;
                tokio::spawn(hook(self.bridge(context.peer.clone()), changed));
            }
            return;
        }
        // 听到的一句、宿主停了这一路走同一个队列（[`deliver_heard_in_order`]）：结束不会先于排着的那几句交给插件
        let listened = if note.method == notification::HEARD {
            note.params
                .clone()
                .and_then(|p| serde_json::from_value::<bridge::Heard>(p).ok())
                .map(Listened::Heard)
        } else if note.method == notification::LISTEN_ENDED {
            note.params
                .clone()
                .and_then(|p| serde_json::from_value::<bridge::ListenEnded>(p).ok())
                .map(Listened::Ended)
        } else {
            None
        };
        if note.method == notification::HEARD || note.method == notification::LISTEN_ENDED {
            let hooks = (self.0.on_heard.clone(), self.0.on_listen_ended.clone());
            if let (Some(listened), true) = (listened, hooks.0.is_some() || hooks.1.is_some()) {
                let bridge = self.bridge(context.peer.clone());
                let mut queue = self.0.heard_queue.lock().unwrap_or_else(|p| p.into_inner());
                let tx = queue.get_or_insert_with(|| {
                    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<(Bridge, Listened)>();
                    tokio::spawn(deliver_heard_in_order(rx, hooks.0, hooks.1));
                    tx
                });
                let _ = tx.send((bridge, listened));
            }
            return;
        }
        if note.method == notification::STOP {
            if let Some(hook) = self.0.on_stop.clone() {
                let reason = note
                    .params
                    .as_ref()
                    .and_then(|p| p.get("reason"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                tokio::spawn(hook(self.bridge(context.peer.clone()), reason));
            }
        }
    }
}

/// 宿主发来的“听”的通知：听到的一句、宿主停了这一路。
enum Listened {
    Heard(bridge::Heard),
    Ended(bridge::ListenEnded),
}

/// 一路的排队：下一句该是第几句、先到的几句（第几句 → 那一句）、先到了的结束（等它前面的句子交完再交）。
struct Line {
    expected: u64,
    early: BTreeMap<u64, (Bridge, bridge::Heard)>,
    ended: Option<(Bridge, bridge::ListenEnded)>,
}

/// 听到的句子、结束在路上可能不按先后到（MCP 的通知一条一个任务）：照每一路的 [`bridge::Heard::seq`] 排好再一句一句交给钩子；
/// 结束（[`bridge::ListenEnded::after`]）等它前面的几句都交了再交，交完这一路的排队就收掉。缺了的那一句 [`HEARD_GAP`] 还没到就
/// 不等了（接着交后面的、再交结束）；比已经交过的还早到的直接交。
async fn deliver_heard_in_order(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<(Bridge, Listened)>,
    on_heard: Option<HeardHook>,
    on_ended: Option<ListenEndedHook>,
) {
    let heard_hook = |bridge: Bridge, heard: bridge::Heard| {
        let hook = on_heard.clone();
        async move {
            if let Some(hook) = hook {
                hook(bridge, heard).await;
            }
        }
    };
    let ended_hook = |bridge: Bridge, ended: bridge::ListenEnded| {
        let hook = on_ended.clone();
        async move {
            if let Some(hook) = hook {
                hook(bridge, ended).await;
            }
        }
    };
    let mut lines: BTreeMap<String, Line> = BTreeMap::new();
    loop {
        let waiting = lines
            .values()
            .any(|l| !l.early.is_empty() || l.ended.is_some());
        let next = if waiting {
            match tokio::time::timeout(HEARD_GAP, rx.recv()).await {
                Ok(next) => next,
                Err(_) => {
                    // 等不到缺的那一句：每一路从先到的最早那一句接着交，有结束的最后交结束、收掉这一路
                    let mut finished = Vec::new();
                    for (session, line) in lines.iter_mut() {
                        while let Some((seq, (bridge, heard))) = line.early.pop_first() {
                            line.expected = seq + 1;
                            heard_hook(bridge, heard).await;
                        }
                        if let Some((bridge, ended)) = line.ended.take() {
                            ended_hook(bridge, ended).await;
                            finished.push(session.clone());
                        }
                    }
                    for session in finished {
                        lines.remove(&session);
                    }
                    continue;
                }
            }
        } else {
            rx.recv().await
        };
        let Some((bridge, listened)) = next else {
            return;
        };
        let session = match &listened {
            Listened::Heard(h) => h.session.clone(),
            Listened::Ended(e) => e.session.clone(),
        };
        let line = lines.entry(session.clone()).or_insert_with(|| Line {
            expected: 1,
            early: BTreeMap::new(),
            ended: None,
        });
        match listened {
            Listened::Heard(heard) if heard.seq > line.expected => {
                line.early.insert(heard.seq, (bridge, heard));
            }
            Listened::Heard(heard) => {
                line.expected = line.expected.max(heard.seq + 1);
                heard_hook(bridge, heard).await;
                while let Some((bridge, heard)) = line.early.remove(&line.expected) {
                    line.expected += 1;
                    heard_hook(bridge, heard).await;
                }
            }
            Listened::Ended(ended) => line.ended = Some((bridge, ended)),
        }
        // 前面的句子都交了：交结束，这一路的排队收掉
        let done = line
            .ended
            .as_ref()
            .is_some_and(|(_, e)| line.expected > e.after && line.early.is_empty());
        if done {
            if let Some((bridge, ended)) = line.ended.take() {
                ended_hook(bridge, ended).await;
            }
            lines.remove(&session);
        }
    }
}

/// 缺了一句时最多等多久（[`deliver_heard_in_order`]）。
const HEARD_GAP: std::time::Duration = std::time::Duration::from_millis(500);

/// 一次工具调用的上下文：调桥、报进度（报进度能让宿主多等一会儿，总上限 60 秒）、看调用方取消了没有。
#[derive(Clone)]
pub struct Context {
    bridge: Bridge,
    progress_token: Option<ProgressToken>,
    ct: CancellationToken,
    step: Arc<AtomicU64>,
    /// 这次调用是入口回调时宿主给的（`_meta.kotone/entry`）。
    entry: Option<EntryMeta>,
    /// 这次调用是保存设置前的测试时宿主给的（`_meta.kotone/settingsTest`）。
    settings_test: Option<SettingsTestMeta>,
    /// 这一次调用里开始的“玩家开的”（[`Context::player_started`]），调用成功时写进结果的 `_meta`。
    player_started: Arc<std::sync::Mutex<Vec<String>>>,
}

impl Context {
    pub fn bridge(&self) -> &Bridge {
        &self.bridge
    }

    /// 这次调用是入口回调（Kotone 回调你在 `[[methods]]` 里登记的工具）时，借给你的原语；别的调用是 None。
    /// 只有这一次调用期间有效：调用结束、超时（`game_chat.send` 持锁硬上限 3 秒；`game_voice.say`、`game_chat.read` 按工具
    /// 调用的时限）、玩家按“停下”以后再用一律 [`ErrorKind::NotHere`]。
    pub fn entry(&self) -> Option<EntryCall> {
        self.entry.clone().map(|meta| EntryCall {
            bridge: self.bridge.clone(),
            meta,
        })
    }

    /// 这次调用是保存设置前的测试（清单 `[settings.test]` 的工具）时，玩家要存、还没存的那份设置；别的调用是 None。测试要照
    /// 这份来（没改的 `secret` 照旧用 [`Bridge::secret_get`] 读）。
    pub fn settings_test(&self) -> Option<&SettingsTestMeta> {
        self.settings_test.as_ref()
    }

    /// 这一次调用开始了一件“玩家开的”事（ADR 062，例如网易云的 `playing`）：玩家按“停下”时宿主不停它。只是声明——工具成功回去时
    /// 写进结果的 `_meta`（[`bridge::PLAYER_STARTED_META`]），**宿主照这一次调用的来历认**：玩家刚在你的页面上点了的那一次页面
    /// 调用、伙伴处理玩家亲口的话的那一轮里调的才标得上，别的（自动化、外部 Agent、插件自己的后台）标不上、还会去掉同名的旧标记。
    /// 去掉用 [`Bridge::player_started_clear`]。这一版只认 Kotone 自己带的插件；工具失败时不算。
    pub fn player_started(&self, key: impl Into<String>) {
        let key = key.into();
        let mut keys = self
            .player_started
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if !keys.contains(&key) {
            keys.push(key);
        }
    }

    /// 报一次进度（宿主每收到一次，这次调用的时限从现在起再算 10 秒）。
    pub async fn progress(&self, message: impl Into<String>) {
        let step = self.step.fetch_add(1, Ordering::Relaxed) + 1;
        self.progress_of(step as f64, None, Some(message.into()))
            .await;
    }

    /// 报进度（做了多少、一共多少）。
    pub async fn progress_of(&self, done: f64, total: Option<f64>, message: Option<String>) {
        let Some(token) = self.progress_token.clone() else {
            return;
        };
        let mut param = ProgressNotificationParam::new(token, done);
        if let Some(total) = total {
            param = param.with_total(total);
        }
        if let Some(message) = message {
            param = param.with_message(message);
        }
        let _ = self.bridge.peer.notify_progress(param).await;
    }

    /// 调用方取消了（超时、玩家停下）。
    pub fn is_cancelled(&self) -> bool {
        self.ct.is_cancelled()
    }

    /// 等到调用方取消。
    pub async fn cancelled(&self) {
        self.ct.cancelled().await
    }
}

/// 入口回调这一次借给你的原语（[`Context::entry`]）。按下没松的键，这一次结束、超时、停下时宿主一定替你松开；没送出去的
/// 按键不补。
#[derive(Clone)]
pub struct EntryCall {
    bridge: Bridge,
    meta: EntryMeta,
}

impl EntryCall {
    /// 哪个入口（`game_chat.send` / `game_chat.read` / `game_voice.say`）。
    pub fn entry(&self) -> &str {
        &self.meta.entry
    }

    /// 哪个游戏（游戏 id；入口不知道时 None）。
    pub fn game(&self) -> Option<&str> {
        self.meta.game.as_deref()
    }

    /// 这一次的令牌（不用 SDK 时自己带在 `kotone/input.*` 的参数里）。
    pub fn token(&self) -> &str {
        &self.meta.token
    }

    async fn key_action(&self, keys: &str, action: KeyAction) -> Result<(), BridgeError> {
        self.bridge
            .call::<_, Value>(
                method::INPUT_KEY,
                InputKeyParams {
                    token: self.meta.token.clone(),
                    keys: keys.to_string(),
                    action,
                },
            )
            .await
            .map(drop)
    }

    /// 按一下（按下再松开）：`Enter`、`Shift+Enter`、`Ctrl+V`。
    pub async fn key(&self, keys: &str) -> Result<(), BridgeError> {
        self.key_action(keys, KeyAction::Press).await
    }

    /// 按下不松（按住说话键）。
    pub async fn key_down(&self, keys: &str) -> Result<(), BridgeError> {
        self.key_action(keys, KeyAction::Down).await
    }

    /// 松开。
    pub async fn key_up(&self, keys: &str) -> Result<(), BridgeError> {
        self.key_action(keys, KeyAction::Up).await
    }

    /// 打字（Unicode 逐字，不碰剪贴板），一次最多 200 个字。
    pub async fn type_text(&self, text: &str) -> Result<(), BridgeError> {
        self.bridge
            .call::<_, Value>(
                method::INPUT_TYPE,
                InputTypeParams {
                    token: self.meta.token.clone(),
                    text: text.to_string(),
                },
            )
            .await
            .map(drop)
    }

    /// 等一会儿（最多 3 秒）；这一次被收回（超时、停下）就提前回错。
    pub async fn wait(&self, duration: std::time::Duration) -> Result<(), BridgeError> {
        self.bridge
            .call::<_, Value>(
                method::INPUT_WAIT,
                InputWaitParams {
                    token: self.meta.token.clone(),
                    ms: duration.as_millis().min(u128::from(u64::MAX)) as u64,
                },
            )
            .await
            .map(drop)
    }

    /// 前台是谁（程序名、是不是 Kotone 自己）：按键前看一眼，前台不是游戏就别按。
    pub async fn foreground(&self) -> Result<Foreground, BridgeError> {
        self.bridge
            .call(
                method::INPUT_FOREGROUND,
                InputToken {
                    token: self.meta.token.clone(),
                },
            )
            .await
    }

    /// 用当前角色的声音合成（单声道 PCM、采样率）：只有 `game_voice.say` 的方法在回调里能用，别的入口回 `not_here`。
    pub async fn synthesize(&self, text: &str) -> Result<(Vec<f32>, u32), BridgeError> {
        self.bridge
            .synthesize_with(text, Some(self.meta.token.clone()))
            .await
    }
}

/// 调桥（插件 → 宿主）。在工具里经 [`Context::bridge`] 拿，在后台经 [`PluginServer::on_start`] 拿。
#[derive(Clone)]
pub struct Bridge {
    peer: Peer<RoleServer>,
    inner: Arc<Inner>,
}

fn service_error(error: ServiceError) -> BridgeError {
    match error {
        ServiceError::McpError(data) => match ErrorKind::from_code(data.code.0) {
            Some(kind) => BridgeError::new(kind, data.message.to_string()),
            None => BridgeError::other(data.message.to_string()),
        },
        other => BridgeError::other(format!("和宿主说不上话：{other}")),
    }
}

impl Bridge {
    /// 这个插件的 id（清单里的）。
    pub fn plugin_id(&self) -> &str {
        &self.inner.manifest.id
    }

    pub fn manifest(&self) -> &Manifest {
        &self.inner.manifest
    }

    /// 自带的自动化 `name`（`automations/<name>.luau` 的文件名）现在开着没有（收尾小修 11f）：照宿主最近一次说的
    /// （`notifications/kotone/automations`）。宿主还没说过、说的里面没有这一条时当开着（和以前一样，什么都照做）。
    pub fn automation_enabled(&self, name: &str) -> bool {
        self.inner
            .switches
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|s| s.get(name).copied())
            .unwrap_or(true)
    }

    /// 宿主最近一次说的自带自动化开关（全量；还没说过是 None）。
    pub fn automation_switches(&self) -> Option<BTreeMap<String, bool>> {
        self.inner
            .switches
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// 宿主在握手时说的（不是 Kotone 的宿主、或者握手还没完时是 None）。
    pub fn host(&self) -> Option<HostInfo> {
        let info = self.peer.peer_info()?;
        let experimental = info.capabilities.experimental.as_ref()?;
        let value = Value::Object(experimental.get(bridge::CAPABILITY)?.clone());
        serde_json::from_value(value).ok()
    }

    /// 宿主分配的目录：握手里有就用握手的，没有就看环境变量（[`bridge::env`]）。
    pub fn dirs(&self) -> Option<Dirs> {
        if let Some(host) = self.host() {
            return Some(host.dirs);
        }
        let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
        Some(Dirs {
            data: var(bridge::env::DATA)?,
            cache: var(bridge::env::CACHE)?,
            logs: var(bridge::env::LOGS)?,
        })
    }

    /// 直接发一个桥的请求（方法名见 [`bridge::method`]）：SDK 还没包的方法、或者要带全部参数时用。
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, BridgeError> {
        self.call(method, params).await
    }

    async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
    ) -> Result<R, BridgeError> {
        let params = serde_json::to_value(params)
            .map_err(|e| BridgeError::new(ErrorKind::InvalidParams, e.to_string()))?;
        let request = ServerRequest::CustomRequest(CustomRequest::new(method, Some(params)));
        let result = self
            .peer
            .send_request(request)
            .await
            .map_err(service_error)?;
        let value = match result {
            ClientResult::CustomResult(custom) => custom.0,
            other => serde_json::to_value(other).unwrap_or_else(|_| json!({})),
        };
        serde_json::from_value(value)
            .map_err(|e| BridgeError::other(format!("宿主回的东西看不懂：{e}")))
    }

    /// 发一件清单里登记过的事（`data` 按清单里的 `schema` 查；每秒最多 20 件）。
    pub async fn emit(&self, event: &str, data: Value) -> Result<EmitResult, BridgeError> {
        self.emit_with(EmitParams {
            event: event.to_string(),
            data,
            game: None,
            match_id: None,
            game_time: None,
        })
        .await
    }

    /// 发一件事，带上游戏、这一局、游戏里的时间。
    pub async fn emit_with(&self, params: EmitParams) -> Result<EmitResult, BridgeError> {
        self.call(method::EVENT_EMIT, params).await
    }

    /// 整块覆盖自己的状态（清单 `[state]`）。
    pub async fn state_put(&self, value: Value) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::STATE_PUT,
            StatePutParams {
                namespace: None,
                value,
            },
        )
        .await
        .map(drop)
    }

    /// 把一部分合并进自己的状态（JSON Merge Patch：值是 null 的键删掉）。
    pub async fn state_patch(&self, patch: Value) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::STATE_PATCH,
            StatePatchParams {
                namespace: None,
                patch,
            },
        )
        .await
        .map(drop)
    }

    /// 读地基共享状态表里的某个命名空间（如 `"kotone"` 或自己的 id）；还没有状态时返回 `null`。
    pub async fn state_get(&self, namespace: &str) -> Result<Value, BridgeError> {
        self.call(
            method::STATE_GET,
            StateGetParams {
                namespace: namespace.to_string(),
            },
        )
        .await
    }

    /// 读取自己声明的数据开关（关掉时应停止采集，而不只是停发事件）。
    pub async fn source_enabled(&self, source: &str) -> Result<bool, BridgeError> {
        self.call(method::SOURCE_ENABLED, json!({"source": source}))
            .await
    }

    /// 报一个数据源能不能用（进 `kotone.state`；不能用时宿主清空你的状态）。
    pub async fn source_status(
        &self,
        source: &str,
        available: bool,
        reason: Option<&str>,
    ) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::SOURCE_STATUS,
            SourceStatusParams {
                source: source.to_string(),
                available,
                reason: reason.map(str::to_string),
            },
        )
        .await
        .map(drop)
    }

    /// 读自己现在的设置（清单 `[[settings.fields]]`：玩家存过的，没存过的是 `default`；`secret` 不在里面）。
    pub async fn settings(&self) -> Result<SettingsValues, BridgeError> {
        self.call(method::SETTINGS_GET, json!({})).await
    }

    /// 报一个 `secret` 设置失效了（登录过期、Key 被吊销）：插件页显示“重新登录”。`reason` 是给玩家看的一句话。
    pub async fn settings_invalid(
        &self,
        field: &str,
        reason: Option<&str>,
    ) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::SETTINGS_INVALID,
            SettingsInvalidParams {
                field: field.to_string(),
                reason: reason.map(str::to_string),
            },
        )
        .await
        .map(drop)
    }

    /// 改自己的几项设置（`kotone/settings.update`：短名 → 新值，null = 恢复默认）。这一版只给 Kotone 自己带的插件、只在工具调用里
    /// （网易云的播放条上调音量、音乐页上换音质）；不会再收到自己这次改的 `settings_changed`。
    pub async fn settings_update(
        &self,
        values: serde_json::Map<String, Value>,
    ) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::SETTINGS_UPDATE,
            bridge::SettingsUpdateParams { values },
        )
        .await
        .map(drop)
    }

    /// 去掉“玩家开的”（`kotone/player_started.clear`，ADR 062：放完了、暂停了、停了）。标上不在这里：在工具里用
    /// [`Context::player_started`]（宿主照那一次调用的来历认）。这一版只给 Kotone 自己带的插件。
    pub async fn player_started_clear(&self, key: &str) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::PLAYER_STARTED_CLEAR,
            bridge::PlayerStartedClearParams {
                key: key.to_string(),
            },
        )
        .await
        .map(drop)
    }

    /// 读自己的一条凭据（没存过是 None）。
    pub async fn secret_get(&self, name: &str) -> Result<Option<String>, BridgeError> {
        self.call::<_, SecretValue>(
            method::SECRET_GET,
            SecretName {
                name: name.to_string(),
            },
        )
        .await
        .map(|v| v.value)
    }

    /// 存自己的一条凭据（None = 删掉）。
    pub async fn secret_set(&self, name: &str, value: Option<&str>) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::SECRET_SET,
            SecretSetParams {
                name: name.to_string(),
                value: value.map(str::to_string),
            },
        )
        .await
        .map(drop)
    }

    /// 下载到自己的 `data/…` 或 `cache/…`（和模型下载共用一个队列）。返回下好的完整路径。
    pub async fn download(
        &self,
        url: &str,
        dest: &str,
        sha256: Option<&str>,
    ) -> Result<PathBuf, BridgeError> {
        self.call::<_, DownloadResult>(
            method::DOWNLOAD,
            DownloadParams {
                url: url.to_string(),
                dest: dest.to_string(),
                sha256: sha256.map(str::to_string),
            },
        )
        .await
        .map(|r| PathBuf::from(r.path))
    }

    /// 打开（或拿到前面）自己的网页登录小窗。
    pub async fn web_window_open(&self, url: &str, title: &str) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::WEB_WINDOW_OPEN,
            WebWindowOpenParams {
                url: url.to_string(),
                title: title.to_string(),
            },
        )
        .await
        .map(drop)
    }

    /// 像在桌面上双击那样打开一个程序、快捷方式或启动器链接（以玩家的普通权限，`kotone/desktop.open`）。这一版只给 Kotone 自己
    /// 带的插件；第三方插件回 `denied`（自己打开就行）。
    pub async fn desktop_open(&self, command: &str) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::DESKTOP_OPEN,
            DesktopOpenParams {
                command: command.to_string(),
            },
        )
        .await
        .map(drop)
    }

    /// 问权限表：替玩家往这几个进程的游戏里输入（键盘鼠标）让不让（`kotone/game_input.allowed`：游戏的“允许自动化输入”；进程名由
    /// Kotone 照游戏库认成游戏，认不出的当允许）。只读。这一版只给 Kotone 自己带的插件、只在工具调用里（第三方、后台循环里回
    /// `denied`）。
    pub async fn game_input_allowed(
        &self,
        processes: &[&str],
    ) -> Result<GameInputAllowed, BridgeError> {
        self.call(
            method::GAME_INPUT_ALLOWED,
            GameInputAllowedParams {
                processes: processes.iter().map(|p| p.to_string()).collect(),
            },
        )
        .await
    }

    /// 以管理员身份运行自己目录里的一个程序（`data/…` / `cache/…` 里的 `.exe`）、等它结束，回退出码（`kotone/elevated.run`：
    /// Windows 弹一次 UAC，玩家能拒绝——拒绝了回 `unavailable`）。只给 Kotone 自己带的插件、只在工具调用里（ADR 065：提权由宿主
    /// 做）；最多等 [`bridge::ELEVATED_RUN_TIMEOUT`]。
    pub async fn run_elevated(&self, program: &str, args: &str) -> Result<u32, BridgeError> {
        self.run_elevated_as(program, args, None).await
    }

    /// 拿一张提权票据（`kotone/elevated.ticket`）：在工具调用里拿，交给这一次起的后台任务（下得慢的安装，工具先回了以后再
    /// 提权，[`Self::run_elevated_with_ticket`]）。一次性、[`bridge::ELEVATED_TICKET_TTL`] 以后作废；只给 Kotone 自己带的插件。
    pub async fn elevated_ticket(&self) -> Result<String, BridgeError> {
        self.call::<_, ElevatedTicket>(method::ELEVATED_TICKET, json!({}))
            .await
            .map(|t| t.ticket)
    }

    /// [`Self::run_elevated`]，带着工具调用里拿的提权票据（[`Self::elevated_ticket`]）：不在工具调用里也放行，用一次就作废。
    pub async fn run_elevated_with_ticket(
        &self,
        program: &str,
        args: &str,
        ticket: &str,
    ) -> Result<u32, BridgeError> {
        self.run_elevated_as(program, args, Some(ticket)).await
    }

    async fn run_elevated_as(
        &self,
        program: &str,
        args: &str,
        ticket: Option<&str>,
    ) -> Result<u32, BridgeError> {
        self.call::<_, ElevatedRunResult>(
            method::ELEVATED_RUN,
            ElevatedRunParams {
                program: program.to_string(),
                args: args.to_string(),
                ticket: ticket.map(str::to_string),
            },
        )
        .await
        .map(|r| r.exit_code)
    }

    /// 现在的声音合成得出能送走的 PCM 没有（`kotone/voice.status`：系统语音合成不出）。不合成、不出声。
    pub async fn can_synthesize(&self) -> Result<bool, BridgeError> {
        self.call::<_, VoiceStatus>(method::VOICE_STATUS, json!({}))
            .await
            .map(|s| s.can_synthesize)
    }

    /// 把一个顶层窗口（HWND 的数值）切到前台（`kotone/window.focus`）。这一版只给 Kotone 自己带的插件。
    pub async fn window_focus(&self, window: u64) -> Result<(), BridgeError> {
        self.call::<_, Value>(method::WINDOW_FOCUS, WindowFocusParams { window })
            .await
            .map(drop)
    }

    /// 读当前前台窗口（`kotone/window.foreground`）：句柄、进程名、标题、是不是 Kotone 自己、是不是桌面。
    /// 只读，这一版只给 Kotone 自己带的插件，随时可调（不要求在工具调用里）。
    pub async fn window_foreground(&self) -> Result<ForegroundWindowResult, BridgeError> {
        self.call(method::WINDOW_FOREGROUND, json!({})).await
    }

    /// 推送当前生效的 ASR 热词列表（`kotone/hearing.set_hotwords`）。
    /// 这一版只给 Kotone 自己带的插件，随时可调（不要求在工具调用里）。
    pub async fn hearing_set_hotwords(
        &self,
        words: Vec<String>,
    ) -> Result<SetHotwordsResult, BridgeError> {
        self.call(method::HEARING_SET_HOTWORDS, SetHotwordsParams { words })
            .await
    }

    /// 纯净 OS 按键/粘贴发聊天原语（`kotone/input.send_chat`）：支持空开框键/空发送键直接打到当前光标。
    /// 这一版只给 Kotone 自己带的插件，且只在副作用标了 `input` 的工具调用里放行。
    pub async fn input_send_chat(
        &self,
        params: SendChatSequenceParams,
    ) -> Result<SendChatSequenceResult, BridgeError> {
        self.call(method::INPUT_SEND_CHAT, params).await
    }

    /// 用玩家给伙伴选的那条 API 连接问一次大模型（`kotone/model.chat`，不带工具、不进她的对话）。这一版只给 Kotone 自己带的
    /// 插件、只在工具调用里；没选连接、没存 Key 回 `unavailable`（`message` 是给玩家看的原因）。
    pub async fn model_chat(&self, params: ModelChatParams) -> Result<String, BridgeError> {
        self.call::<_, ModelReply>(method::MODEL_CHAT, params)
            .await
            .map(|r| r.text)
    }

    /// 经地基的游戏聊天入口发一句（`kotone/game_chat.send`，ADR 070 第 2 期）：回回执（没发出去也是回执，`ok = false`、
    /// `reason`）。这一版只给 Kotone 自己带的插件、只在工具调用里。
    pub async fn game_chat_send(&self, params: GameChatSendParams) -> Result<Value, BridgeError> {
        self.call(method::GAME_CHAT_SEND, params).await
    }

    /// 上面那条连接能不能用（选了、有 Key；不发请求，`kotone/model.status`）。同上，只给内置插件、只在工具调用里。
    pub async fn model_status(&self) -> Result<ModelStatus, BridgeError> {
        self.call(method::MODEL_STATUS, json!({})).await
    }

    /// 和宿主的连接断了没有（插件被停下、崩了、Kotone 关了）：自己开的后台循环（`on_start` 里的）靠它收手。
    pub fn is_closed(&self) -> bool {
        self.peer.is_transport_closed()
    }

    /// 登录小窗还开着没有。
    pub async fn web_window_is_open(&self) -> Result<bool, BridgeError> {
        self.call::<_, WebWindowState>(method::WEB_WINDOW_STATE, json!({}))
            .await
            .map(|s| s.is_open)
    }

    /// 登录小窗里某个网址的 Cookie（是登录凭据：别写进日志）。
    pub async fn web_window_cookies(
        &self,
        url: &str,
    ) -> Result<Vec<(String, String)>, BridgeError> {
        self.call::<_, WebWindowCookies>(
            method::WEB_WINDOW_COOKIES,
            WebWindowCookiesParams {
                url: url.to_string(),
            },
        )
        .await
        .map(|c| c.cookies.into_iter().map(|c| (c.name, c.value)).collect())
    }

    /// 关掉登录小窗。
    pub async fn web_window_close(&self) -> Result<(), BridgeError> {
        self.call::<_, Value>(method::WEB_WINDOW_CLOSE, json!({}))
            .await
            .map(drop)
    }

    /// 用当前角色的声音合成：单声道 PCM 和采样率。只在入口回调里能用（用 [`EntryCall::synthesize`]，它带着这一次的令牌）；
    /// 这里不带令牌，宿主一律拒绝（[`ErrorKind::NotHere`]）。
    pub async fn synthesize(&self, text: &str) -> Result<(Vec<f32>, u32), BridgeError> {
        self.synthesize_with(text, None).await
    }

    async fn synthesize_with(
        &self,
        text: &str,
        token: Option<String>,
    ) -> Result<(Vec<f32>, u32), BridgeError> {
        let out: Synthesized = self
            .call(
                method::VOICE_SYNTHESIZE,
                SynthesizeParams {
                    text: text.to_string(),
                    token,
                },
            )
            .await?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(out.pcm.as_bytes())
            .map_err(|e| BridgeError::other(format!("PCM 解不开：{e}")))?;
        let samples = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        Ok((samples, out.sample_rate))
    }

    /// 伙伴这会儿在不在出声（放声音的插件用它压低自己）。要在清单 `[[resources]]` 里声明扬声器（`speaker`），没声明的
    /// 宿主回 [`ErrorKind::NotDeclared`]。
    pub async fn companion_audible(&self) -> Result<bool, BridgeError> {
        self.call::<_, CompanionAudible>(method::COMPANION_AUDIBLE, json!({}))
            .await
            .map(|a| a.audible)
    }

    /// Kotone 这会儿在不在用麦克风（玩家按着呼叫键、说话键，在通话里，或者自动化在听）。要在清单 `[[resources]]` 里声明
    /// 麦克风（`microphone`），没声明的宿主回 [`ErrorKind::NotDeclared`]。
    pub async fn microphone_in_use(&self) -> Result<bool, BridgeError> {
        self.call::<_, MicrophoneState>(method::MICROPHONE_STATE, json!({}))
            .await
            .map(|m| m.in_use)
    }

    /// 开始听（地基的“听”，第 4 步 6a）：某几个程序的声音（[`bridge::ListenSource::Speaker`]，要在清单 `[[resources]]` 里声明
    /// `speaker`）或者麦克风（[`bridge::ListenSource::Mic`]，要声明 `microphone`）。每听到一句交给 [`PluginServer::on_heard`]。
    /// 这一版只给 Kotone 自己带的插件、只在工具调用里（别的回 [`ErrorKind::Denied`]）；按权限表的只读查，插件被关了就拒绝。
    /// 用完 [`Bridge::listen_stop`]；你停了、崩了宿主替你停。
    pub async fn listen_start(
        &self,
        params: bridge::ListenStartParams,
    ) -> Result<bridge::ListenStarted, BridgeError> {
        self.call(method::LISTEN_START, params).await
    }

    /// 现在开始听的话识别用得了没有（会用哪个、在不在线；用不了的原因）：开始前给玩家看。不录音、不识别。这一版只给 Kotone
    /// 自己带的插件（别的回 [`ErrorKind::Denied`]）。
    pub async fn listen_status(&self) -> Result<bridge::ListenStatus, BridgeError> {
        self.call(method::LISTEN_STATUS, json!({})).await
    }

    /// 不听这一路了。
    pub async fn listen_stop(&self, session: &str) -> Result<(), BridgeError> {
        self.call::<_, Value>(
            method::LISTEN_STOP,
            bridge::ListenStopParams {
                session: session.to_string(),
            },
        )
        .await
        .map(drop)
    }

    /// 截前台窗口（要是 `process` 这个进程的）的一块区域、识别文字（读“看”：按权限表的只读查，插件被关了就拒绝）。
    /// `local_only`：固定用本地模型（先看 [`Bridge::local_ocr`]）。
    pub async fn screen_ocr(
        &self,
        process: &str,
        region: [f64; 4],
        local_only: bool,
    ) -> Result<Vec<bridge::ScreenText>, BridgeError> {
        self.call::<_, bridge::ScreenTexts>(
            method::SCREEN_OCR,
            bridge::ScreenOcrParams {
                process: process.to_string(),
                region,
                local_only,
            },
        )
        .await
        .map(|t| t.texts)
    }

    /// 本地文字识别能不能用（不加载模型，循环里看也行）。
    pub async fn local_ocr(&self) -> Result<bridge::LocalOcr, BridgeError> {
        self.call(method::OCR_LOCAL, json!({})).await
    }

    /// 下载 [`Bridge::local_ocr`] 推荐的本地文字识别模型、等它下完（`kotone/ocr.download_local`，第 4 步 8c）：回下完以后的状态。
    /// **只给 Kotone 自己带的插件**（第三方回 `denied`）；只读模式下回 `denied`，别的模型正在下载回 `busy`（过一会儿再试）。只在
    /// 玩家点了“下载”时调，要几分钟，放在后台任务里等。
    pub async fn download_local_ocr(&self) -> Result<bridge::LocalOcr, BridgeError> {
        self.call(method::OCR_DOWNLOAD_LOCAL, json!({})).await
    }

    /// 问玩家一个选择题（MCP 的 `elicitation/create`，宿主映射到“问玩家”）。`choices` 空 = “可以 / 不要”。
    /// 返回玩家选的那一项；拒绝、超时是 None。表单里不许要密码和 Key（要凭据用 `[settings]` 的 `secret`）。
    pub async fn ask_player(
        &self,
        message: &str,
        choices: &[&str],
    ) -> Result<Option<String>, BridgeError> {
        let schema = if choices.is_empty() {
            json!({"type": "object", "properties": {}})
        } else {
            json!({"type": "object", "properties": {
                "choice": {"type": "string", "title": "选择", "enum": choices}
            }, "required": ["choice"]})
        };
        let request: ServerRequest = serde_json::from_value(json!({
            "method": "elicitation/create",
            "params": {"mode": "form", "message": message, "requestedSchema": schema},
        }))
        .map_err(|e| BridgeError::new(ErrorKind::InvalidParams, e.to_string()))?;
        let result = self
            .peer
            .send_request(request)
            .await
            .map_err(service_error)?;
        let value = serde_json::to_value(result).unwrap_or_default();
        if value.get("action").and_then(Value::as_str) != Some("accept") {
            return Ok(None);
        }
        if choices.is_empty() {
            return Ok(Some(bridge::YES.to_string()));
        }
        Ok(value
            .pointer("/content/choice")
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    /// 写一条日志（MCP `notifications/message`；宿主写进你的 `logs/`，默认只记 warning 以上）。
    pub async fn log(&self, level: LogLevel, message: impl Into<String>) {
        let wanted = *self.inner.level.lock().unwrap_or_else(|p| p.into_inner());
        if LogLevel::rank(level.mcp()) < LogLevel::rank(wanted) {
            return;
        }
        let mut param = LoggingMessageNotificationParam::new(level.mcp(), json!(message.into()));
        param.logger = Some(self.inner.manifest.id.clone());
        let _ = self.peer.notify_logging_message(param).await;
    }

    /// 插件自己结束（独立进程退出进程，进程内的结束服务）。宿主会当它“崩了”，按退避重启。
    pub fn exit(&self, code: i32) {
        match &self.inner.exit {
            Exit::Process => std::process::exit(code),
            Exit::Service(ct) => ct.cancel(),
        }
    }
}
