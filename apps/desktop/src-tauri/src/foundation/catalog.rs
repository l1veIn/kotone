//! 地基·能力目录的外壳这一边（ADR 058）：
//!
//! - **一份目录**（[`catalog`]）：启动时把每块的能力合成一份，四个出口都从它读——伙伴的工具清单（`companion::agent` 的
//!   `her_catalog`）、自动化程序里的 `tool()` 和热键（[`super::hotkey_bind::catalog`]）、外部 Agent 的工具服务
//!   （`exits::tool_service`，MCP 和 `kotone-cli tools list` 照它的 `system.capabilities`）。插件桥出口还没有（ADR 065），目录里
//!   `exits.plugin` 先标上；插件的工具还照原来那条路（开着的插件按开关算，ADR 065 以后也进目录）。合成的顺序就是登记的顺序：
//!   工具服务的（自己实现的、交给宿主的）、地基的 `kotone.state`、`state.get`、`state.schema` 和电脑操作的原语（`input.*`、`screen.*`，ADR 060）、伙伴自己的和本体的（`kotone_agent::catalog::capabilities`）。
//! - **每块的处理函数**（[`invoke_from`]）：工具服务交给宿主执行的工具，按目录里的 `owner` 交给那一块——地基的
//!   [`super::host_tools`]、伙伴的 `companion::host_tools`、自动化的 `automation::host_tools`（游戏库的 `game.*`、`profiles.*`
//!   ADR 069 第 4 期删了，游戏库的工具是插件的 `game-library.*`）；本体的 `game_chat.send` 和插件的工具照原来的路。
//! - **按来源调一个工具**（[`call`]）：玩家设下的热键（ADR 040 第 3 期）和自动化程序里的 `tool()`（ADR 046 D1）共用。能不能
//!   调由调用方先判（热键 [`super::hotkey_bind::state`]，程序 `automation::ToolRules`），这里只管经哪条路调：工具服务的经进程内
//!   的工具服务；本体的（`game_chat.send`）照“替玩家发言”的前台规矩；插件的照自动化的规矩（第三方的也能调：是玩家在 Kotone
//!   里设下的，不是转给外部 Agent）。调用方（ADR 057 的 [`Caller`]）：程序里的是那条自动化，热键是 [`Caller::hotkey`]。结果整理
//!   成一样的形状（[`Reply`]）：给她的那份，和插件给的结构化结果。等多久、停下怎么办由调用方管。
//! - `kotone.state` 的宿主实现（[`state`]）：现在在玩什么照地基记着的总线上的游戏事件，“听”的那部分照外壳的现状；ADR 075
//!   起都在共享世界状态表的 `kotone` 命名空间里。“听”和插件的现状**一变就写**（[`live_changed`]：唤醒词、应用音频、自动化的
//!   “听一句”、地基·听就绪、插件状态 / 数据源变的地方都叫它；后台一个线程合并着写，和现在一样的不写），读的时候只读
//!   （ADR 075 第 3 期，第 1 期审查：以前读的时候写，`updatedAtMs` 成了“最后一次被读的时间”）。`state.get` / `state.schema`
//!   读同一张表（[`state_get`]、[`state_schema`]）。

use super::game_chat;
use crate::exits::tool_service;
use crate::plugins::plugins;
use kotone_agent::catalog::{Source, ToolEntry};
use kotone_core::catalog::Block;
use kotone_core::catalog::Caller;
use kotone_core::catalog::{state as now, CapabilityCatalog};
use kotone_tools::host::HostError;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// 工具服务用的限制：目录里工具服务的那些照它合成，工具服务也照它跑（`exits::tool_service`；对不上工具服务直接报错）。
pub(crate) fn service_limits() -> kotone_tools::ServiceLimits {
    kotone_tools::ServiceLimits::default()
}

/// 进程里那一份目录（第一次用时合成；各块的能力都是编进来的，不读磁盘）。
pub(crate) fn catalog() -> &'static Arc<CapabilityCatalog> {
    static CATALOG: OnceLock<Arc<CapabilityCatalog>> = OnceLock::new();
    CATALOG.get_or_init(|| Arc::new(assemble(&service_limits())))
}

/// 把每块的能力合成一份（名字重复直接报错：每个能力只定义一次）。工具服务那些的参数上下限照 `limits` 写。
pub(crate) fn assemble(limits: &kotone_tools::ServiceLimits) -> CapabilityCatalog {
    let mut caps = kotone_tools::catalog::capabilities(limits);
    // 地基的“现在的状态”（ADR 058）和读共享世界状态表的 state.get / state.schema（ADR 075）
    caps.extend(now::capabilities());
    // 电脑操作的原语（ADR 060）：这一期出口都关着，Lua 函数是它们的简写
    caps.extend(kotone_core::computer::catalog::capabilities());
    // 出口这一期都关着的输出（ADR 061）：叫伙伴、问玩家、说到游戏语音里；程序里有简写
    caps.extend(kotone_core::catalog::output::not_exposed());
    // 地基·听的“听一句”（ADR 056 第 4 期）：只读；出口都关着，程序里的 `listen` 是它的简写
    caps.push(kotone_core::listen_once::capability());
    // 地基·听的“听麦克风”（第 4 步 6c 登记，ADR 071）：只有插件出口（插件桥 `kotone/listen.start` 的 `source = mic` 按它查权限）。
    // “听某个程序”（`hearing.listen_app`，伙伴和插件两个出口）在下面伙伴的那一份里（她直接调，和 `game_chat.send` 一样）
    caps.push(kotone_core::listen_app::listen_mic());
    caps.extend(kotone_agent::catalog::capabilities());
    CapabilityCatalog::new(caps).expect("能力目录里的名字不重复")
}

/// 开始记“现在在玩什么”：启动时调。状态表一变（游戏库报了在跑的、在前台的游戏）就照游戏库的状态重记一遍
/// （`now::Board::sync_known`，和现在一样的不写；ADR 069 第 4 期以前照总线上游戏中心发的 `game.*` 记），也记下最近一次在玩的
/// 游戏（`known_games::remember_played`）。
pub(crate) fn start() {
    let board = now::board().clone();
    let changes = kotone_core::state::global().subscribe("kotone.playing", &[], 64);
    let _ = std::thread::Builder::new()
        .name("kotone-playing".into())
        .spawn(move || loop {
            // 等一帧（隔一会儿也对一次表，没变不写），攒着的几帧并成一次
            let _ = changes.recv_timeout(std::time::Duration::from_secs(5));
            while changes.try_recv().is_some() {}
            board.sync_known(
                &kotone_core::known_games::running(),
                kotone_core::known_games::foreground().as_deref(),
                kotone_ai::agent::now_ms(),
            );
            // 记着最近一次在玩的游戏（以前一直记着的“当前游戏配置”，ADR 069 第 4 期删了；没在玩时她的附注照它，审查 3）
            if let Some(game) = kotone_core::known_games::current() {
                kotone_core::known_games::remember_played(&game);
            }
        });
}

/// “听”现在的样子：就绪没有、谁在听（唤醒词在听、哪段对话在听哪个程序、哪条自动化在“听一句”）。
fn hearing_now(app: &AppHandle) -> Value {
    let wake = super::hearing::wake::status(app);
    let mut listening: Vec<Value> = Vec::new();
    if matches!(wake.state, super::hearing::wake::WakeState::Listening) {
        listening.push(json!({"by": "wake"}));
    }
    if wake.channel_share.active {
        listening.push(json!({
            "by": "channel-share-wake",
            "processes": wake.channel_share.listening_processes,
        }));
    }
    for (session, program) in super::hearing::app_audio::active(app) {
        listening.push(json!({"by": "companion", "session": session, "app": program}));
    }
    // 插件开的“听”（第 4 步 6a，插件桥 `kotone/listen.start`）：哪个插件、哪一路、听程序还是麦克风
    for (plugin, session, source, apps) in super::hearing::plugin_listen::active() {
        listening.push(json!({
            "by": "plugin",
            "plugin": plugin,
            "session": session,
            "source": source.as_str(),
            "apps": apps,
        }));
    }
    // 自动化的“听一句”（ADR 056 第 4 期）：谁在听（“自动化：名字”）
    if let Some(who) = app
        .try_state::<crate::SharedState>()
        .and_then(|state| state.orchestrator.listener())
    {
        listening.push(json!({"by": "automation", "who": who}));
    }
    json!({
        "ready": super::hearing::ready(app),
        "wakeModelReady": wake.model_ready,
        "listening": listening,
        "channelShare": wake.channel_share,
    })
}

/// 把“听”和插件的现状写进 `kotone` 命名空间（和现在一样就不写，[`now::write_live`]）。每个插件的状态和数据源（ADR 065
/// 第 2 期）：插件桥的新宿主管的那些；还走老路的内置插件第 4 步迁过来以后才有。在玩什么由地基照总线上的游戏事件一变就写
/// （`now::board()`，启动时 [`start`] 挂上）。同时对一遍 `companion`（平时事件一变就已经写了）。
fn write_live(app: &AppHandle) -> bool {
    let live_written = now::write_live(
        kotone_core::state::global(),
        hearing_now(app),
        crate::plugins::host::kotone_state(),
    );
    let companion_written = sync_companion_to(kotone_core::state::global());
    live_written || companion_written
}

/// 进程内维护的 `kotone.companion` 状态（ADR 075）：角色信息、对话/说话忙碌合并、玩家消息与主动问询计数。
#[derive(Debug, Default)]
struct CompanionTracker {
    state: now::CompanionState,
    turn_active: bool,
    speaking: bool,
}

impl CompanionTracker {
    fn sync_busy(&mut self) {
        self.state.set_busy(self.turn_active || self.speaking);
    }

    fn set_role(&mut self, role_id: String, role_name: String, persona_summary: &str) {
        self.state.set_role(role_id, role_name, persona_summary);
    }

    fn set_turn_busy(&mut self, busy: bool) {
        self.turn_active = busy;
        self.sync_busy();
    }

    fn set_speaking(&mut self, speaking: bool) {
        self.speaking = speaking;
        self.sync_busy();
    }

    fn record_user_message(&mut self, at_ms: u64) {
        self.state.record_user_message(at_ms);
    }

    fn record_proactive_ask(&mut self, at_ms: u64) {
        self.state.record_proactive_ask(at_ms);
    }
}

fn companion_tracker() -> &'static Mutex<CompanionTracker> {
    static TRACKER: OnceLock<Mutex<CompanionTracker>> = OnceLock::new();
    TRACKER.get_or_init(|| Mutex::new(CompanionTracker::default()))
}

fn update_companion(f: impl FnOnce(&mut CompanionTracker)) {
    let mut tracker = companion_tracker()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    f(&mut tracker);
    now::write_companion(kotone_core::state::global(), &tracker.state);
}

fn sync_companion_to(store: &kotone_core::state::StateStore) -> bool {
    let tracker = companion_tracker()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    now::write_companion(store, &tracker.state)
}

pub(crate) fn companion_set_role(role_id: String, role_name: String, persona_summary: &str) {
    update_companion(|t| t.set_role(role_id, role_name, persona_summary));
}

pub(crate) fn companion_set_turn_busy(busy: bool) {
    update_companion(|t| t.set_turn_busy(busy));
}

pub(crate) fn companion_set_speaking(speaking: bool) {
    update_companion(|t| t.set_speaking(speaking));
}

pub(crate) fn companion_record_user_message(at_ms: u64) {
    update_companion(|t| t.record_user_message(at_ms));
}

pub(crate) fn companion_record_proactive_ask(at_ms: u64) {
    update_companion(|t| t.record_proactive_ask(at_ms));
}

#[allow(dead_code)]
pub(crate) fn companion_snapshot() -> now::CompanionState {
    companion_tracker()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .state
        .clone()
}

/// 合并着写的那个线程：有变化（[`live_changed`]）就醒，稍等一下把紧挨着的几次变化合成一次再写；没人叫时每 [`LIVE_BACKSTOP`]
/// 也对一遍（万一哪处变化没叫到；和现在一样的不写，不动 `updatedAtMs`）。
struct Live {
    dirty: Mutex<bool>,
    wake: Condvar,
}

/// 紧挨着的变化合成一次写（毫秒）。
const LIVE_COALESCE: Duration = Duration::from_millis(30);
/// 没人叫时多久对一遍。
const LIVE_BACKSTOP: Duration = Duration::from_secs(5);

fn live() -> &'static Live {
    static LIVE: OnceLock<Live> = OnceLock::new();
    LIVE.get_or_init(|| Live {
        dirty: Mutex::new(false),
        wake: Condvar::new(),
    })
}

/// “听”或插件的状态变了（ADR 075 第 3 期）：叫后台线程把 `kotone` 命名空间写成现在的样子。不阻塞、不拿别的锁（变化的地方可能正
/// 拿着自己的锁）；还没起线程（[`start_live`] 以前）时只记一笔，起来以后第一件事就写。
pub(crate) fn live_changed() {
    let live = live();
    *live.dirty.lock().unwrap_or_else(|p| p.into_inner()) = true;
    live.wake.notify_one();
}

/// 启动时：起合并着写的线程，先写一次现在的样子。
static LIVE_STARTED: OnceLock<()> = OnceLock::new();

pub(crate) fn start_live(app: &AppHandle) {
    if LIVE_STARTED.set(()).is_err() {
        return;
    }
    write_live(app);
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-state-live".into())
        .spawn(move || loop {
            let live = live();
            {
                let dirty = live.dirty.lock().unwrap_or_else(|p| p.into_inner());
                let (mut dirty, _) = live
                    .wake
                    .wait_timeout_while(dirty, LIVE_BACKSTOP, |dirty| !*dirty)
                    .unwrap_or_else(|p| p.into_inner());
                *dirty = false;
            }
            std::thread::sleep(LIVE_COALESCE);
            *live.dirty.lock().unwrap_or_else(|p| p.into_inner()) = false;
            write_live(&app);
        });
}

/// `kotone.state` 的结果：在玩什么（地基记着的）、听在不在、谁在听、每个插件的状态。ADR 075 起读的是共享世界状态表的 `kotone`
/// 命名空间；第 3 期起只读（“听”和插件的现状一变就写，[`live_changed`]）。合并线程还没起来（启动最早那一刻）时先写一次。
pub(crate) fn state(app: &AppHandle) -> Value {
    if LIVE_STARTED.get().is_none() {
        write_live(app);
    }
    now::current(kotone_core::state::global())
}

/// `state.get`（ADR 075）：只读（`kotone` 命名空间里“听”和插件的现状一变就写，[`live_changed`]）。读到第三方插件的命名空间时
/// 这一次的结果标 `untrusted`（ADR 075 第 2 期：插件桥里登记成 Kotone 自己带的不标，别的都标）。
pub(crate) fn state_get(args: &now::GetArgs) -> Result<Value, HostError> {
    now::get_with(kotone_core::state::global(), args, builtin_plugin)
        .map_err(|e| HostError::InvalidArguments(e.to_string()))
}

/// 这个插件 id 是不是 Kotone 自己带的（插件桥里的登记；不认得的当不是，保守）。
pub(crate) fn builtin_plugin(id: &str) -> bool {
    crate::plugins::host::host()
        .and_then(|h| h.builtin(id))
        .unwrap_or(false)
}

/// `state.schema`（ADR 075）：有哪些命名空间、某个命名空间的字段说明。第三方插件清单写的说明这一次标 `untrusted`
/// （和 [`state_get`] 同一条）。
pub(crate) fn state_schema(args: &now::SchemaArgs) -> Result<Value, HostError> {
    now::schema_with(kotone_core::state::global(), args, builtin_plugin)
        .map_err(HostError::InvalidArguments)
}

// ---------- 按来源调一个工具 ----------

/// 谁在调。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum By {
    /// 玩家按了热键。
    Hotkey,
    /// 自动化程序里的 `tool()`：这条自动化（[`Caller::Automation`]）。
    Program(Caller),
}

impl By {
    /// 调用方（ADR 057）。
    fn who(&self) -> Caller {
        match self {
            By::Hotkey => Caller::hotkey(),
            By::Program(caller) => caller.clone(),
        }
    }

    /// 本体工具记下的调用方（发到游戏的记录里看得到）。
    fn caller(&self) -> &'static str {
        match self {
            By::Hotkey => "hotkey",
            By::Program(_) => "automation",
        }
    }

    fn service_not_ready(&self) -> &'static str {
        match self {
            By::Hotkey => "工具服务还没准备好，过一会再按",
            By::Program(_) => "工具服务还没准备好",
        }
    }

    fn not_bindable(&self, tool: &str) -> String {
        match self {
            By::Hotkey => format!("{tool} 不能绑热键（只在和她的对话里用）"),
            // 说一句：程序里有自己的 say() 函数（ADR 058 第 2 期）
            By::Program(_) if tool == kotone_core::catalog::output::SAY => {
                format!("{tool} 程序里调不了：程序里用 say()")
            }
            By::Program(_) => format!("{tool} 只在和她的对话里用，程序里调不了"),
        }
    }
}

/// 工具回来的东西。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reply {
    /// 给她的那份：工具服务的 `result`（没有时是 null），插件、本体的 `content`。
    pub content: Value,
    /// 插件、本体给的结构化结果（`structuredContent`，例如 `lol.match` 给程序的那份）；工具服务的没有。
    pub structured: Option<Value>,
}

impl Reply {
    /// 给程序的那份（ADR 046 D1）：有结构化结果用它，没有用给她的那份。
    pub(crate) fn for_program(&self) -> &Value {
        self.structured.as_ref().unwrap_or(&self.content)
    }
}

impl From<kotone_core::catalog::tool::ToolResult> for Reply {
    fn from(result: kotone_core::catalog::tool::ToolResult) -> Self {
        Self {
            content: result.content,
            structured: result.structured_content,
        }
    }
}

/// 调 `entry` 这个工具。`Err` 是工具自己说没成（工具服务 ok = false、插件返回错误），或者这条路走不通。
pub(crate) async fn call(
    app: &AppHandle,
    entry: &ToolEntry,
    args: Value,
    by: By,
) -> Result<Reply, String> {
    let tool = entry.name.as_str();
    match &entry.source {
        Source::Service => {
            let service = tool_service::service(app).ok_or(by.service_not_ready())?;
            // 带上是谁（热键、这条自动化）：宿主照它认调用方，不当成外部 Agent（ADR 059 第 1 期）
            let envelope = service
                .call_as(
                    kotone_tools::protocol::ToolCallRequest {
                        request_id: None,
                        tool: tool.to_string(),
                        arguments: args,
                        timeout_ms: None,
                    },
                    by.who(),
                )
                .await;
            if envelope.ok {
                Ok(Reply {
                    content: envelope.result.unwrap_or(Value::Null),
                    structured: None,
                })
            } else {
                Err(envelope
                    .error
                    .map(|e| e.message)
                    .unwrap_or_else(|| format!("{tool} 没成")))
            }
        }
        Source::Body => super::game_chat::body_tool(app, tool, &args, by.caller(), by.who(), None)
            .await
            .map(Reply::from),
        Source::Plugin { .. } => plugins::call(app, tool, &args, by.who())
            .await
            .map(Reply::from),
        _ => Err(by.not_bindable(tool)),
    }
}

// ---------- 每块的处理函数 ----------

/// 委托工具的结果。
pub(crate) type HostResult = Result<Value, HostError>;

pub(crate) fn parse<T: for<'de> Deserialize<'de>>(tool: &str, args: Value) -> Result<T, HostError> {
    serde_json::from_value(args)
        .map_err(|e| HostError::InvalidArguments(format!("{tool} 参数无效：{e}")))
}

pub(crate) fn to_json<T: serde::Serialize>(value: T) -> HostResult {
    serde_json::to_value(value).map_err(|e| HostError::Failed(format!("序列化结果失败：{e}")))
}

/// 游戏窗口操作会短暂阻塞（切前台要等确认），放到阻塞线程池。
pub(crate) async fn blocking(
    work: impl FnOnce() -> Result<Value, String> + Send + 'static,
) -> HostResult {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| HostError::Failed(format!("工具线程异常：{e}")))?
        .map_err(HostError::Failed)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoArgs {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IdArgs {
    pub(crate) id: String,
}

/// 同 [`invoke_until`]，没有期限（按键的工具用入口自己的默认截止时间）。
pub async fn invoke(app: &AppHandle, tool: &str, args: Value) -> HostResult {
    invoke_until(app, tool, args, None).await
}

/// 执行一个工具服务委托给宿主的工具。`deadline` 是工具服务按 `timeoutMs` 算的期限：往游戏里按键的工具
/// （`game_chat.send`）据此在期限前返回真实结果，不会“报超时其实发了”（ADR 041）。
pub async fn invoke_until(
    app: &AppHandle,
    tool: &str,
    args: Value,
    deadline: Option<std::time::Instant>,
) -> HostResult {
    invoke_from(app, tool, args, deadline, &Caller::Kotone).await
}

/// [`invoke_until`]，带上谁调的（`caller`：外部 Agent 经 HTTP（CLI、MCP）来的是 `ExternalAgent`；她、后台的事、热键、自动化的
/// `tool()` 经 `ToolService::call_as` 带上自己）：给外部 Agent 的那份去掉不给它的（`game.state` 的最近几件事里事件目录标了
/// 不给外部 Agent 的，ADR 057），执行记录、输入锁、权限表照它认是谁（ADR 059 第 1 期：她和外部 Agent 分开）。按目录里的
/// `owner` 交给那一块的处理函数（ADR 058 第 3 期：实现交还所属的块）。
pub async fn invoke_from(
    app: &AppHandle,
    tool: &str,
    args: Value,
    deadline: Option<std::time::Instant>,
    caller: &Caller,
) -> HostResult {
    // 本体用 ToolSpec 登记的工具（ADR 039 D2：game_chat.send）：外部 Agent、MCP 经工具服务调到这里，
    // 和琴音调的是同一个实现，执行记录的发起方记成 tool-service；结果的样子和插件的工具一样
    if kotone_agent::body::owns(tool) {
        let session = match caller {
            Caller::ExternalAgent { .. } => "tool-service".to_string(),
            other => other.label(),
        };
        return game_chat::body_tool(app, tool, &args, &session, caller.clone(), deadline)
            .await
            .map(|result| result.to_service_json())
            .map_err(HostError::Failed);
    }
    // 插件的工具（ADR 038）：外部 Agent、MCP 经工具服务调到这里，结果照 MCP（content / structuredContent / _meta.ui）
    // 内置插件的结果卡片只在 Kotone 里显示，对外不带（外部宿主读不到，第 4 步 7b 审查）
    if plugins::owner(tool).is_some() {
        return plugins::call(app, tool, &args, caller.clone())
            .await
            .map(|result| {
                crate::plugins::host::builtin::result_for_outside(result).to_service_json()
            })
            .map_err(HostError::Failed);
    }
    // 地基的输出（ADR 061：外部 Agent 的 `danmaku`、`card`；`say` 在工具服务里受理、经 `AppHost::say` 交付）
    if catalog()
        .get(tool)
        .is_some_and(|c| c.route == kotone_core::catalog::Route::Output)
    {
        return output_tool(app, tool, &args, caller).await;
    }
    match catalog().get(tool).map(|c| host_block(&c.owner)) {
        Some(HostBlock::Companion) => {
            crate::companion::host_tools::invoke(app, tool, args, caller).await
        }
        Some(HostBlock::Automation) => {
            crate::automation::host_tools::invoke(app, tool, args, caller).await
        }
        Some(HostBlock::Foundation) | None => {
            super::host_tools::invoke(app, tool, args, caller).await
        }
    }
}

/// 外部 Agent 调地基的输出（ADR 061）：弹幕不排说话队列、不等飘完（受理就返回）；卡片落进当前会话（会话归伙伴，
/// `companion::agent::post_card`），来源写调用方（“外部 Agent · Claude”）。参数照 `kotone_core::output::args` 查。
async fn output_tool(app: &AppHandle, tool: &str, args: &Value, caller: &Caller) -> HostResult {
    use kotone_core::catalog::output as out;
    use kotone_core::output::args;
    match tool {
        out::DANMAKU => {
            let text = args::parse_danmaku(args).map_err(HostError::InvalidArguments)?;
            let app = app.clone();
            let by = super::output::deliver::By::say(
                caller.clone(),
                super::output::deliver::source_of(caller),
                &args::Say::new(""),
            );
            tauri::async_runtime::spawn(async move {
                if let Err(e) = super::output::deliver::deliver(
                    &app,
                    text,
                    vec![kotone_core::output::DeliveryKind::Danmaku],
                    by,
                )
                .await
                {
                    kotone_core::log::log(&format!("output: 外部 Agent 的弹幕没能显示：{e}"));
                }
            });
            Ok(json!({"status": "accepted"}))
        }
        out::CARD => {
            let card = args::parse_card(args).map_err(HostError::InvalidArguments)?;
            let from = match caller {
                Caller::ExternalAgent { name, connection } => {
                    crate::companion::agent::CardFrom::ExternalAgent {
                        name: name.clone(),
                        connection: connection.clone(),
                    }
                }
                other => {
                    return Err(HostError::Failed(format!(
                        "card 这一期只给外部 Agent 和自动化（{}）",
                        other.label()
                    )))
                }
            };
            let outcome = crate::companion::agent::post_card(app, &from, &card, caller)
                .map_err(HostError::Failed)?;
            Ok(json!({"outcome": outcome}))
        }
        // 屏幕标注（ADR 074 第 2 期）：外部 Agent 画的、清的，调用方是它自己（各算各的上限，只清自己画的）
        out::OVERLAY_DRAW => {
            kotone_core::overlay::draw::parse(args).map_err(HostError::InvalidArguments)?;
            super::overlay::annotations::draw(app, caller, args).map_err(HostError::Failed)
        }
        out::OVERLAY_CLEAR => super::overlay::annotations::clear(app, caller, args)
            .map_err(HostError::InvalidArguments),
        out::OVERLAY_LIST => {
            super::overlay::annotations::list(app, caller).map_err(HostError::Failed)
        }
        other => Err(HostError::Failed(format!("{other} 不经工具服务调"))),
    }
}

/// 委托工具交给哪一块的处理函数（[`invoke_from`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum HostBlock {
    /// `foundation/host_tools.rs`
    Foundation,
    /// `companion/host_tools.rs`
    Companion,
    /// `automation/host_tools.rs`
    Automation,
}

/// 目录里的 `owner` → 哪一块的处理函数。（以前文字处理 `postprocess.*` 归语音输入插件、处理函数暂放地基；ADR 070 第 1 期
/// 搬进了插件，本体目录里现在没有归插件的能力，留着这一支照旧交给地基）
pub(crate) fn host_block(owner: &Block) -> HostBlock {
    match owner {
        Block::Companion => HostBlock::Companion,
        Block::Automation => HostBlock::Automation,
        Block::Foundation | Block::Plugin { .. } => HostBlock::Foundation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 程序拿到的是结构化结果（`lol.match` 的那份），没有就是给她的那份；热键弹幕那一行看给她的那份。
    #[test]
    fn programs_get_the_structured_result_when_there_is_one() {
        let mut result =
            kotone_core::catalog::tool::ToolResult::content(json!("这局 12:30，3 比 5"));
        result.structured_content = Some(json!({"status": "ok", "gameTime": 750}));
        let reply = Reply::from(result);
        assert_eq!(reply.for_program()["gameTime"], 750);
        assert_eq!(reply.content, json!("这局 12:30，3 比 5"));
        let plain = Reply::from(kotone_core::catalog::tool::ToolResult::content(
            json!({"status": "need_login"}),
        ));
        assert_eq!(plain.for_program(), &json!({"status": "need_login"}));
    }

    /// 热键的说法一点不变（「过一会再按」「不能绑热键」），程序的说法不提热键。
    #[test]
    fn hotkeys_and_programs_word_it_their_own_way() {
        let program = By::Program(Caller::automation(
            "a-1",
            kotone_core::catalog::Author::Player,
        ));
        assert_eq!(
            By::Hotkey.service_not_ready(),
            "工具服务还没准备好，过一会再按"
        );
        assert!(!program.service_not_ready().contains("按"));
        assert_eq!(
            By::Hotkey.not_bindable("say"),
            "say 不能绑热键（只在和她的对话里用）"
        );
        assert!(program.not_bindable("say").contains("程序里用 say()"));
        assert!(program.not_bindable("web.search").contains("程序里调不了"));
        assert_eq!(
            (By::Hotkey.caller(), program.caller()),
            ("hotkey", "automation")
        );
        // ADR 057：热键照玩家写的自动化的规矩，程序是它自己那条自动化
        assert_eq!(By::Hotkey.who(), Caller::hotkey());
        assert_eq!(
            program.who(),
            Caller::automation("a-1", kotone_core::catalog::Author::Player)
        );
    }

    #[test]
    fn companion_tracker_merges_turn_and_speaking_busy_and_writes_store() {
        let store = kotone_core::state::StateStore::new();
        now::install(&store);
        let mut tracker = CompanionTracker::default();
        tracker.set_role("kotone".into(), "琴音".into(), "  温暖、轻快 \n 像朋友 ");
        assert!(now::write_companion(&store, &tracker.state));
        assert!(!now::write_companion(&store, &tracker.state));

        tracker.set_turn_busy(true);
        assert!(tracker.state.busy);
        tracker.set_speaking(true);
        assert!(tracker.state.busy);
        // 说话结束但主对话还在跑：仍然忙
        tracker.set_speaking(false);
        assert!(tracker.state.busy);
        tracker.set_turn_busy(false);
        assert!(!tracker.state.busy);

        tracker.record_proactive_ask(100);
        tracker.record_proactive_ask(200);
        assert_eq!(tracker.state.unanswered_proactive_count, 2);
        tracker.record_user_message(300);
        assert_eq!(tracker.state.unanswered_proactive_count, 0);
        assert_eq!(tracker.state.last_user_message_at_ms, Some(300));
        assert_eq!(tracker.state.last_proactive_at_ms, Some(200));

        assert!(now::write_companion(&store, &tracker.state));
        let got = now::current(&store);
        assert_eq!(got["companion"]["roleId"], "kotone");
        assert_eq!(got["companion"]["roleName"], "琴音");
        assert_eq!(got["companion"]["personaSummary"], "温暖、轻快 像朋友");
        assert_eq!(got["companion"]["busy"], false);
        assert_eq!(got["companion"]["lastUserMessageAtMs"], 300);
        assert_eq!(got["companion"]["lastProactiveAtMs"], 200);
        assert_eq!(got["companion"]["unansweredProactiveCount"], 0);
    }
}
