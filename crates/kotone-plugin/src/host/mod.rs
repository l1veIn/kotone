//! Kotone 这边的插件宿主（ADR 065 第 2 期，`host` 特性，只有外壳打开它）：一个宿主，内置和第三方共用。
//!
//! - **两种传输，插件代码看不出区别**（[`Launch`]）：进程内（内存里的一对管道，内置插件）和 stdio（第三方：
//!   `kotone_mcp::process::spawn_server`——Job Object、环境变量白名单、Kotone 是管理员时降到普通权限，降不下来就不启动）。
//!   Streamable HTTP 也接上了（[`Launch::Http`]，用 `kotone-mcp` 现成的传输）。
//! - **宿主服务**（[`connection`] 里的 `BridgeHandler`）：发事件（只能发清单登记过的、按 Schema 校验、每秒 20 件，接
//!   ADR 057 的总线，来源是这个插件）；`state.put` / `state.patch`（写进地基共享状态表里自己的命名空间，ADR 075 第 2 期，
//!   [`state`]：表由 [`HostConfig::state`] 给）；`source.status`（进 `kotone.state`，[`PluginHost::kotone_state`]）；
//!   凭据（`<id>:<名字>`，只能读写自己的）；数据目录；下载、登录小窗、伙伴出声状态（经 [`Services`] 注入，外壳实现）；
//!   合成只在入口回调里能用；`elicitation/create` 映射到“问玩家”；`notifications/message` 收进插件日志。
//! - **入口回调和共享资源**（第 3 期，[`entry`]）：清单 `[[methods]]` 登记进地基的方法挑选（[`PluginHost::methods`]），
//!   工具类方法回调、借原语（`game_chat.send` 在输入锁下回调、3 秒硬上限；`game_voice.say`、`game_chat.read` 借按键那一刻
//!   才拿锁、按工具时限，[`PluginHost::call_method`]）；`[[resources]]` 声明了才给
//!   （[`PluginHost::resources`]、[`PluginHost::avoid_zones`]）。
//! - **生命周期**：启动时机三选一（[`crate::Start`]）；六种状态（[`Status`]）；崩了按 1、5、30 秒退避重启，10 分钟内崩
//!   3 次标“出错”并停下；不在线时工具立刻返回“插件没在运行”；关闭先关输入、等 3 秒再强杀；接 ADR 062 的“停下”
//!   （[`PluginHost::stop_methods`]）。
//! - **时限**：工具调用默认 10 秒，插件报进度可以延长，总上限 60 秒（[`Limits`]）。
//! - **日志**：每个插件的 stderr 和 MCP 日志写进它的 `logs/`（[`log::PluginLog`]）；诊断里清单 `redact` 的键换成 `***`。
//! - **设置**（ADR 066 第 2 期，[`settings`]）：照清单 `[settings]` 给插件页的表单（[`PluginHost::settings_form`]）、保存
//!   （[`PluginHost::save_settings`]：查、必填、`[settings.test]`、`secret` 进凭据库、`settings_changed`）、插件读设置
//!   （`kotone/settings.get`）、设置格式升版本时启动前先迁（`kotone/settings.migrate`）、凭据失效（`kotone/settings.invalid`）。
//!
//! 桥**不提供**：直接让伙伴开口、弹卡片、按键、插件互调、`player_says`、`sampling`、`roots`（客户端都不声明）。

pub mod automations;
mod connection;
mod entry;
pub mod log;
pub mod package;
pub mod settings;
mod state;
pub mod third_party;
pub mod watch;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::bus::{Bus, Event, Filter, Tap};
use kotone_core::catalog::{CatalogEntry, EventSpec};
use kotone_core::output::args::AskPlayer;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::runtime::Handle;

pub use entry::{chat_keys, state_methods, with_channels, InputPorts};
/// 问玩家、下载用的取消令牌（[`Services::ask_player`]、[`Services::download`]）。
pub use tokio_util::sync::CancellationToken;
pub use watch::{interval as watch_interval, STATE_KEY as WATCH_STATE_KEY};

use crate::sdk::{BoxFuture, PluginServer};
use crate::{Manifest, Rules, Start};

use connection::Connection;

/// 宿主的各种时限和上限（测试里调小）。
#[derive(Debug, Clone)]
pub struct Limits {
    /// 起插件（起进程 + 握手）最多等多久。
    pub startup: Duration,
    /// 工具调用默认的时限；插件每报一次进度从那时起重新算。
    pub tool_timeout: Duration,
    /// 工具调用的总上限（报进度也不能超过）。
    pub tool_max: Duration,
    /// 崩了以后第 1、2、3 次重启前等多久。
    pub backoff: Vec<Duration>,
    /// 多久之内崩 [`Limits::crash_limit`] 次就标“出错”。
    pub crash_window: Duration,
    pub crash_limit: usize,
    /// 关闭时关了输入以后等它自己退出多久，然后强杀。
    pub shutdown_grace: Duration,
    /// `on_game` 的插件：游戏关了以后过多久停。
    pub on_game_linger: Duration,
    /// 每个插件的状态快照最大多少字节（JSON）。
    pub state_max_bytes: usize,
    /// 插件日志写满多少字节轮转。
    pub log_max_bytes: u64,
    /// 入口回调持输入锁的硬上限（ADR 065：默认 3 秒，到时收回，回执“插件方法超时”）。
    pub method_hold: Duration,
    /// 观察项（清单 `[[watches]]`）的“一秒”：`every_seconds` 乘它（测试里调小）。
    pub watch_second: Duration,
    /// 观察项间隔的下限（`every_seconds` 写得再小也不低于它）。
    pub watch_floor: Duration,
    /// 观察项连续失败以后退避（间隔 ×2^次数）的上限。
    pub watch_max_backoff: Duration,
    /// 观察项连续失败几次就停下（等插件重新起来，或者玩家点“重试”，[`PluginHost::retry_watch`]）。
    pub watch_max_failures: u32,
    /// 挂在游戏上的观察项（[`WatchPolicy::games`]）：游戏关了以后再查多久（很多工具跑完会关游戏）。
    pub watch_game_grace: Duration,
    /// 观察项没在查（游戏没开、还没信任）时，多久再看一次能不能查。
    pub watch_idle: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            startup: Duration::from_secs(10),
            tool_timeout: Duration::from_secs(10),
            tool_max: Duration::from_secs(60),
            backoff: vec![
                Duration::from_secs(1),
                Duration::from_secs(5),
                Duration::from_secs(30),
            ],
            crash_window: Duration::from_secs(10 * 60),
            crash_limit: 3,
            shutdown_grace: Duration::from_secs(3),
            on_game_linger: Duration::from_secs(60),
            state_max_bytes: 256 * 1024,
            log_max_bytes: 1024 * 1024,
            method_hold: kotone_core::input_lock::PLUGIN_METHOD_HOLD,
            watch_second: Duration::from_secs(1),
            watch_floor: Duration::from_secs(WATCH_FLOOR_SECONDS),
            watch_max_backoff: Duration::from_secs(10 * 60),
            watch_max_failures: WATCH_MAX_FAILURES,
            watch_game_grace: Duration::from_secs(180),
            watch_idle: Duration::from_secs(2),
        }
    }
}

/// 观察项连续失败几次停下（照 0.1 时的做法）。
pub const WATCH_MAX_FAILURES: u32 = 5;
/// 第三方插件连的不是本机的网址时，观察项间隔的下限（秒，照 0.1 时）。
pub const WATCH_REMOTE_FLOOR_SECONDS: u64 = 60;

/// 一个插件的观察项什么时候能查（宿主替插件跑的，[`PluginHost::set_watch_policy`]）。内置插件、开发配置里的插件用缺省（照清单
/// 跑）；第三方插件由第三方那一层定（ADR 065 第 5 期的保守做法：信任过才查、非本机网址 60 秒下限、适配清单挂在游戏上）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WatchPolicy {
    /// 不能查的原因（None = 能查）。例如第三方插件还没被信任。
    pub blocked: Option<String>,
    /// 间隔的下限（None = [`Limits::watch_floor`]）。
    pub floor: Option<Duration>,
    /// 只在这些游戏开着、或者关了不到 [`Limits::watch_game_grace`] 时查；空 = 不限。这些游戏开了，插件也跟着起来（按需
    /// 启动的插件：游戏关了不停）。
    pub games: Vec<String>,
}

/// 一个观察项现在的样子（插件页显示）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "reason")]
pub enum WatchState {
    /// 插件没在跑、游戏没开：等着。
    Waiting,
    /// 在查。
    Polling,
    /// 不能查（例如还没信任这个插件）。
    Blocked(String),
    /// 连续失败停下了（等插件重新起来或者“重试”）。
    Stopped(String),
}

/// 一个观察项的运行情况。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchRun {
    pub state: WatchState,
    /// 连续失败了几次。
    pub failures: u32,
    pub last_error: Option<String>,
    /// 发了几件事。
    pub sent: u64,
}

/// 观察项间隔的下限（秒，照 0.1 时本机服务器的下限）。
pub const WATCH_FLOOR_SECONDS: u64 = 10;

/// 宿主的配置。
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// `KOTONE_HOME`：插件的目录在 `<home>/plugins/<id>/{data,cache,logs}`。
    pub home: PathBuf,
    /// Kotone 的版本（握手时告诉插件）。
    pub kotone_version: String,
    pub limits: Limits,
    /// 插件写状态写进的那张地基共享状态表（ADR 075 第 2 期）：每个插件写自己的命名空间 `<id>`，`state.get` 读的就是它。
    /// 外壳给进程里那一张（`kotone_core::state::global()`）；[`HostConfig::new`] 给一张新的（测试各用各的）。
    pub state: kotone_core::state::StateStore,
}

impl HostConfig {
    pub fn new(home: impl Into<PathBuf>, kotone_version: impl Into<String>) -> Self {
        Self {
            home: home.into(),
            kotone_version: kotone_version.into(),
            limits: Limits::default(),
            state: kotone_core::state::StateStore::new(),
        }
    }
}

/// 进程内的插件：每次启动时调一次，造一个新的 [`PluginServer`]。
pub type InProcessFactory = Arc<dyn Fn() -> PluginServer + Send + Sync>;

/// 插件怎么跑。
#[derive(Clone)]
pub enum Launch {
    /// 编进 Kotone（内置插件）：宿主在内存里给它一对管道。
    InProcess(InProcessFactory),
    /// 独立进程（第三方），经标准输入输出。`env` 是白名单以外另给的环境变量（宿主再加上数据目录那几个）。
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        cwd: Option<PathBuf>,
    },
    /// Streamable HTTP（第三方，已经在跑的服务器）。
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
    /// 第三方（玩家 `mcp.json` 里的一项，ADR 065 第 5 期）：每次起的时候才定成 [`Launch::Stdio`] / [`Launch::Http`]
    /// （`${input:名字}` 要现填凭据库里的 Key）。`kind` 是界面上的写法（`stdio` / `http`）。
    Resolve {
        kind: &'static str,
        resolve: Arc<dyn Fn() -> Result<Resolved, String> + Send + Sync>,
    },
}

/// [`Launch::Resolve`] 定下来的样子：怎么起，和这次填进去的 Key（宿主写状态原因、日志、诊断之前先把它们换成 `***`）。
pub struct Resolved {
    pub launch: Launch,
    pub secrets: Vec<String>,
}

impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Launch::InProcess(_) => f.write_str("InProcess"),
            // 环境变量、请求头里可能有 Key：只写名字
            Launch::Stdio {
                command,
                args,
                env,
                cwd,
            } => f
                .debug_struct("Stdio")
                .field("command", command)
                .field("args", &args.len())
                .field("env", &env.keys().collect::<Vec<_>>())
                .field("cwd", cwd)
                .finish(),
            Launch::Http { headers, .. } => f
                .debug_struct("Http")
                .field("headers", &headers.keys().collect::<Vec<_>>())
                .finish(),
            Launch::Resolve { kind, .. } => write!(f, "Resolve({kind})"),
        }
    }
}

impl Launch {
    pub fn in_process(factory: impl Fn() -> PluginServer + Send + Sync + 'static) -> Self {
        Launch::InProcess(Arc::new(factory))
    }

    pub fn stdio(command: impl Into<String>, args: impl IntoIterator<Item = String>) -> Self {
        Launch::Stdio {
            command: command.into(),
            args: args.into_iter().collect(),
            env: BTreeMap::new(),
            cwd: None,
        }
    }

    /// 界面上的写法：`in_process` / `stdio` / `http`。
    pub fn kind(&self) -> &'static str {
        match self {
            Launch::InProcess(_) => "in_process",
            Launch::Stdio { .. } => "stdio",
            Launch::Http { .. } => "http",
            Launch::Resolve { kind, .. } => kind,
        }
    }

    /// 是 Kotone 自己带的（进程内）。第三方插件给的事件交给伙伴时当数据、不当指令。
    pub fn builtin(&self) -> bool {
        matches!(self, Launch::InProcess(_))
    }
}

/// 插件的六种状态（插件页上显示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// 未启动（按需启动的还没人用、等游戏的游戏没开）。
    NotStarted,
    /// 启动中。
    Starting,
    /// 运行中。
    Running,
    /// 崩了，等一会儿重启。
    Retrying,
    /// 出错（10 分钟内崩了 3 次，或者起不来），等玩家手动重启。
    Error,
    /// 已停止（玩家停的、Kotone 关的）。
    Stopped,
}

/// 一个数据源现在怎样（`source.status` 报的）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceState {
    pub source: String,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 一个插件现在的样子（插件页、`kotone.state`、界面事件都用它）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStatus {
    pub id: String,
    pub name: String,
    pub status: Status,
    /// 出错、重试、停了的原因。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `in_process` / `stdio` / `http`。
    pub transport: &'static str,
    /// `always` / `on_game` / `on_demand`。
    pub activation: &'static str,
    /// 最近一段时间（[`Limits::crash_window`]）里崩了几次。
    pub crashes: usize,
    /// 报过的数据源状态。
    pub sources: Vec<SourceState>,
}

/// 正在运行的外部子进程插件（供资源占用明细按 PID 统计进程树内存）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalPluginProcess {
    pub id: String,
    pub name: String,
    pub pid: u32,
}

/// “停下”通知了几个插件、取消了几个正在进行（或排着锁）的入口回调（[`PluginHost::stop_methods`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MethodsStopped {
    /// 发了 `notifications/kotone/stop` 的插件个数（标着“玩家开的”的不发）。
    pub notified: usize,
    /// 取消的入口回调个数（正在进行的，加上排着锁的）。
    pub callbacks: usize,
}

/// 调插件的工具没调成。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// 没有这个工具（不是哪个插件的）。
    NoSuchTool(String),
    /// 插件没在运行（重试中、出错、停了、等的游戏没开）：立刻返回，不等。
    NotRunning { plugin: String, status: Status },
    /// 超时了（默认 10 秒，报进度可以延长，总上限 60 秒）。
    Timeout(Duration),
    /// 别的（连接断了、插件崩了、协议错误）。
    Failed(String),
}

/// 插件不在线时工具返回的那句话。
pub const NOT_RUNNING: &str = "插件没在运行";

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::NoSuchTool(name) => write!(f, "没有工具 {name}"),
            CallError::NotRunning { plugin, .. } => write!(f, "{NOT_RUNNING}（{plugin}）"),
            CallError::Timeout(after) => {
                write!(f, "插件的工具超过 {} 秒没回", after.as_secs_f32())
            }
            CallError::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for CallError {}

/// 问一个插件要热词最多等多久（识别开始时问，不能拖慢开麦）。
pub const HOTWORDS_TIMEOUT: Duration = Duration::from_secs(1);
/// 热词最多几个、每个最多几个字（和旧的游戏配置一样）。
pub const MAX_HOTWORDS: usize = 4096;
pub const MAX_HOTWORD_CHARS: usize = 128;

/// 工具调成了（插件自己说失败的 `is_error` 是 true）。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutcome {
    pub is_error: bool,
    /// 所有文字内容连起来。
    pub text: String,
    /// `structuredContent`。
    pub structured: Option<Value>,
    /// MCP 原样的结果。
    pub raw: Value,
    /// 这一次调用开始的“玩家开的”（插件在结果 `_meta` 里声明的 [`crate::bridge::PLAYER_STARTED_META`]，只认 Kotone 自己带的插件、
    /// 只认成功的调用；第 4 步 4a）。宿主不认来历：外壳拿这一次调用的来历认（标不上的去掉同名的旧标记）。
    pub player_started: Vec<String>,
}

/// 插件的一个资源（页面、卡片的 HTML）：[`PluginHost::read_resource`]。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceText {
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub text: String,
    /// 内容的 `_meta`（MCP Apps 的 `_meta.ui`：CSP、边框）。
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

/// 第三方插件连上时告诉宿主的东西（ADR 065 第 5 期）：`tools/list`、`resources/list`、握手时的 `serverInfo`、
/// `kotone://manifest` 的原文。都是协议原样的 JSON（第三方那一层 [`third_party`] 再读成自己的类型、记在磁盘上）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listing {
    pub tools: Vec<Value>,
    pub resources: Vec<Value>,
    pub server: Option<Value>,
    /// `kotone://manifest` 的原文（没给 = None）。
    pub manifest: Option<String>,
    /// 给了、但用不了的原因（太大、不是文字）。
    pub manifest_error: Option<String>,
}

/// 宿主读 `kotone://manifest` 最多等多久：不认这个资源又不回话的服务器不能把启动拖到超时。
pub const MANIFEST_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// 服务器给的清单最多多大（字节）。
pub const MANIFEST_MAX_BYTES: usize = 64 * 1024;

/// 宿主服务里要外壳来做的（ADR 065“经一个 trait 注入，不让 `kotone-plugin` 依赖外壳”）。默认实现一律做不了。
pub trait Services: Send + Sync + 'static {
    /// 插件的某个数据开关开着没有（事件的 `needs` 用）。
    fn source_enabled(&self, plugin: &str, source: &str) -> bool {
        let _ = (plugin, source);
        true
    }
    /// 插件开着没有（玩家在插件页关了的，读“听和看”一律拒绝）。
    fn plugin_enabled(&self, plugin: &str) -> bool {
        let _ = plugin;
        true
    }
    /// 权限表让不让这个插件读这样“听和看”（`screen.ocr`、`ocr.local`；地基的“听” `hearing.listen_app` / `hearing.listen_mic`：
    /// Kotone 照能力目录那一条的副作用、影响分级判，只读模式下不让）。不让的返回原因。
    fn permit_read(&self, plugin: &str, capability: &str) -> Result<(), String> {
        let _ = (plugin, capability);
        Ok(())
    }
    /// 截前台窗口（要是 `process` 的）的一块区域、识别文字。
    fn screen_text(
        &self,
        plugin: &str,
        process: &str,
        region: [f64; 4],
        local_only: bool,
    ) -> BoxFuture<Result<Vec<crate::bridge::ScreenText>, String>> {
        let _ = (plugin, process, region, local_only);
        Box::pin(async { Err("这里没有截图识别".to_string()) })
    }
    /// 本地文字识别能不能用（要快：只核对文件）。
    fn local_ocr(&self, plugin: &str) -> crate::bridge::LocalOcr {
        let _ = plugin;
        crate::bridge::LocalOcr::Failed {
            reason: "这里没有本地文字识别".into(),
        }
    }
    /// 下载 [`crate::bridge::LocalOcr::Missing`] 里推荐的本地文字识别模型（`kotone/ocr.download_local`，第 4 步 8c；只给内置插件，
    /// 桥那边先拦了）：和「设置 → 模型 → 文字识别」的下载同一套（同一时间只下一个模型、逐文件校验、进度照常给 Kotone 的界面），
    /// **不改**全局的文字识别选择。下完（或者本来就装好了）回 Ok；`cancel` 取消了（插件停了、崩了）就不用再等。
    /// 现在有没有模型正在下载（模型、语音包共用一个下载名额）：`kotone/ocr.download_local` 先看一眼，正在下的回“忙”
    /// （[`crate::bridge::ErrorKind::Busy`]），不排队等别的下载。
    fn model_download_busy(&self) -> bool {
        false
    }
    fn download_local_ocr(
        &self,
        plugin: &str,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<(), String>> {
        let _ = (plugin, cancel);
        Box::pin(async { Err("这里不能下载文字识别模型".to_string()) })
    }
    /// 读一条凭据（`key` 已经是 [`secret_entry`] 拼好的 `plugin:<插件 id>:<名字>`）。
    fn secret_get(&self, key: &str) -> Result<Option<String>, String> {
        let _ = key;
        Err("这里没有凭据库".into())
    }
    /// 存（`None` = 删掉）一条凭据。
    fn secret_set(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        let _ = (key, value);
        Err("这里没有凭据库".into())
    }
    /// 下载（插件的下载排插件自己的队，不占模型下载的名额；`cancel` 取消了就停：插件停了、崩了）。
    fn download(
        &self,
        url: &str,
        dest: PathBuf,
        sha256: Option<&str>,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<(), String>> {
        let _ = (url, dest, sha256, cancel);
        Box::pin(async { Err("这里不能下载".to_string()) })
    }
    /// 像在桌面上双击那样打开一个程序 / 链接（`kotone/desktop.open`，以玩家的普通权限；只给内置插件，桥那边先拦了）。
    fn desktop_open(&self, plugin: &str, command: &str) -> Result<(), String> {
        let _ = (plugin, command);
        Err("这里不能打开程序".into())
    }
    /// 权限表里这几个进程的游戏让不让这个插件替玩家输入（`kotone/game_input.allowed`：游戏的“允许自动化输入”，只读；只给内置
    /// 插件、只在工具调用里，桥那边先拦了）。进程名照游戏库认成游戏，认不出的不算。回第一个设成“不允许”的游戏（id，名字），
    /// 都让是 None；查不了回原因。
    fn game_input_blocked(
        &self,
        plugin: &str,
        processes: &[String],
    ) -> Result<Option<(String, String)>, String> {
        let _ = (plugin, processes);
        Err("这里查不了允不允许自动化输入".into())
    }
    /// 以管理员身份运行一个程序、等它结束（`kotone/elevated.run`，Windows 弹一次 UAC；只给内置插件、只在工具调用里，程序在插件
    /// 自己的目录里，桥那边先拦了）：回退出码；玩家没允许、到了 `timeout` 还没结束回原因。在阻塞线程上调。
    fn run_elevated(
        &self,
        plugin: &str,
        program: &std::path::Path,
        args: &str,
        timeout: Duration,
    ) -> Result<u32, String> {
        let _ = (plugin, program, args, timeout);
        Err("这里不能以管理员身份运行程序".into())
    }
    /// 现在的声音合成得出 PCM 没有（`kotone/voice.status`；系统语音合成不出）。要快：不合成。
    fn can_synthesize(&self, plugin: &str) -> bool {
        let _ = plugin;
        false
    }
    /// 把一个顶层窗口切到前台（`kotone/window.focus`；只给内置插件，桥那边先拦了）。不是 Kotone 自己的窗口。
    fn window_focus(&self, plugin: &str, window: u64) -> Result<(), String> {
        let _ = (plugin, window);
        Err("这里不能切前台窗口".into())
    }
    /// 读当前前台窗口（`kotone/window.foreground`；只给内置插件，随时可调，桥那边先拦了）。
    fn window_foreground(&self, plugin: &str) -> crate::bridge::ForegroundWindowResult {
        let _ = plugin;
        crate::bridge::ForegroundWindowResult::default()
    }
    /// 推送当前生效的 ASR 热词列表（`kotone/hearing.set_hotwords`；只给内置插件，随时可调，桥那边先拦了）。
    fn hearing_set_hotwords(
        &self,
        plugin: &str,
        words: Vec<String>,
    ) -> crate::bridge::SetHotwordsResult {
        let _ = plugin;
        let count = kotone_core::hotwords::set(words);
        crate::bridge::SetHotwordsResult {
            supported: false,
            count,
        }
    }
    /// 纯净 OS 按键/粘贴发聊天原语（`kotone/input.send_chat`；只给内置插件且只在副作用标了 `input` 的工具调用里，桥那边先拦了）。
    fn input_send_chat(
        &self,
        plugin: &str,
        params: crate::bridge::SendChatSequenceParams,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<crate::bridge::SendChatSequenceResult, String>> {
        let _ = (plugin, params, cancel);
        Box::pin(async { Err("这里没有聊天按键注入".to_string()) })
    }
    /// 用玩家给伙伴选的那条 API 连接问一次大模型（`kotone/model.chat`；只给内置插件，桥那边先拦了）。回模型说的字；没选连接、
    /// 没 Key、请求失败回给玩家看的原因（不带服务商的响应、不带 Key）。`cancel` 取消了（插件停了、崩了）就不等了。
    fn model_chat(
        &self,
        plugin: &str,
        params: crate::bridge::ModelChatParams,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<String, String>> {
        let _ = (plugin, params, cancel);
        Box::pin(async { Err("这里没有大模型".to_string()) })
    }
    /// 这个工具（全名）的副作用里有 `input`（替玩家往游戏里打字、按键；外壳的副作用标记）：插件只在这样的工具调用里能发到游戏
    /// 聊天（`kotone/game_chat.send`）。默认没有。
    fn tool_types_into_games(&self, tool: &str) -> bool {
        let _ = tool;
        false
    }
    /// 经地基的游戏聊天入口发一句（`kotone/game_chat.send`；只给内置插件、只在副作用标了 `input` 的工具调用里，桥那边先拦了）：
    /// 回回执（没发出去也是回执，`ok = false`、`reason`）。`cancel` 取消了（插件停了、崩了）就停掉还没发的。
    fn game_chat_send(
        &self,
        plugin: &str,
        params: crate::bridge::GameChatSendParams,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<serde_json::Value, String>> {
        let _ = (plugin, params, cancel);
        Box::pin(async { Err("这里没有游戏聊天".to_string()) })
    }
    /// 工具调用里插件报的进度（`Context::progress_of`，ADR 070 第 2 期）：外壳照它在悬浮窗上写进度（语音输入的“润色中”）。
    /// 要快：在插件桥的通知线程里调。
    fn tool_progress(
        &self,
        plugin: &str,
        progress: f64,
        total: Option<f64>,
        message: Option<&str>,
    ) {
        let _ = (plugin, progress, total, message);
    }
    /// 上面那条连接能不能用（`kotone/model.status`）：选了、有 Key 回 Ok，不然回原因。要快：不发请求。
    fn model_status(&self, plugin: &str) -> Result<(), String> {
        let _ = plugin;
        Err("这里没有大模型".into())
    }
    /// 打开（或拿到前面）这个插件的网页登录小窗。
    fn web_window_open(&self, plugin: &str, url: &str, title: &str) -> Result<(), String> {
        let _ = (plugin, url, title);
        Err("这里不能开网页窗口".into())
    }
    fn web_window_is_open(&self, plugin: &str) -> bool {
        let _ = plugin;
        false
    }
    fn web_window_cookies(
        &self,
        plugin: &str,
        url: &str,
    ) -> BoxFuture<Result<Vec<(String, String)>, String>> {
        let _ = (plugin, url);
        Box::pin(async { Err("没有网页窗口".to_string()) })
    }
    fn web_window_close(&self, plugin: &str) {
        let _ = plugin;
    }
    /// 入口回调里借的原语（`input.key`、`input.type`）这一下让不让按（ADR 060 的同一套权限：插件 × 能力 × 这个游戏）。
    /// 不让的返回原因。
    fn permit_input(
        &self,
        plugin: &str,
        capability: &str,
        game: Option<&str>,
    ) -> Result<(), String> {
        let _ = (plugin, capability, game);
        Ok(())
    }
    /// Kotone 这会儿在不在用麦克风（玩家按着呼叫键、说话键，在通话里，自动化在听）。只给声明了麦克风的插件。
    fn microphone_in_use(&self) -> bool {
        false
    }
    /// 这个工具（全名）的副作用里有没有开这一路要的标记（[`crate::bridge::ListenSource::side_effect`]：`listens-to-game-audio` /
    /// `listens-to-microphone`，外壳的副作用标记）：插件只在这样的工具调用里能开始听（`kotone/listen.start`）。默认没有。
    fn tool_listens(&self, tool: &str, source: crate::bridge::ListenSource) -> bool {
        let _ = (tool, source);
        false
    }
    /// 开始听（`kotone/listen.start`，地基的“听”，ADR 065 第 1 类 `listen_app`）：照 `request` 录某几个程序的声音或者麦克风、
    /// 切句、识别（选哪个识别由外壳照地基的规则定），每听到一句调一次 `sink`（[`Hearing::Heard`]）；外壳自己停了这一路
    /// （本地语音识别停了、识别起不来）调一次 [`Hearing::Ended`] 以后不再调。只在内存里处理，不存录音。麦克风那一路玩家按着
    /// 呼叫键、说话键时（ADR 056）不收。放行（内置插件、工具调用里、调的工具标了这一路的副作用、声明了资源、插件开着、权限表
    /// “只读”）桥那边先查了。在阻塞线程上调（开设备、建切句器会卡一会儿）。回用哪个识别；做不了回原因。
    fn listen_start(
        &self,
        plugin: &str,
        request: ListenRequest,
        sink: HeardSink,
    ) -> Result<ListenInfo, String> {
        let _ = (plugin, request, sink);
        Err("这里不会听".into())
    }
    /// 停掉这一路（插件自己停的、插件停了崩了宿主替它停的）。停了以后不再调它的 `sink`。没有这一路什么都不做。
    fn listen_stop(&self, plugin: &str, session: &str) {
        let _ = (plugin, session);
    }
    /// 现在开始听的话用哪个识别、在不在线（`kotone/listen.status`，开始前给玩家看）：照 [`Self::listen_start`] 同一条规则挑；
    /// 用不了回给玩家看的原因（去哪儿下载、填 Key）。要快：不录音、不加载模型、不发请求。
    fn listen_status(&self, plugin: &str) -> Result<(String, bool), String> {
        let _ = plugin;
        Err("这里不会听".into())
    }
    /// 用当前角色的声音合成（单声道 PCM、采样率）。只有入口回调里会调到（`game_voice.say` 的方法）。
    fn synthesize(&self, plugin: &str, text: &str) -> BoxFuture<Result<(Vec<f32>, u32), String>> {
        let _ = (plugin, text);
        Box::pin(async { Err("这里没有语音合成".to_string()) })
    }
    /// 伙伴这会儿在不在出声。
    fn companion_audible(&self) -> bool {
        false
    }
    /// 问玩家（地基的 `ask_player`）：返回选的那一项，没回答是 None。`cancel` 取消了（插件停了、崩了、玩家按了“停下”）
    /// 就不等了、收起卡片。
    fn ask_player(
        &self,
        plugin: &str,
        ask: AskPlayer,
        cancel: CancellationToken,
    ) -> BoxFuture<Option<String>> {
        let _ = (plugin, ask, cancel);
        Box::pin(async { None })
    }
    /// 第三方插件能不能问玩家（MCP `elicitation/create` 映射成“问玩家”，ADR 065 / 067）：“问玩家”是第一档，玩家在这个插件的
    /// 弹窗里点过“好”才能用（外壳照权限表那一行答）。内置插件不问这里（第一档允许）。默认不能（最保守）。
    fn third_party_may_ask_player(&self, plugin: &str) -> bool {
        let _ = plugin;
        false
    }
    /// 这个插件正在做的事标着“玩家开的”（ADR 062：“停下”时不通知它）。
    fn player_started(&self, plugin: &str) -> bool {
        let _ = plugin;
        false
    }
    /// 去掉“玩家开的”标记（`key` 是 None：这个插件的全部，插件停了、崩了时）。
    fn player_started_clear(&self, plugin: &str, key: Option<&str>) {
        let _ = (plugin, key);
    }
    /// 某个插件的状态变了（外壳转成界面事件）。
    fn status_changed(&self, status: &PluginStatus) {
        let _ = status;
    }
    /// 读一个插件存着的设置（外壳：`plugins.<id>.settings` 和 `settingsVersion`，ADR 066 第 2 期）。
    fn plugin_settings(&self, plugin: &str) -> settings::StoredSettings {
        let _ = plugin;
        settings::StoredSettings::default()
    }
    /// 存一个插件的设置（整份换掉）。`secret` 永远不在里面。
    fn save_plugin_settings(
        &self,
        plugin: &str,
        stored: &settings::StoredSettings,
    ) -> Result<(), String> {
        let _ = (plugin, stored);
        Err("这里存不了设置".into())
    }
    /// 某个插件的设置表单要重新读（插件报了凭据失效、迁了格式）。
    fn settings_changed(&self, plugin: &str) {
        let _ = plugin;
    }
}

/// 要外壳开始听的一路（[`Services::listen_start`]）。参数桥那边查过、整理过（[`crate::bridge::listen_params`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenRequest {
    /// 宿主给这一路起的 id（[`crate::bridge::ListenStarted::session`]）。
    pub session: String,
    pub source: crate::bridge::ListenSource,
    /// 听哪几个程序（`speaker`）；`mic` 是空的。
    pub apps: Vec<String>,
    /// 插件说的大概是什么语言（现在的识别自动判语种，可以不用）。
    pub language: Option<String>,
}

/// 外壳开始听以后回的（[`Services::listen_start`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenInfo {
    /// 用哪个识别（模型 id）。
    pub recognizer: String,
    /// 在线识别（每一句都发出去、按句计费）。
    pub online: bool,
    /// 要听的程序里没在运行的（[`bridge::ListenStarted::not_running`]）。
    pub not_running: Vec<String>,
}

/// 外壳交回来的（[`HeardSink`]）。
#[derive(Debug, Clone, PartialEq)]
pub enum Hearing {
    /// 听到了一句：哪个程序（`mic` 没有）、原文、识别判的语种。
    Heard {
        app: Option<String>,
        text: String,
        language: Option<String>,
    },
    /// 外壳停了这一路（为什么）。之后不再交东西。
    Ended(String),
}

/// 外壳每听到一句调它（在外壳的识别线程里调：要快，宿主只把它排进这一路的队列）。
pub type HeardSink = Arc<dyn Fn(Hearing) + Send + Sync>;

/// 通知插件这几项设置改了（`settings_changed`；一个都没有、插件没在跑就不发）。
async fn notify_settings_changed(managed: &Managed, changed: Vec<String>) {
    if changed.is_empty() {
        return;
    }
    if let Some(conn) = managed
        .conn()
        .filter(|_| managed.life().status == Status::Running)
    {
        conn.notify(
            crate::bridge::notification::SETTINGS_CHANGED,
            serde_json::to_value(crate::bridge::SettingsChanged { changed }).unwrap_or_default(),
        )
        .await;
    }
}

/// 凭据库里的条目名：`plugin:<插件 id>:<名字>`。带自己的前缀，和模型的 Key（`asr:…`、`tts:…`，`kotone_core::model_secrets`）、
/// 老宿主的插件凭据（`<插件 id>:<名字>`）永远不撞（插件桥的新宿主没有存量数据）。
pub fn secret_entry(plugin: &str, name: &str) -> String {
    format!("{SECRET_PREFIX}:{plugin}:{name}")
}

/// [`secret_entry`] 的前缀。
pub const SECRET_PREFIX: &str = "plugin";

/// 插件经桥存过哪些凭据（只记名字，在插件目录里）：删插件时照着删（[`PluginHost::forget_secrets`]）。
pub const SECRET_NAMES_FILE: &str = "secret-names.json";

/// 记下插件存过这个名字的凭据。
pub(crate) fn remember_secret_name(dir: &std::path::Path, name: &str) {
    let path = dir.join(SECRET_NAMES_FILE);
    let mut names: Vec<String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if names.iter().any(|n| n == name) {
        return;
    }
    names.push(name.to_string());
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&path, serde_json::to_string(&names).unwrap_or_default());
}

/// 什么都不做的服务（测试、命令行）。
pub struct NoServices;
impl Services for NoServices {}

struct Life {
    status: Status,
    reason: Option<String>,
    crashes: VecDeque<Instant>,
    /// 每次启动、停下加一：过时的重启计划、过时的连接认得出来。
    generation: u64,
}

pub(crate) struct Managed {
    manifest: Manifest,
    launch: Launch,
    /// 没接桥（ADR 065 第 5 期“三种第三方”：0.1 清单的、没有清单的普通 MCP）：**只给工具**——工具是服务器 `tools/list`
    /// 里的（Kotone 里的名字 `<id>.<原名>`），不声明桥、桥的请求一律拒绝。清单只是宿主替它合成的（或者 Kotone 带的适配清单）。
    tools_only: bool,
    /// 第三方插件连上时列出来的（[`Listing`]）；内置插件没有。
    listing: Mutex<Option<Listing>>,
    /// [`Managed::listing`] 每变一次加一。
    listing_tx: tokio::sync::watch::Sender<u64>,
    start: Start,
    dir: PathBuf,
    life: Mutex<Life>,
    conn: Mutex<Option<Arc<Connection>>>,
    starting: tokio::sync::Mutex<()>,
    sources: Mutex<BTreeMap<String, SourceState>>,
    log: log::PluginLog,
    /// `on_game`：在跑的、它等的游戏；游戏关了以后的停下计时。
    games: Mutex<(Vec<String>, u64)>,
    /// 正在等玩家回答的问题（每个插件同一时间最多一个）：取消它就收起卡片。
    asking: Mutex<Option<CancellationToken>>,
    /// 正在进行的入口回调（令牌 → 这一次）。
    callbacks: Mutex<HashMap<String, Arc<entry::Callback>>>,
    /// 正在排输入锁的入口回调（令牌 → 取消它就不排了）。
    pending: Mutex<HashMap<String, CancellationToken>>,
    /// 不先拿锁的入口回调（`game_voice.say`、`game_chat.read`）按入口一个一个来（入口 → 轮次）：同一个插件的两句话不同时进
    /// 虚拟麦克风。
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// 这一次登记的编号（同一个 id 拿掉再登记，编号不同：[`PluginHost::remove_registration`] 只拿掉自己那一份）。
    serial: u64,
    /// 观察项什么时候能查。
    watch_policy: Mutex<WatchPolicy>,
    /// 每个观察项（事件全名）的运行情况。
    watch_runs: Mutex<BTreeMap<String, WatchRun>>,
    /// 叫醒观察项（策略变了、玩家点了重试）。
    watch_wake: tokio::sync::Notify,
    /// 玩家点了重试的观察项（事件全名）。
    watch_retry: Mutex<Vec<String>>,
    /// 插件报了失效的 `secret` 设置（短名 → 原因，插件没写原因是空的）：插件页显示“重新登录”。
    invalid: Mutex<BTreeMap<String, String>>,
    /// 经桥写状态的窗口和待写槽（每秒最多直接写 [`crate::bridge::STATE_WRITES_PER_SECOND`] 次，超了只留最新一帧，ADR 075
    /// 第 2 期）。
    state_writes: state::Writes,
    /// 正在进行的工具调用（工具全名，[`PluginHost::call_tool`]：她、自动化、外部 Agent、页面调的）。打开程序、切前台
    /// （`kotone/desktop.open`、`kotone/window.focus`）只在有一个在进行时放行：插件自己的后台循环里调回 `denied`；发到游戏聊天
    /// 还要其中有一个是副作用标了 `input` 的工具（[`Services::tool_types_into_games`]）。
    tool_calls: Mutex<Vec<String>>,
    /// 工具调用里发出去、还没用的提权票据（`kotone/elevated.ticket`：一次性、有时限，`crate::elevation_tickets`）。
    elevation_tickets: crate::elevation_tickets::Tickets,
    /// 正在听的几路（`kotone/listen.start`：id → 听哪一路）。插件停了、崩了时宿主全停掉（[`Shared::forget`]）。
    listens: Mutex<BTreeMap<String, crate::bridge::ListenSource>>,
    /// 下一路的编号（这个插件里不重）。
    listen_serial: std::sync::atomic::AtomicU64,
    /// 发自带自动化开关通知排的队（[`Shared::push_switches`]，收尾小修 11f）。
    switches_turn: tokio::sync::Mutex<()>,
}

/// 一次工具调用在进行（[`Managed::tool_calls`] 记上这个工具，结束、被取消时去掉）。
struct ToolCallInFlight<'a>(&'a Managed, String);

impl<'a> ToolCallInFlight<'a> {
    fn new(managed: &'a Managed, tool: &str) -> Self {
        managed
            .tool_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(tool.to_string());
        Self(managed, tool.to_string())
    }
}

impl Drop for ToolCallInFlight<'_> {
    fn drop(&mut self) {
        let mut calls = self
            .0
            .tool_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(i) = calls.iter().position(|t| *t == self.1) {
            calls.remove(i);
        }
    }
}

impl Managed {
    /// 有没有一次工具调用正在进行（[`Managed::tool_calls`]）。
    pub(crate) fn in_tool_call(&self) -> bool {
        !self.tools_in_call().is_empty()
    }

    /// 正在进行的工具调用是哪几个工具（全名）。
    pub(crate) fn tools_in_call(&self) -> Vec<String> {
        self.tool_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Managed {
    fn id(&self) -> &str {
        &self.manifest.id
    }

    /// 观察项挂的游戏（[`WatchPolicy::games`]）。
    fn watch_games(&self) -> Vec<String> {
        self.watch_policy
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .games
            .clone()
    }

    /// 这个全名的工具是不是它的：接桥的看清单 `[[tools]]`；只给工具的看前缀 `<id>.`。
    fn owns_tool(&self, tool: &str) -> bool {
        if self.tools_only {
            self.raw_tool(tool).is_some()
        } else {
            self.manifest.tool(tool).is_some()
        }
    }

    /// 只给工具的插件：Kotone 里的名字 `<id>.<原名>` → 服务器上的原名。
    fn raw_tool<'a>(&self, tool: &'a str) -> Option<&'a str> {
        tool.strip_prefix(self.id())
            .and_then(|rest| rest.strip_prefix('.'))
            .filter(|rest| !rest.is_empty())
    }

    /// 调工具时线上用的名字（接桥的就是全名；只给工具的去掉 `<id>.`）。
    fn wire_name<'a>(&self, tool: &'a str) -> &'a str {
        if self.tools_only {
            self.raw_tool(tool).unwrap_or(tool)
        } else {
            tool
        }
    }

    fn set_listing(&self, listing: Listing) {
        *self.listing.lock().unwrap_or_else(|p| p.into_inner()) = Some(listing);
        self.listing_tx.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn life(&self) -> std::sync::MutexGuard<'_, Life> {
        self.life.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn conn(&self) -> Option<Arc<Connection>> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// 现在起得来、能马上用（存设置时要不要为迁格式、保存前测试去用它）：在跑、启动中，或者按需的 / 一直开着还没起的。
    /// 等游戏但游戏没开、已停止、出错、重试中的不算（ADR 066 第 2 期审查：不为了存设置去起它）。
    fn runnable(&self) -> bool {
        match self.life().status {
            Status::Running | Status::Starting => true,
            Status::NotStarted => !matches!(self.start, Start::OnGame(_)),
            Status::Retrying | Status::Error | Status::Stopped => false,
        }
    }

    fn activation(&self) -> &'static str {
        match self.start {
            Start::Always => "always",
            Start::OnGame(_) => "on_game",
            Start::OnDemand => "on_demand",
        }
    }

    fn status(&self, window: Duration) -> PluginStatus {
        let life = self.life();
        let now = Instant::now();
        PluginStatus {
            id: self.manifest.id.clone(),
            name: self.manifest.name.clone(),
            status: life.status,
            reason: life.reason.clone(),
            transport: self.launch.kind(),
            activation: self.activation(),
            crashes: life
                .crashes
                .iter()
                .filter(|t| now.duration_since(**t) < window)
                .count(),
            sources: self
                .sources
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values()
                .cloned()
                .collect(),
        }
    }
}

pub(crate) struct Shared {
    config: HostConfig,
    services: Arc<dyn Services>,
    bus: Arc<Bus>,
    /// 地基共享状态表（[`HostConfig::state`] 那一张）。
    state: kotone_core::state::StateStore,
    plugins: Mutex<BTreeMap<String, Arc<Managed>>>,
    runtime: Handle,
    /// 借给入口回调的电脑操作（外壳给，[`PluginHost::set_input`]）。
    input: Mutex<Option<InputPorts>>,
    /// 总线上看到的游戏：开着的是 None，关了的记关的时刻（观察项的宽限、后登记的插件补游戏用）。
    playing: Mutex<BTreeMap<String, Option<Instant>>>,
    /// Kotone 自己带的插件在清单里声明的“游戏开了 / 关了”信号（事件全名 → 信号，[`crate::Signal`]）。空的时候照旧认
    /// [`GAME_STARTED`] / [`GAME_STOPPED`]（[`Shared::game_signal`]）。
    signals: Mutex<BTreeMap<String, crate::Signal>>,
    /// 下一次登记的编号。
    serial: std::sync::atomic::AtomicU64,
    /// 外壳明说的插件文件夹（[`PluginHost::set_folder`]，ADR 067 第 2 期读自带的自动化）。
    folders: Mutex<BTreeMap<String, PathBuf>>,
    /// 编进 Kotone 的内置插件带的文件（[`PluginHost::embed_automations`]：插件 id → （文件名，文字））：进程内的插件没有文件夹，
    /// 它带的 `automations/*.luau` 编译时嵌入，照插件文件夹同一套规矩读（[`PluginHost::automation_files`]）。
    embedded: Mutex<BTreeMap<String, Vec<(String, String)>>>,
    /// 凭据库里哪些条目存着（条目名 → 存没存，[`Shared::secret_is_set`]）：第一次问到读一次，之后经宿主存、删的时候跟着改，
    /// 不再为看有没有每次读出明文（配置目录、插件页表单都要问）。
    secrets_known: Mutex<BTreeMap<String, bool>>,
    /// 外壳交来的每个插件带的每条自动化开没开（插件 id → 文件名 → 开着；收尾小修 11f，[`PluginHost::set_automation_switches`]）。
    switches: Mutex<BTreeMap<String, BTreeMap<String, bool>>>,
}

/// 插件宿主。进程里一份（外壳）；测试各建各的。
#[derive(Clone)]
pub struct PluginHost {
    shared: Arc<Shared>,
}

impl PluginHost {
    /// 新建（要在 tokio 运行时里调：重启计划、`on_game` 的计时都跑在这个运行时上）。`bus` 是插件发事件进的那条总线
    /// （外壳是 `kotone_core::bus::shared()`）。
    pub fn new(config: HostConfig, services: Arc<dyn Services>, bus: Arc<Bus>) -> Self {
        Self::with_runtime(config, services, bus, Handle::current())
    }

    /// 同 [`PluginHost::new`]，指定运行时。
    pub fn with_runtime(
        config: HostConfig,
        services: Arc<dyn Services>,
        bus: Arc<Bus>,
        runtime: Handle,
    ) -> Self {
        let state = config.state.clone();
        Self {
            shared: Arc::new(Shared {
                config,
                services,
                bus,
                state,
                plugins: Mutex::new(BTreeMap::new()),
                runtime,
                input: Mutex::new(None),
                playing: Mutex::new(BTreeMap::new()),
                signals: Mutex::new(BTreeMap::new()),
                serial: std::sync::atomic::AtomicU64::new(1),
                folders: Mutex::new(BTreeMap::new()),
                embedded: Mutex::new(BTreeMap::new()),
                secrets_known: Mutex::new(BTreeMap::new()),
                switches: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    pub fn config(&self) -> &HostConfig {
        &self.shared.config
    }

    /// 宿主跑在哪个运行时上（第三方那一层起后台的事用）。
    pub fn runtime(&self) -> Handle {
        self.shared.runtime.clone()
    }

    /// 插件的目录 `<home>/plugins/<id>`。
    pub fn plugin_dir(&self, id: &str) -> PathBuf {
        self.shared.config.home.join("plugins").join(id)
    }

    /// 加一个插件（先查清单：有 ✗ 的不加；id 重复不加）。不启动：一直开着的等 [`PluginHost::start`]，等游戏的等游戏开，
    /// 按需的等第一次调工具。`builtin`：是 Kotone 自己带的（可以用内置插件的 id）。
    pub fn add(&self, manifest: Manifest, launch: Launch) -> Result<(), String> {
        let builtin = launch.builtin();
        let problems: Vec<String> = manifest
            .validate(&Rules { builtin })
            .into_iter()
            .filter(|p| p.is_error())
            .map(|p| format!("{}：{}", p.at, p.text))
            .collect();
        if !problems.is_empty() {
            return Err(format!(
                "插件 {} 的清单不对：{}",
                manifest.id,
                problems.join("；")
            ));
        }
        self.insert(manifest, launch, false)
    }

    /// 加一个**只给工具**的第三方插件（ADR 065 第 5 期：0.1 清单的、没有清单的普通 MCP，原则 5）：工具是服务器 `tools/list`
    /// 里的，Kotone 里叫 `<id>.<原名>`；不声明桥。`manifest` 是宿主替它合成的（[`third_party::stub_manifest`]），或者 Kotone
    /// 带的适配清单（只用它的事件和观察项，例如绝区零一条龙）。id 由第三方那一层按 `mcp.json` 的规矩查过（ADR 057 以前加的
    /// `model`、`user` 照旧能用），这里不再按 0.2 的保留名查。
    pub fn add_tools_only(&self, manifest: Manifest, launch: Launch) -> Result<(), String> {
        let problems: Vec<String> = manifest
            .validate(&Rules { builtin: false })
            .into_iter()
            .filter(|p| p.is_error() && p.at != "id")
            .map(|p| format!("{}：{}", p.at, p.text))
            .collect();
        if !problems.is_empty() {
            return Err(format!(
                "插件 {} 的适配清单不对：{}",
                manifest.id,
                problems.join("；")
            ));
        }
        self.insert(manifest, launch, true)
    }

    fn insert(&self, manifest: Manifest, launch: Launch, tools_only: bool) -> Result<(), String> {
        let start = manifest
            .start()
            .ok_or_else(|| format!("插件 {} 的 activation 写得不对", manifest.id))?;
        let mut plugins = self.shared.lock_plugins();
        if plugins.contains_key(&manifest.id) {
            return Err(format!("插件 {} 已经加过了", manifest.id));
        }
        let dir = self.plugin_dir(&manifest.id);
        let managed = Arc::new(Managed {
            log: log::PluginLog::new(&dir.join("logs"), self.shared.config.limits.log_max_bytes),
            dir,
            launch,
            tools_only,
            listing: Mutex::new(None),
            listing_tx: tokio::sync::watch::channel(0).0,
            start,
            life: Mutex::new(Life {
                status: Status::NotStarted,
                reason: None,
                crashes: VecDeque::new(),
                generation: 0,
            }),
            conn: Mutex::new(None),
            starting: tokio::sync::Mutex::new(()),
            sources: Mutex::new(BTreeMap::new()),
            games: Mutex::new((Vec::new(), 0)),
            asking: Mutex::new(None),
            callbacks: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            turns: Mutex::new(HashMap::new()),
            serial: self
                .shared
                .serial
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            watch_policy: Mutex::new(WatchPolicy::default()),
            watch_runs: Mutex::new(BTreeMap::new()),
            watch_wake: tokio::sync::Notify::new(),
            watch_retry: Mutex::new(Vec::new()),
            invalid: Mutex::new(BTreeMap::new()),
            state_writes: state::Writes::default(),
            tool_calls: Mutex::default(),
            elevation_tickets: Default::default(),
            listens: Mutex::new(BTreeMap::new()),
            listen_serial: std::sync::atomic::AtomicU64::new(1),
            switches_turn: tokio::sync::Mutex::new(()),
            manifest,
        });
        // 清单 `[state]` 的字段说明注册进地基共享状态表（ADR 075 第 2 期，`state.schema` 查得到）；在登记表的锁里做，和拿掉时的
        // 注销不会交错
        if let Err(why) = state::register(&self.shared.state, &managed.manifest) {
            managed.log.line(
                "kotone",
                &format!("清单 [state] 的说明没登记进状态表：{why}"),
            );
        }
        plugins.insert(managed.manifest.id.clone(), managed.clone());
        drop(plugins);
        // 内置插件声明的“游戏开了 / 关了”（第 4 步 ADR 069 第 1 期）：`on_game` 的插件从此只认它们
        if managed.launch.builtin() {
            let mut signals = self.shared.lock_signals();
            for event in &managed.manifest.events {
                if let Some(signal) = event.signal {
                    signals.insert(event.name.clone(), signal);
                }
            }
        }
        // 后登记的、等游戏的插件：它等的游戏已经开着（总线上看到过），补上并照开关起来
        self.shared.clone().catch_up_games(&managed);
        Ok(())
    }

    /// 这个插件这一次登记的编号（[`PluginHost::remove_registration`]）。
    pub fn serial(&self, id: &str) -> Option<u64> {
        self.shared.get(id).map(|m| m.serial)
    }

    /// 只拿掉编号是 `serial` 的那一份登记（同一个 id 已经换了一份新的就不动它）。返回拿掉了没有。
    pub async fn remove_registration(&self, id: &str, serial: u64) -> bool {
        let Some(managed) = self.shared.get(id).filter(|m| m.serial == serial) else {
            return false;
        };
        self.shared
            .clone()
            .stop_plugin(&managed, Status::Stopped, None)
            .await;
        let mut plugins = self.shared.lock_plugins();
        if plugins.get(id).is_some_and(|m| Arc::ptr_eq(m, &managed)) {
            plugins.remove(id);
            // 卸载：注销 `[state]` 的说明、清空命名空间（ADR 075 第 2 期）
            state::unregister(&self.shared.state, id);
            // 它声明的游戏信号也不认了
            let mut signals = self.shared.lock_signals();
            for event in &managed.manifest.events {
                if event.signal.is_some() {
                    signals.remove(&event.name);
                }
            }
            true
        } else {
            false
        }
    }

    /// 定一个插件的观察项什么时候能查（第三方那一层用；内置插件不用调）。挂在游戏上的：那些游戏开着就把插件起来。
    pub fn set_watch_policy(&self, id: &str, policy: WatchPolicy) {
        let Some(managed) = self.shared.get(id) else {
            return;
        };
        *managed
            .watch_policy
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = policy;
        managed.watch_wake.notify_one();
        self.shared.clone().catch_up_games(&managed);
    }

    /// 每个观察项（事件全名）现在的样子。
    pub fn watch_runs(&self, id: &str) -> Vec<(String, WatchRun)> {
        self.shared
            .get(id)
            .map(|m| {
                m.watch_runs
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 连续失败停下的观察项再试（玩家点了“重试”）。
    pub fn retry_watch(&self, id: &str, event: &str) {
        if let Some(managed) = self.shared.get(id) {
            managed
                .watch_retry
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(event.to_string());
            managed.watch_wake.notify_one();
        }
    }

    /// 拿掉一个插件（第三方插件从 `mcp.json` 删了、配置变了要换一个）：先停（关连接、清状态），再从表里去掉。只拿掉调的时候
    /// 登记着的那一份（停的半路别人换上的新登记不动，[`PluginHost::remove_registration`]）。
    pub async fn remove(&self, id: &str) {
        if let Some(serial) = self.serial(id) {
            self.remove_registration(id, serial).await;
        }
    }

    /// 是不是只给工具的插件（[`PluginHost::add_tools_only`]）。
    pub fn tools_only(&self, id: &str) -> Option<bool> {
        self.shared.get(id).map(|m| m.tools_only)
    }

    /// 怎么跑的（`in_process` / `stdio` / `http`）。
    pub fn transport(&self, id: &str) -> Option<&'static str> {
        self.shared.get(id).map(|m| m.launch.kind())
    }

    /// 总线上的这件事（事件全名）是不是“游戏开了 / 关了”：Kotone 自己带的插件在清单里声明了信号就只认声明的（游戏库的），
    /// 没有时认 [`GAME_STARTED`] / [`GAME_STOPPED`]——和等游戏的插件起停（`on_game`）同一个判断。外壳拿它给自动化的“每局”记账
    /// 收尾（游戏关了，这个游戏的每局次数清零），本体不写插件的事件名。
    pub fn game_signal(&self, kind: &str) -> Option<crate::Signal> {
        self.shared.game_signal(kind)
    }

    /// 第三方插件上次连上时列出来的东西（[`Listing`]）；没连上过是 None。
    pub fn listing(&self, id: &str) -> Option<Listing> {
        self.shared
            .get(id)
            .and_then(|m| m.listing.lock().unwrap_or_else(|p| p.into_inner()).clone())
    }

    /// [`PluginHost::listing`] 每变一次（连上、服务器说工具变了），这里的数加一。
    pub fn listing_changes(&self, id: &str) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.shared.get(id).map(|m| m.listing_tx.subscribe())
    }

    /// 起来（已经在跑就不动）：按需的、一直开着还没起的、停了的都起；起不来的回原因。出错了的不起（等玩家点“重启”，
    /// [`PluginHost::restart`]）；等游戏的游戏没开也不起。
    pub async fn ensure_started(&self, id: &str) -> Result<(), CallError> {
        let managed = self
            .shared
            .get(id)
            .ok_or_else(|| CallError::Failed(format!("没有插件 {id}")))?;
        if managed.life().status == Status::Stopped && !matches!(managed.start, Start::OnGame(_)) {
            let _ = self.shared.clone().start_plugin(&managed).await;
        }
        self.shared.clone().ready(&managed).await.map(drop)
    }

    /// 删掉插件经桥存过的凭据（`plugin:<id>:<名字>`，照 [`SECRET_NAMES_FILE`] 记着的名字），删完把记录也删掉。插件不在表里
    /// 也行（照目录找）。返回删了几条。
    pub fn forget_secrets(&self, id: &str) -> usize {
        let path = self.plugin_dir(id).join(SECRET_NAMES_FILE);
        let names: Vec<String> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let mut removed = 0;
        for name in &names {
            let entry = secret_entry(id, name);
            if self.shared.services.secret_set(&entry, None).is_ok() {
                self.shared.secret_written(&entry, None);
                removed += 1;
            } else {
                self.shared.secret_unsure(&entry);
            }
        }
        let _ = std::fs::remove_file(&path);
        removed
    }

    /// 插件现在的设置（`kotone/settings.get` 回的就是这个）：清单里没有设置的插件是 None。
    pub fn settings_values(&self, id: &str) -> Option<crate::bridge::SettingsValues> {
        let managed = self.shared.get(id)?;
        self.shared.settings_values(&managed)
    }

    /// 配置目录里插件的设置（ADR 073 第 3 期）：宿主里每个清单写了 `[[settings.fields]]` 的插件，每个字段一项
    /// （[`settings::config_entries`]）。插件装上、卸载、升级（清单换了）以后跟着变：外壳每次用的时候现拿。
    pub fn config_entries(&self) -> Vec<kotone_core::config::registry::Entry> {
        let plugins = self.shared.lock_plugins();
        let mut out = Vec::new();
        for (id, managed) in plugins.iter() {
            if let Some(declared) = managed.manifest.settings.as_ref() {
                out.extend(settings::config_entries(
                    id,
                    &managed.manifest.name,
                    declared,
                ));
            }
        }
        out
    }

    /// 凭据库里存着的插件 `secret`（配置目录的键 `plugin.<id>.<短名>`，只有键）：配置目录说“存了 `***`”用。存没存记在宿主里
    /// （[`Shared::secret_is_set`]），不为这个读明文。
    pub fn secrets_set(&self) -> Vec<String> {
        let fields: Vec<(String, String)> = {
            let plugins = self.shared.lock_plugins();
            plugins
                .iter()
                .filter_map(|(id, managed)| Some((id, managed.manifest.settings.as_ref()?)))
                .flat_map(|(id, declared)| {
                    declared
                        .fields
                        .iter()
                        .filter(|f| f.kind == crate::manifest::FieldKind::Secret)
                        .map(move |f| (id.clone(), f.id.clone()))
                })
                .collect()
        };
        fields
            .into_iter()
            .filter(|(id, short)| self.shared.secret_is_set(&secret_entry(id, short)))
            .map(|(id, short)| settings::key(&id, &short))
            .collect()
    }

    /// 插件页的设置表单（ADR 066 第 2 期）：字段（Kotone 的 `FieldSpec`）、分组、现在的值、每个 `secret` 存了没有、失效了没有。
    /// 清单里没有设置字段的插件是 None。
    pub fn settings_form(&self, id: &str) -> Option<settings::SettingsForm> {
        let managed = self.shared.get(id)?;
        let declared = managed
            .manifest
            .settings
            .as_ref()
            .filter(|s| !s.fields.is_empty())?;
        let fields = settings::fields(id, declared);
        let stored = self.shared.services.plugin_settings(id);
        let invalid = managed
            .invalid
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let secrets = fields
            .iter()
            .filter(|f| f.is_secret())
            .map(|f| {
                let short = f.short().to_string();
                let set = self.shared.secret_is_set(&secret_entry(id, &short));
                let state = settings::SecretState {
                    set,
                    invalid: invalid.get(&short).cloned(),
                };
                (short, state)
            })
            .collect();
        Some(settings::SettingsForm {
            plugin: id.to_string(),
            version: declared.version,
            values: kotone_core::config::effective_values(&fields, &stored.values),
            groups: declared
                .groups
                .iter()
                .map(settings::group_to_core)
                .collect(),
            fields,
            secrets,
            test: declared.test.as_ref().map(|t| t.tool.clone()),
            login: declared.login.clone(),
            pages: declared.pages.clone(),
            signed_in: declared
                .login
                .as_ref()
                .and_then(|l| l.state.as_deref())
                .and_then(|key| {
                    self.shared
                        .state
                        .get(id, None)
                        .ok()
                        .flatten()?
                        .get(key)?
                        .as_bool()
                }),
            untested: false,
        })
    }

    /// 玩家在插件页存设置（ADR 066 第 2 期）：
    ///
    /// 1. **先迁格式**：存着的是旧版本、插件现在起得来（在跑、启动中、按需的或一直开着还没起的），先把它起来（启动时就迁），
    ///    在跑却还没迁成的再迁一次；然后重新读存着的值。起不来（等游戏但游戏没开、已停止、出错、重试中）不为这个去起它；
    /// 2. 逐个查（类型、选项、范围）→ 显示着的必填都填了；
    /// 3. **保存前测试**（`[settings.test]`）：插件起得来就把还没存的那份放进 `_meta.kotone/settingsTest` 调那个工具，不行就
    ///    什么都不存，回插件说的话；起不来就不试，直接存，回的表单标 `untested`（界面说“没法先试，已经存下”）；
    /// 4. **写回**：先写设置（写之前重新读最新的 `plugins.<id>.settings`，只合进这次改的几项，别处同时改的 `trusted` 不会被冲掉；
    ///    迁过了才标成清单的版本，没迁成的保留原来的版本号，留给下次启动再迁），再存 `secret`（凭据库 `plugin:<id>:<短名>`）；
    ///    写设置失败不碰凭据，存凭据失败把设置和这次已经存了的凭据恢复原样；
    /// 5. 插件在跑就发 `settings_changed`。
    pub async fn save_settings(
        &self,
        id: &str,
        change: settings::SettingsChange,
    ) -> Result<settings::SettingsForm, settings::SaveError> {
        use settings::SaveError;
        let no_settings = || SaveError::NoSettings {
            message: format!("插件 {id} 没有设置"),
        };
        let managed = self.shared.get(id).ok_or_else(no_settings)?;
        let declared = managed
            .manifest
            .settings
            .as_ref()
            .filter(|s| !s.fields.is_empty())
            .ok_or_else(no_settings)?;
        let services = &self.shared.services;
        let fields = settings::fields(id, declared);
        let runnable = managed.runnable();
        // 1. 先迁格式（起得来才迁；起插件时 start_plugin 就会迁）
        let pending = |stored: &settings::StoredSettings| {
            settings::pending_migrate(Some(declared), stored).filter(|_| !managed.tools_only)
        };
        if pending(&services.plugin_settings(id)).is_some() && runnable {
            if let Ok(conn) = self.shared.clone().ready(&managed).await {
                // 在跑、但启动时没迁成：再迁一次
                if let Some(range) = pending(&services.plugin_settings(id)) {
                    self.shared.migrate_settings(&managed, &conn, range).await;
                }
            }
        }
        let stored = services.plugin_settings(id);
        let next = settings::apply(&fields, &stored.values, &change)?;
        let before = kotone_core::config::effective_values(&fields, &stored.values);
        let after = kotone_core::config::effective_values(&fields, &next);
        let secret_set = |short: &str| match change.secrets.get(short) {
            Some(value) => value.is_some(),
            None => self.shared.secret_is_set(&secret_entry(id, short)),
        };
        settings::check_required(&fields, &after, secret_set)?;
        // 3. 保存前测试：起得来就试，插件说不行就什么都不存；起不来不为试去起它
        let mut untested = false;
        if let Some(test) = &declared.test {
            if !managed.runnable() {
                untested = true;
            } else {
                let meta = crate::bridge::SettingsTestMeta {
                    values: after.clone(),
                    secrets: change
                        .secrets
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone().map_or(Value::Null, Value::String)))
                        .collect(),
                };
                let meta = json!({ crate::bridge::SETTINGS_TEST_META: meta });
                let outcome = match self.shared.clone().ready(&managed).await {
                    Ok(conn) => {
                        conn.call_tool_meta(
                            managed.wire_name(&test.tool),
                            json!({}),
                            Some(meta),
                            &self.shared.config.limits,
                        )
                        .await
                    }
                    Err(e) => Err(e),
                };
                match outcome {
                    Ok(out) if !out.is_error => {}
                    Ok(out) => {
                        let said = managed.log.scrub(out.text.trim());
                        return Err(SaveError::Test {
                            message: if said.is_empty() {
                                "插件说这样不能用".into()
                            } else {
                                said
                            },
                        });
                    }
                    Err(e) => {
                        return Err(SaveError::Test {
                            message: managed.log.scrub(&e.to_string()),
                        })
                    }
                }
            }
        }
        // 4. 写回：先设置（重新读最新的，只合进这次改的），再凭据
        let latest = services.plugin_settings(id);
        let merged = settings::apply(&fields, &latest.values, &change)?;
        let version = if pending(&latest).is_some() {
            latest.version
        } else {
            declared.version
        };
        services
            .save_plugin_settings(
                id,
                &settings::StoredSettings {
                    version,
                    values: merged,
                },
            )
            .map_err(|message| SaveError::Store { message })?;
        let mut written: Vec<(String, Option<String>)> = Vec::new();
        for (short, value) in &change.secrets {
            let entry = secret_entry(id, short);
            let old = services.secret_get(&entry).ok().flatten();
            if services.secret_set(&entry, value.as_deref()).is_err() {
                // 恢复原样：这次已经存了的凭据、设置
                self.shared.secret_unsure(&entry);
                for (entry, old) in written.iter().rev() {
                    let _ = services.secret_set(entry, old.as_deref());
                    self.shared.secret_unsure(entry);
                }
                let _ = services.save_plugin_settings(id, &latest);
                return Err(SaveError::Store {
                    message: format!("「{short}」存不进 Windows 的安全存储，这次什么都没存"),
                });
            }
            self.shared.secret_written(&entry, value.as_deref());
            written.push((entry, old));
        }
        for (short, value) in &change.secrets {
            if value.is_some() {
                remember_secret_name(&managed.dir, short);
            }
            managed
                .invalid
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(short);
        }
        // 5. 通知插件：改了哪几个（值真变了的、碰过的 secret）
        let mut changed: Vec<String> = fields
            .iter()
            .filter(|f| !f.is_secret() && before.get(f.short()) != after.get(f.short()))
            .map(|f| f.short().to_string())
            .collect();
        changed.extend(change.secrets.keys().cloned());
        notify_settings_changed(&managed, changed).await;
        let mut form = self.settings_form(id).ok_or_else(no_settings)?;
        form.untested = untested;
        Ok(form)
    }

    /// 一个插件存着的设置（格式版本 + 非默认的值，`secret` 不在里面）。
    pub fn stored_settings(&self, id: &str) -> settings::StoredSettings {
        self.shared.services.plugin_settings(id)
    }

    /// 按原样写回一个插件存着的设置（整份换掉，`secret` 不在里面）：**不查、不跑保存前测试**（`[settings.test]` 可能联网、可能这
    /// 时候就是过不了）。给改到一半失败往回退用（ADR 073 第 3 期：`config.set` 存到一半失败，把已经存了的插件设置退回改之前的
    /// 样子）。写回以后照样通知插件 `settings_changed`（值真变了的那几个），也让插件页开着的表单重新读。
    pub async fn restore_settings(
        &self,
        id: &str,
        stored: settings::StoredSettings,
    ) -> Result<(), settings::SaveError> {
        use settings::SaveError;
        let no_settings = || SaveError::NoSettings {
            message: format!("插件 {id} 没有设置"),
        };
        let managed = self.shared.get(id).ok_or_else(no_settings)?;
        let declared = managed
            .manifest
            .settings
            .as_ref()
            .filter(|s| !s.fields.is_empty())
            .ok_or_else(no_settings)?;
        let services = &self.shared.services;
        let fields = settings::fields(id, declared);
        let before =
            kotone_core::config::effective_values(&fields, &services.plugin_settings(id).values);
        let after = kotone_core::config::effective_values(&fields, &stored.values);
        services
            .save_plugin_settings(id, &stored)
            .map_err(|message| SaveError::Store { message })?;
        let changed: Vec<String> = fields
            .iter()
            .filter(|f| !f.is_secret() && before.get(f.short()) != after.get(f.short()))
            .map(|f| f.short().to_string())
            .collect();
        notify_settings_changed(&managed, changed).await;
        services.settings_changed(id);
        Ok(())
    }

    /// 宿主管着的插件 id。
    pub fn ids(&self) -> Vec<String> {
        self.shared.lock_plugins().keys().cloned().collect()
    }

    /// 清单。
    pub fn manifest(&self, id: &str) -> Option<Manifest> {
        self.shared.get(id).map(|m| m.manifest.clone())
    }

    /// 插件的某个数据开关开着没有（和事件的 `needs` 同一个判断，[`Services::source_enabled`]）。外壳给进程内的内置插件现读用
    /// （第 4 步 7a 审查：CS2 照数据开关关端口、清状态；插件桥没有“数据开关变了”的通知）。
    pub fn source_enabled(&self, plugin: &str, source: &str) -> bool {
        self.shared.services.source_enabled(plugin, source)
    }

    /// 宿主管着的插件登记的事件（外壳合进事件目录，总线才认）。
    pub fn catalog_entries(&self) -> Vec<CatalogEntry> {
        self.shared
            .lock_plugins()
            .values()
            .flat_map(|m| {
                // 观察项挂在游戏上的（适配清单，插件本身按需启动）：事件也挂在那些游戏上
                let games = m.watch_games();
                catalog_entries(&m.manifest, m.launch.builtin())
                    .into_iter()
                    .map(move |mut entry| {
                        if entry.games.is_empty() {
                            entry.games = games.clone();
                        }
                        entry
                    })
            })
            .collect()
    }

    /// 启动：先接上总线上的游戏事件（返回的把手 drop 了就不看了），再按 `playing`（现在已经开着的游戏，外壳给
    /// `kotone_core::catalog::state::board()` 记着的）补一遍等游戏的插件，一直开着的一起起（并发）。有内置插件声明了游戏信号时
    /// `playing` 不算数（它是照 `game.started` 记的）：报信号的插件（游戏库）起来以后自己会报现在开着的游戏。
    pub async fn start(&self, playing: impl FnOnce() -> Vec<String>) -> Tap {
        let tap = self.watch_games();
        let mut starts = tokio::task::JoinSet::new();
        for game in playing() {
            let shared = self.shared.clone();
            let event =
                Event::new(GAME_STARTED, kotone_core::catalog::Caller::Kotone).in_game(game);
            starts.spawn(async move { shared.on_game_event(&event).await });
        }
        // 玩家在插件页关了的不起
        let always: Vec<Arc<Managed>> = self
            .shared
            .plugins()
            .into_iter()
            .filter(|m| m.start == Start::Always && self.shared.services.plugin_enabled(m.id()))
            .collect();
        for managed in always {
            let shared = self.shared.clone();
            starts.spawn(async move {
                let _ = shared.start_plugin(&managed).await;
            });
        }
        while starts.join_next().await.is_some() {}
        tap
    }

    /// 看总线上的“游戏开了 / 关了”，给 `on_game` 的插件开、停。认哪几件事看 [`Shared::game_signal`]：Kotone 自己带的插件在清单
    /// 里声明了信号（[`crate::Signal`]，游戏库）就只认它们；一个都没有时认 `game.started` / `game.stopped`。
    pub fn watch_games(&self) -> Tap {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
        let shared = Arc::downgrade(&self.shared);
        self.shared.runtime.spawn(async move {
            while let Some(event) = rx.recv().await {
                let Some(shared) = shared.upgrade() else {
                    break;
                };
                shared.on_game_event(&event).await;
            }
        });
        // 信号是插件清单声明的（装插件以后才知道）：总线上的事都看一眼，只转交是信号的（查一张小表）
        let signals = Arc::downgrade(&self.shared);
        self.shared.bus.tap(
            Filter::all(),
            Box::new(move |event| {
                let is_signal = signals
                    .upgrade()
                    .is_some_and(|s| s.game_signal(&event.kind).is_some());
                if is_signal {
                    let _ = tx.send(event.clone());
                }
            }),
        )
    }

    /// 所有插件现在的样子。
    pub fn statuses(&self) -> Vec<PluginStatus> {
        let window = self.shared.config.limits.crash_window;
        self.shared
            .lock_plugins()
            .values()
            .map(|m| m.status(window))
            .collect()
    }

    /// 当前运行中的外部子进程插件（含插件 id、显示名、子进程 PID；不含内置进程内插件与 HTTP 插件）。
    pub fn external_processes(&self) -> Vec<ExternalPluginProcess> {
        self.shared
            .lock_plugins()
            .values()
            .filter_map(|m| {
                let pid = m.conn().and_then(|c| c.pid())?;
                let name = if m.manifest.name.trim().is_empty() {
                    m.manifest.id.clone()
                } else {
                    m.manifest.name.clone()
                };
                Some(ExternalPluginProcess {
                    id: m.manifest.id.clone(),
                    name,
                    pid,
                })
            })
            .collect()
    }

    pub fn status(&self, id: &str) -> Option<PluginStatus> {
        self.shared
            .get(id)
            .map(|m| m.status(self.shared.config.limits.crash_window))
    }

    /// 调一个插件的工具（全名）。插件没在运行时立刻返回 [`CallError::NotRunning`]；按需启动的、一直开着还没起的先起。
    pub async fn call_tool(&self, tool: &str, arguments: Value) -> Result<ToolOutcome, CallError> {
        let managed = self
            .shared
            .owner_of(tool)
            .ok_or_else(|| CallError::NoSuchTool(tool.to_string()))?;
        let conn = self.shared.clone().ready(&managed).await?;
        let _in_flight = ToolCallInFlight::new(&managed, tool);
        let mut outcome = conn
            .call_tool(
                managed.wire_name(tool),
                arguments,
                &self.shared.config.limits,
            )
            .await?;
        // “玩家开的”按这一次调用记账（ADR 062，第 4 步 4a）：插件在这一次的结果里声明，外壳照这一次的来历认
        let declared = crate::bridge::player_started_in(&outcome.raw);
        if !declared.is_empty() {
            if !managed.launch.builtin() {
                managed.log.line(
                    "kotone",
                    "插件在工具结果里声明了“玩家开的”：这一版只认 Kotone 自己带的插件，不理",
                );
            } else if !outcome.is_error {
                outcome.player_started = declared;
            }
        }
        Ok(outcome)
    }

    /// 识别时要的热词（插件标准 `[hotwords]`，ADR 069 第 2 期下半）：问每个开着、正在运行的、声明了 `[hotwords]` 的插件
    /// （`allow` 再筛一道：外壳只问哪些）这个游戏（`*` = 没对上游戏时）的热词，合在一起去重。每个插件最多等
    /// [`HOTWORDS_TIMEOUT`]；没在运行的不为这个起、不等；出错、超时、回的不对的那个插件当没有。每个词去掉首尾空白、空的和
    /// 超过 128 字的不要，最多 4096 个。
    pub async fn hotwords(&self, game: &str, allow: impl Fn(&str) -> bool) -> Vec<String> {
        let services = &self.shared.services;
        // 先在登记表的锁里抄一份，锁外再问外壳（`plugin_enabled`、`allow`）：外壳的回调会回来读宿主（例如
        // `host.builtin(id)`），拿着锁问会自己等自己（第 4 步 8c 评审）
        let asks: Vec<String> = self
            .shared
            .plugins()
            .into_iter()
            .filter(|m| services.plugin_enabled(m.id()) && allow(m.id()))
            .filter(|m| m.life().status == Status::Running)
            .filter_map(|m| m.manifest.hotwords.as_ref().map(|h| h.tool.clone()))
            .collect();
        // 各插件一起问（一共最多等 HOTWORDS_TIMEOUT 左右，不是一个个加起来），合的时候照插件的先后
        let calls: Vec<_> = asks
            .into_iter()
            .map(|tool| {
                let host = self.clone();
                let game = game.to_string();
                tokio::spawn(async move {
                    let call = host.call_tool(&tool, serde_json::json!({ "game": game }));
                    tokio::time::timeout(HOTWORDS_TIMEOUT, call).await
                })
            })
            .collect();
        let mut words: Vec<String> = Vec::new();
        for call in calls {
            let Ok(Ok(Ok(outcome))) = call.await else {
                continue;
            };
            if outcome.is_error {
                continue;
            }
            let given = outcome
                .structured
                .as_ref()
                .and_then(|v| v.get("words"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for word in given.iter().filter_map(Value::as_str) {
                let word = word.trim();
                if word.is_empty() || word.chars().count() > MAX_HOTWORD_CHARS {
                    continue;
                }
                if words.len() >= MAX_HOTWORDS {
                    break;
                }
                if !words.iter().any(|w| w == word) {
                    words.push(word.to_string());
                }
            }
        }
        words
    }

    /// 读一个插件的资源（清单里的 `ui://<id>/…` 页面、卡片；`kotone://manifest`）。和调工具一样：没在运行的立刻返回
    /// [`CallError::NotRunning`]，按需启动的先起。只读它自己命名空间里的页面。
    pub async fn read_resource(&self, plugin: &str, uri: &str) -> Result<ResourceText, CallError> {
        let managed = self
            .shared
            .get(plugin)
            .ok_or_else(|| CallError::Failed(format!("没有插件 {plugin}")))?;
        let own = format!("ui://{plugin}/");
        // 只给工具的第三方插件：它的 `ui://` 地址什么样都有（归属由第三方那一层按“哪个服务器给的”查过）
        let third_party_page = managed.tools_only && uri.starts_with("ui://");
        if !uri.starts_with(&own) && uri != crate::MANIFEST_URI && !third_party_page {
            return Err(CallError::Failed(format!(
                "资源 {uri} 不是插件 {plugin} 的（要以 {own} 开头）"
            )));
        }
        let conn = self.shared.clone().ready(&managed).await?;
        conn.read_resource(uri, &self.shared.config.limits).await
    }

    /// 读一个插件的页面素材（`ui://<插件>/assets/<path>`，第 4 步 8c）：**只给 Kotone 自己带的、清单写了 `[ui] assets = true`
    /// 的插件**，插件被玩家关了不读。路径、扩展名照 [`crate::assets`] 查（`..`、绝对路径、不认的扩展名先拦掉，不问插件）；插件回的
    /// 类型要和扩展名对得上，最多 [`crate::assets::MAX_ASSET_BYTES`]。和读页面一样，按需启动的先起。
    pub async fn read_asset(
        &self,
        plugin: &str,
        path: &str,
    ) -> Result<crate::assets::Asset, CallError> {
        let managed = self
            .shared
            .get(plugin)
            .ok_or_else(|| CallError::Failed(format!("没有插件 {plugin}")))?;
        if !managed.launch.builtin() {
            return Err(CallError::Failed(format!(
                "插件 {plugin} 不是 Kotone 自己带的：页面素材经桥读只给内置插件"
            )));
        }
        if !managed.manifest.ui.as_ref().is_some_and(|ui| ui.assets) {
            return Err(CallError::Failed(format!(
                "插件 {plugin} 的清单没写 [ui] assets = true"
            )));
        }
        if !self.shared.services.plugin_enabled(plugin) {
            return Err(CallError::Failed(format!("插件 {plugin} 被玩家关了")));
        }
        let mime = crate::assets::check_path(path).map_err(CallError::Failed)?;
        let uri = crate::assets::asset_uri(plugin, path);
        let conn = self.shared.clone().ready(&managed).await?;
        let (given, bytes) = conn
            .read_blob(
                &uri,
                &self.shared.config.limits,
                crate::assets::MAX_ASSET_BYTES,
            )
            .await?;
        if given.as_deref().is_some_and(|g| g != mime) {
            return Err(CallError::Failed(format!(
                "素材 {uri} 的类型是 {}，扩展名说是 {mime}",
                given.unwrap_or_default()
            )));
        }
        crate::assets::check_content(mime, &bytes)
            .map_err(|why| CallError::Failed(format!("素材 {uri}：{why}")))?;
        Ok(crate::assets::Asset {
            mime_type: mime.to_string(),
            bytes,
        })
    }

    /// 玩家点了“重启”：清掉崩溃记录，停掉现在的（如果有），重新起。
    pub async fn restart(&self, id: &str) -> Result<(), String> {
        let managed = self
            .shared
            .get(id)
            .ok_or_else(|| format!("没有插件 {id}"))?;
        self.shared
            .clone()
            .stop_plugin(&managed, Status::Stopped, None)
            .await;
        managed.life().crashes.clear();
        self.shared.clone().start_plugin(&managed).await
    }

    /// 停一个插件（玩家停的）：状态“已停止”，清空它的状态快照。
    pub async fn stop(&self, id: &str) {
        if let Some(managed) = self.shared.get(id) {
            self.shared
                .clone()
                .stop_plugin(&managed, Status::Stopped, None)
                .await;
        }
    }

    /// Kotone 要关了：全部一起停下（每个都先关输入，等一会儿再强杀）。
    pub async fn shutdown(&self) {
        let all: Vec<Arc<Managed>> = self.shared.lock_plugins().values().cloned().collect();
        let mut stops = tokio::task::JoinSet::new();
        for managed in all {
            let shared = self.shared.clone();
            stops.spawn(async move { shared.stop_plugin(&managed, Status::Stopped, None).await });
        }
        while stops.join_next().await.is_some() {}
    }

    /// “停下”的第 5 件（ADR 062，插件方法跟着停）：正在执行的入口回调全部取消（收回锁、松开按着的键，给插件发 MCP 的
    /// 取消通知，回执“被停下”；“玩家开的”插件的也取消——入口回调本来就在碰玩家），再给每个在跑、没标着“玩家开的”插件发
    /// `notifications/kotone/stop`。返回通知了几个插件、取消了几个回调。
    pub fn stop_methods(&self, reason: &str) -> MethodsStopped {
        let callbacks = self.cancel_callbacks();
        // 问玩家的卡片都收起来（它在碰玩家）
        let plugins = self.shared.plugins();
        for managed in &plugins {
            if let Some(ask) = managed
                .asking
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                ask.cancel();
            }
        }
        // 锁外问外壳（`player_started`）：见 [`Shared::plugins`]
        let running: Vec<Arc<Connection>> = plugins
            .iter()
            .filter(|m| !self.shared.services.player_started(m.id()))
            // 没接桥的第三方（只给工具）不认桥的通知
            .filter(|m| !m.tools_only)
            .filter_map(|m| m.conn())
            .collect();
        let count = running.len();
        let reason = reason.to_string();
        for conn in running {
            let reason = reason.clone();
            self.shared.runtime.spawn(async move {
                conn.notify(
                    crate::bridge::notification::STOP,
                    json!({ "reason": reason }),
                )
                .await;
            });
        }
        MethodsStopped {
            notified: count,
            callbacks,
        }
    }

    /// 某个插件现在的状态快照：地基共享状态表里它的命名空间（ADR 075 第 2 期；和 `state.get{namespace: <id>}` 读的同一份）。
    pub fn state_of(&self, id: &str) -> Option<Value> {
        self.shared.state.get(id, None).ok().flatten()
    }

    /// 插件写状态写进的那张地基共享状态表（[`HostConfig::state`]）。
    pub fn state_store(&self) -> &kotone_core::state::StateStore {
        &self.shared.state
    }

    /// 是不是 Kotone 自己带的插件（进程内）；没有这个插件是 None。第三方插件写的状态别人读到时当数据、不当指令（ADR 059）。
    pub fn builtin(&self, id: &str) -> Option<bool> {
        self.shared.get(id).map(|m| m.launch.builtin())
    }

    /// `kotone.state` 里的 `plugins`：每个插件的状态和数据源（ADR 058 / 065）。
    ///
    /// `kotone` 命名空间是可信的（程序 `state("kotone.plugins")`、她读到的都原样用），所以**第三方插件写的字不进来**（ADR 075
    /// 第 3 期审查）：第三方插件（不是 Kotone 自己带的）的名字换成它的 id（id 只有小写字母、数字和 `-`），`reason` 只留按状态
    /// 给的固定的话（[`fixed_reason`]），数据源只留 `source` / `available`（`source.status` 报的原因是它写的）；另标
    /// `thirdParty: true`。它写的名字、原因要看去插件页（或 `state.schema` 的标了 `untrusted` 的说明）。
    pub fn kotone_state(&self) -> Value {
        Value::Array(
            self.statuses()
                .into_iter()
                .map(|s| {
                    if self.builtin(&s.id).unwrap_or(false) {
                        return json!({
                            "id": s.id,
                            "name": s.name,
                            "status": s.status,
                            "reason": s.reason,
                            "sources": s.sources,
                        });
                    }
                    let sources: Vec<Value> = s
                        .sources
                        .iter()
                        .map(|source| json!({"source": source.source, "available": source.available}))
                        .collect();
                    json!({
                        "id": s.id,
                        "name": s.id,
                        "thirdParty": true,
                        "status": s.status,
                        "reason": s.reason.as_ref().map(|_| fixed_reason(s.status)),
                        "sources": sources,
                    })
                })
                .collect(),
        )
    }

    /// 诊断包里的一份（诊断归地基）：每个插件的状态、数据源、状态快照和日志的最后几行（`since_unix_ms` 以后的，
    /// 照诊断包的时间窗），清单 `redact` 声明的键换成 `***`。凭据宿主从来不记，不会在里面。用户目录由外壳再换掉。
    pub fn diagnostics(&self, since_unix_ms: Option<u64>) -> Value {
        let window = self.shared.config.limits.crash_window;
        let plugins: Vec<Value> = self
            .shared
            .lock_plugins()
            .values()
            .map(|m| {
                let keys = &m.manifest.redact;
                let mut snapshot = self
                    .shared
                    .state
                    .get(m.id(), None)
                    .ok()
                    .flatten()
                    .unwrap_or(Value::Null);
                crate::json::redact(&mut snapshot, keys);
                let tail: Vec<String> = m
                    .log
                    .tail(DIAGNOSTIC_LOG_LINES)
                    .iter()
                    .filter(|line| {
                        since_unix_ms.is_none_or(|since| {
                            log::line_unix_ms(line).is_none_or(|at| at >= since)
                        })
                    })
                    .map(|line| log::redact_line(line, keys))
                    .collect();
                json!({
                    "status": m.status(window),
                    "version": m.manifest.version,
                    "state": snapshot,
                    "log": tail,
                })
            })
            .collect();
        json!({ "plugins": plugins })
    }
}

/// 诊断包里每个插件带日志的最后几行。
const DIAGNOSTIC_LOG_LINES: usize = 200;

/// 游戏中心（本体，ADR 069 第 4 期删）在总线上发的“游戏开了 / 关了”。没有内置插件在清单里声明游戏信号（[`crate::Signal`]）
/// 时 `on_game` 认这两件；声明了（游戏库插件）就只认声明的。
pub const GAME_STARTED: &str = "game.started";
pub const GAME_STOPPED: &str = "game.stopped";

/// 第三方插件进 `kotone` 命名空间时 `reason` 的固定说法（[`PluginHost::kotone_state`]：它自己写的原因不进可信的命名空间）。
pub fn fixed_reason(status: Status) -> &'static str {
    match status {
        Status::Retrying => "崩了，等一会儿重启（原因看插件页）",
        Status::Error => "出错了（原因看插件页）",
        Status::Stopped => "停了",
        Status::NotStarted | Status::Starting | Status::Running => "看插件页",
    }
}

/// 清单 `[[events]]` 在事件目录里的样子。第三方插件给的事件一律当不可信（交给伙伴时包成数据，ADR 057 第 4 期）。
pub fn catalog_entries(manifest: &Manifest, builtin: bool) -> Vec<CatalogEntry> {
    manifest
        .events
        .iter()
        .map(|event| {
            let data = event
                .schema
                .get("properties")
                .and_then(Value::as_object)
                .map(|props| {
                    props
                        .iter()
                        .map(|(field, schema)| {
                            let about = schema
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or(field)
                                .to_string();
                            (field.clone(), about)
                        })
                        .collect()
                })
                .unwrap_or_default();
            CatalogEntry {
                spec: EventSpec {
                    kind: event.name.clone(),
                    label: event.label.clone(),
                    data,
                    needs: event.needs.clone(),
                    external: event.external,
                    // 第三方插件的一律不可信；内置插件在清单里标了的（同传听到的原话，第 4 步 6a）也是
                    untrusted: !builtin || event.untrusted,
                    // 一局的开始（第 4 步 7a 审查）：只认 Kotone 自己带的插件声明的
                    starts_match: builtin && event.starts_match,
                },
                adapter: manifest.id.clone(),
                plugin: Some((manifest.id.clone(), manifest.name.clone())),
                // 关联的游戏（`on_game` 加上清单的 `games`，第 4 步 9e-1：一直开着的内置插件英雄联盟、原神、CS2 也挂上）
                games: manifest.all_games(),
                off: None,
                version: event.version,
                external: event.external,
                triggers: true,
            }
        })
        .collect()
}

impl Shared {
    /// 凭据库里这一条存着没有（空的算没存）。记着的直接回；没记过的读一次记下（读不了不记，下次再读）。
    pub(crate) fn secret_is_set(&self, entry: &str) -> bool {
        let known = |s: &Self| {
            s.secrets_known
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(entry)
                .copied()
        };
        if let Some(set) = known(self) {
            return set;
        }
        match self.services.secret_get(entry) {
            Ok(value) => {
                let set = value.is_some_and(|v| !v.is_empty());
                self.secrets_known
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(entry.to_string(), set);
                set
            }
            Err(_) => false,
        }
    }

    /// 经宿主存好（`Some`）、删掉（`None`）了一条凭据：记下存没存。存失败了、拿不准的用 [`Shared::secret_unsure`]。
    pub(crate) fn secret_written(&self, entry: &str, value: Option<&str>) {
        self.secrets_known
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(entry.to_string(), value.is_some_and(|v| !v.is_empty()));
    }

    /// 这一条拿不准了（存到一半失败、往回恢复）：不记，下次问到再读。
    pub(crate) fn secret_unsure(&self, entry: &str) {
        self.secrets_known
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(entry);
    }

    /// 插件现在的设置值（`kotone/settings.get`）。
    pub(crate) fn settings_values(
        &self,
        managed: &Managed,
    ) -> Option<crate::bridge::SettingsValues> {
        let declared = managed.manifest.settings.as_ref()?;
        let fields = settings::fields(managed.id(), declared);
        let stored = self.services.plugin_settings(managed.id());
        Some(crate::bridge::SettingsValues {
            version: declared.version,
            values: kotone_core::config::effective_values(&fields, &stored.values),
        })
    }

    /// 插件报某个 `secret` 设置失效了（`kotone/settings.invalid`）。
    pub(crate) fn mark_invalid(&self, managed: &Managed, field: &str, reason: Option<String>) {
        managed
            .invalid
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(field.to_string(), reason.unwrap_or_default());
        self.services.settings_changed(managed.id());
    }

    /// 插件自己存了某条凭据：同名的 `secret` 设置不再算失效。
    pub(crate) fn secret_renewed(&self, managed: &Managed, name: &str) {
        let removed = managed
            .invalid
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(name)
            .is_some();
        if removed {
            self.services.settings_changed(managed.id());
        }
    }

    fn lock_plugins(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Managed>>> {
        self.plugins.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn get(&self, id: &str) -> Option<Arc<Managed>> {
        self.lock_plugins().get(id).cloned()
    }

    /// 登记表现在的一份（按 id 排）。要问外壳（[`Services`]）或者调外面给的回调的，先拿这一份、放开锁再问：外壳的回调会回来
    /// 读宿主（`manifest`、`builtin`……又拿这把锁），拿着锁问会自己等自己（第 4 步 8c 评审）。
    pub(crate) fn plugins(&self) -> Vec<Arc<Managed>> {
        self.lock_plugins().values().cloned().collect()
    }

    fn owner_of(&self, tool: &str) -> Option<Arc<Managed>> {
        self.lock_plugins()
            .values()
            .find(|m| m.owns_tool(tool))
            .cloned()
    }

    fn notify(&self, managed: &Managed) {
        self.services
            .status_changed(&managed.status(self.config.limits.crash_window));
    }

    fn set_status(&self, managed: &Managed, status: Status, reason: Option<String>) {
        {
            let mut life = managed.life();
            life.status = status;
            life.reason = reason;
        }
        self.notify(managed);
    }

    /// 插件停了、崩了：清空它的状态快照和数据源，去掉它标的“玩家开的”（第 4 步 4a），停掉它开着的“听”（第 4 步 6a：录音跟着停，
    /// 不留）。
    fn forget(&self, managed: &Managed) {
        let listens = std::mem::take(
            &mut *managed
                .listens
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for session in listens.keys() {
            self.services.listen_stop(managed.id(), session);
        }
        self.services.player_started_clear(managed.id(), None);
        // 待写的那份先丢掉（尾沿合并的槽，ADR 075 第 2 期审查）：清空以后不会被它写回来
        managed.state_writes.lock().drop_pending();
        self.state.clear(managed.id());
        managed
            .sources
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    /// 等到能调工具：在跑就直接用；按需的、一直开着还没起的先起；启动中的等它起完；别的立刻拒绝。
    async fn ready(self: Arc<Self>, managed: &Arc<Managed>) -> Result<Arc<Connection>, CallError> {
        let not_running = |status| CallError::NotRunning {
            plugin: managed.manifest.id.clone(),
            status,
        };
        let status = managed.life().status;
        match status {
            Status::Running => {}
            Status::Starting => {
                drop(managed.starting.lock().await);
            }
            Status::NotStarted if !matches!(managed.start, Start::OnGame(_)) => {
                self.clone()
                    .start_plugin(managed)
                    .await
                    .map_err(|_| not_running(managed.life().status))?;
            }
            other => return Err(not_running(other)),
        }
        match (managed.life().status, managed.conn()) {
            (Status::Running, Some(conn)) => Ok(conn),
            (status, _) => Err(not_running(status)),
        }
    }

    /// 起一个插件（同一时间只起一次）。起不来算崩一次（按退避重启，崩够了标出错）。
    fn start_plugin(self: Arc<Self>, managed: &Arc<Managed>) -> BoxFuture<Result<(), String>> {
        let managed = managed.clone();
        Box::pin(async move {
            let _starting = managed.starting.lock().await;
            let generation = {
                let mut life = managed.life();
                if life.status == Status::Running {
                    return Ok(());
                }
                life.generation += 1;
                life.status = Status::Starting;
                life.reason = None;
                life.generation
            };
            self.notify(&managed);
            // 凭据失效只算这一次运行报的（插件标准 3.9）：重启以后要插件再报
            let had_invalid = {
                let mut invalid = managed.invalid.lock().unwrap_or_else(|p| p.into_inner());
                let had = !invalid.is_empty();
                invalid.clear();
                had
            };
            if had_invalid {
                self.services.settings_changed(managed.id());
            }
            for sub in ["data", "cache", "logs"] {
                let _ = std::fs::create_dir_all(managed.dir.join(sub));
            }
            // 设置格式升了版本（ADR 066 第 2 期）：握手时告诉插件，连上以后先迁，迁完才算起来了
            let migrate = if managed.tools_only {
                None
            } else {
                settings::pending_migrate(
                    managed.manifest.settings.as_ref(),
                    &self.services.plugin_settings(managed.id()),
                )
            };
            match connection::connect(self.clone(), managed.clone(), generation, migrate).await {
                Ok(conn) => {
                    if let Some(range) = migrate {
                        self.migrate_settings(&managed, &conn, range).await;
                    }
                    let current = managed.life().generation == generation;
                    if !current {
                        // 起的时候被停了
                        conn.close(self.config.limits.shutdown_grace).await;
                        return Err("启动中被停下了".into());
                    }
                    *managed.conn.lock().unwrap_or_else(|p| p.into_inner()) = Some(conn);
                    managed.log.line("kotone", "启动了");
                    self.set_status(&managed, Status::Running, None);
                    // 自带自动化开关（收尾小修 11f）：接上桥时给一份记着的全量
                    self.push_switches(&managed).await;
                    // 清单 `[[watches]]`：宿主替插件定时调只读工具（ADR 065 第 5 期）
                    watch::spawn(&self, &managed, generation);
                    Ok(())
                }
                Err(why) => {
                    managed.log.line("kotone", &format!("起不来：{why}"));
                    self.clone().crashed(&managed, generation, why.clone());
                    Err(why)
                }
            }
        })
    }

    /// 迁设置格式：发 `kotone/settings.migrate`、按新清单查回来的值、存成新版本。没迁成（插件不认、出错、超时）照旧存着，
    /// 不丢；插件照常起（它读到的是按新清单还放得进的那些）。
    async fn migrate_settings(
        &self,
        managed: &Arc<Managed>,
        conn: &Arc<connection::Connection>,
        range: crate::bridge::MigrateRange,
    ) {
        let Some(declared) = managed.manifest.settings.as_ref() else {
            return;
        };
        let stored = self.services.plugin_settings(managed.id());
        let fields = settings::fields(managed.id(), declared);
        let old: serde_json::Map<String, Value> = stored
            .values
            .iter()
            .filter(|(k, _)| !crate::naming::RESERVED_SETTING_IDS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let params = crate::bridge::MigrateParams {
            from: range.from,
            to: range.to,
            values: old,
        };
        let answer = conn
            .request(
                crate::bridge::host_method::SETTINGS_MIGRATE,
                serde_json::to_value(params).unwrap_or_default(),
                self.config.limits.tool_timeout,
            )
            .await
            .and_then(|value| {
                serde_json::from_value::<crate::bridge::MigrateResult>(value)
                    .map_err(|e| format!("插件回的东西看不懂：{e}"))
            });
        match answer {
            Ok(result) => {
                let next = settings::StoredSettings {
                    version: range.to,
                    values: settings::migrated(&fields, &stored.values, result.values),
                };
                match self.services.save_plugin_settings(managed.id(), &next) {
                    Ok(()) => {
                        managed.log.line(
                            "kotone",
                            &format!("设置从第 {} 版迁到了第 {} 版", range.from, range.to),
                        );
                        self.services.settings_changed(managed.id());
                    }
                    Err(why) => managed
                        .log
                        .line("kotone", &format!("迁好的设置存不进去：{why}")),
                }
            }
            Err(why) => managed.log.line(
                "kotone",
                &format!(
                    "设置没迁成（第 {} 版 → 第 {} 版），照旧存着：{why}",
                    range.from, range.to
                ),
            ),
        }
    }

    /// 连接断了（不是宿主关的）：插件崩了。
    pub(crate) fn ended(self: Arc<Self>, managed: &Arc<Managed>, generation: u64, why: String) {
        {
            let mut conn = managed.conn.lock().unwrap_or_else(|p| p.into_inner());
            if conn.as_ref().is_some_and(|c| c.generation == generation) {
                *conn = None;
            }
        }
        managed.log.line("kotone", &format!("崩了：{why}"));
        self.crashed(managed, generation, why);
    }

    /// 记一次崩溃：清空状态；10 分钟内崩够 3 次标“出错”，不然按退避重启。原因里的 Key 先换成 `***`（地址、命令行、报错都
    /// 可能带着它，原因会进插件页、`kotone.state` 和诊断包）。
    fn crashed(self: Arc<Self>, managed: &Arc<Managed>, generation: u64, why: String) {
        let why = managed.log.scrub(&why);
        self.forget(managed);
        self.clone().release_games(managed);
        let limits = &self.config.limits;
        let (count, delay) = {
            let mut life = managed.life();
            if life.generation != generation {
                return;
            }
            let now = Instant::now();
            life.crashes.push_back(now);
            while life
                .crashes
                .front()
                .is_some_and(|t| now.duration_since(*t) >= limits.crash_window)
            {
                life.crashes.pop_front();
            }
            let count = life.crashes.len();
            if count >= limits.crash_limit {
                life.status = Status::Error;
                life.reason = Some(format!(
                    "{} 分钟内崩了 {count} 次，停下了：{why}",
                    limits.crash_window.as_secs().div_ceil(60)
                ));
                (count, None)
            } else {
                let delay = limits
                    .backoff
                    .get(count - 1)
                    .or(limits.backoff.last())
                    .copied()
                    .unwrap_or(Duration::from_secs(1));
                life.status = Status::Retrying;
                life.reason = Some(format!(
                    "崩了（第 {count} 次），{} 秒后重启：{why}",
                    delay.as_secs_f32()
                ));
                (count, Some(delay))
            }
        };
        self.notify(managed);
        let Some(delay) = delay else {
            managed
                .log
                .line("kotone", &format!("崩了 {count} 次，标成出错、不再重启"));
            return;
        };
        let managed = managed.clone();
        let shared = self.clone();
        self.runtime.spawn(async move {
            tokio::time::sleep(delay).await;
            let due = {
                let life = managed.life();
                life.generation == generation && life.status == Status::Retrying
            };
            if due {
                let _ = shared.start_plugin(&managed).await;
            }
        });
    }

    /// 停一个插件：作废等着的重启，关连接（先关输入，等一会儿再强杀），清空状态。
    fn stop_plugin(
        self: Arc<Self>,
        managed: &Arc<Managed>,
        status: Status,
        reason: Option<String>,
    ) -> BoxFuture<()> {
        let managed = managed.clone();
        Box::pin(async move {
            {
                let mut life = managed.life();
                life.generation += 1;
            }
            let conn = managed
                .conn
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            if let Some(conn) = conn {
                conn.close(self.config.limits.shutdown_grace).await;
                managed.log.line("kotone", "停了");
            }
            self.forget(&managed);
            self.clone().release_games(&managed);
            self.set_status(&managed, status, reason);
        })
    }

    /// 现在开着的游戏（总线上看到的）。
    fn running_games(&self) -> Vec<String> {
        self.playing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|(_, stopped)| stopped.is_none())
            .map(|(g, _)| g.clone())
            .collect()
    }

    /// 这些游戏里有开着的、或者关了不到 `grace` 的。
    fn games_live(&self, games: &[String], grace: Duration) -> bool {
        let playing = self.playing.lock().unwrap_or_else(|p| p.into_inner());
        games.iter().any(|g| match playing.get(g) {
            Some(None) => true,
            Some(Some(stopped)) => stopped.elapsed() < grace,
            None => false,
        })
    }

    /// 后登记的插件（或者刚定了观察项挂哪个游戏）：它等的游戏已经开着，补上、照开关起来。
    fn catch_up_games(self: Arc<Self>, managed: &Arc<Managed>) {
        let running = self.running_games();
        if running.is_empty() {
            return;
        }
        let on_game: Vec<String> = match &managed.start {
            Start::OnGame(games) => games
                .iter()
                .filter(|g| running.contains(g))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let for_watches = managed.watch_games().iter().any(|g| running.contains(g));
        if on_game.is_empty() && !for_watches {
            return;
        }
        if !on_game.is_empty() {
            let mut games = managed.games.lock().unwrap_or_else(|p| p.into_inner());
            for game in on_game {
                if !games.0.contains(&game) {
                    games.0.push(game);
                }
            }
            games.1 += 1;
        }
        let managed = managed.clone();
        let shared = self.clone();
        self.runtime.spawn(async move {
            if matches!(managed.start, Start::OnGame(_)) {
                if managed.life().status == Status::NotStarted
                    && shared.services.plugin_enabled(managed.id())
                {
                    let _ = shared.start_plugin(&managed).await;
                }
            } else {
                shared.start_for_watches(&managed).await;
            }
        });
    }

    /// 观察项挂的游戏开了：按需启动的插件还没起（或者停着）就起（玩家关了的不起，观察项不让查的不起）。
    async fn start_for_watches(self: Arc<Self>, managed: &Arc<Managed>) {
        let blocked = managed
            .watch_policy
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .blocked
            .is_some();
        if blocked || !self.services.plugin_enabled(managed.id()) {
            return;
        }
        if matches!(managed.life().status, Status::NotStarted | Status::Stopped)
            && !matches!(managed.start, Start::OnGame(_))
        {
            let _ = self.start_plugin(managed).await;
        }
    }

    /// 这件事是不是“游戏开了 / 关了”（[`PluginHost::watch_games`]）：有内置插件声明了信号就只认声明的；没有时认
    /// [`GAME_STARTED`] / [`GAME_STOPPED`]。
    fn game_signal(&self, kind: &str) -> Option<crate::Signal> {
        let signals = self.lock_signals();
        if signals.is_empty() {
            return match kind {
                GAME_STARTED => Some(crate::Signal::GameStarted),
                GAME_STOPPED => Some(crate::Signal::GameStopped),
                _ => None,
            };
        }
        signals.get(kind).copied()
    }

    fn lock_signals(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, crate::Signal>> {
        self.signals.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 报游戏信号的插件（游戏库）停了、崩了、被关了：它报过“开了”的游戏一律当关了（等游戏的插件照常过 60 秒停；它马上又起来、
    /// 又报“开了”的话不停）。
    fn release_games(self: Arc<Self>, managed: &Managed) {
        if !managed.launch.builtin() {
            return;
        }
        let Some(stopped) = managed
            .manifest
            .events
            .iter()
            .find(|e| e.signal == Some(crate::Signal::GameStopped))
            .map(|e| e.name.clone())
        else {
            return;
        };
        let games = self.running_games();
        if games.is_empty() {
            return;
        }
        let shared = self.clone();
        let source = kotone_core::catalog::Caller::plugin(managed.id());
        self.runtime.spawn(async move {
            for game in games {
                let event = Event::new(stopped.clone(), source.clone()).in_game(game);
                shared.clone().on_game_event(&event).await;
            }
        });
    }

    /// 总线上的“游戏开了 / 关了”（[`Shared::game_signal`]；游戏是事件的 `game`，没有就看 `data.game`）：等这个游戏的插件
    /// 起来；游戏都关了过一会儿停。
    async fn on_game_event(self: Arc<Self>, event: &Event) {
        let Some(signal) = self.game_signal(&event.kind) else {
            return;
        };
        let started = signal == crate::Signal::GameStarted;
        let Some(game) = event
            .game
            .as_deref()
            .or_else(|| event.data.get("game").and_then(Value::as_str))
            .filter(|g| !g.is_empty())
        else {
            return;
        };
        {
            let mut playing = self.playing.lock().unwrap_or_else(|p| p.into_inner());
            if started {
                playing.insert(game.to_string(), None);
            } else {
                playing.insert(game.to_string(), Some(Instant::now()));
            }
        }
        // 观察项挂在这个游戏上的（适配清单）：游戏开了把插件起来（按需启动的，游戏关了不停），叫醒它的观察项
        let watching: Vec<Arc<Managed>> = self
            .lock_plugins()
            .values()
            .filter(|m| m.watch_games().iter().any(|g| g == game))
            .cloned()
            .collect();
        for managed in watching {
            managed.watch_wake.notify_one();
            if started {
                self.clone().start_for_watches(&managed).await;
            }
        }
        let waiting: Vec<Arc<Managed>> = self
            .lock_plugins()
            .values()
            .filter(|m| matches!(&m.start, Start::OnGame(games) if games.iter().any(|g| g == game)))
            .cloned()
            .collect();
        for managed in waiting {
            if started {
                {
                    let mut games = managed.games.lock().unwrap_or_else(|p| p.into_inner());
                    if !games.0.iter().any(|g| g == game) {
                        games.0.push(game.to_string());
                    }
                    games.1 += 1;
                }
                let status = managed.life().status;
                if matches!(status, Status::NotStarted)
                    && self.services.plugin_enabled(managed.id())
                {
                    let _ = self.clone().start_plugin(&managed).await;
                }
            } else {
                let ticket = {
                    let mut games = managed.games.lock().unwrap_or_else(|p| p.into_inner());
                    games.0.retain(|g| g != game);
                    games.1 += 1;
                    (!games.0.is_empty())
                        .then_some(())
                        .map_or(Some(games.1), |_| None)
                };
                let Some(ticket) = ticket else {
                    continue;
                };
                let shared = self.clone();
                let linger = self.config.limits.on_game_linger;
                self.runtime.spawn(async move {
                    tokio::time::sleep(linger).await;
                    let still_closed = {
                        let games = managed.games.lock().unwrap_or_else(|p| p.into_inner());
                        games.0.is_empty() && games.1 == ticket
                    };
                    let status = managed.life().status;
                    if still_closed
                        && matches!(
                            status,
                            Status::Running | Status::Starting | Status::Retrying
                        )
                    {
                        shared.stop_plugin(&managed, Status::NotStarted, None).await;
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 默认的时限和上限照 ADR 065：工具 10 秒、总上限 60 秒、关闭等 3 秒、10 分钟内崩 3 次、状态 256 KB；退避 1、5、30 秒。
    #[test]
    fn default_limits_follow_the_adr() {
        let limits = Limits::default();
        assert_eq!(limits.tool_timeout, Duration::from_secs(10));
        assert_eq!(limits.tool_max, Duration::from_secs(60));
        assert_eq!(limits.shutdown_grace, Duration::from_secs(3));
        assert_eq!(limits.crash_window, Duration::from_secs(10 * 60));
        assert_eq!(limits.crash_limit, 3);
        assert_eq!(limits.state_max_bytes, 256 * 1024);
        assert_eq!(limits.backoff, [1, 5, 30].map(Duration::from_secs).to_vec());
    }

    /// 凭据条目带自己的前缀：和模型的 Key（`asr:…`、`tts:…`）、老宿主的插件凭据（`<id>:<名字>`）永远不撞。
    #[test]
    fn plugin_secrets_never_collide_with_model_keys() {
        for field in kotone_core::model_secrets::FIELDS {
            // 模型的类别都是保留名：没有插件能叫 asr、tts
            assert!(
                crate::naming::RESERVED_IDS.contains(&field.category),
                "{} 要进 RESERVED_IDS",
                field.category
            );
            // 就算有个插件叫 tts，它读 minimax-tts 拿到的也是自己的那一条
            let entry = secret_entry(field.category, field.model);
            assert_ne!(entry, field.name());
            assert!(entry.starts_with("plugin:"));
        }
        // 老宿主的插件凭据是 `<id>:<名字>`（例如 music:netease）：新宿主的永远多一个 plugin: 前缀
        assert_eq!(secret_entry("music", "netease"), "plugin:music:netease");
        assert!(crate::naming::RESERVED_IDS.contains(&SECRET_PREFIX));
    }
}
