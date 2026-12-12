//! 假宿主测试框架（`testing` 特性，ADR 065 第 4 期“打包、检查和测试”）：插件自己的测试用它，不用起 Kotone。
//!
//! [`FakeHost::start`] 在内存里给你的 [`PluginServer`] 接一对管道（和 Kotone 装内置插件一样的进程内传输），然后：
//!
//! - **调工具**（[`FakeHost::call_tool`]）、**读页面**（[`FakeHost::read_resource`]）；
//! - **调方法**（[`FakeHost::call_method`]）：照清单 `[[methods]]` 回调你登记的工具，`_meta.kotone/entry` 里带这一次的令牌，
//!   这一次调用期间**借出假原语**（按键、打字、等待、看前台；`game_voice.say` 的还能合成那一句一次）——假原语不发任何系统
//!   输入，只记下来（[`FakeHost::lent`]）；时限和 Kotone 一样：`game_chat.send` 整段拿着一把假输入锁、持锁 3 秒硬上限，
//!   `game_voice.say`、`game_chat.read` 不先拿锁、按工具调用的时限算，只在借按键、打字那一刻拿锁（按下没松的键松完以前一直
//!   拿着；排不上回“键盘被占着”；同一个入口一次一个，排着的时间算进时限）；到点发 `notifications/cancelled`，回“插件方法超时”；
//! - **记录插件发了什么**：事件（[`FakeHost::events`]）、状态（[`FakeHost::state`]）、日志（[`FakeHost::logs`]）、数据源
//!   （[`FakeHost::sources`]）、问玩家（[`FakeHost::asks`]）、被拒的桥请求（[`FakeHost::refused`]）；
//! - **发“停下”**（[`FakeHost::stop`]）；
//! - **听**（第 4 步 6a，`kotone/listen.start`）：放行的规矩和 Kotone 一样（只给内置插件、只在工具调用里、声明了扬声器 / 麦克风、
//!   插件开着、权限表“只读”让——后两样照 [`Fake::plugin_off`]、[`Fake::read_denied`]；同时最多 4 路），假宿主不录音，测试自己
//!   “说一句”（[`FakeHost::hear`]）交给插件；玩家按着呼叫键 / 说话键时（[`FakeHost::set_player_talking`]）麦克风那一路的不收，
//!   和 Kotone 一样；在听哪几路（[`FakeHost::listening`]），宿主停一路（[`FakeHost::end_listen`]），玩家关了插件
//!   （[`FakeHost::disable`]：开着的全停）；
//! - **设置**（ADR 066 第 2 期）：一开始存着的设置和版本（[`Fake::settings`]、[`Fake::settings_version`]，版本比清单旧就像
//!   Kotone 一样握手以后先发 `kotone/settings.migrate`，迁完的在 [`FakeHost::stored_settings`]）；插件读 `kotone/settings.get`；
//!   玩家改了设置（[`FakeHost::set_settings`]，发 `settings_changed`）；保存前测试（[`FakeHost::test_settings`]）；插件报的凭据
//!   失效（[`FakeHost::invalid_settings`]）；
//! - **自带自动化开关**（收尾小修 11f，`notifications/kotone/automations`）：接上时发一份（[`Fake::automations`]），玩家开关了
//!   （[`FakeHost::set_automations`]，全量）。
//!
//! **规矩和真宿主一样**（`docs/plugin-standard.md` 第 5、6 节；同一份规矩的放在标准侧两边共用：问玩家
//! [`bridge::question_from_elicitation`]、键名 [`bridge::key_known`]、每秒件数 [`bridge::EVENTS_PER_SECOND`]）：
//! 清单有 ✗ 的装不上（默认按第三方查，[`Fake::builtin`]）；事件要登记、在自己的命名空间、合 Schema，每秒最多 20 件，要的
//! 数据开关关着回 `source_off`；状态要有 `[state]`、只写自己的、不带 `watches`、合 Schema、不超过 256 KB，每秒最多直接写 10 次、
//! 超了只留最新一帧（到点写进去，查不过的记进日志）；`input.*` 只认这一次的令牌；
//! 伙伴在不在出声、麦克风要声明共享资源；第三方插件问玩家回 `denied`；工具调用默认 10 秒、报进度延长、总上限 60 秒；
//! 伙伴的模型、发到游戏聊天只给内置插件、只在工具调用里，发到游戏聊天还要正在调的工具副作用标了 `input`（[`Fake::input_tools`]）；
//! 开始听同样还要正在调的工具标了这一路的副作用（[`Fake::listen_tools`]）；
//! 日志只收 warning 以上；参数不对的照样回 `invalid_params`、`not_yours`。
//!
//! **不得不不一样的**：凭据存在内存里（[`Fake::secrets`]）；下载、登录小窗、截图识字查完参数以后回 `unavailable`（假宿主
//! 没有这些服务）；问玩家时“玩家”按 [`Fake::answer`] 回答；假原语不发任何系统输入，只记下来（[`FakeHost::lent`]）；没有
//! 权限表、插件开关、“停下”以外的地基。
//!
//! **不依赖 `kotone-core`**（`tests/boundaries.rs`：只有 `host` 特性能带本体的 crate）。
//!
//! ```no_run
//! # async fn run() {
//! use kotone_plugin::testing::FakeHost;
//! # let server: kotone_plugin::sdk::PluginServer = todo!();
//! let host = FakeHost::start(server).await.unwrap();
//! let out = host.call_tool("farm.harvest_status", serde_json::json!({})).await.unwrap();
//! assert!(!out.is_error);
//! assert_eq!(host.events()[0].event, "farm.harvested");
//! host.close().await;
//! # }
//! ```

// MCP 的日志在 2026-07-28 被标成过时（SEP-2577）；桥固定在 2025-11-25，照用（见 `crate::sdk`）。
#![allow(deprecated)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use rmcp::model::{
    CallToolRequest, CallToolRequestParams, CancelledNotification, CancelledNotificationParam,
    ClientCapabilities, ClientConfig, ClientNotification, ClientRequest, CustomNotification,
    CustomRequest, CustomResult, ElicitRequestParams, ElicitResult, ErrorCode, Implementation,
    LoggingLevel, LoggingMessageNotificationParam, ProgressNotificationParam, ProtocolVersion,
    RequestMetaObject, ServerResult, SetLevelRequest, SetLevelRequestParams,
};
use rmcp::service::{PeerRequestOptions, RequestContext, RoleClient, RunningService};
use rmcp::{ClientHandler, ErrorData, Peer, ServiceExt};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::bridge::{
    self, method, CompanionAudible, DesktopOpenParams, Dirs, DownloadParams, DownloadResult,
    ElevatedRunParams, ElevatedRunResult, ElevatedTicket, EmitParams, EmitResult, EntryMeta,
    ErrorKind, Foreground, ForegroundWindowResult, GameChatSendParams, GameInputAllowed,
    GameInputAllowedParams, GameRef, HostInfo, InputKeyParams, InputToken, InputTypeParams,
    InputWaitParams, KeyAction, LocalOcr, MicrophoneState, ModelChatParams, ModelReply,
    ModelStatus, ScreenOcrParams, SecretName, SecretSetParams, SecretValue, SendChatSequenceParams,
    SendChatSequenceResult, SetHotwordsParams, SetHotwordsResult, SourceStatusParams,
    StatePatchParams, StatePutParams, SynthesizeParams, Synthesized, VoiceStatus,
    WebWindowCookiesParams, WebWindowOpenParams, WebWindowState, WindowFocusParams,
};
use crate::sdk::PluginServer;
use crate::state_writes::{Due, Offer, Write};
use crate::{Manifest, ResourceKind};

/// 假宿主装插件时的设定（都有默认值）。
#[derive(Debug, Clone)]
pub struct Fake {
    /// 握手时说的 Kotone 版本。
    pub kotone_version: String,
    /// 宿主分配的目录（默认在系统临时目录下一个不存在的地方：假宿主不建目录）。
    pub dirs: Option<Dirs>,
    /// 入口回调里 `input.foreground` 回的前台程序名。
    pub foreground: Option<String>,
    /// `kotone/window.foreground` 回的前台窗口信息（只给内置插件，不要求工具调用）。为 None 时若 `foreground` 有值则从中推导。
    pub foreground_window: Option<ForegroundWindowResult>,
    /// `kotone/hearing.set_hotwords` 回的 `supported`（当前 ASR 引擎是否支持热词）。默认 true。
    pub hotwords_supported: bool,
    /// `kotone/input.send_chat` 回的失败原因：None = 全部行发送成功；Some(原因) = 发送失败（`ok = false`）。
    pub send_chat_fails: Option<String>,
    /// 伙伴在不在出声（`companion.audible`）。
    pub companion_audible: bool,
    /// Kotone 在不在用麦克风（`microphone.state`）。
    pub microphone_in_use: bool,
    /// 被玩家关掉的数据开关（事件的 `needs` 里有它就回 `source_off`）。
    pub sources_off: Vec<String>,
    /// 一开始就有的凭据（短名 → 值）。
    pub secrets: BTreeMap<String, String>,
    /// 问玩家时玩家点哪个按钮（None = 没回答，回 `cancel`；没给选项时 `"可以"` 回 `accept`、别的回 `decline`；布尔字段
    /// 点 `"是"` / `"否"`）。[`Fake::builtin`] 的插件问得了；第三方的要 [`Fake::accepted`]（玩家在它的弹窗里点过“好”），没有回
    /// `denied`，和 Kotone 一样（ADR 067：问玩家是第一档）。
    pub answer: Option<String>,
    /// 入口回调持锁的硬上限（默认 3 秒，和 Kotone 一样；只管整段拿锁的 `game_chat.send`）。
    pub method_hold: Duration,
    /// 入口回调排输入锁最多排多久（默认 5 秒，和 Kotone 一样）：整段拿锁的回调开始前排；不先拿锁的回调借按键、打字时排。
    /// 排不上：方法回 `Err("键盘被占着…")`，借的那一下回 `unavailable`。假宿主里拿锁的只有入口回调自己。
    pub lock_wait: Duration,
    /// 工具调用的时限（默认 10 秒，插件每报一次进度从那时起重新算）。
    pub tool_timeout: Duration,
    /// 工具调用的总上限（默认 60 秒）。
    pub tool_max: Duration,
    /// 按 Kotone 自己带的内置插件装（默认 false，按第三方）：内置插件的 id 能用、问玩家放行。
    pub builtin: bool,
    /// 第三方插件：玩家在它的弹窗里点过“好”（ADR 067 第一档，问玩家放行）。默认 false。
    pub accepted: bool,
    /// 一开始存着的设置（短名 → 值，不含 `secret`；`secret` 放 [`Fake::secrets`]）。
    pub settings: serde_json::Map<String, Value>,
    /// [`Fake::settings`] 是照第几版存的（0 = 没存过）。比清单 `[settings] version` 旧就先迁。
    pub settings_version: u32,
    /// 伙伴的模型（`kotone/model.chat`，只给内置插件）：None = 没选连接、没 Key（`model.chat` 回 `unavailable`，`model.status`
    /// 回不能用）；`Some(Ok(回答))` 每次都回这句，里面的 `{input}` 换成最后一条 `user` 消息；`Some(Err(原因))` 每次都失败。
    /// 插件发过的请求在 [`FakeHost::model_calls`]。
    pub model: Option<Result<String, String>>,
    /// 地基的游戏聊天入口（`kotone/game_chat.send`，只给内置插件）回的回执：None = 发出去了（`{ok: true, game, channel}`，照
    /// 请求的频道）；`Some(原因)` = 没发出去（`{ok: false, reason}`）。插件发过的请求在 [`FakeHost::game_chat_calls`]。
    pub game_chat_fails: Option<String>,
    /// 宿主给哪些工具标了副作用 `input`（替玩家往游戏里打字、按键；Kotone 里是 `Services::tool_types_into_games`，外壳的内置
    /// 插件表写着）。`kotone/game_chat.send` 和 Kotone 一样只在正在调的工具里有一个在这里面时放行。默认空（什么都不放行）。
    pub input_tools: Vec<String>,
    /// 宿主给哪些工具标了副作用 `speaks-to-teammates`（用麦克风在语音里对队友说话；Kotone 里是 `Services::tool_speaks_to_teammates`）。
    /// `kotone/voice.synthesize` 无令牌时和 Kotone 一样只在内置插件、且正在调的工具里有一个在这里面时放行。默认空（什么都不放行）。
    pub synthesize_tools: Vec<String>,
    /// 现在的声音合成得出 PCM 没有（`kotone/voice.status`）。默认 true。
    pub can_synthesize: bool,
    /// 以管理员身份运行程序（`kotone/elevated.run`，只给内置插件、只在工具调用里）回什么：`Ok(退出码)`（默认 `Ok(0)`）或
    /// `Err(原因)`（玩家没允许）。假宿主不真的运行、不弹 UAC，只记下来（[`FakeHost::elevated`]）。
    pub elevated: Result<u32, String>,
    /// 权限表里设成“不允许自动化输入”的游戏（`kotone/game_input.allowed`，只给内置插件、只在工具调用里）：（游戏 id，名字，
    /// 认它的进程名）。问的进程名里有一个是这里的（大小写不敏感）就回不让、带上这个游戏；别的都让（和 Kotone 一样，游戏库
    /// 认不出的当允许）。默认空。
    pub input_blocked: Vec<(String, String, Vec<String>)>,
    /// `kotone/download` 下到的东西（地址 → 文件内容）：在这里面、又给了 [`Fake::dirs`] 的，写进 `dest`（插件目录里）回路径，
    /// 不校验 sha256、不连网；别的照旧回 `unavailable`（假宿主不下载）。默认空。
    pub downloads: BTreeMap<String, Vec<u8>>,
    /// `kotone/download` 回之前先等多久（假的慢网络，默认不等）。
    pub download_delay: Duration,
    /// 玩家把这个插件关了（读“听和看”一律回 `denied`，和 Kotone 一样）。默认开着。
    pub plugin_off: bool,
    /// 权限表不让这个插件读“听和看”（`kotone/listen.start`）、下载模型（`kotone/ocr.download_local`）：回 `denied`、带这句
    /// 原因。默认让。
    pub read_denied: Option<String>,
    /// 开始听时说用的哪个识别（`kotone/listen.start` 回的 `recognizer`、`online`）。默认本地的 `sensevoice`。
    pub recognizer: (String, bool),
    /// 识别用不了（例如本地 SenseVoice 没下载）：`kotone/listen.status` 回 `ready: false` 和这句原因，`kotone/listen.start` 回
    /// `unavailable`、带这句原因（和 Kotone 一样：开始时挑不出识别就开不了）。默认 None（用得了，[`Fake::recognizer`]）。
    pub recognizer_missing: Option<String>,
    /// 宿主给哪些工具标了开这一路要的副作用（工具全名，哪一路：`Speaker` = `listens-to-game-audio`、`Mic` =
    /// `listens-to-microphone`；Kotone 里是 `Services::tool_listens`，外壳的内置插件表写着）。`kotone/listen.start` 和 Kotone
    /// 一样只在正在调的工具里有一个标了这一路时放行。默认空（什么都不放行）。
    pub listen_tools: Vec<(String, bridge::ListenSource)>,
    /// 下载本地文字识别模型（`kotone/ocr.download_local`，第 4 步 8c，只给内置插件）回什么：`Ok(())` = 下好了（回
    /// `ready`，模型 `fake-ocr`），`Err(原因)` = 没下成（回 `unavailable`、带这句原因）。先等 [`Fake::download_delay`]。
    /// 默认 `Err("假宿主不下载文字识别模型")`。插件要下了几次在 [`FakeHost::ocr_downloads`]。
    pub local_ocr_download: Result<(), String>,
    /// 别的模型正在下载（`kotone/ocr.download_local` 回 `busy`，不下）。默认没有。
    pub model_download_busy: bool,
    /// 插件带的每条自动化开没开（文件名 → 开着；收尾小修 11f）：有的话像 Kotone 一样，接上以后先发一份
    /// `notifications/kotone/automations`（全量）；之后用 [`FakeHost::set_automations`] 改。默认 None（不发：宿主还不知道）。
    pub automations: Option<BTreeMap<String, bool>>,
    /// 假 `kotone` 共享状态（`kotone/state.get` 读 `"kotone"` 时返回）。
    pub kotone_state: Option<Value>,
    /// 假其他内置插件命名空间的共享状态（如 `"game-library"`）。
    pub states: BTreeMap<String, Value>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            kotone_version: "0.2.0".into(),
            dirs: None,
            foreground: None,
            foreground_window: None,
            hotwords_supported: true,
            send_chat_fails: None,
            companion_audible: false,
            microphone_in_use: false,
            sources_off: Vec::new(),
            secrets: BTreeMap::new(),
            answer: None,
            method_hold: Duration::from_secs(3),
            lock_wait: Duration::from_secs(5),
            tool_timeout: Duration::from_secs(10),
            tool_max: Duration::from_secs(60),
            builtin: false,
            accepted: false,
            settings: serde_json::Map::new(),
            settings_version: 0,
            model: None,
            game_chat_fails: None,
            input_tools: Vec::new(),
            synthesize_tools: Vec::new(),
            can_synthesize: true,
            elevated: Ok(0),
            input_blocked: Vec::new(),
            downloads: BTreeMap::new(),
            download_delay: Duration::ZERO,
            plugin_off: false,
            read_denied: None,
            recognizer: ("sensevoice".into(), false),
            recognizer_missing: None,
            listen_tools: Vec::new(),
            local_ocr_download: Err("假宿主不下载文字识别模型".into()),
            model_download_busy: false,
            automations: None,
            kotone_state: None,
            states: BTreeMap::new(),
        }
    }
}

/// 发一份自带自动化开关（`notifications/kotone/automations`，全量）。
async fn send_automations(peer: &Peer<RoleClient>, switches: BTreeMap<String, bool>) {
    let note = CustomNotification::new(
        bridge::notification::AUTOMATIONS,
        Some(
            serde_json::to_value(bridge::AutomationSwitches {
                automations: switches,
            })
            .unwrap_or_default(),
        ),
    );
    let _ = peer
        .send_notification(ClientNotification::CustomNotification(note))
        .await;
}

/// 插件发的一件事。
#[derive(Debug, Clone, PartialEq)]
pub struct Emitted {
    pub event: String,
    pub data: Value,
    pub game: Option<String>,
    pub match_id: Option<String>,
    pub game_time: Option<f64>,
}

/// 插件写的一条日志（MCP `notifications/message`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    /// `debug` / `info` / `warning` / `error`……
    pub level: String,
    pub message: String,
}

/// 入口回调里插件用了的一样假原语（不发任何系统输入，只记下来）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lent {
    Key {
        keys: String,
        action: KeyAction,
    },
    Type {
        text: String,
    },
    Wait {
        ms: u64,
    },
    Foreground,
    Synthesize {
        text: String,
    },
    /// 这一次结束时插件还按着没松的键，假宿主替它松开（和 Kotone 一样）。
    Released {
        keys: String,
    },
}

/// 工具（或方法）回来的东西。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    /// 插件自己说没做成（MCP 的 `isError`）。
    pub is_error: bool,
    /// 所有文字内容连起来。
    pub text: String,
    /// `structuredContent`。
    pub structured: Option<Value>,
    /// 这一次调用声明的“玩家开的”（结果 `_meta` 里的 [`bridge::PLAYER_STARTED_META`]；和 Kotone 一样只认内置插件、只认成功的
    /// 调用）。
    pub player_started: Vec<String>,
}

/// 一个资源的内容（页面、卡片的 HTML）。
#[derive(Debug, Clone, PartialEq)]
pub struct Resource {
    pub uri: String,
    pub mime_type: Option<String>,
    pub text: String,
    /// 内容的 `_meta`（MCP Apps 的 `_meta.ui`），没有是 None。
    pub meta: Option<Value>,
}

/// 正在进行的一次入口回调。
struct Callback {
    token: String,
    entry: String,
    /// `game_voice.say` 这一次要说的那句（合成只放行它一次）。
    say: Option<String>,
    /// 按下没松的键。
    down: Vec<String>,
    /// 整段拿着假输入锁（`game_chat.send`）；否则只在借按键、打字那一刻拿。
    whole: bool,
}

#[derive(Default)]
struct Recorded {
    events: Vec<Emitted>,
    /// 每件事发出那一刻状态表的样子（和 `events` 一一对应）。
    states_at_events: Vec<Option<Value>>,
    state: Option<Value>,
    logs: Vec<Logged>,
    lent: Vec<Lent>,
    sources: BTreeMap<String, (bool, Option<String>)>,
    secrets: BTreeMap<String, String>,
    asks: Vec<String>,
    refused: Vec<(String, ErrorKind)>,
    /// 插件经桥打开的程序 / 链接（`desktop.open`）、切到前台的窗口（`window.focus`）。
    desktop: Vec<Desktop>,
    /// 插件问伙伴的模型的请求（`model.chat`）。
    model_calls: Vec<ModelChatParams>,
    /// 插件经桥发到游戏聊天的请求（`game_chat.send`）。
    game_chat_calls: Vec<GameChatSendParams>,
    /// 测试中途改的当前前台窗口（`kotone/window.foreground`）。
    foreground_window: Option<ForegroundWindowResult>,
    /// 插件经 `kotone/hearing.set_hotwords` 推送的热词列表（清洗后，按先后）。
    hotwords: Vec<Vec<String>>,
    /// 插件经 `kotone/input.send_chat` 发送的聊天按键序列请求（按先后）。
    send_chat_calls: Vec<SendChatSequenceParams>,
    /// 插件要以管理员身份运行的程序（`elevated.run`：程序、参数）。
    elevated: Vec<(String, String)>,
    /// 工具调用里插件报的进度（`notifications/progress` 的 message，先后顺序）。
    progress: Vec<String>,
    /// 插件要下本地文字识别模型的次数（`ocr.download_local`，被拒的不算）。
    ocr_downloads: usize,
    /// 正在进行的入口回调（不先拿锁的可以同时有好几个）。
    callbacks: Vec<Callback>,
    /// 那一把假输入锁现在在哪一次回调手里（令牌）。
    lock: Option<String>,
    /// 这一秒从什么时候起算、发了几件（[`bridge::EVENTS_PER_SECOND`]）。
    window: Option<(std::time::Instant, usize)>,
    /// 写状态的窗口和待写槽（[`bridge::STATE_WRITES_PER_SECOND`]，超了只留最新一帧，和真宿主同一份做法）。
    state_writes: crate::state_writes::Coalescer,
    /// 存着的设置（短名 → 值）和版本。
    settings: serde_json::Map<String, Value>,
    settings_version: u32,
    /// 插件报失效的 `secret` 设置（短名 → 原因）。
    invalid: BTreeMap<String, Option<String>>,
    /// 插件标着的“玩家开的”（工具结果里声明的，去掉的经 `kotone/player_started.clear`；假宿主不核对调用的来历）。
    player_started: BTreeSet<String>,
    /// 测试中途改的“伙伴在不在出声”（[`FakeHost::set_companion_audible`]；没改过按 [`Fake::companion_audible`]）。
    companion_audible: Option<bool>,
    /// 正在听的几路（id → 哪一路、哪几个程序）。
    listens: BTreeMap<String, (bridge::ListenSource, Vec<String>)>,
    /// 下一路的编号。
    listen_serial: u64,
    /// 每一路交过几句（[`bridge::Heard::seq`]）。
    heard_seq: BTreeMap<String, u64>,
    /// 玩家按着呼叫键 / 说话键（[`FakeHost::set_player_talking`]）。
    player_talking: bool,
    /// 玩家中途关了插件（[`FakeHost::disable`]）。
    disabled: bool,
}

/// 插件经桥碰桌面的一下（[`FakeHost::desktop`]）。假宿主只记下来，不真的打开、不真的切前台。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Desktop {
    /// `kotone/desktop.open`：打开的命令。
    Open(String),
    /// `kotone/window.focus`：切到前台的窗口。
    Focus(u64),
}

/// 状态快照的上限（和 Kotone 一样）。
const STATE_MAX_BYTES: usize = 256 * 1024;

struct Shared {
    manifest: Manifest,
    fake: Fake,
    recorded: Mutex<Recorded>,
    seq: AtomicU64,
    /// 正在进行的工具调用（[`FakeHost::call_tool`]）有几个：打开程序、切前台只在有一个在进行时放行，和 Kotone 一样。
    tool_calls: AtomicUsize,
    /// 正在进行的工具调用调的是哪几个工具（同名的调几次记几次）：发到游戏聊天看它们里有没有副作用标了 `input` 的
    /// （[`Fake::input_tools`]），和 Kotone 一样。
    tools_in_call: Mutex<Vec<String>>,
    /// 工具调用里发出去、还没用的提权票据（`kotone/elevated.ticket`），和 Kotone 一样（`crate::elevation_tickets`）。
    elevation_tickets: crate::elevation_tickets::Tickets,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Recorded> {
        self.recorded.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 写进去之前查：对象、不超过 256 KB、合清单 `[state]` 的 Schema（和真宿主一样）。
    fn check_state(&self, value: Value) -> Result<Value, ErrorData> {
        let Some(declared) = &self.manifest.state else {
            return Err(refuse(
                ErrorKind::NotDeclared,
                "清单里没有 [state]，不能写状态",
            ));
        };
        if !value.is_object() {
            return Err(refuse(ErrorKind::InvalidParams, "状态要是一个 JSON 对象"));
        }
        let size = serde_json::to_vec(&value).map_or(usize::MAX, |b| b.len());
        if size > STATE_MAX_BYTES {
            return Err(refuse(
                ErrorKind::TooLarge,
                format!("状态 {size} 字节，超过了上限 {STATE_MAX_BYTES} 字节"),
            ));
        }
        if let Err(why) = crate::json_schema::validate(&declared.schema, &value) {
            return Err(refuse(
                ErrorKind::Schema,
                format!("状态不合清单 [state] 的 Schema：{why}"),
            ));
        }
        Ok(value)
    }
}

/// 观察项结果的键（宿主写的，插件不能写；和真宿主一样）。
const WATCHES: &str = "watches";

/// 按需的定时任务（和真宿主一样）：睡到窗口到点，把待写槽里的写进去；查不过的记进日志（[`FakeHost::logs`]，`warning`）。
async fn flush_state_at(shared: Arc<Shared>, mut at: std::time::Instant) {
    loop {
        tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
        let mut recorded = shared.lock();
        match recorded.state_writes.due(
            0,
            std::time::Instant::now(),
            bridge::STATE_WRITES_PER_SECOND,
        ) {
            Due::Nothing => return,
            Due::Wait(next) => at = next,
            Due::Write(value) => {
                match shared.check_state(value) {
                    Ok(value) => recorded.state = Some(value),
                    Err(error) => recorded.logs.push(Logged {
                        level: "warning".into(),
                        message: format!(
                            "Kotone：合并后到点写进去的状态没写成（之前写进去的不变）：{}",
                            error.message
                        ),
                    }),
                }
                return;
            }
        }
    }
}

fn refuse(kind: ErrorKind, message: impl Into<String>) -> ErrorData {
    ErrorData::new(ErrorCode(kind.code()), message.into(), Some(kind.data()))
}

fn params<T: DeserializeOwned>(request: &CustomRequest) -> Result<T, ErrorData> {
    serde_json::from_value(request.params.clone().unwrap_or_else(|| json!({})))
        .map_err(|e| refuse(ErrorKind::InvalidParams, format!("参数不对：{e}")))
}

fn reply(value: impl serde::Serialize) -> Result<CustomResult, ErrorData> {
    serde_json::to_value(value)
        .map(CustomResult::new)
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))
}

fn empty() -> Result<CustomResult, ErrorData> {
    Ok(CustomResult::new(json!({})))
}

/// 假宿主收插件请求的那一侧。
#[derive(Clone)]
struct FakeClient {
    shared: Arc<Shared>,
    info: ClientConfig,
}

impl FakeClient {
    fn id(&self) -> &str {
        &self.shared.manifest.id
    }

    fn emit(&self, request: &CustomRequest) -> Result<CustomResult, ErrorData> {
        let p: EmitParams = params(request)?;
        if !p
            .event
            .strip_prefix(self.id())
            .is_some_and(|rest| rest.starts_with('.'))
        {
            return Err(refuse(
                ErrorKind::NotYours,
                format!("事件只能是自己的（{}）", self.id()),
            ));
        }
        let Some(declared) = self.shared.manifest.event(&p.event) else {
            return Err(refuse(
                ErrorKind::NotDeclared,
                format!("事件 {} 没在清单 [[events]] 里登记", p.event),
            ));
        };
        if let Some(off) = declared
            .needs
            .iter()
            .find(|s| self.shared.fake.sources_off.contains(s))
        {
            return Err(refuse(
                ErrorKind::SourceOff,
                format!("数据开关 {off} 关着，事件 {} 不发", p.event),
            ));
        }
        if let Err(why) = crate::json_schema::validate(&declared.schema, &p.data) {
            return Err(refuse(
                ErrorKind::Schema,
                format!("事件 {} 的数据不合清单里的 Schema：{why}", p.event),
            ));
        }
        {
            // 每秒最多 20 件（和总线一样：从这一秒的第一件起算 1 秒）
            let mut recorded = self.shared.lock();
            let now = std::time::Instant::now();
            let window = recorded.window.get_or_insert((now, 0));
            if now.duration_since(window.0) >= Duration::from_secs(1) {
                *window = (now, 0);
            }
            window.1 += 1;
            if window.1 > bridge::EVENTS_PER_SECOND {
                return Err(refuse(
                    ErrorKind::RateLimited,
                    format!("每秒最多发 {} 件事，这件丢了", bridge::EVENTS_PER_SECOND),
                ));
            }
        }
        let seq = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut recorded = self.shared.lock();
        let state = recorded.state.clone();
        recorded.states_at_events.push(state);
        recorded.events.push(Emitted {
            event: p.event,
            data: p.data,
            game: p.game,
            match_id: p.match_id,
            game_time: p.game_time,
        });
        drop(recorded);
        reply(EmitResult {
            id: format!("evt_fake_{seq}"),
            seq,
        })
    }

    fn write_state(
        &self,
        namespace: Option<&str>,
        write: Write,
    ) -> Result<CustomResult, ErrorData> {
        if namespace.is_some_and(|ns| ns != self.id()) {
            return Err(refuse(
                ErrorKind::NotYours,
                format!("状态的命名空间只能是自己的（{}）", self.id()),
            ));
        }
        if self.shared.manifest.state.is_none() {
            return Err(refuse(
                ErrorKind::NotDeclared,
                "清单里没有 [state]，不能写状态",
            ));
        }
        let (Write::Put(value) | Write::Patch(value)) = &write;
        if !value.is_object() {
            return Err(refuse(
                ErrorKind::InvalidParams,
                "状态要是一个 JSON 对象（patch 也是）",
            ));
        }
        if value.get(WATCHES).is_some() {
            return Err(refuse(
                ErrorKind::NotYours,
                "watches 是 Kotone 写观察项结果的地方，插件不能写",
            ));
        }
        let mut recorded = self.shared.lock();
        let Recorded {
            state,
            state_writes,
            ..
        } = &mut *recorded;
        // 每秒最多直接写 10 次，超了照样回 ok、只留最新一帧，到点写进去（和真宿主一样）
        match state_writes.offer(
            0,
            std::time::Instant::now(),
            bridge::STATE_WRITES_PER_SECOND,
            || state.clone(),
            write,
        ) {
            Offer::Now(value) => {
                let value = self.shared.check_state(value)?;
                recorded.state = Some(value);
                empty()
            }
            Offer::Later { at, schedule } => {
                drop(recorded);
                if schedule {
                    tokio::spawn(flush_state_at(self.shared.clone(), at));
                }
                empty()
            }
        }
    }

    fn needs(&self, kind: ResourceKind, what: &str) -> Result<(), ErrorData> {
        if self
            .shared
            .manifest
            .resources
            .iter()
            .any(|r| r.kind == kind)
        {
            return Ok(());
        }
        Err(refuse(
            ErrorKind::NotDeclared,
            format!(
                "{what}要在清单 [[resources]] 里声明 kind = \"{}\"",
                kind.as_str()
            ),
        ))
    }

    /// 这一次的令牌对不对（是正在进行的那一次）。对了就记下用了什么。不先拿锁的回调借按键、打字时照 Kotone 的规矩拿那一把
    /// 假输入锁：别的回调拿着就排队（最多 [`Fake::lock_wait`]，排不上回 `unavailable`“键盘被占着”）；按下的键没松完一直拿着，
    /// 松完放；没拿着锁时松开键不拿锁。
    async fn lend(&self, token: &str, lent: Lent) -> Result<(), ErrorData> {
        let start = std::time::Instant::now();
        while !self.try_lend(token, &lent)? {
            if start.elapsed() >= self.shared.fake.lock_wait {
                return Err(refuse(
                    ErrorKind::Unavailable,
                    format!(
                        "{KEYBOARD_BUSY}：等了 {} 秒还没轮到，这次没按",
                        start.elapsed().as_secs().max(1)
                    ),
                ));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(())
    }

    /// [`Self::lend`] 的一次：令牌不对回 `not_here`；要拿的锁在别的回调手里回 `Ok(false)`（接着排）；借成了记下来回 `Ok(true)`。
    fn try_lend(&self, token: &str, lent: &Lent) -> Result<bool, ErrorData> {
        let mut recorded = self.shared.lock();
        let lock = recorded.lock.clone();
        let Some(callback) = recorded.callbacks.iter_mut().find(|c| c.token == token) else {
            return Err(refuse(
                ErrorKind::NotHere,
                "按键、打字这些只在入口回调这一次调用期间能用：令牌不对，或者这一次已经结束、超时、被停下了",
            ));
        };
        let wants_lock = match lent {
            Lent::Key {
                action: KeyAction::Up,
                ..
            } => !callback.whole && lock.as_deref() == Some(token),
            Lent::Key { .. } | Lent::Type { .. } => !callback.whole,
            _ => false,
        };
        if wants_lock && lock.as_deref().is_some_and(|holder| holder != token) {
            return Ok(false);
        }
        if let Lent::Key { keys, action } = lent {
            match action {
                KeyAction::Down => callback.down.push(keys.clone()),
                KeyAction::Up => callback.down.retain(|k| k != keys),
                KeyAction::Press => {}
            }
        }
        let (whole, holding) = (callback.whole, !callback.down.is_empty());
        // 不先拿锁的：按着的键没松完就一直拿着，松完放
        if !whole {
            if holding {
                recorded.lock = Some(token.to_string());
            } else if lock.as_deref() == Some(token) {
                recorded.lock = None;
            }
        }
        recorded.lent.push(lent.clone());
        Ok(true)
    }

    async fn dispatch(&self, request: CustomRequest) -> Result<CustomResult, ErrorData> {
        let fake = &self.shared.fake;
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
                let p: bridge::StateGetParams = params(&request)?;
                let declared_dep = self
                    .shared
                    .manifest
                    .uses
                    .iter()
                    .chain(&self.shared.manifest.requires)
                    .any(|id| id == &p.namespace);
                let is_shared =
                    p.namespace == "kotone" || p.namespace == "game-library" || declared_dep;
                if p.namespace != self.shared.manifest.id && !is_shared {
                    return Err(refuse(ErrorKind::NotYours, "只能读自己的状态或 kotone"));
                }
                if is_shared && !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "读取 kotone 共享状态只给内置插件",
                    ));
                }
                let value = if p.namespace == "kotone" {
                    fake.kotone_state.clone().unwrap_or(Value::Null)
                } else if p.namespace == self.shared.manifest.id {
                    self.shared.lock().state.clone().unwrap_or(Value::Null)
                } else {
                    fake.states
                        .get(&p.namespace)
                        .cloned()
                        .unwrap_or(Value::Null)
                };
                reply(value)
            }
            method::SOURCE_ENABLED => {
                let p: crate::bridge::SourceEnabledParams = params(&request)?;
                if !self
                    .shared
                    .manifest
                    .sources
                    .iter()
                    .any(|s| s.id == p.source)
                {
                    return Err(refuse(ErrorKind::NotDeclared, "未声明的数据源"));
                }
                reply(!self.shared.fake.sources_off.contains(&p.source))
            }
            method::SOURCE_STATUS => {
                let p: SourceStatusParams = params(&request)?;
                if !self
                    .shared
                    .manifest
                    .sources
                    .iter()
                    .any(|s| s.id == p.source)
                {
                    return Err(refuse(
                        ErrorKind::NotDeclared,
                        format!("数据源 {} 没在清单 [[sources]] 里", p.source),
                    ));
                }
                let mut recorded = self.shared.lock();
                if !p.available {
                    // 数据源不可用：旧状态不能当真（插件标准 5.1）；待写的那份也丢掉
                    recorded.state = None;
                    recorded.state_writes.drop_pending();
                }
                recorded
                    .sources
                    .insert(p.source, (p.available, p.reason.filter(|r| !r.is_empty())));
                empty()
            }
            method::SETTINGS_GET => {
                let Some(declared) = &self.shared.manifest.settings else {
                    return Err(refuse(ErrorKind::NotDeclared, "清单里没有 [settings]"));
                };
                let stored = self.shared.lock().settings.clone();
                reply(bridge::SettingsValues {
                    version: declared.version,
                    values: crate::validate::effective_values(&declared.fields, &stored),
                })
            }
            method::SETTINGS_INVALID => {
                let p: bridge::SettingsInvalidParams = params(&request)?;
                let secret = self.shared.manifest.settings.as_ref().is_some_and(|s| {
                    s.fields
                        .iter()
                        .any(|f| f.id == p.field && f.kind == crate::FieldKind::Secret)
                });
                if !secret {
                    return Err(refuse(
                        ErrorKind::NotDeclared,
                        format!("{} 不是清单 [settings] 里的 secret 字段", p.field),
                    ));
                }
                self.shared.lock().invalid.insert(p.field, p.reason);
                empty()
            }
            // 改自己的设置、去掉“玩家开的”（第 4 步 4a）：和 Kotone 一样只给内置插件；改设置只在工具调用里
            method::SETTINGS_UPDATE => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "改自己的设置这一版只给 Kotone 自己带的插件（第三方插件的设置由玩家在插件页改）",
                    ));
                }
                if self.shared.tool_calls.load(Ordering::SeqCst) == 0 {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "改自己的设置只能在工具调用里（插件自己的后台循环里不行）",
                    ));
                }
                let Some(declared) = self
                    .shared
                    .manifest
                    .settings
                    .as_ref()
                    .filter(|s| !s.fields.is_empty())
                else {
                    return Err(refuse(ErrorKind::NotDeclared, "清单里没有 [settings]"));
                };
                let p: bridge::SettingsUpdateParams = params(&request)?;
                for (short, value) in &p.values {
                    let field = declared.fields.iter().find(|f| f.id == *short);
                    match field {
                        Some(f) if f.kind != crate::FieldKind::Secret => {
                            if !value.is_null() {
                                crate::validate::value_fits(f, value)
                                    .map_err(|why| refuse(ErrorKind::InvalidParams, why))?;
                            }
                        }
                        _ => {
                            return Err(refuse(
                                ErrorKind::InvalidParams,
                                format!("没有设置 {short}（secret 用 secret.set）"),
                            ))
                        }
                    }
                }
                let mut recorded = self.shared.lock();
                for (short, value) in p.values {
                    if value.is_null() {
                        recorded.settings.remove(&short);
                    } else {
                        recorded.settings.insert(short, value);
                    }
                }
                // 和 Kotone 同一条规矩：存着的格式还没迁成的照旧的版本号存
                recorded.settings_version =
                    bridge::settings_update_version(recorded.settings_version, declared.version);
                empty()
            }
            method::PLAYER_STARTED_CLEAR => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "“玩家开的”这一版只给 Kotone 自己带的插件",
                    ));
                }
                let p: bridge::PlayerStartedClearParams = params(&request)?;
                let key = bridge::player_started_key(&p.key)
                    .ok_or_else(|| refuse(ErrorKind::InvalidParams, "key 不能是空的、不能太长"))?;
                self.shared.lock().player_started.remove(key);
                empty()
            }
            method::SECRET_GET | method::SECRET_SET => {
                let name = if request.method == method::SECRET_GET {
                    params::<SecretName>(&request)?.name
                } else {
                    params::<SecretSetParams>(&request)?.name
                };
                if name.contains(':') || name.contains('.') {
                    return Err(refuse(ErrorKind::NotYours, "凭据只能是自己的"));
                }
                if !bridge::valid_secret_name(&name) {
                    return Err(refuse(ErrorKind::InvalidParams, "凭据名要是短名"));
                }
                if request.method == method::SECRET_GET {
                    let value = self.shared.lock().secrets.get(&name).cloned();
                    reply(SecretValue { value })
                } else {
                    let p: SecretSetParams = params(&request)?;
                    let mut recorded = self.shared.lock();
                    match p.value {
                        Some(value) => {
                            recorded.invalid.remove(&name);
                            recorded.secrets.insert(name, value)
                        }
                        None => recorded.secrets.remove(&name),
                    };
                    empty()
                }
            }
            // 下载、登录小窗、截图识字：参数照真宿主查，查过了回“这里做不了”
            method::DOWNLOAD => {
                let p: DownloadParams = params(&request)?;
                if !p.url.to_ascii_lowercase().starts_with("https://") {
                    return Err(refuse(ErrorKind::InvalidParams, "只下 https:// 的地址"));
                }
                let Some(parts) = bridge::split_download_dest(&p.dest) else {
                    return Err(refuse(
                        ErrorKind::NotYours,
                        "dest 要是 data/… 或 cache/…（插件自己的目录），不能有 ..",
                    ));
                };
                if !fake.download_delay.is_zero() {
                    tokio::time::sleep(fake.download_delay).await;
                }
                let (Some(bytes), Some(dirs)) = (fake.downloads.get(&p.url), fake.dirs.as_ref())
                else {
                    return Err(refuse(ErrorKind::Unavailable, "假宿主不下载"));
                };
                let mut path = std::path::PathBuf::from(if parts[0] == "data" {
                    &dirs.data
                } else {
                    &dirs.cache
                });
                path.extend(&parts[1..]);
                let written = path
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&path, bytes));
                match written {
                    Ok(()) => reply(DownloadResult {
                        path: path.to_string_lossy().into_owned(),
                    }),
                    Err(e) => Err(refuse(ErrorKind::Unavailable, format!("写不进去：{e}"))),
                }
            }
            method::WEB_WINDOW_OPEN => {
                let p: WebWindowOpenParams = params(&request)?;
                if !p.url.to_ascii_lowercase().starts_with("https://") {
                    return Err(refuse(ErrorKind::InvalidParams, "只开 https:// 的地址"));
                }
                Err(refuse(ErrorKind::Unavailable, "假宿主没有登录小窗"))
            }
            method::WEB_WINDOW_COOKIES => {
                let _: WebWindowCookiesParams = params(&request)?;
                Err(refuse(ErrorKind::Unavailable, "假宿主没有登录小窗"))
            }
            method::SCREEN_OCR => {
                let p: ScreenOcrParams = params(&request)?;
                if p.process.trim().is_empty()
                    || p.region.iter().any(|v| !(0.0..=1.0).contains(v))
                    || p.region[2] <= 0.0
                    || p.region[3] <= 0.0
                {
                    return Err(refuse(
                        ErrorKind::InvalidParams,
                        "要写进程名；region 是 [x, y, w, h]，都在 0 到 1 之间，宽高大于 0",
                    ));
                }
                Err(refuse(ErrorKind::Unavailable, "假宿主没有截图识字"))
            }
            // 打开程序、切前台（第 4 步 ADR 069 第 1 期）：和 Kotone 一样只给内置插件、只在工具调用里；假宿主只记下来
            method::DESKTOP_OPEN | method::WINDOW_FOCUS => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "打开程序、切前台这一版只给 Kotone 自己带的插件",
                    ));
                }
                if self.shared.tool_calls.load(Ordering::SeqCst) == 0 {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "打开程序、切前台只能在工具调用里做（插件自己的后台循环里不行）",
                    ));
                }
                let done = if request.method == method::DESKTOP_OPEN {
                    let p: DesktopOpenParams = params(&request)?;
                    if p.command.trim().is_empty() {
                        return Err(refuse(ErrorKind::InvalidParams, "command 不能是空的"));
                    }
                    Desktop::Open(p.command.trim().to_string())
                } else {
                    let p: WindowFocusParams = params(&request)?;
                    Desktop::Focus(p.window)
                };
                self.shared.lock().desktop.push(done);
                empty()
            }
            // 允不允许自动化输入（第 4 步 5a）：和 Kotone 一样只给内置插件、只在工具调用里；照 Fake::input_blocked 回
            method::GAME_INPUT_ALLOWED => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "允不允许自动化输入这一版只给 Kotone 自己带的插件查",
                    ));
                }
                if self.shared.tool_calls.load(Ordering::SeqCst) == 0 {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "允不允许自动化输入只能在工具调用里查（插件自己的后台循环里不行）",
                    ));
                }
                let p: GameInputAllowedParams = params(&request)?;
                let processes = bridge::game_input_processes(&p.processes)
                    .map_err(|why| refuse(ErrorKind::InvalidParams, &why))?;
                let blocked = fake.input_blocked.iter().find(|(_, _, exes)| {
                    exes.iter()
                        .any(|e| processes.iter().any(|p| p.eq_ignore_ascii_case(e)))
                });
                reply(GameInputAllowed {
                    allowed: blocked.is_none(),
                    game: blocked.map(|(id, name, _)| GameRef {
                        id: id.clone(),
                        name: name.clone(),
                    }),
                })
            }
            // 现在的声音合成得出 PCM 没有（第 4 步 ADR 068）：谁都能问
            method::VOICE_STATUS => reply(VoiceStatus {
                can_synthesize: fake.can_synthesize,
            }),
            // 以管理员身份运行程序（第 4 步 ADR 068）：和 Kotone 一样只给内置插件、只在工具调用里或者带着工具调用里拿的提权票据
            // （一次性、有时限，3b 审查 2）、只能是自己目录里的 .exe；假宿主不真的运行、不弹 UAC，只记下来，回 Fake::elevated
            method::ELEVATED_RUN | method::ELEVATED_TICKET => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "以管理员身份运行程序只给 Kotone 自己带的插件（插件进程一律降权，ADR 065）",
                    ));
                }
                let in_call = self.shared.tool_calls.load(Ordering::SeqCst) > 0;
                if request.method == method::ELEVATED_TICKET {
                    if !in_call {
                        return Err(refuse(
                            ErrorKind::Denied,
                            "提权票据只在工具调用里发（插件自己的后台循环里不行）",
                        ));
                    }
                    return reply(ElevatedTicket {
                        ticket: self.shared.elevation_tickets.issue(),
                        expires_in_ms: bridge::ELEVATED_TICKET_TTL.as_millis() as u64,
                    });
                }
                let p: ElevatedRunParams = params(&request)?;
                match &p.ticket {
                    Some(ticket) if !self.shared.elevation_tickets.take(ticket) => {
                        return Err(refuse(
                            ErrorKind::Denied,
                            "提权票据不认（不是这个插件的、用过了或者过期了）",
                        ));
                    }
                    Some(_) => {}
                    None if !in_call => {
                        return Err(refuse(
                            ErrorKind::Denied,
                            "以管理员身份运行程序只能在工具调用里（插件自己的后台循环里不行；工具先回的后台任务带上工具调用里拿的提权票据）",
                        ));
                    }
                    None => {}
                }
                let exe = p.program.to_ascii_lowercase().ends_with(".exe");
                if bridge::split_download_dest(&p.program).is_none() || !exe {
                    return Err(refuse(
                        ErrorKind::NotYours,
                        "program 要是 data/… 或 cache/… 里的一个 .exe，不能有 ..",
                    ));
                }
                self.shared
                    .lock()
                    .elevated
                    .push((p.program.clone(), p.args.clone()));
                match &fake.elevated {
                    Ok(code) => reply(ElevatedRunResult { exit_code: *code }),
                    Err(why) => Err(refuse(ErrorKind::Unavailable, why.clone())),
                }
            }
            // 伙伴的模型（第 4 步 ADR 070 第 1 期）：和 Kotone 一样只给内置插件、只在工具调用里；回 Fake::model 设好的
            method::MODEL_CHAT | method::MODEL_STATUS => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "用伙伴的模型这一版只给 Kotone 自己带的插件",
                    ));
                }
                if self.shared.tool_calls.load(Ordering::SeqCst) == 0 {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "用伙伴的模型只能在工具调用里（插件自己的后台循环里不行）",
                    ));
                }
                const NO_KEY: &str = "假宿主没有选连接、没有 Key";
                if request.method == method::MODEL_STATUS {
                    return reply(match &fake.model {
                        Some(_) => ModelStatus {
                            ready: true,
                            reason: None,
                        },
                        None => ModelStatus {
                            ready: false,
                            reason: Some(NO_KEY.into()),
                        },
                    });
                }
                let p: ModelChatParams = params(&request)?;
                if let Some(why) = bridge::model_params_problem(&p) {
                    return Err(refuse(ErrorKind::InvalidParams, why));
                }
                let input = p
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "user")
                    .map(|m| m.content.clone())
                    .unwrap_or_default();
                self.shared.lock().model_calls.push(p);
                match &fake.model {
                    None => Err(refuse(ErrorKind::Unavailable, NO_KEY)),
                    Some(Err(why)) => Err(refuse(ErrorKind::Unavailable, why.clone())),
                    Some(Ok(answer)) => reply(ModelReply {
                        text: answer.replace("{input}", &input),
                    }),
                }
            }
            // 读当前前台窗口（只给内置插件，随时可调）
            method::WINDOW_FOREGROUND => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "读当前前台窗口这一版只给 Kotone 自己带的插件",
                    ));
                }
                let result = self
                    .shared
                    .lock()
                    .foreground_window
                    .clone()
                    .or_else(|| fake.foreground_window.clone())
                    .unwrap_or_else(|| {
                        let process = fake.foreground.clone();
                        let is_desktop = process.as_deref().is_some_and(|p| {
                            p.is_empty() || p.eq_ignore_ascii_case("explorer.exe")
                        });
                        ForegroundWindowResult {
                            handle: process.as_ref().map(|_| 1),
                            process,
                            title: None,
                            is_kotone: false,
                            is_desktop,
                        }
                    });
                reply(result)
            }
            // 推送热词（只给内置插件，随时可调）
            method::HEARING_SET_HOTWORDS => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "推送热词这一版只给 Kotone 自己带的插件",
                    ));
                }
                let p: SetHotwordsParams = params(&request)?;
                let cleaned = bridge::clean_hotwords(p.words);
                let count = cleaned.len();
                self.shared.lock().hotwords.push(cleaned);
                reply(SetHotwordsResult {
                    supported: fake.hotwords_supported,
                    count,
                })
            }
            // 纯净 OS 按键/粘贴发聊天原语（只给内置插件且只在副作用标了 `input` 的工具调用里）
            method::INPUT_SEND_CHAT => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "发送聊天按键序列这一版只给 Kotone 自己带的插件",
                    ));
                }
                if self.shared.tool_calls.load(Ordering::SeqCst) == 0 {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "发送聊天按键序列只能在工具调用里（插件自己的后台循环里不行）",
                    ));
                }
                let typing = self
                    .shared
                    .tools_in_call
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .iter()
                    .any(|tool| fake.input_tools.contains(tool));
                if !typing {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "发送聊天按键序列只能在副作用标了 input 的工具调用里",
                    ));
                }
                let p: SendChatSequenceParams = params(&request)?;
                if let Some(why) = bridge::send_chat_sequence_problem(&p) {
                    return Err(refuse(ErrorKind::InvalidParams, why));
                }
                let total = p.lines.len();
                let window = p.restore_window.or_else(|| {
                    self.shared
                        .lock()
                        .foreground_window
                        .as_ref()
                        .and_then(|f| f.handle)
                        .or_else(|| fake.foreground_window.as_ref().and_then(|f| f.handle))
                });
                self.shared.lock().send_chat_calls.push(p);
                reply(match &fake.send_chat_fails {
                    Some(reason) => SendChatSequenceResult {
                        ok: false,
                        sent_lines: 0,
                        window,
                        reason: Some(reason.clone()),
                    },
                    None => SendChatSequenceResult {
                        ok: true,
                        sent_lines: total,
                        window,
                        reason: None,
                    },
                })
            }
            // 发到游戏聊天（第 4 步 ADR 070 第 2 期）：和 Kotone 一样只给内置插件、只在工具调用里；不真的按键
            method::GAME_CHAT_SEND => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "发到游戏聊天这一版只给 Kotone 自己带的插件",
                    ));
                }
                if self.shared.tool_calls.load(Ordering::SeqCst) == 0 {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "发到游戏聊天只能在工具调用里（插件自己的后台循环里不行）",
                    ));
                }
                // 和 Kotone 一样（`host::connection` 的 `game_chat`）：正在调的工具里要有副作用标了 `input` 的
                let typing = self
                    .shared
                    .tools_in_call
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .iter()
                    .any(|tool| fake.input_tools.contains(tool));
                if !typing {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "发到游戏聊天只能在副作用标了 input 的工具调用里",
                    ));
                }
                let p: GameChatSendParams = params(&request)?;
                let chars = p.text.trim().chars().count();
                if chars == 0 || chars > bridge::MAX_GAME_CHAT_CHARS {
                    return Err(refuse(ErrorKind::InvalidParams, "text 要有 1 到 1000 个字"));
                }
                let channel = p.channel.clone().unwrap_or_else(|| "team".into());
                self.shared.lock().game_chat_calls.push(p);
                reply(match &fake.game_chat_fails {
                    Some(reason) => json!({ "ok": false, "reason": reason }),
                    None => json!({
                        "ok": true,
                        "game": { "id": "fake", "name": "假游戏" },
                        "channel": { "id": channel, "name": channel },
                    }),
                })
            }
            method::WEB_WINDOW_STATE => reply(WebWindowState { is_open: false }),
            method::WEB_WINDOW_CLOSE => empty(),
            method::OCR_LOCAL => reply(LocalOcr::Failed {
                reason: "假宿主没有本地文字识别".into(),
            }),
            // 下载本地文字识别模型（第 4 步 8c）：和 Kotone 一样只给内置插件、插件开着；不用在工具调用里
            method::OCR_DOWNLOAD_LOCAL => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "下载本地文字识别模型这一版只给 Kotone 自己带的插件",
                    ));
                }
                if fake.plugin_off {
                    return Err(refuse(ErrorKind::Denied, "插件被玩家关了"));
                }
                if let Some(why) = &fake.read_denied {
                    return Err(refuse(ErrorKind::Denied, why));
                }
                if fake.model_download_busy {
                    return Err(refuse(
                        ErrorKind::Busy,
                        "现在有别的模型正在下载（同一时间只下一个）：等它下完再试",
                    ));
                }
                self.shared.lock().ocr_downloads += 1;
                if !fake.download_delay.is_zero() {
                    tokio::time::sleep(fake.download_delay).await;
                }
                match &fake.local_ocr_download {
                    Ok(()) => reply(LocalOcr::Ready {
                        model: "fake-ocr".into(),
                        name: "假的本地识别".into(),
                    }),
                    Err(why) => Err(refuse(
                        ErrorKind::Unavailable,
                        format!("本地文字识别模型没下成：{why}"),
                    )),
                }
            }
            method::COMPANION_AUDIBLE => {
                self.needs(ResourceKind::Speaker, "伙伴在不在出声（共用扬声器）")?;
                let now = self.shared.lock().companion_audible;
                reply(CompanionAudible {
                    audible: now.unwrap_or(fake.companion_audible),
                })
            }
            // 听（第 4 步 6a）：和 Kotone 一样只给内置插件、只在工具调用里；参数同一份规矩；声明了资源；插件开着、权限表让
            method::LISTEN_START => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "听程序的声音、听麦克风这一版只给 Kotone 自己带的插件（录别的程序、玩家的麦克风是隐私）",
                    ));
                }
                if self.shared.tool_calls.load(Ordering::SeqCst) == 0 {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "开始听只能在工具调用里（插件自己的后台循环里不行）",
                    ));
                }
                let p: bridge::ListenStartParams = params(&request)?;
                let p = bridge::listen_params(&p)
                    .map_err(|why| refuse(ErrorKind::InvalidParams, &why))?;
                // 和 Kotone 一样（`host::connection` 的 `listen_start`）：正在调的工具里要有副作用标了这一路的
                let marked = self
                    .shared
                    .tools_in_call
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .iter()
                    .any(|tool| fake.listen_tools.contains(&(tool.clone(), p.source)));
                if !marked {
                    return Err(refuse(
                        ErrorKind::Denied,
                        format!(
                            "开始听只能在副作用标了 {} 的工具调用里",
                            p.source.side_effect()
                        ),
                    ));
                }
                match p.source {
                    bridge::ListenSource::Speaker => {
                        self.needs(ResourceKind::Speaker, "听程序的声音")?
                    }
                    bridge::ListenSource::Mic => {
                        self.needs(ResourceKind::Microphone, "听麦克风")?
                    }
                }
                if fake.plugin_off || self.shared.lock().disabled {
                    return Err(refuse(ErrorKind::Denied, "插件被玩家关了"));
                }
                if let Some(why) = &fake.read_denied {
                    return Err(refuse(ErrorKind::Denied, why));
                }
                if let Some(why) = &fake.recognizer_missing {
                    return Err(refuse(ErrorKind::Unavailable, why));
                }
                let mut recorded = self.shared.lock();
                if recorded.listens.len() >= bridge::MAX_LISTEN_SESSIONS {
                    return Err(refuse(
                        ErrorKind::Denied,
                        format!("同时最多听 {} 路", bridge::MAX_LISTEN_SESSIONS),
                    ));
                }
                recorded.listen_serial += 1;
                let session = format!("{}-{}", p.source.as_str(), recorded.listen_serial);
                recorded
                    .listens
                    .insert(session.clone(), (p.source, p.apps.clone()));
                reply(bridge::ListenStarted {
                    session,
                    source: p.source,
                    apps: p.apps,
                    not_running: Vec::new(),
                    recognizer: fake.recognizer.0.clone(),
                    online: fake.recognizer.1,
                })
            }
            // 开始前识别用不用得了（第 4 步 6c）：和 Kotone 一样只给内置插件，随时能问
            method::LISTEN_STATUS => {
                if !fake.builtin {
                    return Err(refuse(
                        ErrorKind::Denied,
                        "听程序的声音、听麦克风这一版只给 Kotone 自己带的插件（录别的程序、玩家的麦克风是隐私）",
                    ));
                }
                reply(match &fake.recognizer_missing {
                    None => bridge::ListenStatus {
                        ready: true,
                        recognizer: Some(fake.recognizer.0.clone()),
                        online: fake.recognizer.1,
                        reason: None,
                    },
                    Some(why) => bridge::ListenStatus {
                        ready: false,
                        recognizer: None,
                        online: false,
                        reason: Some(why.clone()),
                    },
                })
            }
            method::LISTEN_STOP => {
                let p: bridge::ListenStopParams = params(&request)?;
                if self.shared.lock().listens.remove(&p.session).is_none() {
                    return Err(refuse(
                        ErrorKind::NotYours,
                        format!("没有 {} 这一路：只能停自己开的、还在听的", p.session),
                    ));
                }
                empty()
            }
            method::MICROPHONE_STATE => {
                self.needs(ResourceKind::Microphone, "麦克风在不在用")?;
                reply(MicrophoneState {
                    in_use: fake.microphone_in_use,
                })
            }
            method::INPUT_KEY => {
                let p: InputKeyParams = params(&request)?;
                if !bridge::key_known(&p.keys) {
                    return Err(refuse(
                        ErrorKind::InvalidParams,
                        format!("不认识的键 “{}”", p.keys),
                    ));
                }
                self.lend(
                    &p.token,
                    Lent::Key {
                        keys: p.keys,
                        action: p.action,
                    },
                )
                .await?;
                empty()
            }
            method::INPUT_TYPE => {
                let p: InputTypeParams = params(&request)?;
                if p.text.is_empty() || p.text.chars().count() > bridge::MAX_TYPE_CHARS {
                    return Err(refuse(
                        ErrorKind::InvalidParams,
                        format!("一次打 1–{} 个字", bridge::MAX_TYPE_CHARS),
                    ));
                }
                self.lend(&p.token, Lent::Type { text: p.text }).await?;
                empty()
            }
            method::INPUT_WAIT => {
                let p: InputWaitParams = params(&request)?;
                if p.ms > bridge::MAX_WAIT_MS {
                    return Err(refuse(
                        ErrorKind::InvalidParams,
                        format!("一次最多等 {} 毫秒", bridge::MAX_WAIT_MS),
                    ));
                }
                let token = p.token.clone();
                self.lend(&p.token, Lent::Wait { ms: p.ms }).await?;
                tokio::time::sleep(Duration::from_millis(p.ms)).await;
                // 等的时候这一次结束了（超时）
                let live = self
                    .shared
                    .lock()
                    .callbacks
                    .iter()
                    .any(|c| c.token == token);
                if live {
                    empty()
                } else {
                    Err(refuse(
                        ErrorKind::NotHere,
                        "等的时候这一次入口回调结束了（超时、被停下）",
                    ))
                }
            }
            method::INPUT_FOREGROUND => {
                let p: InputToken = params(&request)?;
                self.lend(&p.token, Lent::Foreground).await?;
                reply(Foreground {
                    process: fake.foreground.clone(),
                    is_kotone: false,
                })
            }
            method::VOICE_SYNTHESIZE => {
                let p: SynthesizeParams = params(&request)?;
                let allowed = if let Some(token) = p.token.as_deref() {
                    let mut recorded = self.shared.lock();
                    match recorded
                        .callbacks
                        .iter_mut()
                        .find(|c| c.token.as_str() == token)
                    {
                        Some(c)
                            if c.entry == crate::Entry::GameVoiceSay.as_str()
                                && c.say.as_deref() == Some(p.text.as_str()) =>
                        {
                            c.say = None;
                            true
                        }
                        _ => false,
                    }
                } else {
                    fake.builtin
                        && self.shared.tool_calls.load(Ordering::SeqCst) > 0
                        && self
                            .shared
                            .tools_in_call
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .iter()
                            .any(|tool| fake.synthesize_tools.contains(tool))
                };
                if !allowed {
                    return Err(refuse(
                        ErrorKind::NotHere,
                        "用她的声音合成只在支持语音的工具调用或入口回调里能用",
                    ));
                }
                self.shared
                    .lock()
                    .lent
                    .push(Lent::Synthesize { text: p.text });
                // 0.1 秒的静音
                let pcm: Vec<u8> = std::iter::repeat_n(0f32, 2400)
                    .flat_map(|s| s.to_le_bytes())
                    .collect();
                reply(Synthesized {
                    sample_rate: 24_000,
                    pcm: base64::engine::general_purpose::STANDARD.encode(pcm),
                })
            }
            other => Err(refuse(
                ErrorKind::MethodNotFound,
                format!("插件桥没有方法 {other}"),
            )),
        }
    }
}

impl ClientHandler for FakeClient {
    fn get_info(&self) -> ClientConfig {
        self.info.clone()
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        _context: RequestContext<RoleClient>,
    ) -> Result<CustomResult, ErrorData> {
        let name = request.method.clone();
        let outcome = self.dispatch(request).await;
        if let Err(error) = &outcome {
            let kind = ErrorKind::from_code(error.code.0).unwrap_or(ErrorKind::InvalidParams);
            self.shared.lock().refused.push((name, kind));
        }
        outcome
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        let value = serde_json::to_value(&request).unwrap_or_default();
        let message = value
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        self.shared.lock().asks.push(message);
        // 和 Kotone 一样（ADR 067）：问玩家是第一档——内置插件放行；第三方要玩家在弹窗里点过“好”
        if !self.shared.fake.builtin && !self.shared.fake.accepted {
            self.shared
                .lock()
                .refused
                .push(("elicitation/create".into(), ErrorKind::Denied));
            return Err(refuse(
                ErrorKind::Denied,
                "第三方插件问玩家要先在它的插件页弹出来的说明里点“好”",
            ));
        }
        let question = bridge::question_from_elicitation(&value).map_err(|why| {
            self.shared
                .lock()
                .refused
                .push(("elicitation/create".into(), ErrorKind::InvalidParams));
            ErrorData::invalid_params(why, None)
        })?;
        serde_json::from_value(question.answer(self.shared.fake.answer.as_deref()))
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))
    }

    /// 工具调用里插件报的进度（和 Kotone 一样，外壳拿它画悬浮窗）：记下 message。
    async fn on_progress(
        &self,
        params: ProgressNotificationParam,
        _context: rmcp::service::NotificationContext<RoleClient>,
    ) {
        if let Some(message) = params.message {
            self.shared.lock().progress.push(message);
        }
    }

    async fn on_logging_message(
        &self,
        params: LoggingMessageNotificationParam,
        _context: rmcp::service::NotificationContext<RoleClient>,
    ) {
        // 和 Kotone 一样只收 warning 以上
        if matches!(
            params.level,
            LoggingLevel::Debug | LoggingLevel::Info | LoggingLevel::Notice
        ) {
            return;
        }
        let level = serde_json::to_value(params.level)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        let message = match params.data {
            Value::String(text) => text,
            other => other.to_string(),
        };
        self.shared.lock().logs.push(Logged { level, message });
    }
}

/// 假宿主：装着一个插件（进程内）。用完 [`FakeHost::close`]。
pub struct FakeHost {
    shared: Arc<Shared>,
    peer: Peer<RoleClient>,
    running: tokio::sync::Mutex<Option<RunningService<RoleClient, FakeClient>>>,
    plugin: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    ct: CancellationToken,
    tokens: AtomicU64,
}

impl FakeHost {
    /// 装上插件（默认设定）。
    pub async fn start(server: PluginServer) -> Result<Self, String> {
        Self::start_with(server, Fake::default()).await
    }

    /// 装上插件。清单有 ✗ 的、注册的工具和清单对不上的，装不上。
    pub async fn start_with(server: PluginServer, fake: Fake) -> Result<Self, String> {
        let manifest = server.manifest().clone();
        let problems: Vec<String> = manifest
            .validate(&crate::Rules {
                builtin: fake.builtin,
            })
            .into_iter()
            .filter(|p| p.is_error())
            .map(|p| format!("{}：{}", p.at, p.text))
            .collect();
        if !problems.is_empty() {
            return Err(format!("清单不对：{}", problems.join("；")));
        }
        server.check().map_err(|e| e.to_string())?;
        let dirs = fake.dirs.clone().unwrap_or_else(|| {
            let base = std::env::temp_dir()
                .join("kotone-fake-host")
                .join(&manifest.id);
            let text = |sub: &str| base.join(sub).to_string_lossy().into_owned();
            Dirs {
                data: text("data"),
                cache: text("cache"),
                logs: text("logs"),
            }
        });
        let migrate = manifest.settings.as_ref().and_then(|declared| {
            (fake.settings_version != 0 && fake.settings_version < declared.version).then_some(
                bridge::MigrateRange {
                    from: fake.settings_version,
                    to: declared.version,
                },
            )
        });
        let info = HostInfo {
            bridge_api: crate::BRIDGE_API,
            kotone: fake.kotone_version.clone(),
            plugin: manifest.id.clone(),
            dirs,
            settings_migrate: migrate,
        };
        let capabilities: ClientCapabilities = serde_json::from_value(json!({
            "elicitation": {"form": {}},
            "experimental": {bridge::CAPABILITY: info},
        }))
        .map_err(|e| e.to_string())?;
        let config = ClientConfig::new(
            capabilities,
            Implementation::new("kotone-fake-host", fake.kotone_version.clone()),
        )
        .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE);
        let secrets = fake.secrets.clone();
        let settings = fake.settings.clone();
        let settings_version = fake.settings_version;
        let shared = Arc::new(Shared {
            manifest,
            fake,
            recorded: Mutex::new(Recorded {
                secrets,
                settings,
                settings_version,
                ..Recorded::default()
            }),
            seq: AtomicU64::new(0),
            tool_calls: AtomicUsize::new(0),
            tools_in_call: Mutex::new(Vec::new()),
            elevation_tickets: Default::default(),
        });
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let plugin = tokio::spawn(async move {
            let (read, write) = tokio::io::split(server_io);
            let _ = server.serve(read, write).await;
        });
        let ct = CancellationToken::new();
        let (read, write) = tokio::io::split(client_io);
        let client = FakeClient {
            shared: shared.clone(),
            info: config,
        };
        let running = tokio::time::timeout(
            Duration::from_secs(10),
            client.serve_with_ct((read, write), ct.clone()),
        )
        .await
        .map_err(|_| "10 秒内没握手".to_string())?
        .map_err(|e| format!("握手失败：{e}"))?;
        let peer = running.peer().clone();
        // 和 Kotone 一样：只要 warning 以上
        if running
            .peer_info()
            .is_some_and(|info| info.capabilities.logging.is_some())
        {
            let _ = peer
                .send_request(ClientRequest::SetLevelRequest(SetLevelRequest::new(
                    SetLevelRequestParams::new(LoggingLevel::Warning),
                )))
                .await;
        }
        // 和 Kotone 一样：设置格式要迁的，握手以后先迁；迁完的按新清单查，放不进的丢掉；没迁成照旧
        if let (Some(range), Some(declared)) = (migrate, shared.manifest.settings.clone()) {
            let values = shared.lock().settings.clone();
            let params = bridge::MigrateParams {
                from: range.from,
                to: range.to,
                values,
            };
            let request = ClientRequest::CustomRequest(CustomRequest::new(
                bridge::host_method::SETTINGS_MIGRATE,
                Some(serde_json::to_value(params).unwrap_or_default()),
            ));
            let answer = tokio::time::timeout(shared.fake.tool_timeout, peer.send_request(request))
                .await
                .ok()
                .and_then(Result::ok);
            if let Some(ServerResult::CustomResult(custom)) = answer {
                if let Ok(result) = serde_json::from_value::<bridge::MigrateResult>(custom.0) {
                    let mut recorded = shared.lock();
                    recorded.settings = result
                        .values
                        .into_iter()
                        .filter(|(k, v)| {
                            declared.fields.iter().any(|f| {
                                f.id == *k
                                    && f.kind != crate::FieldKind::Secret
                                    && crate::validate::value_fits(f, v).is_ok()
                            })
                        })
                        .collect();
                    recorded.settings_version = range.to;
                }
            }
        }
        // 和 Kotone 一样：接上（迁完）以后给一份自带自动化开关的全量（收尾小修 11f）
        if let Some(switches) = shared.fake.automations.clone() {
            send_automations(&peer, switches).await;
        }
        Ok(Self {
            shared,
            peer,
            running: tokio::sync::Mutex::new(Some(running)),
            plugin: tokio::sync::Mutex::new(Some(plugin)),
            ct,
            tokens: AtomicU64::new(0),
        })
    }

    /// 装着的插件的清单。
    pub fn manifest(&self) -> &Manifest {
        &self.shared.manifest
    }

    /// 插件列的工具（MCP `tools/list` 原样）。
    pub async fn tools(&self) -> Result<Vec<Value>, String> {
        let tools = self
            .peer
            .list_all_tools()
            .await
            .map_err(|e| e.to_string())?;
        Ok(tools
            .into_iter()
            .map(|t| serde_json::to_value(t).unwrap_or_default())
            .collect())
    }

    /// 调一个工具（全名）。`Err` = 协议层面没调成（没有这个工具、插件断了）；插件自己说没做成是 `is_error`。
    pub async fn call_tool(&self, name: &str, args: Value) -> Result<ToolResult, String> {
        /// 一次工具调用在进行（结束、被取消时减一，调的工具从名单上划掉一次）。
        struct InFlight<'a>(&'a Shared, String);
        impl Drop for InFlight<'_> {
            fn drop(&mut self) {
                self.0.tool_calls.fetch_sub(1, Ordering::SeqCst);
                let mut tools = self
                    .0
                    .tools_in_call
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if let Some(at) = tools.iter().position(|t| *t == self.1) {
                    tools.remove(at);
                }
            }
        }
        self.shared.tool_calls.fetch_add(1, Ordering::SeqCst);
        self.shared
            .tools_in_call
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(name.to_string());
        let _in_flight = InFlight(&self.shared, name.to_string());
        let result = self
            .call(name, args, None, Timing::Tool)
            .await
            .map_err(|e| e.0)??;
        // 这一次声明的“玩家开的”记下来（假宿主不核对调用的来历：调工具的就当是玩家刚在页面上点的；来历的核对在外壳，见
        // [`FakeHost::player_started`]）
        self.shared
            .lock()
            .player_started
            .extend(result.player_started.iter().cloned());
        Ok(result)
    }

    async fn call(
        &self,
        name: &str,
        args: Value,
        meta: Option<Value>,
        timing: Timing,
    ) -> Result<Result<ToolResult, String>, CallFailed> {
        let mut params = CallToolRequestParams::new(name.to_string());
        match args {
            Value::Null => {}
            Value::Object(map) => params = params.with_arguments(map),
            _ => return Err(CallFailed("工具的参数要是一个 JSON 对象".into())),
        }
        let fake = &self.shared.fake;
        // 和 Kotone 一样：工具默认 10 秒、报进度从那时起重新算、总上限 60 秒（不先拿锁的入口回调也是）；整段拿锁的入口回调
        // 不报进度不延长，按持锁上限
        let hold = timing == Timing::EntryHold;
        let max = match timing {
            Timing::EntryTool { max } => max,
            _ => fake.tool_max,
        };
        let mut options = if hold {
            PeerRequestOptions::no_options()
        } else {
            PeerRequestOptions::with_timeout(fake.tool_timeout.min(max))
                .reset_timeout_on_progress()
                .with_max_total_timeout(max)
        };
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
            .map_err(|e| CallFailed(format!("插件断开了：{e}")))?;
        let id = handle.id.clone();
        let response = if hold {
            tokio::select! {
                response = handle.await_response() => response,
                _ = tokio::time::sleep(fake.method_hold) => {
                    let note = CancelledNotification::new(CancelledNotificationParam::new(
                        Some(id),
                        Some("入口回调超时".to_string()),
                    ));
                    let _ = self.peer.send_notification(note.into()).await;
                    return Ok(Err(TIMED_OUT.to_string()));
                }
            }
        } else {
            // 和 Kotone 一样（`host::connection::CancelOnDrop`）：调用方不等了（调用的 future 被丢掉）就给插件发
            // `notifications/cancelled`
            let mut guard = CancelOnDrop {
                peer: Some(self.peer.clone()),
                id,
            };
            let response = handle.await_response().await;
            guard.peer = None;
            response
        };
        let result = match response {
            Ok(ServerResult::CallToolResult(result)) => {
                serde_json::to_value(result).unwrap_or_default()
            }
            Ok(other) => {
                return Ok(Err(format!(
                    "插件回的不是工具结果：{}",
                    serde_json::to_value(other).unwrap_or_default()
                )))
            }
            // 不先拿锁的入口回调到了工具时限：和 Kotone 的回执同一句
            Err(rmcp::ServiceError::Timeout { .. })
                if matches!(timing, Timing::EntryTool { .. }) =>
            {
                return Ok(Err(TIMED_OUT.to_string()))
            }
            Err(rmcp::ServiceError::Timeout { timeout }) => {
                return Ok(Err(format!(
                    "插件的工具超过 {} 秒没回",
                    timeout.as_secs_f32()
                )))
            }
            Err(e) => return Ok(Err(e.to_string())),
        };
        let text = result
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
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // “玩家开的”：和 Kotone 一样只认内置插件、只认成功的；第三方写了不理
        let player_started = if fake.builtin && !is_error {
            bridge::player_started_in(&result)
        } else {
            Vec::new()
        };
        Ok(Ok(ToolResult {
            is_error,
            text,
            structured: result.get("structuredContent").cloned(),
            player_started,
        }))
    }

    /// 回调清单 `[[methods]]` 里登记的一个工具方法（`method` 是方法的全名，例如 `farm.chat_client`），像 Kotone 的入口那样：
    /// `_meta.kotone/entry` 带这一次的令牌、入口、游戏（清单 `games` 的第一个），这一次调用期间借出假原语。`game_chat.send`
    /// 先排假输入锁（排不上回 `Err("键盘被占着…")`）、持锁硬上限到了回 `Err("插件方法超时")`；`game_voice.say`、
    /// `game_chat.read` 不先拿锁，到了工具时限回 `Err("插件方法超时")`（都给插件发 `notifications/cancelled`）；这一次结束后
    /// 令牌作废，没松的键记一笔
    /// [`Lent::Released`]。`args` 是入口给工具的参数（`game_chat.send`：`{"text", "lines", "channel", "send"}`；
    /// `game_voice.say`：`{"text"}`）。
    pub async fn call_method(&self, method: &str, args: Value) -> Result<ToolResult, String> {
        let declared = self
            .shared
            .manifest
            .methods
            .iter()
            .find(|m| m.name == method)
            .ok_or_else(|| format!("清单 [[methods]] 里没有 {method}"))?;
        let tool = declared
            .tool
            .clone()
            .ok_or_else(|| format!("{method} 是按键数据，Kotone 照着按，不回调插件"))?;
        let entry = declared.entry.as_str().to_string();
        let game = declared.games.first().cloned();
        let whole = declared.entry.holds_lock_throughout();
        let n = self.tokens.fetch_add(1, Ordering::SeqCst) + 1;
        let token = format!("fake-{n}");
        let say = (entry == crate::Entry::GameVoiceSay.as_str())
            .then(|| args.get("text").and_then(Value::as_str).map(str::to_string))
            .flatten();
        // 整段拿锁的（发游戏聊天）先排那一把假输入锁（最多 `lock_wait`）；不先拿锁的直接回调
        let start = std::time::Instant::now();
        let callback = Callback {
            token: token.clone(),
            entry: entry.clone(),
            say,
            down: Vec::new(),
            whole,
        };
        // 不先拿锁的：同一个入口一个一个来，最多排一个工具默认时限，排掉的从总上限里扣（和 Kotone 一样）
        let mut waiting = Some(callback);
        while let Some(callback) = waiting.take() {
            waiting = self.try_enter(callback);
            if waiting.is_none() {
                break;
            }
            if whole && start.elapsed() >= self.shared.fake.lock_wait {
                return Err(format!(
                    "{KEYBOARD_BUSY}：等了 {} 秒还没轮到，这次没发",
                    start.elapsed().as_secs().max(1)
                ));
            }
            if !whole && start.elapsed() >= self.shared.fake.tool_timeout {
                return Err(TIMED_OUT.to_string());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let meta = json!({ bridge::ENTRY_META: EntryMeta { token: token.clone(), entry, game } });
        let timing = if whole {
            Timing::EntryHold
        } else {
            Timing::EntryTool {
                max: self.shared.fake.tool_max.saturating_sub(start.elapsed()),
            }
        };
        let outcome = self.call(&tool, args, Some(meta), timing).await;
        // 这一次结束：令牌作废，按着的键替它松开，再放锁
        {
            let mut recorded = self.shared.lock();
            if let Some(at) = recorded.callbacks.iter().position(|c| c.token == token) {
                let callback = recorded.callbacks.remove(at);
                for keys in callback.down {
                    recorded.lent.push(Lent::Released { keys });
                }
            }
            if recorded.lock.as_deref() == Some(token.as_str()) {
                recorded.lock = None;
            }
        }
        outcome.map_err(|e| e.0)?
    }

    /// 这一次回调开始：整段拿锁的要那一把假输入锁空着（拿上）；不先拿锁的要同一个入口没有正在进行的。轮不到时原样还回来
    /// （接着排）。
    fn try_enter(&self, callback: Callback) -> Option<Callback> {
        let mut recorded = self.shared.lock();
        if callback.whole {
            if recorded.lock.is_some() {
                return Some(callback);
            }
            recorded.lock = Some(callback.token.clone());
        } else if recorded
            .callbacks
            .iter()
            .any(|c| !c.whole && c.entry == callback.entry)
        {
            // 同一个入口正有一次在进行：等它完
            return Some(callback);
        }
        recorded.callbacks.push(callback);
        None
    }

    /// 读插件的一个资源（`ui://<id>/…` 页面、卡片；`kotone://manifest`）。
    pub async fn read_resource(&self, uri: &str) -> Result<Resource, String> {
        let params: rmcp::model::ReadResourceRequestParams =
            serde_json::from_value(json!({ "uri": uri })).map_err(|e| e.to_string())?;
        let read = self
            .peer
            .read_resource(params)
            .await
            .map_err(|e| e.to_string())?;
        let raw = serde_json::to_value(read).unwrap_or_default();
        let first = raw
            .pointer("/contents/0")
            .ok_or_else(|| format!("插件没给资源 {uri} 的内容"))?;
        Ok(Resource {
            uri: uri.to_string(),
            mime_type: first
                .get("mimeType")
                .and_then(Value::as_str)
                .map(str::to_string),
            text: first
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("资源 {uri} 不是文字"))?
                .to_string(),
            meta: first.get("_meta").cloned(),
        })
    }

    /// 读插件的一个页面素材（`ui://<id>/assets/<path>`，第 4 步 8c），照 Kotone 的规矩：插件要是内置的（[`Fake::builtin`]）、
    /// 清单写了 `[ui] assets = true`；路径、扩展名照 [`crate::assets`] 查过才问插件；回的要是 blob、类型和扩展名对得上、最多
    /// [`crate::assets::MAX_ASSET_BYTES`]。
    pub async fn read_asset(&self, path: &str) -> Result<crate::assets::Asset, String> {
        if !self.shared.fake.builtin {
            return Err("页面素材经桥读只给 Kotone 自己带的插件".into());
        }
        if !self.shared.manifest.ui.as_ref().is_some_and(|ui| ui.assets) {
            return Err("清单没写 [ui] assets = true".into());
        }
        let mime = crate::assets::check_path(path)?;
        let uri = crate::assets::asset_uri(&self.shared.manifest.id, path);
        let params: rmcp::model::ReadResourceRequestParams =
            serde_json::from_value(json!({ "uri": uri })).map_err(|e| e.to_string())?;
        let read = self
            .peer
            .read_resource(params)
            .await
            .map_err(|e| e.to_string())?;
        let raw = serde_json::to_value(read).unwrap_or_default();
        let first = raw
            .pointer("/contents/0")
            .ok_or_else(|| format!("插件没给资源 {uri} 的内容"))?;
        let blob = first
            .get("blob")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("资源 {uri} 不是二进制内容（blob）"))?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(blob)
            .map_err(|e| format!("资源 {uri} 的 blob 解不开：{e}"))?;
        if bytes.len() > crate::assets::MAX_ASSET_BYTES {
            return Err(format!("资源 {uri} 太大"));
        }
        if first.get("mimeType").and_then(Value::as_str) != Some(mime) {
            return Err(format!("资源 {uri} 的类型和扩展名对不上"));
        }
        crate::assets::check_content(mime, &bytes).map_err(|why| format!("资源 {uri}：{why}"))?;
        Ok(crate::assets::Asset {
            mime_type: mime.to_string(),
            bytes,
        })
    }

    /// 发“停下”（`notifications/kotone/stop`）。
    pub async fn stop(&self, reason: &str) {
        let note = CustomNotification::new(
            bridge::notification::STOP,
            Some(json!({ "reason": reason })),
        );
        let _ = self
            .peer
            .send_notification(ClientNotification::CustomNotification(note))
            .await;
    }

    /// 正在听的几路：（id，哪一路，哪几个程序）。
    pub fn listening(&self) -> Vec<(String, bridge::ListenSource, Vec<String>)> {
        self.shared
            .lock()
            .listens
            .iter()
            .map(|(id, (source, apps))| (id.clone(), *source, apps.clone()))
            .collect()
    }

    /// 那一路“听到”一句（假宿主不录音：测试替声音说）。没有这一路（停了、没开过）回 false；麦克风那一路在玩家按着呼叫键 /
    /// 说话键时（[`FakeHost::set_player_talking`]）不收、回 false（和 Kotone 一样，ADR 056）。听扬声器的那一路 `app` 要是它在听的
    /// 程序之一（没写时是第一个）；麦克风那一路没有程序。收了的发 `notifications/kotone/heard` 给插件，回 true。
    pub async fn hear(
        &self,
        session: &str,
        app: Option<&str>,
        text: &str,
        language: Option<&str>,
    ) -> bool {
        let heard = {
            let mut recorded = self.shared.lock();
            let recorded = &mut *recorded;
            let Some((source, apps)) = recorded.listens.get(session) else {
                return false;
            };
            let app = match source {
                bridge::ListenSource::Mic if recorded.player_talking => return false,
                bridge::ListenSource::Mic => None,
                bridge::ListenSource::Speaker => match app {
                    Some(app) if apps.iter().any(|a| a.eq_ignore_ascii_case(app)) => {
                        Some(app.to_string())
                    }
                    Some(_) => return false,
                    None => apps.first().cloned(),
                },
            };
            let source = *source;
            let seq = recorded.heard_seq.entry(session.to_string()).or_insert(0);
            *seq += 1;
            bridge::Heard {
                session: session.to_string(),
                seq: *seq,
                source,
                app,
                text: text.to_string(),
                language: language.map(str::to_string),
                at_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0),
            }
        };
        let note = CustomNotification::new(
            bridge::notification::HEARD,
            Some(serde_json::to_value(heard).unwrap_or_default()),
        );
        self.peer
            .send_notification(ClientNotification::CustomNotification(note))
            .await
            .is_ok()
    }

    /// 玩家按着（`true`）/ 松开了呼叫键、说话键：按着时麦克风那一路的句子不收（[`FakeHost::hear`]）。
    pub fn set_player_talking(&self, talking: bool) {
        self.shared.lock().player_talking = talking;
    }

    /// 宿主停了一路（本地语音识别被停了这类）：去掉、发 `notifications/kotone/listen_ended`。没有这一路回 false。
    pub async fn end_listen(&self, session: &str, reason: &str) -> bool {
        let after = {
            let mut recorded = self.shared.lock();
            if recorded.listens.remove(session).is_none() {
                return false;
            }
            recorded.heard_seq.get(session).copied().unwrap_or(0)
        };
        let ended = bridge::ListenEnded {
            session: session.to_string(),
            reason: reason.to_string(),
            after,
        };
        let note = CustomNotification::new(
            bridge::notification::LISTEN_ENDED,
            Some(serde_json::to_value(ended).unwrap_or_default()),
        );
        self.peer
            .send_notification(ClientNotification::CustomNotification(note))
            .await
            .is_ok()
    }

    /// 玩家把插件关了：开着的“听”全停（Kotone 停掉插件时一样，录音不留），之后再开回 `denied`。
    pub fn disable(&self) {
        let mut recorded = self.shared.lock();
        recorded.disabled = true;
        recorded.listens.clear();
    }

    /// 存着的设置（短名 → 值）和版本（迁过的是迁完的）。
    pub fn stored_settings(&self) -> (serde_json::Map<String, Value>, u32) {
        let recorded = self.shared.lock();
        (recorded.settings.clone(), recorded.settings_version)
    }

    /// 插件报失效的 `secret` 设置（短名 → 原因）。插件自己存了同名的新凭据就去掉。
    pub fn invalid_settings(&self) -> BTreeMap<String, Option<String>> {
        self.shared.lock().invalid.clone()
    }

    /// 玩家开关了插件带的自动化（「自动化」页、`config.set`、撤销……，收尾小修 11f）：像 Kotone 一样发
    /// `notifications/kotone/automations`（`switches` 是全量）。
    pub async fn set_automations(&self, switches: BTreeMap<String, bool>) {
        send_automations(&self.peer, switches).await;
    }

    /// 玩家改了设置：`values` 合进存着的（null = 恢复默认），`secrets` 存进凭据（None = 清掉），然后像 Kotone 一样发
    /// `notifications/kotone/settings_changed`（改了的短名）。不查值（查值、必填、保存前测试是 Kotone 的事）。
    pub async fn set_settings(
        &self,
        values: serde_json::Map<String, Value>,
        secrets: BTreeMap<String, Option<String>>,
    ) {
        let mut changed: Vec<String> = values.keys().cloned().collect();
        changed.extend(secrets.keys().cloned());
        {
            let mut recorded = self.shared.lock();
            for (k, v) in values {
                if v.is_null() {
                    recorded.settings.remove(&k);
                } else {
                    recorded.settings.insert(k, v);
                }
            }
            for (k, v) in secrets {
                recorded.invalid.remove(&k);
                match v {
                    Some(v) => recorded.secrets.insert(k, v),
                    None => recorded.secrets.remove(&k),
                };
            }
            if let Some(declared) = &self.shared.manifest.settings {
                recorded.settings_version = declared.version;
            }
        }
        let note = CustomNotification::new(
            bridge::notification::SETTINGS_CHANGED,
            Some(serde_json::to_value(bridge::SettingsChanged { changed }).unwrap_or_default()),
        );
        let _ = self
            .peer
            .send_notification(ClientNotification::CustomNotification(note))
            .await;
    }

    /// 保存前测试：像 Kotone 一样调清单 `[settings.test]` 的工具，参数 `{}`，`_meta.kotone/settingsTest` 里放还没存的那份
    /// （`values` 是存了以后的全部值，`secrets` 是这次改了的凭据）。清单没写测试回 `Err`。
    pub async fn test_settings(
        &self,
        values: serde_json::Map<String, Value>,
        secrets: BTreeMap<String, Option<String>>,
    ) -> Result<ToolResult, String> {
        let tool = self
            .shared
            .manifest
            .settings
            .as_ref()
            .and_then(|s| s.test.as_ref())
            .map(|t| t.tool.clone())
            .ok_or("清单里没有 [settings.test]")?;
        let meta = bridge::SettingsTestMeta {
            values,
            secrets: secrets
                .into_iter()
                .map(|(k, v)| (k, v.map_or(Value::Null, Value::String)))
                .collect(),
        };
        let meta = json!({ bridge::SETTINGS_TEST_META: meta });
        self.call(&tool, json!({}), Some(meta), Timing::Tool)
            .await
            .map_err(|e| e.0)?
    }

    /// 插件到现在发了的事件（按先后）。
    pub fn events(&self) -> Vec<Emitted> {
        self.shared.lock().events.clone()
    }

    /// 每件事发出那一刻状态表的样子（和 [`FakeHost::events`] 一一对应）：查“先写状态、再发事件”——收到事件的一方去读
    /// 状态表时已经看得到这次变化。
    pub fn states_at_events(&self) -> Vec<Option<Value>> {
        self.shared.lock().states_at_events.clone()
    }

    /// 插件现在的状态快照（没写过、或者报了数据源不可用以后是 None）。
    pub fn state(&self) -> Option<Value> {
        self.shared.lock().state.clone()
    }

    /// 插件写的日志（warning 以上，和 Kotone 一样；按先后）。
    pub fn logs(&self) -> Vec<Logged> {
        self.shared.lock().logs.clone()
    }

    /// 插件经桥发到游戏聊天的请求（`game_chat.send`，先后顺序；参数不对的不在里面）。
    pub fn game_chat_calls(&self) -> Vec<GameChatSendParams> {
        self.shared.lock().game_chat_calls.clone()
    }

    /// 中途改当前前台窗口（`kotone/window.foreground`）。
    pub fn set_foreground_window(&self, fg: ForegroundWindowResult) {
        self.shared.lock().foreground_window = Some(fg);
    }

    /// 插件经 `kotone/hearing.set_hotwords` 推送的热词列表（清洗后，先后顺序）。
    pub fn hotwords(&self) -> Vec<Vec<String>> {
        self.shared.lock().hotwords.clone()
    }

    /// 插件经 `kotone/input.send_chat` 发送的聊天按键序列请求（先后顺序；被拒或参数不对的不在里面）。
    pub fn send_chat_calls(&self) -> Vec<SendChatSequenceParams> {
        self.shared.lock().send_chat_calls.clone()
    }

    /// 插件要以管理员身份运行的程序（`kotone/elevated.run`：自己目录里的相对路径、参数），先后顺序。
    pub fn elevated(&self) -> Vec<(String, String)> {
        self.shared.lock().elevated.clone()
    }

    /// 插件要下本地文字识别模型的次数（`kotone/ocr.download_local`；被拒的不算）。
    pub fn ocr_downloads(&self) -> usize {
        self.shared.lock().ocr_downloads
    }

    /// 工具调用里插件报的进度（`Context::progress` / `progress_of` 的 message，先后顺序）。
    pub fn progress(&self) -> Vec<String> {
        self.shared.lock().progress.clone()
    }

    /// 插件问伙伴的模型的请求（`model.chat`，先后顺序；参数不对的不在里面）。
    pub fn model_calls(&self) -> Vec<ModelChatParams> {
        self.shared.lock().model_calls.clone()
    }

    /// 插件经桥打开的程序、切到前台的窗口（先后顺序）。
    pub fn desktop(&self) -> Vec<Desktop> {
        self.shared.lock().desktop.clone()
    }

    /// 入口回调里插件用了的假原语（按先后）。
    pub fn lent(&self) -> Vec<Lent> {
        self.shared.lock().lent.clone()
    }

    /// 插件报的数据源（id → 能不能用、原因）。
    pub fn sources(&self) -> BTreeMap<String, (bool, Option<String>)> {
        self.shared.lock().sources.clone()
    }

    /// 插件现在存着的凭据（短名 → 值）。
    pub fn secrets(&self) -> BTreeMap<String, String> {
        self.shared.lock().secrets.clone()
    }

    /// 插件问了玩家的话（按先后）。
    pub fn asks(&self) -> Vec<String> {
        self.shared.lock().asks.clone()
    }

    /// 中途改“伙伴在不在出声”（她开始 / 说完一句，测试“她说话时压低”）。
    pub fn set_companion_audible(&self, audible: bool) {
        self.shared.lock().companion_audible = Some(audible);
    }

    /// 插件现在标着的“玩家开的”：内置插件在成功的工具调用的结果里声明的（`Context::player_started`），减去经
    /// `kotone/player_started.clear` 去掉的。**假宿主不核对调用的来历**（调工具的都当是玩家刚在页面上点的）；Kotone 照每一次
    /// 调用的来历认，标不上的去掉同名的旧标记。每一次声明了什么看 [`ToolResult::player_started`]。
    pub fn player_started(&self) -> BTreeSet<String> {
        self.shared.lock().player_started.clone()
    }

    /// 被假宿主拒了的桥请求（方法名、错误种类）。
    pub fn refused(&self) -> Vec<(String, ErrorKind)> {
        self.shared.lock().refused.clone()
    }

    /// 清掉记下来的事件、日志、借出的原语、被拒的请求（状态、凭据、数据源不动）。
    pub fn clear(&self) {
        let mut recorded = self.shared.lock();
        recorded.events.clear();
        recorded.states_at_events.clear();
        recorded.logs.clear();
        recorded.lent.clear();
        recorded.refused.clear();
        recorded.asks.clear();
        recorded.desktop.clear();
    }

    /// 关掉（断开连接，等插件结束）。
    pub async fn close(self) {
        self.ct.cancel();
        // 连接断了：待写的那份丢掉、开着的“听”全停（和真宿主一样）
        self.shared.lock().state_writes.drop_pending();
        self.shared.lock().listens.clear();
        if let Some(running) = self.running.lock().await.take() {
            let _ = running.cancel().await;
        }
        if let Some(plugin) = self.plugin.lock().await.take() {
            if tokio::time::timeout(Duration::from_secs(3), plugin)
                .await
                .is_err()
            {
                // 插件不理断开：不等了
            }
        }
    }
}

/// 入口回调到了时限（整段拿锁的到了持锁上限，不先拿锁的到了工具时限；和 Kotone 的回执同一句）。
pub const TIMED_OUT: &str = "插件方法超时";

/// 入口回调排那一把输入锁排到时候还没轮到（方法回的、借按键打字回的 `unavailable` 都以它开头）。
pub const KEYBOARD_BUSY: &str = "键盘被占着";

/// 一次工具调用的时限。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Timing {
    /// 工具调用的（默认时限、报进度延长、总上限）。
    Tool,
    /// 不先拿锁的入口回调：和工具调用一样（总上限扣掉排轮次用掉的，这里是剩下的），到时回 [`TIMED_OUT`]。
    EntryTool { max: Duration },
    /// 整段拿锁的入口回调：不报进度不延长，持锁上限到了回 [`TIMED_OUT`]。
    EntryHold,
}

/// 协议层面没调成。
struct CallFailed(String);

/// 一次工具调用还没拿到回应就被丢掉时，给插件发 `notifications/cancelled`（和宿主的 `CancelOnDrop` 一样）。
struct CancelOnDrop {
    peer: Option<rmcp::service::Peer<rmcp::RoleClient>>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::{ToolError, ToolOutput};

    const OS_PRIMITIVES_MANIFEST: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "osprim"
name = "OS 原语测试"
version = "0.1.0"
activation = "always"

[[tools]]
name = "osprim.read"
description = "只读工具（无 input 副作用）"
effect = "read"
visible_to = ["companion"]

[[tools]]
name = "osprim.send"
description = "带 input 副作用的发聊天工具"
effect = "external"
visible_to = ["companion"]
"#;

    fn plugin_server(bg_results: Arc<Mutex<Vec<String>>>) -> PluginServer {
        PluginServer::from_toml(OS_PRIMITIVES_MANIFEST)
            .unwrap()
            .on_start(move |bridge| {
                let bg = bg_results.clone();
                async move {
                    let fg = bridge.window_foreground().await;
                    let hw = bridge
                        .hearing_set_hotwords(vec![
                            "  大龙 ".into(),
                            "".into(),
                            "大龙".into(),
                            "闪现".into(),
                        ])
                        .await;
                    let bg_send = bridge
                        .input_send_chat(SendChatSequenceParams {
                            lines: vec!["后台尝试发".into()],
                            ..Default::default()
                        })
                        .await;
                    let mut out = bg.lock().unwrap();
                    out.push(format!(
                        "fg={}",
                        fg.map(|f| format!("{:?}:{}", f.process, f.is_desktop))
                            .unwrap_or_else(|e| format!("err:{:?}", e.kind))
                    ));
                    out.push(format!(
                        "hw={}",
                        hw.map(|r| format!("{}:{}", r.supported, r.count))
                            .unwrap_or_else(|e| format!("err:{:?}", e.kind))
                    ));
                    out.push(format!(
                        "send={}",
                        bg_send
                            .map(|r| format!("ok:{}", r.ok))
                            .unwrap_or_else(|e| format!("err:{:?}", e.kind))
                    ));
                }
            })
            .tool("osprim.read", |ctx, _args| async move {
                let fg = ctx.bridge().window_foreground().await;
                let hw = ctx.bridge().hearing_set_hotwords(vec!["肉山".into()]).await;
                let send = ctx
                    .bridge()
                    .input_send_chat(SendChatSequenceParams {
                        lines: vec!["无权限尝试".into()],
                        ..Default::default()
                    })
                    .await;
                Ok(ToolOutput::json(json!({
                    "fg": fg.ok(),
                    "hw": hw.ok(),
                    "sendErr": send.err().and_then(|e| e.kind).map(ErrorKind::name),
                })))
            })
            .tool("osprim.send", |ctx, args| async move {
                let params: SendChatSequenceParams =
                    serde_json::from_value(args).map_err(ToolError::from)?;
                match ctx.bridge().input_send_chat(params).await {
                    Ok(res) => Ok(ToolOutput::json(serde_json::to_value(res).unwrap())),
                    Err(e) => Ok(ToolOutput::json(json!({
                        "err": e.kind.map(ErrorKind::name),
                        "message": e.message,
                    }))),
                }
            })
    }

    #[tokio::test]
    async fn builtin_os_primitives_and_gates_work_in_fake_host() {
        let bg = Arc::new(Mutex::new(Vec::new()));
        let host = FakeHost::start_with(
            plugin_server(bg.clone()),
            Fake {
                builtin: true,
                foreground_window: Some(ForegroundWindowResult {
                    handle: Some(42),
                    process: Some("notepad.exe".into()),
                    title: Some("无标题 - 记事本".into()),
                    is_kotone: false,
                    is_desktop: false,
                }),
                hotwords_supported: true,
                input_tools: vec!["osprim.send".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // 等 on_start 跑完：window.foreground / hearing.set_hotwords 允许后台调用，input.send_chat 后台被拒
        let started = std::time::Instant::now();
        while bg.lock().unwrap().len() < 3 {
            assert!(started.elapsed() < Duration::from_secs(3));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            *bg.lock().unwrap(),
            vec![
                "fg=Some(\"notepad.exe\"):false",
                "hw=true:2",
                "send=err:Some(Denied)"
            ]
        );
        assert_eq!(host.hotwords(), vec![vec!["大龙", "闪现"]]);

        // 无 input 副作用的工具：允许读前台和推热词，拒绝 input.send_chat
        host.set_foreground_window(ForegroundWindowResult {
            handle: Some(99),
            process: Some("explorer.exe".into()),
            title: None,
            is_kotone: false,
            is_desktop: true,
        });
        let read_out = host
            .call_tool("osprim.read", json!({}))
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(read_out["fg"]["handle"], 99);
        assert_eq!(read_out["fg"]["isDesktop"], true);
        assert_eq!(read_out["hw"], json!({"supported": true, "count": 1}));
        assert_eq!(read_out["sendErr"], "denied");

        // 带 input 副作用的工具：纯光标输入（openKey=""、sendKey=""）放行
        let send_out = host
            .call_tool(
                "osprim.send",
                json!({
                    "lines": ["你好世界"],
                    "openKey": "",
                    "sendKey": "",
                    "preOpenMs": 0,
                    "prePasteMs": 20,
                    "preSendMs": 0,
                    "preferClipboardPaste": false,
                    "strictTarget": false
                }),
            )
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(send_out, json!({"ok": true, "sentLines": 1, "window": 99}));
        assert_eq!(host.send_chat_calls().len(), 1);
        assert_eq!(host.send_chat_calls()[0].open_key, "");
        assert_eq!(host.send_chat_calls()[0].send_key, "");

        // 不认识的键名回 invalid_params
        let bad_out = host
            .call_tool(
                "osprim.send",
                json!({
                    "lines": ["hi"],
                    "openKey": "NotAKey"
                }),
            )
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(bad_out["err"], "invalid_params");
        host.close().await;
    }

    #[tokio::test]
    async fn third_party_plugins_are_denied_all_three_os_primitives() {
        let bg = Arc::new(Mutex::new(Vec::new()));
        let host = FakeHost::start_with(
            plugin_server(bg.clone()),
            Fake {
                builtin: false,
                input_tools: vec!["osprim.send".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let started = std::time::Instant::now();
        while bg.lock().unwrap().len() < 3 {
            assert!(started.elapsed() < Duration::from_secs(3));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            *bg.lock().unwrap(),
            vec![
                "fg=err:Some(Denied)",
                "hw=err:Some(Denied)",
                "send=err:Some(Denied)"
            ]
        );
        let send_out = host
            .call_tool(
                "osprim.send",
                json!({"lines": ["hi"], "openKey": "", "sendKey": ""}),
            )
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(send_out["err"], "denied");
        assert!(host.hotwords().is_empty());
        assert!(host.send_chat_calls().is_empty());
        host.close().await;
    }
}
