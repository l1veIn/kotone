//! 一条到插件的连接：起插件（进程内 / stdio / HTTP）、握手、调工具（带时限）、关；以及宿主这一侧收插件请求的
//! `BridgeHandler`（宿主服务、`elicitation/create`、`notifications/message`）。

// MCP 的日志在 2026-07-28 被标成过时（SEP-2577）；桥固定在 2025-11-25，照用（见 `crate::sdk`）。
#![allow(deprecated)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use kotone_core::bus::{Event, PublishError};
use kotone_core::catalog::Caller;
use kotone_core::output::args::{AskPlayer, DEFAULT_ASK_TIMEOUT_SECS};
use kotone_core::state::UpdateError;
use rmcp::model::{
    CallToolRequest, CallToolRequestParams, CancelledNotification, CancelledNotificationParam,
    ClientCapabilities, ClientConfig, ClientRequest, CustomNotification, CustomRequest,
    CustomResult, ElicitRequestParams, ElicitResult, ErrorCode, Implementation, LoggingLevel,
    LoggingMessageNotificationParam, ProtocolVersion, RequestMetaObject, ServerResult,
    SetLevelRequest, SetLevelRequestParams,
};
use rmcp::service::{PeerRequestOptions, RequestContext, RoleClient};
use rmcp::{ClientHandler, ErrorData, Peer, ServiceError, ServiceExt};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::entry::{self, Callback, Op, Refused};
use super::{CallError, Launch, Limits, Managed, Shared, SourceState, ToolOutcome};
use crate::bridge::{
    self, method, CompanionAudible, Cookie, DesktopOpenParams, Dirs, DownloadParams,
    DownloadResult, ElevatedRunParams, ElevatedRunResult, ElevatedTicket, EmitParams, EmitResult,
    ErrorKind, Foreground, GameChatSendParams, GameInputAllowed, GameInputAllowedParams, GameRef,
    HostInfo, InputKeyParams, InputToken, InputTypeParams, InputWaitParams, KeyAction,
    MicrophoneState, ModelChatParams, ModelReply, ModelStatus, PlayerStartedClearParams,
    ScreenOcrParams, ScreenTexts, SecretName, SecretSetParams, SecretValue, SendChatSequenceParams,
    SetHotwordsParams, SettingsInvalidParams, SettingsUpdateParams, SourceStatusParams,
    StateGetParams, StatePatchParams, StatePutParams, SynthesizeParams, Synthesized, VoiceStatus,
    WebWindowCookies, WebWindowCookiesParams, WebWindowOpenParams, WebWindowState,
    WindowFocusParams,
};
use crate::manifest::ResourceKind;
use crate::state_writes::{Due, Offer, Write};

/// 一条连上的插件。
pub(crate) struct Connection {
    /// 第几次启动（过时的连接认得出来）。
    pub(crate) generation: u64,
    peer: Peer<RoleClient>,
    ct: CancellationToken,
    /// 是宿主自己关的（不算崩）。
    closing: AtomicBool,
    /// 这条连接还算数：宿主关它、它崩了时先置 false，之后在路上的桥请求（写状态……）一律拒绝。
    live: Arc<AtomicBool>,
    /// 外部子进程的 PID（进程内插件与 HTTP 插件为 None）。
    pid: Option<u32>,
    process: tokio::sync::Mutex<Option<kotone_mcp::process::ServerProcess>>,
    /// 进程内插件跑在这个任务里。
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Connection {
    /// 仍在线的外部子进程 PID。
    pub(crate) fn pid(&self) -> Option<u32> {
        self.live
            .load(Ordering::SeqCst)
            .then_some(self.pid)
            .flatten()
    }
}

/// 事件挂在哪个游戏、哪一局上（插件经桥发的才有；观察项发的由宿主定）。
pub(crate) struct Placement {
    pub game: Option<String>,
    pub match_id: Option<String>,
    pub game_time: Option<f64>,
}

/// 发一件插件的事（经桥的 `event.emit`，和宿主替插件跑的观察项共用）：只能是自己的、清单里登记过的；`needs` 的数据开关
/// 要开着；数据合清单里的 Schema；进总线（来源是这个插件，每秒 20 件）。
pub(crate) fn publish(
    shared: &Shared,
    managed: &Managed,
    name: &str,
    data: Value,
    placement: Option<Placement>,
) -> Result<Event, (ErrorKind, String)> {
    let id = managed.manifest.id.as_str();
    if !name
        .strip_prefix(id)
        .is_some_and(|rest| rest.starts_with('.'))
    {
        return Err((ErrorKind::NotYours, format!("事件只能是自己的（{id}）")));
    }
    let Some(declared) = managed.manifest.event(name) else {
        return Err((
            ErrorKind::NotDeclared,
            format!("事件 {name} 没在清单 [[events]] 里登记"),
        ));
    };
    if let Some(off) = declared
        .needs
        .iter()
        .find(|s| !shared.services.source_enabled(id, s))
    {
        return Err((
            ErrorKind::SourceOff,
            format!("数据开关 {off} 关着，事件 {name} 不发"),
        ));
    }
    if let Err(why) = crate::json_schema::validate(&declared.schema, &data) {
        return Err((
            ErrorKind::Schema,
            format!("事件 {name} 的数据不合清单里的 Schema：{why}"),
        ));
    }
    let mut event = Event::new(name.to_string(), Caller::plugin(id));
    event.data = data;
    if let Some(p) = placement {
        event.game = p.game.filter(|g| !g.is_empty());
        event.match_id = p.match_id.filter(|m| !m.is_empty());
        event.game_time = p.game_time;
    }
    match shared.bus.publish(event) {
        Ok(sent) => Ok(sent),
        Err(PublishError::RateLimited { limit, .. }) => Err((
            ErrorKind::RateLimited,
            format!("每秒最多发 {limit} 件事，这件丢了"),
        )),
        Err(PublishError::Unregistered(kind)) => Err((
            ErrorKind::NotDeclared,
            format!("事件 {kind} 不在 Kotone 的事件目录里（插件刚装上，目录还没更新？）"),
        )),
        Err(PublishError::Schema(why)) => Err((ErrorKind::Schema, why)),
    }
}

fn bridge_error(kind: ErrorKind, message: impl Into<String>) -> ErrorData {
    ErrorData::new(ErrorCode(kind.code()), message.into(), Some(kind.data()))
}

fn params<T: DeserializeOwned>(request: &CustomRequest) -> Result<T, ErrorData> {
    let value = request.params.clone().unwrap_or_else(|| json!({}));
    serde_json::from_value(value)
        .map_err(|e| bridge_error(ErrorKind::InvalidParams, format!("参数不对：{e}")))
}

fn reply(value: impl serde::Serialize) -> Result<CustomResult, ErrorData> {
    serde_json::to_value(value)
        .map(CustomResult::new)
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))
}

fn empty() -> Result<CustomResult, ErrorData> {
    Ok(CustomResult::new(json!({})))
}

/// 替一条连接把状态写进表（直接写的那一次、到点的定时任务共用）。
struct StateWriter {
    shared: Arc<Shared>,
    managed: Arc<Managed>,
    live: Arc<AtomicBool>,
    generation: u64,
}

impl StateWriter {
    fn current(&self) -> bool {
        self.live.load(Ordering::SeqCst) && self.managed.life().generation == self.generation
    }

    /// 写进表：查 Schema（插件写的那一半，不带 `watches`）、大小（连着表里现有的 `watches` 一起算）；在表的锁里查连接还算不
    /// 算数（停 / 崩以后在路上的写不会把命名空间写回来），表里现有的 `watches` 留着。调用方拿着这个插件的写锁。
    fn commit(&self, value: Value) -> Result<(), ErrorData> {
        let Some(declared) = &self.managed.manifest.state else {
            return Err(bridge_error(
                ErrorKind::NotDeclared,
                "清单里没有 [state]，不能写状态",
            ));
        };
        if let Err(why) = crate::json_schema::validate(&declared.schema, &value) {
            return Err(bridge_error(
                ErrorKind::Schema,
                format!("状态不合清单 [state] 的 Schema：{why}"),
            ));
        }
        let max = self.shared.config.limits.state_max_bytes;
        let id = self.managed.id();
        let written = self
            .shared
            .state
            .update(&super::state::owner(id), id, |current| {
                if !self.current() {
                    return Err(BridgeHandler::stale());
                }
                let mut value = value;
                if let (Some(watches), Some(object)) = (
                    current.and_then(|c| c.get(super::state::WATCHES)),
                    value.as_object_mut(),
                ) {
                    object.insert(super::state::WATCHES.to_string(), watches.clone());
                }
                let size = serde_json::to_vec(&value).map_or(usize::MAX, |b| b.len());
                if size > max {
                    return Err(bridge_error(
                        ErrorKind::TooLarge,
                        format!("状态 {size} 字节，超过了上限 {max} 字节"),
                    ));
                }
                Ok(value)
            });
        match written {
            Ok(_) => Ok(()),
            Err(UpdateError::Rejected(error)) => Err(error),
            Err(UpdateError::State(error)) => Err(bridge_error(
                super::state::bridge_kind(&error),
                error.to_string(),
            )),
        }
    }

    /// 按需的定时任务：睡到窗口到点，把待写槽里的写进去（写完就结束；槽被丢掉了、被直接写带走了、连接作废了什么都不写）。
    /// 到点时查不过的写进插件日志（插件那时已经拿到 ok 了）。
    async fn flush_at(self, mut at: std::time::Instant) {
        loop {
            tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
            let mut slot = self.managed.state_writes.lock();
            match slot.due(
                self.generation,
                std::time::Instant::now(),
                bridge::STATE_WRITES_PER_SECOND,
            ) {
                Due::Nothing => return,
                Due::Wait(next) => at = next,
                Due::Write(value) => {
                    if !self.current() {
                        return;
                    }
                    if let Err(error) = self.commit(value) {
                        if self.current() {
                            self.managed.log.line(
                                "state",
                                &format!(
                                    "合并后到点写进去的状态没写成（之前写进去的不变）：{}",
                                    error.message
                                ),
                            );
                        }
                    }
                    return;
                }
            }
        }
    }
}

/// 宿主这一侧：每个插件连接一个。
pub(crate) struct BridgeHandler {
    shared: Arc<Shared>,
    managed: Arc<Managed>,
    info: ClientConfig,
    /// 第几次启动的连接。
    generation: u64,
    live: Arc<AtomicBool>,
    /// 连接的取消令牌：插件停了、崩了时取消（正在问玩家的、正在下的跟着停）。
    ct: CancellationToken,
}

impl BridgeHandler {
    fn id(&self) -> &str {
        &self.managed.manifest.id
    }

    /// 这条连接还算不算数（没被宿主关掉、没崩、也不是上一次启动的）。
    fn current(&self) -> bool {
        self.live.load(Ordering::SeqCst) && self.managed.life().generation == self.generation
    }

    fn stale() -> ErrorData {
        bridge_error(ErrorKind::Stale, "这条连接已经作废了（插件停了或者崩了）")
    }

    fn not_yours(&self, what: &str) -> ErrorData {
        bridge_error(
            ErrorKind::NotYours,
            format!("{what}只能是自己的（{}）", self.id()),
        )
    }

    /// `desktop.open` / `window.focus`（第 4 步 ADR 069 第 1 期）：这一版只给 Kotone 自己带的插件（进程内的）——第三方插件以普通
    /// 权限跑，自己打开程序就行；切前台要动玩家的前台，先不开放（**待玩家定**）。而且只在这个插件正有一次工具调用在进行时
    /// 放行（[`Managed::in_tool_call`]：是她、自动化、外部 Agent、页面叫它做的，询问规则已经照工具的副作用标记过了）；插件
    /// 自己的后台循环里调回 `denied`。
    /// 打开程序、切前台：交给宿主服务，在阻塞线程上做（打开程序、等前台切过去都可能要几百毫秒，不占着异步线程）。
    async fn desktop(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !(self.managed.launch.builtin()
            || (request.method == method::DESKTOP_OPEN
                && self
                    .managed
                    .verified_tool(|policy| policy.launch_tool.as_deref())))
        {
            return Err(bridge_error(
                ErrorKind::Denied,
                "打开程序、切前台这一版只给 Kotone 自己带的插件",
            ));
        }
        if !self.managed.in_tool_call() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "打开程序、切前台只能在工具调用里做（插件自己的后台循环里不行）",
            ));
        }
        let services = self.shared.services.clone();
        let id = self.id().to_string();
        let job: Box<dyn FnOnce() -> Result<(), String> + Send> =
            if request.method == method::DESKTOP_OPEN {
                let p: DesktopOpenParams = params(request)?;
                let command = p.command.trim().to_string();
                if command.is_empty() {
                    return Err(bridge_error(ErrorKind::InvalidParams, "command 不能是空的"));
                }
                Box::new(move || services.desktop_open(&id, &command))
            } else {
                let p: WindowFocusParams = params(request)?;
                Box::new(move || services.window_focus(&id, p.window))
            };
        tokio::task::spawn_blocking(job)
            .await
            .map_err(|e| bridge_error(ErrorKind::Unavailable, e.to_string()))?
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        empty()
    }

    /// `game_input.allowed`（第 4 步 5a，ADR 068 原神启动 BetterGI）：问权限表这几个进程的游戏让不让替玩家输入。和
    /// [`Self::desktop`] 一样只给 Kotone 自己带的插件、只在这个插件正有一次工具调用在进行时（第三方插件没有替玩家操作游戏的口子，
    /// 问了也没用；后台循环里不需要）。只读：进程名照游戏库认、照权限表判，不按任何键。
    fn game_input(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !(self.managed.launch.builtin()
            || self
                .managed
                .verified_tool(|policy| policy.launch_tool.as_deref()))
        {
            return Err(bridge_error(
                ErrorKind::Denied,
                "允不允许自动化输入这一版只给 Kotone 自己带的插件查",
            ));
        }
        if !self.managed.in_tool_call() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "允不允许自动化输入只能在工具调用里查（插件自己的后台循环里不行）",
            ));
        }
        let p: GameInputAllowedParams = params(request)?;
        let processes = bridge::game_input_processes(&p.processes)
            .map_err(|why| bridge_error(ErrorKind::InvalidParams, why))?;
        let blocked = self
            .shared
            .services
            .game_input_blocked(self.id(), &processes)
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        reply(GameInputAllowed {
            allowed: blocked.is_none(),
            game: blocked.map(|(id, name)| GameRef { id, name }),
        })
    }

    /// `elevated.run`（第 4 步 ADR 068：游戏语音装 VB-CABLE）：ADR 065“内置插件要做的提权操作由宿主弹 UAC”。和 [`Self::desktop`]
    /// 一样只给 Kotone 自己带的插件、只在这个插件正有一次工具调用在进行时（是她、外部 Agent、页面叫它装的，询问规则已经照工具的
    /// 副作用标记——`shows-uac-prompt`——问过），或者带着工具调用里拿的提权票据（`elevated.ticket`，一次性、有时限：工具先回了
    /// 以后后台任务再提权，3b 审查 2）；程序只能是插件自己目录里的（`data/…` / `cache/…`，不能有 `..`）、要是 `.exe`。
    /// 在阻塞线程上等（UAC 等玩家点、安装程序跑，最多 [`bridge::ELEVATED_RUN_TIMEOUT`]）。
    /// `elevated.ticket`：同样只给内置插件、只在工具调用里发。
    async fn elevated(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "以管理员身份运行程序只给 Kotone 自己带的插件（插件进程一律降权，ADR 065）",
            ));
        }
        if request.method == method::ELEVATED_TICKET {
            if !self.managed.in_tool_call() {
                return Err(bridge_error(
                    ErrorKind::Denied,
                    "提权票据只在工具调用里发（插件自己的后台循环里不行）",
                ));
            }
            return reply(ElevatedTicket {
                ticket: self.managed.elevation_tickets.issue(),
                expires_in_ms: bridge::ELEVATED_TICKET_TTL.as_millis() as u64,
            });
        }
        let p: ElevatedRunParams = params(request)?;
        match &p.ticket {
            Some(ticket) if !self.managed.elevation_tickets.take(ticket) => {
                return Err(bridge_error(
                    ErrorKind::Denied,
                    "提权票据不认（不是这个插件的、用过了或者过期了）",
                ));
            }
            Some(_) => {}
            None if !self.managed.in_tool_call() => {
                return Err(bridge_error(
                    ErrorKind::Denied,
                    "以管理员身份运行程序只能在工具调用里（插件自己的后台循环里不行；工具先回的后台任务带上工具调用里拿的提权票据）",
                ));
            }
            None => {}
        }
        let parts = bridge::split_download_dest(&p.program).ok_or_else(|| {
            bridge_error(
                ErrorKind::NotYours,
                "program 要是 data/… 或 cache/…（插件自己的目录），不能有 ..",
            )
        })?;
        let mut program: PathBuf = self.managed.dir.clone();
        for part in parts {
            program.push(part);
        }
        let is_exe = program
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        if !is_exe || !program.is_file() {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                format!("{} 不是自己目录里的一个 .exe", p.program),
            ));
        }
        let services = self.shared.services.clone();
        let id = self.id().to_string();
        let code = tokio::task::spawn_blocking(move || {
            services.run_elevated(&id, &program, &p.args, bridge::ELEVATED_RUN_TIMEOUT)
        })
        .await
        .map_err(|e| bridge_error(ErrorKind::Unavailable, e.to_string()))?
        .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        reply(ElevatedRunResult { exit_code: code })
    }

    /// `model.chat` / `model.status`（第 4 步 ADR 070 第 1 期：语音输入的润色、翻译用玩家给伙伴选的连接）：和 [`Self::desktop`]
    /// 一样这一版只给 Kotone 自己带的插件、只在工具调用里（她、自动化、外部 Agent、页面叫它做的：调那个工具时已经照工具问过；
    /// 会用到这里的工具由外壳标成外发 `connection-dependent`、影响分级算对外，询问 / 允许照它的副作用标记，和以前本体的文字
    /// 处理试跑工具一样）。这里不再另问。插件停了、崩了就取消在路上的请求。
    async fn model(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "用伙伴的模型这一版只给 Kotone 自己带的插件",
            ));
        }
        if !self.managed.in_tool_call() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "用伙伴的模型只能在工具调用里（插件自己的后台循环里不行）",
            ));
        }
        let services = self.shared.services.clone();
        if request.method == method::MODEL_STATUS {
            return reply(match services.model_status(self.id()) {
                Ok(()) => ModelStatus {
                    ready: true,
                    reason: None,
                },
                Err(why) => ModelStatus {
                    ready: false,
                    reason: Some(why),
                },
            });
        }
        let p: ModelChatParams = params(request)?;
        if let Some(why) = bridge::model_params_problem(&p) {
            return Err(bridge_error(ErrorKind::InvalidParams, why));
        }
        let text = services
            .model_chat(self.id(), p, self.ct.child_token())
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        reply(ModelReply { text })
    }

    /// `window.foreground`：读当前前台窗口（句柄、进程名、标题、是不是 Kotone 自己、是不是桌面）。
    /// 只读，只给 Kotone 自己带的插件，随时可调（不要求在工具调用里）。
    async fn window_foreground(&self) -> Result<CustomResult, ErrorData> {
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "读当前前台窗口这一版只给 Kotone 自己带的插件",
            ));
        }
        let services = self.shared.services.clone();
        let id = self.id().to_string();
        let info = tokio::task::spawn_blocking(move || services.window_foreground(&id))
            .await
            .map_err(|e| bridge_error(ErrorKind::Unavailable, e.to_string()))?;
        reply(info)
    }

    /// `hearing.set_hotwords`：推送当前生效的 ASR 热词列表（前台切换时更新）。
    /// 只给 Kotone 自己带的插件，随时可调（不要求在工具调用里）。
    fn hearing_set_hotwords(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "推送热词这一版只给 Kotone 自己带的插件",
            ));
        }
        let p: SetHotwordsParams = params(request)?;
        let res = self
            .shared
            .services
            .hearing_set_hotwords(self.id(), p.words);
        reply(res)
    }

    /// `input.send_chat`：纯净 OS 按键/粘贴发聊天原语（不含任何游戏名、方法表、频道表）。
    /// 只给 Kotone 自己带的插件，且只在副作用标了 `input` 的工具调用里放行。
    async fn input_send_chat(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "发送聊天按键序列这一版只给 Kotone 自己带的插件",
            ));
        }
        if !self.managed.in_tool_call() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "发送聊天按键序列只能在工具调用里（插件自己的后台循环里不行）",
            ));
        }
        let services = &self.shared.services;
        if !self
            .managed
            .tools_in_call()
            .iter()
            .any(|tool| services.tool_types_into_games(tool))
        {
            return Err(bridge_error(
                ErrorKind::Denied,
                "发送聊天按键序列只能在副作用标了 input 的工具调用里",
            ));
        }
        let p: SendChatSequenceParams = params(request)?;
        if let Some(why) = bridge::send_chat_sequence_problem(&p) {
            return Err(bridge_error(ErrorKind::InvalidParams, why));
        }
        let res = self
            .shared
            .services
            .clone()
            .input_send_chat(self.id(), p, self.ct.child_token())
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        reply(res)
    }

    /// `game_chat.send`（第 4 步 ADR 070 第 2 期：语音输入的“重发”）：和 [`Self::model`] 一样这一版只给 Kotone 自己带的插件、只在
    /// 工具调用里，而且正在进行的工具里要有副作用标了 `input` 的（[`super::Services::tool_types_into_games`]：调那个工具时已经照
    /// 工具问过，程序里调不了）。这里不再另问。
    async fn game_chat(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "发到游戏聊天这一版只给 Kotone 自己带的插件",
            ));
        }
        if !self.managed.in_tool_call() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "发到游戏聊天只能在工具调用里（插件自己的后台循环里不行）",
            ));
        }
        let services = &self.shared.services;
        if !self
            .managed
            .tools_in_call()
            .iter()
            .any(|tool| services.tool_types_into_games(tool))
        {
            return Err(bridge_error(
                ErrorKind::Denied,
                "发到游戏聊天只能在副作用标了 input 的工具调用里",
            ));
        }
        let p: GameChatSendParams = params(request)?;
        let chars = p.text.trim().chars().count();
        if chars == 0 || chars > bridge::MAX_GAME_CHAT_CHARS {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                "text 要有 1 到 1000 个字",
            ));
        }
        let receipt = self
            .shared
            .services
            .clone()
            .game_chat_send(self.id(), p, self.ct.child_token())
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        Ok(CustomResult::new(receipt))
    }

    fn emit(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: EmitParams = params(request)?;
        let sent = publish(
            &self.shared,
            &self.managed,
            &p.event,
            p.data,
            Some(Placement {
                game: p.game,
                match_id: p.match_id,
                game_time: p.game_time,
            }),
        )
        .map_err(|(kind, why)| bridge_error(kind, why))?;
        reply(EmitResult {
            id: sent.id,
            seq: sent.seq,
        })
    }

    /// `state.put` / `state.patch`（ADR 075 第 2 期）：写进地基共享状态表里**这条连接的插件**的命名空间（身份只从连接拿，
    /// 参数里的 `namespace` 只拿来比对：不是自己的拒绝）；要有 `[state]`；不能带 `watches`（那是宿主写观察项结果的地方）。
    /// 每秒最多直接写 [`bridge::STATE_WRITES_PER_SECOND`] 次，超了照样回 ok、只留最新一帧（尾沿合并，`crate::state_writes`），
    /// 窗口到点时由一个按需的定时任务写进去。直接写的查不过 Schema、大小回错误；到点时写的查不过写进插件日志。
    fn write_state(
        &self,
        namespace: Option<&str>,
        write: Write,
    ) -> Result<CustomResult, ErrorData> {
        if namespace.is_some_and(|ns| ns != self.id()) {
            return Err(self.not_yours("状态的命名空间"));
        }
        if self.managed.manifest.state.is_none() {
            return Err(bridge_error(
                ErrorKind::NotDeclared,
                "清单里没有 [state]，不能写状态",
            ));
        }
        let (Write::Put(value) | Write::Patch(value)) = &write;
        if !value.is_object() {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                "状态要是一个 JSON 对象（patch 也是）",
            ));
        }
        if value.get(super::state::WATCHES).is_some() {
            return Err(bridge_error(
                ErrorKind::NotYours,
                "watches 是 Kotone 写观察项结果的地方，插件不能写",
            ));
        }
        let writer = self.writer();
        let mut slot = self.managed.state_writes.lock();
        if !self.current() {
            slot.drop_pending();
            return Err(Self::stale());
        }
        // patch 的底：表里现在的那份去掉 watches（插件写的那一半）
        let current = || {
            self.shared
                .state
                .get(self.id(), None)
                .ok()
                .flatten()
                .map(super::state::plugin_part)
        };
        match slot.offer(
            self.generation,
            std::time::Instant::now(),
            bridge::STATE_WRITES_PER_SECOND,
            current,
            write,
        ) {
            // 拿着这把锁写：同一个插件的写按先后进表
            Offer::Now(value) => writer.commit(value).and_then(|()| empty()),
            Offer::Later { at, schedule } => {
                drop(slot);
                if schedule {
                    self.shared.runtime.spawn(writer.flush_at(at));
                }
                empty()
            }
        }
    }

    fn writer(&self) -> StateWriter {
        StateWriter {
            shared: self.shared.clone(),
            managed: self.managed.clone(),
            live: self.live.clone(),
            generation: self.generation,
        }
    }

    fn source_status(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: SourceStatusParams = params(request)?;
        if !self
            .managed
            .manifest
            .sources
            .iter()
            .any(|s| s.id == p.source)
        {
            return Err(bridge_error(
                ErrorKind::NotDeclared,
                format!("数据源 {} 没在清单 [[sources]] 里", p.source),
            ));
        }
        let available = p.available;
        // 先记下不可用、再清空：观察项写状态时在表的锁里看这个（有数据源不可用就不写），清空以后不会被写回来
        self.managed
            .sources
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                p.source.clone(),
                SourceState {
                    source: p.source,
                    available,
                    reason: p.reason.filter(|r| !r.trim().is_empty()),
                },
            );
        if !available {
            // 数据源不可用：旧状态不能当真（插件标准 5.1）；待写的那份也丢掉
            self.managed.state_writes.lock().drop_pending();
            self.shared.state.clear(self.id());
        }
        self.shared.notify(&self.managed);
        empty()
    }

    /// 凭据的全名 `plugin:<id>:<名字>`（[`super::secret_entry`]）；名字里带别的插件、或者不是短名的拒绝。
    fn secret_key(&self, name: &str) -> Result<String, ErrorData> {
        if name.contains(':') || name.contains('.') {
            return Err(self.not_yours("凭据"));
        }
        if !bridge::valid_secret_name(name) {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                "凭据名要是短名（小写字母开头，小写字母、数字、-、_，不超过 32 个字）",
            ));
        }
        Ok(super::secret_entry(self.id(), name))
    }

    fn secret_get(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: SecretName = params(request)?;
        let key = self.secret_key(&p.name)?;
        // 凭据永远不进日志：失败也只说哪一条
        let value =
            self.shared.services.secret_get(&key).map_err(|_| {
                bridge_error(ErrorKind::Unavailable, format!("读不了凭据 {}", p.name))
            })?;
        reply(SecretValue { value })
    }

    fn secret_set(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: SecretSetParams = params(request)?;
        let key = self.secret_key(&p.name)?;
        if self
            .shared
            .services
            .secret_set(&key, p.value.as_deref())
            .is_err()
        {
            self.shared.secret_unsure(&key);
            return Err(bridge_error(
                ErrorKind::Unavailable,
                format!("存不了凭据 {}", p.name),
            ));
        }
        self.shared.secret_written(&key, p.value.as_deref());
        // 记下存过哪些名字（只记名字）：删插件时一起删掉（[`super::PluginHost::forget_secrets`]）
        if p.value.is_some() {
            super::remember_secret_name(&self.managed.dir, &p.name);
            // 存了新的：同名的 secret 设置不再算失效（ADR 066 第 2 期）
            self.shared.secret_renewed(&self.managed, &p.name);
        }
        empty()
    }

    async fn download(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: DownloadParams = params(request)?;
        if !p.url.to_ascii_lowercase().starts_with("https://") {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                "只下 https:// 的地址",
            ));
        }
        let parts = bridge::split_download_dest(&p.dest).ok_or_else(|| {
            bridge_error(
                ErrorKind::NotYours,
                "dest 要是 data/… 或 cache/…（插件自己的目录），不能有 ..",
            )
        })?;
        let mut dest: PathBuf = self.managed.dir.clone();
        for part in parts {
            dest.push(part);
        }
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        self.shared
            .services
            .download(
                &p.url,
                dest.clone(),
                p.sha256.as_deref(),
                self.ct.child_token(),
            )
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, format!("下载失败：{why}")))?;
        reply(DownloadResult {
            path: dest.to_string_lossy().into_owned(),
        })
    }

    /// 下载推荐的本地文字识别模型（`kotone/ocr.download_local`，第 4 步 8c）：**只给 Kotone 自己带的插件**——下的是 Kotone 自己
    /// 的模型（一百多 MB，进 Kotone 的模型目录、不是插件自己的目录，占全局“同一时间只下一个模型”的名额），第三方插件要下东西用
    /// `kotone/download` 下进自己的目录；插件被玩家关了也不下。不要求在工具调用里（玩家在页面上点了“下载”，插件在后台等它下完，
    /// 下的时候 Kotone 的界面照常显示进度）。下完回现在的 [`bridge::LocalOcr`]，没下成回 `unavailable`（原因写着）。
    async fn download_local_ocr(&self) -> Result<CustomResult, ErrorData> {
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "下载本地文字识别模型这一版只给 Kotone 自己带的插件（下进 Kotone 的模型目录、占模型下载的名额）；要下东西用 kotone/download 下进自己的目录",
            ));
        }
        // 插件开着、权限表让（第 4 步 8c 评审：照能力目录里 `models.download` 那一条判，和她下载模型同一个判断——只读模式下不让）
        self.may_read(kotone_core::catalog::host::foundation::TOOL_MODELS_DOWNLOAD)?;
        let services = &self.shared.services;
        // 下好了的直接回；别的模型正在下（共用一个名额）回“忙”，不排队等（等多久说不准，插件自己决定过一会儿再点）
        if !matches!(
            services.local_ocr(self.id()),
            bridge::LocalOcr::Ready { .. }
        ) && services.model_download_busy()
        {
            return Err(bridge_error(
                ErrorKind::Busy,
                "现在有别的模型正在下载（同一时间只下一个）：等它下完再试",
            ));
        }
        services
            .download_local_ocr(self.id(), self.ct.child_token())
            .await
            .map_err(|why| {
                bridge_error(
                    ErrorKind::Unavailable,
                    format!("本地文字识别模型没下成：{why}"),
                )
            })?;
        reply(self.shared.services.local_ocr(self.id()))
    }

    /// 用当前角色的声音合成：只在副作用标了 `speaks-to-teammates` 的内置插件工具调用里，或者带着入口回调的令牌时放行，
    /// 别的时候一律拒绝，免得插件拿她的声音绕过说话队列。
    async fn synthesize(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: SynthesizeParams = params(request)?;
        let allowed = if let Some(token) = p.token.as_deref() {
            // 入口回调带着令牌：只放行这一次要说的那一句、只放行一次
            entry::callback_of(&self.managed, token).is_some_and(|c| c.take_say(&p.text))
        } else {
            let services = &self.shared.services;
            self.managed.launch.builtin()
                && self.managed.in_tool_call()
                && self
                    .managed
                    .tools_in_call()
                    .iter()
                    .any(|tool| services.tool_speaks_to_teammates(tool))
        };
        if !allowed {
            return Err(bridge_error(
                ErrorKind::NotHere,
                "用她的声音合成只在支持语音的工具调用（副作用标了 speaks-to-teammates）或入口回调里能用",
            ));
        }
        let (pcm, sample_rate) = self
            .shared
            .services
            .synthesize(self.id(), &p.text)
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        reply(Synthesized {
            sample_rate,
            pcm: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    /// 读“听和看”（ADR 065 类 1）：插件被关了、权限表不让的拒绝。
    fn may_read(&self, capability: &str) -> Result<(), ErrorData> {
        if !self.shared.services.plugin_enabled(self.id()) {
            return Err(bridge_error(ErrorKind::Denied, "插件被玩家关了"));
        }
        self.shared
            .services
            .permit_read(self.id(), capability)
            .map_err(|why| bridge_error(ErrorKind::Denied, why))
    }

    async fn screen_ocr(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: ScreenOcrParams = params(request)?;
        if p.process.trim().is_empty()
            || p.region.iter().any(|v| !(0.0..=1.0).contains(v))
            || p.region[2] <= 0.0
            || p.region[3] <= 0.0
        {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                "要写进程名；region 是 [x, y, w, h]，都在 0 到 1 之间，宽高大于 0",
            ));
        }
        self.may_read("screen.ocr")?;
        let texts = self
            .shared
            .services
            .screen_text(self.id(), &p.process, p.region, p.local_only)
            .await
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        reply(ScreenTexts { texts })
    }

    /// 共享资源（ADR 065 类 3）：清单 `[[resources]]` 里声明了这一种才给。
    fn needs_resource(&self, kind: ResourceKind, what: &str) -> Result<(), ErrorData> {
        if entry::declares(&self.managed, kind) {
            return Ok(());
        }
        Err(bridge_error(
            ErrorKind::NotDeclared,
            format!(
                "{what}要在清单 [[resources]] 里声明 kind = \"{}\"，没声明的拿不到",
                kind.as_str()
            ),
        ))
    }

    /// 入口回调这一次（令牌）：是自己正在进行的、还没结束（没调用完、没超时、没被停下）的才算。
    fn callback(&self, token: &str) -> Result<Arc<Callback>, ErrorData> {
        entry::callback_of(&self.managed, token).ok_or_else(|| {
            bridge_error(
                ErrorKind::NotHere,
                "按键、打字这些只在入口回调这一次调用期间能用：令牌不对，或者这一次已经结束、超时、被停下了",
            )
        })
    }

    /// 借给入口回调的按键原语的结果：这一次结束了、被收回（超时、停下）以后再按是 `not_here`；借的那一刻排输入锁没排上
    /// （“键盘被占着”）、发不出去是 `unavailable`。
    fn pressed(result: Result<(), Refused>) -> Result<CustomResult, ErrorData> {
        match result {
            Ok(()) => empty(),
            Err(Refused::Gone(why)) => Err(bridge_error(
                ErrorKind::NotHere,
                format!("这一次入口回调的键盘{why}，没按出去的不补"),
            )),
            Err(Refused::Busy(busy)) => Err(bridge_error(
                ErrorKind::Unavailable,
                format!("键盘被占着：{busy}"),
            )),
            Err(Refused::Failed(why)) => Err(bridge_error(ErrorKind::Unavailable, why)),
        }
    }

    fn permit_input(&self, callback: &Callback, capability: &str) -> Result<(), ErrorData> {
        self.shared
            .services
            .permit_input(self.id(), capability, callback.game.as_deref())
            .map_err(|why| bridge_error(ErrorKind::Denied, why))
    }

    async fn input_key(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: InputKeyParams = params(request)?;
        let callback = self.callback(&p.token)?;
        // 键名规矩在标准侧（`bridge::key_known`，假宿主也用它）；发键那一处也得认识
        if !bridge::key_known(&p.keys) || !callback.hands.key_known(&p.keys) {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                format!(
                    "不认识的键 “{}”（写法和游戏配置里的聊天键一样：Enter、Shift+Enter）",
                    p.keys
                ),
            ));
        }
        self.permit_input(&callback, "input.key")?;
        let op = match p.action {
            KeyAction::Press => Op::Press(p.keys),
            KeyAction::Down => Op::Down(p.keys),
            KeyAction::Up => Op::Up(p.keys),
        };
        Self::pressed(callback.input(op).await)
    }

    async fn input_type(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: InputTypeParams = params(request)?;
        let callback = self.callback(&p.token)?;
        if p.text.is_empty() || p.text.chars().count() > bridge::MAX_TYPE_CHARS {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                format!("一次打 1–{} 个字", bridge::MAX_TYPE_CHARS),
            ));
        }
        self.permit_input(&callback, "input.type")?;
        Self::pressed(callback.input(Op::Type(p.text)).await)
    }

    async fn input_wait(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: InputWaitParams = params(request)?;
        let callback = self.callback(&p.token)?;
        if p.ms > bridge::MAX_WAIT_MS {
            return Err(bridge_error(
                ErrorKind::InvalidParams,
                format!("一次最多等 {} 毫秒", bridge::MAX_WAIT_MS),
            ));
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(p.ms)) => {}
            _ = callback.done.cancelled() => {}
        }
        if callback.live() {
            empty()
        } else {
            Err(bridge_error(
                ErrorKind::NotHere,
                "等的时候这一次入口回调结束了（超时、被停下）",
            ))
        }
    }

    fn input_foreground(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: InputToken = params(request)?;
        let callback = self.callback(&p.token)?;
        let front = (callback.foreground)();
        reply(Foreground {
            process: front.as_ref().and_then(|f| f.process.clone()),
            is_kotone: front.is_some_and(|f| f.own_process),
        })
    }

    /// `settings.update`（第 4 步 4a：网易云的播放条上调音量、音乐页上换音质，ADR 065 宿主服务表的 `update_settings`）：和
    /// [`Self::desktop`] 一样只给 Kotone 自己带的插件、只在工具调用里（玩家在页面上点的、她或自动化叫它改的）。只写给的这几项
    /// （照清单校验、`secret` 不行），存好以后插件页的表单重新读；不给插件自己发 `settings_changed`（它自己改的）。
    async fn settings_update(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !(self.managed.launch.builtin()
            || self
                .managed
                .verified_tool(|policy| policy.settings_tool.as_deref()))
        {
            return Err(bridge_error(
                ErrorKind::Denied,
                "改自己的设置这一版只给 Kotone 自己带的插件（第三方插件的设置由玩家在插件页改）",
            ));
        }
        if !self.managed.in_tool_call() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "改自己的设置只能在工具调用里（插件自己的后台循环里不行）",
            ));
        }
        let p: SettingsUpdateParams = params(request)?;
        let declared = self
            .managed
            .manifest
            .settings
            .as_ref()
            .filter(|s| !s.fields.is_empty())
            .ok_or_else(|| bridge_error(ErrorKind::NotDeclared, "清单里没有 [settings]"))?;
        let services = &self.shared.services;
        let fields = super::settings::fields(self.id(), declared);
        let change = super::settings::SettingsChange {
            values: p.values,
            secrets: Default::default(),
        };
        let latest = services.plugin_settings(self.id());
        let merged = super::settings::apply(&fields, &latest.values, &change)
            .map_err(|e| bridge_error(ErrorKind::InvalidParams, e.message().to_string()))?;
        // 存着的格式还没迁（迁不了）：照旧的版本号存，下次再迁；没存过（0）或者是现在的：照清单的
        let version = bridge::settings_update_version(latest.version, declared.version);
        services
            .save_plugin_settings(
                self.id(),
                &super::settings::StoredSettings {
                    version,
                    values: merged,
                },
            )
            .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
        services.settings_changed(self.id());
        empty()
    }

    /// `player_started.clear`（第 4 步 4a：网易云放完了、暂停了，ADR 062 / 068）：只给 Kotone 自己带的插件，随时都行。标上不走
    /// 这里：插件在工具结果的 `_meta` 里声明（[`bridge::PLAYER_STARTED_META`]），外壳在那一次调用回来时照来历认。
    fn player_started_clear(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "“玩家开的”这一版只给 Kotone 自己带的插件",
            ));
        }
        let p: PlayerStartedClearParams = params(request)?;
        let key = bridge::player_started_key(&p.key).ok_or_else(|| {
            bridge_error(
                ErrorKind::InvalidParams,
                format!(
                    "key 不能是空的，最多 {} 个字",
                    bridge::MAX_PLAYER_STARTED_KEY_CHARS
                ),
            )
        })?;
        self.shared
            .services
            .player_started_clear(self.id(), Some(key));
        empty()
    }

    /// `listen.start`（第 4 步 6a，同传的两类工具的底子；ADR 065 第 1 类 `listen_app`）：只给 Kotone 自己带的插件（第三方以后
    /// 要不要给待玩家定：录别的程序的声音、玩家的麦克风是隐私）、只在工具调用里（是她、自动化、页面叫它听的；插件自己的后台
    /// 循环里不行），而且正在进行的调用里要有工具的副作用标了这一路的标记（[`bridge::ListenSource::side_effect`]，
    /// [`super::Services::tool_listens`]：询问规则调那个工具时已经照它判过，和 `elevated.run`、`game_chat.send` 一样）；参数照
    /// 标准侧同一份规矩查（[`bridge::listen_params`]）；听程序要声明扬声器、听麦克风要声明麦克风；插件开着、权限表“只读”让
    /// （`hearing.listen_app` / `hearing.listen_mic`）；同时最多 [`bridge::MAX_LISTEN_SESSIONS`] 路（在锁里先占名额，同时来的
    /// 几个不会超）。外壳开设备、建切句器在阻塞线程上做。外壳每听到一句经 [`Self::heard_sink`] 排进这一路的队列，宿主照先后发
    /// `notifications/kotone/heard`。
    ///
    /// 开了不读的上限（没人读的那一路过一会儿停）这一版只在插件里做（同传的 `idleStopSec`）：只给内置插件时可以接受；开放给第三方
    /// 以前要在这里加。
    async fn listen_start(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        use bridge::{ListenSource, ListenStartParams, ListenStarted};
        if !self.managed.launch.builtin() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "听程序的声音、听麦克风这一版只给 Kotone 自己带的插件（录别的程序、玩家的麦克风是隐私）",
            ));
        }
        if !self.managed.in_tool_call() {
            return Err(bridge_error(
                ErrorKind::Denied,
                "开始听只能在工具调用里（插件自己的后台循环里不行）",
            ));
        }
        let p: ListenStartParams = params(request)?;
        let p =
            bridge::listen_params(&p).map_err(|why| bridge_error(ErrorKind::InvalidParams, why))?;
        let services = self.shared.services.clone();
        if !self
            .managed
            .tools_in_call()
            .iter()
            .any(|tool| services.tool_listens(tool, p.source))
        {
            return Err(bridge_error(
                ErrorKind::Denied,
                format!(
                    "开始听只能在副作用标了 {} 的工具调用里",
                    p.source.side_effect()
                ),
            ));
        }
        let capability = match p.source {
            ListenSource::Speaker => {
                self.needs_resource(ResourceKind::Speaker, "听程序的声音")?;
                kotone_core::listen_app::LISTEN_APP
            }
            ListenSource::Mic => {
                self.needs_resource(ResourceKind::Microphone, "听麦克风")?;
                kotone_core::listen_app::LISTEN_MIC
            }
        };
        self.may_read(capability)?;
        // 在锁里先占名额（同时来的几个不会超过上限）；开不成再让出来
        let session = {
            let mut listens = self
                .managed
                .listens
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if listens.len() >= bridge::MAX_LISTEN_SESSIONS {
                return Err(bridge_error(
                    ErrorKind::Denied,
                    format!(
                        "同时最多听 {} 路：先停掉不用的（kotone/listen.stop）",
                        bridge::MAX_LISTEN_SESSIONS
                    ),
                ));
            }
            let n = self.managed.listen_serial.fetch_add(1, Ordering::SeqCst);
            let session = format!("{}-{n}", p.source.as_str());
            listens.insert(session.clone(), p.source);
            session
        };
        let release = || {
            self.managed
                .listens
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&session);
        };
        let sink = self.heard_sink(&session, p.source);
        let plugin = self.id().to_string();
        let listen = super::ListenRequest {
            session: session.clone(),
            source: p.source,
            apps: p.apps.clone(),
            language: p.language.clone(),
        };
        // 开设备、建切句器会卡一会儿：放到阻塞线程上，不占着宿主的异步线程
        let opened =
            tokio::task::spawn_blocking(move || services.listen_start(&plugin, listen, sink))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
        let info = match opened {
            Ok(info) => info,
            Err(why) => {
                release();
                return Err(bridge_error(ErrorKind::Unavailable, why));
            }
        };
        // 开的时候插件停了、崩了（连接作废，`forget` 已经清过）、或者占的名额被清掉了：这一路马上停掉
        let still_mine = self
            .managed
            .listens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&session);
        if !self.current() || !still_mine {
            release();
            self.shared.services.listen_stop(self.id(), &session);
            return Err(Self::stale());
        }
        self.managed.log.line(
            "kotone",
            &format!("开始听 {session}（{}）", info.recognizer),
        );
        reply(ListenStarted {
            session,
            source: p.source,
            apps: p
                .apps
                .into_iter()
                .filter(|a| !info.not_running.contains(a))
                .collect(),
            not_running: info.not_running,
            recognizer: info.recognizer,
            online: info.online,
        })
    }

    /// 外壳交回来的东西进这一路的队列：一个任务照先后发给这条连接的插件（听到的一句；外壳停了这一路时去掉、告诉插件）。
    /// 这一路停了（插件停的、宿主替它停的）以后到的不发；连接换了（插件重启）不发给新的那条。外壳放掉 `sink` 时任务结束。
    fn heard_sink(&self, session: &str, source: bridge::ListenSource) -> super::HeardSink {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<super::Hearing>();
        let managed = self.managed.clone();
        let generation = self.generation;
        let session = session.to_string();
        self.shared.runtime.spawn(async move {
            let mut seq = 0u64;
            while let Some(hearing) = rx.recv().await {
                let open = managed
                    .listens
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .contains_key(&session);
                let conn = managed.conn().filter(|c| c.generation == generation);
                match hearing {
                    super::Hearing::Heard {
                        app,
                        text,
                        language,
                    } => {
                        let (true, Some(conn)) = (open, conn) else {
                            continue;
                        };
                        seq += 1;
                        let heard = bridge::Heard {
                            session: session.clone(),
                            seq,
                            source,
                            app,
                            text,
                            language,
                            at_ms: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0),
                        };
                        conn.notify(
                            bridge::notification::HEARD,
                            serde_json::to_value(heard).unwrap_or_default(),
                        )
                        .await;
                    }
                    super::Hearing::Ended(reason) => {
                        let removed = managed
                            .listens
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .remove(&session)
                            .is_some();
                        if let (true, Some(conn)) = (removed, conn) {
                            managed
                                .log
                                .line("kotone", &format!("{session} 停了：{reason}"));
                            let ended = bridge::ListenEnded {
                                session: session.clone(),
                                reason,
                                after: seq,
                            };
                            conn.notify(
                                bridge::notification::LISTEN_ENDED,
                                serde_json::to_value(ended).unwrap_or_default(),
                            )
                            .await;
                        }
                        break;
                    }
                }
            }
        });
        Arc::new(move |hearing| {
            let _ = tx.send(hearing);
        })
    }

    /// `listen.stop`：只停自己开的、还在听的那一路（随时都行）。
    fn listen_stop(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: bridge::ListenStopParams = params(request)?;
        let had = self
            .managed
            .listens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&p.session)
            .is_some();
        if !had {
            return Err(bridge_error(
                ErrorKind::NotYours,
                format!("没有 {} 这一路：只能停自己开的、还在听的", p.session),
            ));
        }
        self.shared.services.listen_stop(self.id(), &p.session);
        self.managed
            .log
            .line("kotone", &format!("不听 {} 了", p.session));
        empty()
    }

    async fn dispatch(&self, request: CustomRequest) -> Result<CustomResult, ErrorData> {
        let services = &self.shared.services;
        if !self.current() {
            return Err(Self::stale());
        }
        // 没接桥的第三方（0.1 清单的、没有清单的普通 MCP）只给工具（原则 5）
        if self.managed.tools_only {
            return Err(bridge_error(
                ErrorKind::MethodNotFound,
                "这个插件没有接插件桥（没有 0.2 的清单），只给工具：要用桥，照插件标准 0.2 写清单",
            ));
        }
        match request.method.as_str() {
            method::EVENT_EMIT => self.emit(&request),
            method::STATE_PUT => {
                let p: StatePutParams = params(&request)?;
                self.write_state(p.namespace.as_deref(), Write::Put(p.value))
            }
            method::STATE_PATCH => {
                let p: StatePatchParams = params(&request)?;
                self.write_state(p.namespace.as_deref(), Write::Patch(p.patch))
            }
            method::STATE_GET => {
                let p: StateGetParams = params(&request)?;
                let declared_dep = self
                    .managed
                    .manifest
                    .uses
                    .iter()
                    .chain(&self.managed.manifest.requires)
                    .any(|id| id == &p.namespace);
                let is_shared =
                    p.namespace == "kotone" || p.namespace == "game-library" || declared_dep;
                if p.namespace != self.id() && !is_shared {
                    return Err(self.not_yours("状态的命名空间"));
                }
                if is_shared && !self.managed.launch.builtin() {
                    return Err(bridge_error(
                        ErrorKind::Denied,
                        "读取 kotone 共享状态这一版只给 Kotone 自己带的插件",
                    ));
                }
                let value = self
                    .shared
                    .state
                    .get(&p.namespace, None)
                    .map_err(|why| bridge_error(ErrorKind::Unavailable, why.to_string()))?
                    .unwrap_or(Value::Null);
                reply(value)
            }
            method::SOURCE_ENABLED => {
                let p: bridge::SourceEnabledParams = params(&request)?;
                if !self
                    .managed
                    .manifest
                    .sources
                    .iter()
                    .any(|s| s.id == p.source)
                {
                    return Err(bridge_error(ErrorKind::NotDeclared, "未声明的数据源"));
                }
                reply(self.shared.services.source_enabled(self.id(), &p.source))
            }
            method::SOURCE_STATUS => self.source_status(&request),
            method::SETTINGS_GET => match self.shared.settings_values(&self.managed) {
                Some(values) => reply(values),
                None => Err(bridge_error(
                    ErrorKind::NotDeclared,
                    "清单里没有 [settings]",
                )),
            },
            method::SETTINGS_INVALID => {
                let p: SettingsInvalidParams = params(&request)?;
                let declared = self
                    .managed
                    .manifest
                    .settings
                    .as_ref()
                    .and_then(|s| s.fields.iter().find(|f| f.id == p.field));
                match declared {
                    Some(field) if field.kind == crate::FieldKind::Secret => {}
                    _ => {
                        return Err(bridge_error(
                            ErrorKind::NotDeclared,
                            format!("{} 不是清单 [settings] 里的 secret 字段", p.field),
                        ))
                    }
                }
                let reason = p
                    .reason
                    .map(|r| self.managed.log.scrub(r.trim()))
                    .filter(|r| !r.is_empty())
                    .map(|r| r.chars().take(200).collect());
                self.shared.mark_invalid(&self.managed, &p.field, reason);
                empty()
            }
            method::SETTINGS_UPDATE => self.settings_update(&request).await,
            method::PLAYER_STARTED_CLEAR => self.player_started_clear(&request),
            method::SECRET_GET => self.secret_get(&request),
            method::SECRET_SET => self.secret_set(&request),
            method::DOWNLOAD => self.download(&request).await,
            method::DESKTOP_OPEN | method::WINDOW_FOCUS => self.desktop(&request).await,
            method::WINDOW_FOREGROUND => self.window_foreground().await,
            method::HEARING_SET_HOTWORDS => self.hearing_set_hotwords(&request),
            method::INPUT_SEND_CHAT => self.input_send_chat(&request).await,
            method::ELEVATED_RUN | method::ELEVATED_TICKET => self.elevated(&request).await,
            method::GAME_INPUT_ALLOWED => self.game_input(&request),
            method::VOICE_STATUS => reply(VoiceStatus {
                can_synthesize: services.can_synthesize(self.id()),
            }),
            method::MODEL_CHAT | method::MODEL_STATUS => self.model(&request).await,
            method::GAME_CHAT_SEND => self.game_chat(&request).await,
            method::WEB_WINDOW_OPEN => {
                let p: WebWindowOpenParams = params(&request)?;
                if !p.url.to_ascii_lowercase().starts_with("https://") {
                    return Err(bridge_error(
                        ErrorKind::InvalidParams,
                        "只开 https:// 的地址",
                    ));
                }
                services
                    .web_window_open(self.id(), &p.url, &p.title)
                    .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
                empty()
            }
            method::WEB_WINDOW_STATE => reply(WebWindowState {
                is_open: services.web_window_is_open(self.id()),
            }),
            method::WEB_WINDOW_COOKIES => {
                let p: WebWindowCookiesParams = params(&request)?;
                let cookies = services
                    .web_window_cookies(self.id(), &p.url)
                    .await
                    .map_err(|why| bridge_error(ErrorKind::Unavailable, why))?;
                reply(WebWindowCookies {
                    cookies: cookies
                        .into_iter()
                        .map(|(name, value)| Cookie { name, value })
                        .collect(),
                })
            }
            method::WEB_WINDOW_CLOSE => {
                services.web_window_close(self.id());
                empty()
            }
            method::VOICE_SYNTHESIZE => self.synthesize(&request).await,
            method::COMPANION_AUDIBLE => {
                self.needs_resource(ResourceKind::Speaker, "伙伴在不在出声（共用扬声器）")?;
                reply(CompanionAudible {
                    audible: services.companion_audible(),
                })
            }
            method::LISTEN_START => self.listen_start(&request).await,
            method::LISTEN_STOP => self.listen_stop(&request),
            method::LISTEN_STATUS => {
                // 和开始听一样只给 Kotone 自己带的插件（第 4 步 6c）；只是问，不用在工具调用里
                if !self.managed.launch.builtin() {
                    return Err(bridge_error(
                        ErrorKind::Denied,
                        "听程序的声音、听麦克风这一版只给 Kotone 自己带的插件（录别的程序、玩家的麦克风是隐私）",
                    ));
                }
                reply(match services.listen_status(self.id()) {
                    Ok((recognizer, online)) => bridge::ListenStatus {
                        ready: true,
                        recognizer: Some(recognizer),
                        online,
                        reason: None,
                    },
                    Err(why) => bridge::ListenStatus {
                        ready: false,
                        recognizer: None,
                        online: false,
                        reason: Some(why),
                    },
                })
            }
            method::MICROPHONE_STATE => {
                self.needs_resource(ResourceKind::Microphone, "麦克风在不在用")?;
                reply(MicrophoneState {
                    in_use: services.microphone_in_use(),
                })
            }
            method::INPUT_KEY => self.input_key(&request).await,
            method::INPUT_TYPE => self.input_type(&request).await,
            method::INPUT_WAIT => self.input_wait(&request).await,
            method::INPUT_FOREGROUND => self.input_foreground(&request),
            method::SCREEN_OCR => self.screen_ocr(&request).await,
            method::OCR_LOCAL => {
                self.may_read("ocr.local")?;
                reply(services.local_ocr(self.id()))
            }
            method::OCR_DOWNLOAD_LOCAL => self.download_local_ocr().await,
            other => Err(bridge_error(
                ErrorKind::MethodNotFound,
                format!("插件桥没有方法 {other}"),
            )),
        }
    }
}

/// `elicitation/create` → 地基的“问玩家”：规矩在标准侧（[`bridge::question_from_elicitation`]，假宿主也用它）。
fn ask_from_elicitation(request: &Value) -> Result<(AskPlayer, bridge::Question), String> {
    let question = bridge::question_from_elicitation(request)?;
    let ask = AskPlayer {
        text: question.text.clone(),
        choices: question.choices.clone(),
        timeout: Duration::from_secs(DEFAULT_ASK_TIMEOUT_SECS),
    };
    Ok((ask, question))
}

impl ClientHandler for BridgeHandler {
    fn get_info(&self) -> ClientConfig {
        self.info.clone()
    }

    /// 服务器说工具变了（`notifications/tools/list_changed`）：第三方插件重新列一遍（[`super::Listing`]）。
    async fn on_tool_list_changed(&self, context: rmcp::service::NotificationContext<RoleClient>) {
        if self.managed.launch.builtin() || !self.current() {
            return;
        }
        let peer = context.peer.clone();
        let managed = self.managed.clone();
        tokio::spawn(async move {
            let Ok(Ok(tools)) = tokio::time::timeout(LIST_TIMEOUT, peer.list_all_tools()).await
            else {
                return;
            };
            let mut listing = managed
                .listing
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
                .unwrap_or_default();
            listing.tools = tools
                .iter()
                .filter_map(|t| serde_json::to_value(t).ok())
                .collect();
            managed.set_listing(listing);
        });
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        _context: RequestContext<RoleClient>,
    ) -> Result<CustomResult, ErrorData> {
        let method = request.method.clone();
        let outcome = self.dispatch(request).await;
        if let Err(error) = &outcome {
            // 只记方法和原因，不记参数（里面可能有凭据）
            self.managed
                .log
                .line("bridge", &format!("{method} 被拒：{}", error.message));
        }
        outcome
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        // “问玩家”是第一档（ADR 067）：内置插件允许；第三方插件要玩家在它的弹窗里点过“好”（外壳照权限表那一行答）
        if !self.managed.launch.builtin()
            && !self.shared.services.third_party_may_ask_player(self.id())
        {
            return Err(bridge_error(
                ErrorKind::Denied,
                "第三方插件问玩家要先在它的插件页弹出来的说明里点“好”",
            ));
        }
        if !self.current() {
            return Err(Self::stale());
        }
        let value = serde_json::to_value(&request).unwrap_or_default();
        let (ask, question) =
            ask_from_elicitation(&value).map_err(|why| ErrorData::invalid_params(why, None))?;
        // 每个插件同一时间最多一个待答的问题；连接作废（停 / 崩）或者玩家按“停下”时取消，卡片收掉
        let cancel = {
            let mut asking = self
                .managed
                .asking
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if asking.as_ref().is_some_and(|t| !t.is_cancelled()) {
                return Err(bridge_error(
                    ErrorKind::Denied,
                    "还有一个问题在等玩家回答，同一时间只能问一个",
                ));
            }
            let token = self.ct.child_token();
            *asking = Some(token.clone());
            token
        };
        let answer = self
            .shared
            .services
            .ask_player(self.id(), ask, cancel.clone())
            .await;
        {
            let mut asking = self
                .managed
                .asking
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if asking.as_ref().is_some_and(|t| t == &cancel) {
                *asking = None;
            }
        }
        let answer = if cancel.is_cancelled() { None } else { answer };
        serde_json::from_value(question.answer(answer.as_deref()))
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))
    }

    /// 工具调用里插件报的进度（`notifications/progress`，SDK 的 `Context::progress_of`）：交给外壳（ADR 070 第 2 期：语音输入的
    /// 文字处理进度，地基直接画到悬浮窗）。时限的重新计算由 rmcp 在请求那一头做，这里只转告。
    async fn on_progress(
        &self,
        params: rmcp::model::ProgressNotificationParam,
        _context: rmcp::service::NotificationContext<RoleClient>,
    ) {
        self.shared.services.tool_progress(
            self.id(),
            params.progress,
            params.total,
            params.message.as_deref(),
        );
    }

    async fn on_logging_message(
        &self,
        params: LoggingMessageNotificationParam,
        _context: rmcp::service::NotificationContext<RoleClient>,
    ) {
        // 默认只记 warning 以上（握手后也让插件只发这些，`logging/setLevel`）
        if matches!(
            params.level,
            LoggingLevel::Debug | LoggingLevel::Info | LoggingLevel::Notice
        ) {
            return;
        }
        let mut data = params.data;
        crate::json::redact(&mut data, &self.managed.manifest.redact);
        let text = match data {
            Value::String(text) => text,
            other => other.to_string(),
        };
        let level = serde_json::to_value(params.level)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "warning".into());
        self.managed.log.line(&format!("mcp:{level}"), &text);
    }
}

impl Connection {
    /// 调一个工具：默认 [`Limits::tool_timeout`]，插件每报一次进度从那时起重新算，总上限 [`Limits::tool_max`]。
    pub(crate) async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        limits: &Limits,
    ) -> Result<ToolOutcome, CallError> {
        self.call_tool_meta(name, arguments, None, limits).await
    }

    /// 同 [`Connection::call_tool`]，`_meta` 里多带几项（保存设置前的测试：`kotone/settingsTest`）。
    pub(crate) async fn call_tool_meta(
        &self,
        name: &str,
        arguments: Value,
        meta: Option<Value>,
        limits: &Limits,
    ) -> Result<ToolOutcome, CallError> {
        let mut params = CallToolRequestParams::new(name.to_string());
        match arguments {
            Value::Null => {}
            Value::Object(map) => params = params.with_arguments(map),
            _ => return Err(CallError::Failed("工具的参数要是一个 JSON 对象".into())),
        }
        let mut options = PeerRequestOptions::with_timeout(limits.tool_timeout)
            .reset_timeout_on_progress()
            .with_max_total_timeout(limits.tool_max);
        if let Some(meta) = meta {
            let meta: RequestMetaObject = serde_json::from_value(meta).unwrap_or_default();
            options = options.with_meta(meta);
        }
        let handle = self
            .peer
            .send_request_with_option(
                ClientRequest::CallToolRequest(CallToolRequest::new(params)),
                options,
            )
            .await
            .map_err(|e| CallError::Failed(format!("插件断开了：{e}")))?;
        // 调用方不等了（她这一轮被停下、后台的事停了、调用的 future 被丢掉）：给插件发 `notifications/cancelled`，免得插件里那一次
        // 还在等（例如同传的 read 等着下一句，会把后面的句子拿走）。超时 rmcp 自己发；正常拿到结果的不发。
        let mut guard = CancelOnDrop {
            peer: Some(self.peer.clone()),
            id: handle.id.clone(),
        };
        let result = handle.await_response().await;
        guard.peer = None;
        tool_outcome(result)
    }

    /// 入口回调调插件的工具（[`super::PluginHost::call_method`]）：`_meta` 里带这一次的令牌；`revoked`（锁被收回、这一次结束）、
    /// `stop`（停下）、闹钟（[`EntryTiming`]）任何一个先到，就给插件发 `notifications/cancelled`、返回 None（不等插件）。
    pub(crate) async fn call_tool_until(
        &self,
        name: &str,
        arguments: Value,
        meta: Value,
        revoked: &CancellationToken,
        stop: &CancellationToken,
        timing: EntryTiming,
    ) -> Option<Result<ToolOutcome, CallError>> {
        let mut params = CallToolRequestParams::new(name.to_string());
        match arguments {
            Value::Null => {}
            Value::Object(map) => params = params.with_arguments(map),
            _ => {
                return Some(Err(CallError::Failed(
                    "工具的参数要是一个 JSON 对象".into(),
                )))
            }
        }
        let meta: RequestMetaObject = serde_json::from_value(meta).unwrap_or_default();
        let (options, max) = match timing {
            EntryTiming::Tool { timeout, max } => (
                PeerRequestOptions::with_timeout(timeout.min(max))
                    .reset_timeout_on_progress()
                    .with_max_total_timeout(max),
                max + Duration::from_millis(500),
            ),
            EntryTiming::Hold(max) => (PeerRequestOptions::no_options(), max),
        };
        let handle = match self
            .peer
            .send_request_with_option(
                ClientRequest::CallToolRequest(CallToolRequest::new(params)),
                options.with_meta(meta),
            )
            .await
        {
            Ok(handle) => handle,
            Err(e) => return Some(Err(CallError::Failed(format!("插件断开了：{e}")))),
        };
        let id = handle.id.clone();
        let reason = tokio::select! {
            result = handle.await_response() => return Some(tool_outcome(result)),
            _ = revoked.cancelled() => "入口回调的输入锁被收回了（超时或者停下）",
            _ = stop.cancelled() => "玩家按了停下",
            _ = tokio::time::sleep(max) => "入口回调超时",
        };
        let note = CancelledNotification::new(CancelledNotificationParam::new(
            Some(id),
            Some(reason.to_string()),
        ));
        let _ = self.peer.send_notification(note.into()).await;
        None
    }
}

/// 一次工具调用还没拿到回应就被丢掉时，给插件发 `notifications/cancelled`（[`Connection::call_tool_meta`]）。
struct CancelOnDrop {
    /// 拿到回应以后清掉（不发）。
    peer: Option<Peer<RoleClient>>,
    id: rmcp::model::RequestId,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let Some(peer) = self.peer.take() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let note = CancelledNotification::new(CancelledNotificationParam::new(
            Some(self.id.clone()),
            Some("调用方不等了（被停下或取消）".to_string()),
        ));
        runtime.spawn(async move {
            let _ = peer.send_notification(note.into()).await;
        });
    }
}

/// 入口回调这一次的时限（[`Connection::call_tool_until`]）。
pub(crate) enum EntryTiming {
    /// 整段拿锁的（`game_chat.send`）：不报进度、不延长，只看这个闹钟（比持锁上限稍晚，收回由输入锁到点自己做）。
    Hold(Duration),
    /// 不先拿锁的（`game_voice.say`、`game_chat.read`）：照工具调用的时限（默认时限 `timeout`、报进度延长、总上限 `max`，到时
    /// 回 [`CallError::Timeout`]），再垫一个比总上限稍晚的闹钟。
    Tool { timeout: Duration, max: Duration },
}

/// 工具调用的回应 → [`ToolOutcome`]。
fn tool_outcome(response: Result<ServerResult, ServiceError>) -> Result<ToolOutcome, CallError> {
    let result = response.map_err(|e| match e {
        ServiceError::Timeout { timeout } => CallError::Timeout(timeout),
        ServiceError::McpError(data) => CallError::Failed(data.message.to_string()),
        ServiceError::TransportClosed => CallError::Failed("插件断开了".into()),
        other => CallError::Failed(other.to_string()),
    })?;
    let raw = match result {
        ServerResult::CallToolResult(result) => serde_json::to_value(result).unwrap_or_default(),
        other => {
            return Err(CallError::Failed(format!(
                "插件回的不是工具结果：{}",
                serde_json::to_value(other).unwrap_or_default()
            )))
        }
    };
    let text = raw
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    Ok(ToolOutcome {
        is_error: raw.get("isError").and_then(Value::as_bool).unwrap_or(false),
        text,
        structured: raw.get("structuredContent").cloned(),
        raw,
        player_started: Vec::new(),
    })
}

impl Connection {
    /// 读插件的一个资源（页面、卡片的 HTML；`kotone://manifest`）：时限和工具调用默认的一样。
    pub(crate) async fn read_resource(
        &self,
        uri: &str,
        limits: &Limits,
    ) -> Result<super::ResourceText, CallError> {
        let params: rmcp::model::ReadResourceRequestParams =
            serde_json::from_value(json!({ "uri": uri }))
                .map_err(|e| CallError::Failed(e.to_string()))?;
        let read = tokio::time::timeout(limits.tool_timeout, self.peer.read_resource(params))
            .await
            .map_err(|_| CallError::Timeout(limits.tool_timeout))?
            .map_err(|e| match e {
                ServiceError::McpError(data) => CallError::Failed(data.message.to_string()),
                ServiceError::TransportClosed => CallError::Failed("插件断开了".into()),
                other => CallError::Failed(other.to_string()),
            })?;
        let raw = serde_json::to_value(read).unwrap_or_default();
        let first = raw
            .pointer("/contents/0")
            .ok_or_else(|| CallError::Failed(format!("插件没给资源 {uri} 的内容")))?;
        let text = first
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| CallError::Failed(format!("资源 {uri} 不是文字")))?;
        Ok(super::ResourceText {
            uri: uri.to_string(),
            mime_type: first
                .get("mimeType")
                .and_then(Value::as_str)
                .map(str::to_string),
            text: text.to_string(),
            meta: first.get("_meta").cloned(),
        })
    }

    /// 读一个二进制资源（页面素材 `ui://<id>/assets/…`，第 4 步 8c）：回 (插件说的类型, 内容)。插件回的不是 `blob`、base64 解不开、
    /// 比 `max_bytes` 大都算错（大的在解开以前就拦）。
    pub(crate) async fn read_blob(
        &self,
        uri: &str,
        limits: &Limits,
        max_bytes: usize,
    ) -> Result<(Option<String>, Vec<u8>), CallError> {
        let params: rmcp::model::ReadResourceRequestParams =
            serde_json::from_value(json!({ "uri": uri }))
                .map_err(|e| CallError::Failed(e.to_string()))?;
        let read = tokio::time::timeout(limits.tool_timeout, self.peer.read_resource(params))
            .await
            .map_err(|_| CallError::Timeout(limits.tool_timeout))?
            .map_err(|e| match e {
                ServiceError::McpError(data) => CallError::Failed(data.message.to_string()),
                ServiceError::TransportClosed => CallError::Failed("插件断开了".into()),
                other => CallError::Failed(other.to_string()),
            })?;
        let raw = serde_json::to_value(read).unwrap_or_default();
        let first = raw
            .pointer("/contents/0")
            .ok_or_else(|| CallError::Failed(format!("插件没给资源 {uri} 的内容")))?;
        let blob = first
            .get("blob")
            .and_then(Value::as_str)
            .ok_or_else(|| CallError::Failed(format!("资源 {uri} 不是二进制内容（blob）")))?;
        if blob.len() > max_bytes.div_ceil(3) * 4 {
            return Err(CallError::Failed(format!(
                "资源 {uri} 超过 {max_bytes} 字节"
            )));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(blob)
            .map_err(|e| CallError::Failed(format!("资源 {uri} 的 blob 解不开：{e}")))?;
        if bytes.len() > max_bytes {
            return Err(CallError::Failed(format!(
                "资源 {uri} 超过 {max_bytes} 字节"
            )));
        }
        let mime = first
            .get("mimeType")
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok((mime, bytes))
    }

    /// 宿主调插件的请求（`kotone/settings.migrate`）：回的结果，或者为什么没回（插件不认、出错、超时、断了）。
    pub(crate) async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let request = ClientRequest::CustomRequest(CustomRequest::new(method, Some(params)));
        let answer = tokio::time::timeout(timeout, self.peer.send_request(request))
            .await
            .map_err(|_| format!("{} 秒内没回", timeout.as_secs_f32()))?
            .map_err(|e| match e {
                ServiceError::McpError(data) => data.message.to_string(),
                ServiceError::TransportClosed => "插件断开了".into(),
                other => other.to_string(),
            })?;
        match answer {
            ServerResult::CustomResult(custom) => Ok(custom.0),
            other => Ok(serde_json::to_value(other).unwrap_or_default()),
        }
    }

    /// 发一个通知（“停下”、“设置改了”）。
    pub(crate) async fn notify(&self, method: &str, params: Value) {
        let note = CustomNotification::new(method, Some(params));
        let _ = self
            .peer
            .send_notification(rmcp::model::ClientNotification::CustomNotification(note))
            .await;
    }

    /// 关：先关输入（结束会话：独立进程的标准输入关了），等它自己退出，`grace` 后强杀（连同它启动的进程）。
    pub(crate) async fn close(&self, grace: Duration) {
        self.closing.store(true, Ordering::SeqCst);
        self.live.store(false, Ordering::SeqCst);
        self.ct.cancel();
        if let Some(process) = self.process.lock().await.take() {
            process.shutdown_within(grace).await;
        }
        let task = self.task.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(mut task) = task {
            if tokio::time::timeout(grace, &mut task).await.is_err() {
                task.abort();
            }
        }
    }
}

fn host_info(
    shared: &Shared,
    managed: &Managed,
    migrate: Option<bridge::MigrateRange>,
) -> (HostInfo, Dirs) {
    let dir = &managed.dir;
    let text = |sub: &str| dir.join(sub).to_string_lossy().into_owned();
    let dirs = Dirs {
        data: text("data"),
        cache: text("cache"),
        logs: text("logs"),
    };
    (
        HostInfo {
            bridge_api: crate::BRIDGE_API,
            kotone: shared.config.kotone_version.clone(),
            plugin: managed.manifest.id.clone(),
            dirs: dirs.clone(),
            settings_migrate: migrate,
        },
        dirs,
    )
}

fn client_config(info: &HostInfo, tools_only: bool) -> ClientConfig {
    // 只声明问玩家（表单）；sampling、roots 不声明（ADR 065）。没接桥的第三方连桥也不声明（插件看不到 `experimental.kotone`，
    // 就当普通 MCP 客户端）
    let capabilities = if tools_only {
        json!({})
    } else {
        json!({
            "elicitation": {"form": {}},
            "experimental": {bridge::CAPABILITY: info},
        })
    };
    let capabilities: ClientCapabilities =
        serde_json::from_value(capabilities).expect("能力是合法的 JSON");
    ClientConfig::new(
        capabilities,
        Implementation::new("kotone", info.kotone.clone()),
    )
    .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE)
}

/// 起插件、握手，挂上“断了就当崩了”的看守。
pub(crate) async fn connect(
    shared: Arc<Shared>,
    managed: Arc<Managed>,
    generation: u64,
    migrate: Option<bridge::MigrateRange>,
) -> Result<Arc<Connection>, String> {
    let (info, dirs) = host_info(&shared, &managed, migrate);
    let ct = CancellationToken::new();
    let live = Arc::new(AtomicBool::new(true));
    let handler = BridgeHandler {
        shared: shared.clone(),
        managed: managed.clone(),
        info: client_config(&info, managed.tools_only),
        generation,
        live: live.clone(),
        ct: ct.clone(),
    };
    let limits = &shared.config.limits;
    let mut process = None;
    let mut task = None;
    let resolved;
    let launch = match &managed.launch {
        Launch::Resolve { resolve, .. } => {
            let super::Resolved { launch, secrets } = resolve()?;
            // 先记下这次的 Key：之后的报错、stderr、原因都先换成 ***
            managed.log.set_secrets(secrets);
            resolved = launch;
            if matches!(resolved, Launch::Resolve { .. } | Launch::InProcess(_)) {
                return Err("第三方插件只能是独立进程或网址".into());
            }
            &resolved
        }
        other => other,
    };
    let started = match launch {
        Launch::Resolve { .. } => unreachable!("上面换掉了"),
        Launch::InProcess(factory) => {
            let server = factory();
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            task = Some(tokio::spawn(async move {
                let (read, write) = tokio::io::split(server_io);
                let _ = server.serve(read, write).await;
            }));
            let (read, write) = tokio::io::split(client_io);
            tokio::time::timeout(
                limits.startup,
                handler.serve_with_ct((read, write), ct.clone()),
            )
            .await
        }
        Launch::Stdio {
            command,
            args,
            env,
            cwd,
        } => {
            let mut env = env.clone();
            env.insert(bridge::env::PLUGIN_ID.into(), info.plugin.clone());
            env.insert(
                bridge::env::BRIDGE_API.into(),
                crate::BRIDGE_API.to_string(),
            );
            env.insert(bridge::env::DATA.into(), dirs.data.clone());
            env.insert(bridge::env::CACHE.into(), dirs.cache.clone());
            env.insert(bridge::env::LOGS.into(), dirs.logs.clone());
            let log = managed.clone();
            let sink: kotone_mcp::process::StderrSink =
                Arc::new(move |bytes| log.log.stderr(bytes));
            let spawned =
                kotone_mcp::process::spawn_server(command, args, &env, cwd.as_deref(), Some(sink))
                    .map_err(|e| e.to_string())?;
            process = Some(spawned.process);
            tokio::time::timeout(
                limits.startup,
                handler.serve_with_ct((spawned.stdout, spawned.stdin), ct.clone()),
            )
            .await
        }
        Launch::Http { url, headers } => {
            let transport =
                kotone_mcp::http_transport(url, headers, "kotone").map_err(|e| e.to_string())?;
            tokio::time::timeout(limits.startup, handler.serve_with_ct(transport, ct.clone())).await
        }
    };
    let running = match started {
        Ok(Ok(running)) => running,
        failed => {
            live.store(false, Ordering::SeqCst);
            ct.cancel();
            let mut why = match failed {
                Ok(Err(e)) => format!("握手失败：{e}"),
                _ => format!("{} 秒内没起来", limits.startup.as_secs_f32()),
            };
            if let Some(mut process) = process {
                let note = process.failure_note().await;
                if !note.is_empty() {
                    why = format!("{why}。{note}");
                }
                process.kill().await;
            }
            if let Some(task) = task {
                task.abort();
            }
            return Err(why);
        }
    };
    let peer = running.peer().clone();
    // 第三方插件：列出它有什么（只给工具的，列不出工具就算没起来）
    if !managed.launch.builtin() {
        let server = running
            .peer_info()
            .and_then(|info| serde_json::to_value(&info.server_info).ok());
        match list(&peer, server, managed.tools_only).await {
            Ok(listing) => managed.set_listing(listing),
            Err(why) => {
                live.store(false, Ordering::SeqCst);
                ct.cancel();
                if let Some(mut process) = process {
                    process.kill().await;
                }
                return Err(why);
            }
        }
    }
    // 默认只收 warning 以上的日志
    let declares_logging = running
        .peer_info()
        .is_some_and(|info| info.capabilities.logging.is_some());
    if declares_logging {
        let _ = peer
            .send_request(ClientRequest::SetLevelRequest(SetLevelRequest::new(
                SetLevelRequestParams::new(LoggingLevel::Warning),
            )))
            .await;
    }
    let pid = process
        .as_ref()
        .and_then(kotone_mcp::process::ServerProcess::id);
    let conn = Arc::new(Connection {
        generation,
        peer,
        ct,
        closing: AtomicBool::new(false),
        live: live.clone(),
        pid,
        process: tokio::sync::Mutex::new(process),
        task: Mutex::new(task),
    });
    let watched = conn.clone();
    tokio::spawn(async move {
        let _ = running.waiting().await;
        // 先作废连接（在路上的桥请求拒绝），再取消问玩家、下载
        watched.live.store(false, Ordering::SeqCst);
        watched.ct.cancel();
        if watched.closing.load(Ordering::SeqCst) {
            return;
        }
        let mut why = "连接断了".to_string();
        if let Some(process) = watched.process.lock().await.as_mut() {
            let note = process.failure_note().await;
            if !note.is_empty() {
                why = note;
            }
            process.kill().await;
        }
        shared.ended(&managed, generation, why);
    });
    Ok(conn)
}

/// 列工具、资源最多等多久。
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// 第三方插件连上以后列一遍（[`super::Listing`]）：工具（只给工具的列不出来算没起来）、资源（没有资源的回“方法不存在”，
/// 当空的）、`kotone://manifest`（读不到、超时都当没给，不算出错）。
async fn list(
    peer: &Peer<RoleClient>,
    server: Option<Value>,
    tools_only: bool,
) -> Result<super::Listing, String> {
    let tools = match tokio::time::timeout(LIST_TIMEOUT, peer.list_all_tools()).await {
        Ok(Ok(tools)) => tools
            .iter()
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect(),
        Ok(Err(e)) if tools_only => return Err(format!("连上了，但列不出工具：{e}")),
        Err(_) if tools_only => return Err("连上了，但列工具超时了".into()),
        _ => Vec::new(),
    };
    let resources = match tokio::time::timeout(LIST_TIMEOUT, peer.list_all_resources()).await {
        Ok(Ok(resources)) => resources
            .iter()
            .filter_map(|r| serde_json::to_value(r).ok())
            .collect(),
        _ => Vec::new(),
    };
    let (manifest, manifest_error) = read_manifest(peer).await;
    Ok(super::Listing {
        tools,
        resources,
        server,
        manifest,
        manifest_error,
    })
}

/// 读服务器给的清单（`resources/read kotone://manifest`）：`(原文, 用不了的原因)`。资源不存在、方法不存在、别的错、超时 =
/// 没给（两个都是 None）。
pub(crate) async fn read_manifest(peer: &Peer<RoleClient>) -> (Option<String>, Option<String>) {
    let params: rmcp::model::ReadResourceRequestParams =
        match serde_json::from_value(json!({ "uri": crate::MANIFEST_URI })) {
            Ok(p) => p,
            Err(_) => return (None, None),
        };
    let read = tokio::time::timeout(super::MANIFEST_READ_TIMEOUT, peer.read_resource(params)).await;
    let Ok(Ok(result)) = read else {
        return (None, None);
    };
    let raw = serde_json::to_value(result).unwrap_or_default();
    let contents = raw
        .get("contents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let text = contents
        .iter()
        .find(|c| c.get("uri").and_then(Value::as_str) == Some(crate::MANIFEST_URI))
        .and_then(|c| c.get("text"))
        .or_else(|| contents.iter().find_map(|c| c.get("text")))
        .and_then(Value::as_str);
    match text {
        Some(text) if text.len() > super::MANIFEST_MAX_BYTES => (
            None,
            Some(format!(
                "服务器给的清单太大了（{} KiB，最多 64 KiB），当没给",
                text.len().div_ceil(1024)
            )),
        ),
        Some(text) => (Some(text.to_string()), None),
        None if contents.is_empty() => (None, None),
        None => (
            None,
            Some("服务器给的清单不是文字（要是 application/json 的文字内容），当没给".into()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::output::args::{MAX_ASK_PLAYER_CHARS, MAX_CHOICES, MAX_CHOICE_CHARS};

    /// 标准侧的上限就是地基“问玩家”的上限（问玩家的规矩挪到了 `bridge.rs`，真假宿主共用）。
    #[test]
    fn ask_limits_match_the_foundation() {
        assert_eq!(bridge::MAX_ASK_CHARS, MAX_ASK_PLAYER_CHARS);
        assert_eq!(bridge::MAX_ASK_CHOICES, MAX_CHOICES);
        assert_eq!(bridge::MAX_ASK_CHOICE_CHARS, MAX_CHOICE_CHARS);
        assert_eq!(bridge::EVENTS_PER_SECOND, kotone_core::bus::RATE_LIMIT);
        let (ask, _) = ask_from_elicitation(&json!({"message": "开吗", "requestedSchema": {
            "type": "object", "properties": {"on": {"type": "boolean"}}}}))
        .unwrap();
        assert_eq!(ask.choices, vec!["是", "否"]);
        assert_eq!(ask.timeout, Duration::from_secs(DEFAULT_ASK_TIMEOUT_SECS));
    }
}
