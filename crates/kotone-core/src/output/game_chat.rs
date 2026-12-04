//! 发到游戏聊天（ADR 041；ADR 061 的入口 `game_chat.send`，以前叫 `send_to_game`）：“把这段话发到当前游戏的聊天”只有这一个入口。
//!
//! 用它的有：语音输入（玩家自己说的话）、她和外部 Agent（`game_chat.send`）、自动化的 `chat()`（旧工具
//! `companion.type` 和旧陪玩流程的“帮忙打字”以前也用，ADR 053 退掉了）。入口里统一做（D4–D6）：
//!
//! 1. 整理文字：一行一条，丢掉空行，最多 [`MAX_LINES`] 行、每行 [`MAX_LINE_CHARS`] 字；
//! 2. 挑方法（ADR 061“入口和方法”，[`super::method`]：入口 + 游戏 + 场景，玩家给这个游戏选过的 > 专门插件 > 游戏库 >
//!    内置默认）：前台（语音输入：开始收音的那个窗口）是某个游戏插件登记的窗口（例如英雄联盟客户端，选人阶段）、挑中的是
//!    插件的方法 → 交给插件（[`provider`]），不按键，下面 3–7 都不做；插件关着时替玩家发言的不发、说开哪个开关，玩家
//!    自己的语音输入照旧往下走。插件接手以后失败了也不退回按键（选中的方法失败只回执失败，不换下一个）；
//! 3. 拿宿主那一把输入锁（[`crate::input_lock`]），排队最多 5 秒、不超过调用方的截止时间；
//! 4. 等修饰键松开（每行最多 1 秒）；按住 Shift 时开聊天框的回车会变成 Shift+Enter（全体频道）；
//! 5. 有 `restore` 就拿到锁以后再切回那个窗口（语音输入：回到开始收音时的窗口，D5）；
//! 6. 按**前台检测到的游戏**认游戏（[`pick_game`]：游戏库认得的游戏，ADR 069 第 2 期从游戏库的状态读），挑对局中的方法：
//!    插件给的按键数据（没有专门插件的游戏是游戏库里这个游戏的一份，前台不是认得的游戏时是游戏库里“没对上游戏时”的那一份；
//!    地基不写死按键，原则 6），再挑频道（[`pick_channel`]）；按键数据声明了 Source 2 控制台通道的，这一行走得通就走它，
//!    走不通照按键发（[`keys`]：只用地基的原语）；
//! 7. 逐行发：每行之前看取消、截止时间、前台还是不是同一个窗口；一行一个 ADR 032 的挡键窗口；行间 65 毫秒；
//! 8. 结果说清楚（[`ChatOutcome`]）：走了哪条路、哪个频道、发了几行、没发完的原因。
//!
//! **不重试、不补发**（ADR 032、原则 4）：没发出去的就说没发出去。调用方拿到的结果总是真的——
//! 截止时间之前一定返回，开始一行之前估计来不及就不开始。

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::method::{
    self, ChatGame, ChatKeys, Method, MethodCall, MethodCallback, MethodFailure, MethodTable, Scene,
};
use crate::catalog::Caller;
use crate::inject::{CancelToken, FocusBackend, InjectError, Injector, TargetWindow};
pub use crate::inject::{ForegroundInfo, SendRoute};
use crate::input_lock::{
    InputBusy, InputHolder, InputLock, InputUse, LockError, RevokeReason, INPUT_LOCK_WAIT,
};
use crate::known_games::{self, KnownGame, NO_GAME_ID, NO_GAME_NAME};
use crate::process_log::EventData;
pub mod target;
use crate::settings::Settings;
pub use target::{ChannelSpec, ChannelStrategy, ChatTarget, ConsoleChat};

pub mod keys;
pub mod provider;
pub use keys::{ConsoleLine, KeyPorts, KeysMethod};
pub use provider::{ChatProvider, ChatSend, ChatSent, ChatStop, SendToGameSpec, StopCode};

/// 一次最多几行：英雄联盟“战绩一条一行”，一局 10 个人。
pub const MAX_LINES: usize = 10;
/// 每行最多几个字（和以前的单行上限一样）。
pub const MAX_LINE_CHARS: usize = 200;
/// 工具参数 `text` 的上限（10 行 × 200 字）。
pub const MAX_TEXT_CHARS: usize = MAX_LINES * MAX_LINE_CHARS;
/// 行间隔：LeagueAkari 的默认 `sendInterval = 65`（`in-game-send/state.ts`）。
pub const LINE_INTERVAL: Duration = Duration::from_millis(65);
/// 修饰键最多等多久（每行）：语音输入原来的值，ADR 032 C4“最多 1 秒，等不到就不发”。
pub const MODIFIER_WAIT: Duration = Duration::from_millis(1000);
const MODIFIER_POLL: Duration = Duration::from_millis(10);
/// 调用方没给截止时间时（她、语音输入）：排队最多 5 秒，加上发几行的时间。
/// 比语音输入的发送看门狗（10 秒）短，正常情况下看门狗不会先到。
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(8);

/// 估一行要多久：每个键按住 50 毫秒加调度、挡键窗口的尾巴 30 毫秒、留一点余量。
const KEY_PRESS_MS: u64 = 60;
const LINE_TAIL_MS: u64 = 30;
const LINE_MARGIN_MS: u64 = 100;
/// 剪贴板粘贴后恢复原内容前的等待（`inject.rs` 的 `CLIPBOARD_RESTORE_DELAY_MS`）。
const CLIPBOARD_RESTORE_MS: u64 = 100;

/// 频道 id：游戏配置里的语义 id（跨游戏通用，`ChannelSpec.id`）。
pub const CHANNEL_TEAM: &str = "team";
pub const CHANNEL_ALL: &str = "all";

/// 频道怎么选。`for_game` = 这个频道是在哪个游戏配置里选的（语音输入记的是 (游戏, 频道)）：
/// 和挑中的游戏不是同一个时退回默认频道。工具传 None：频道 id 跨游戏通用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPick {
    pub id: String,
    pub for_game: Option<String>,
}

/// 拿到锁以后先切回这个窗口、等 `settle` 再发。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreFocus {
    pub window: TargetWindow,
    pub settle: Duration,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    /// 要发的话；多行时一行发一条。
    pub text: String,
    /// None = 游戏配置的默认频道（内置配置都是“队伍”）。
    pub channel: Option<ChannelPick>,
    /// false = 只打进聊天框、不按发送键（只能一行）。
    pub send: bool,
    /// 谁在发（ADR 057 的调用方）：写进锁的占用者；决定前台不对时拦不拦（[`pick_game`]）。玩家自己（以前的语音输入）
    /// 打进他开始收音的那个窗口；她、外部 Agent、自动化是“替玩家发言”。
    pub caller: Caller,
    pub restore: Option<RestoreFocus>,
    /// 这个时间之前一定返回（工具服务：它自己的期限减一点余量）；None = [`DEFAULT_DEADLINE`]。
    pub deadline: Option<Instant>,
    pub cancel: CancelToken,
    /// 只发到要发去的那个窗口（语音输入推送卡片上的“重发”：玩家在聊天里点的，这时前台多半是 Kotone 自己，ADR 043 D10）：
    /// 切不回 `restore` 那个窗口（关了、切不过去）就不发；前台是 Kotone 自己、桌面、没有前台也不发——不退回“发到
    /// 现在的前台”，免得打进 Kotone 自己的输入框。默认 false：语音输入照旧（窗口没了就发到现在的前台）。
    pub strict_target: bool,
    /// 不写频道（`channel` 是 None）时照方法的 [`Method::chosen_channel`]（插件给这个游戏选的频道，例如游戏库 `channel.next`
    /// 切到的）。缺省 false：自动化程序里的 `chat()` 明写 `channel = "chosen"` 才是 true（ADR 070 第 2 期：语音输入“发到哪个
    /// 频道”选“照选的频道”时）；她、外部 Agent 是 false（她的说明写着缺省发到队伍）。
    pub follow_chosen: bool,
    /// 这一句是玩家自己的语音输入（ADR 070 第 2 期：玩家按热键触发的、Kotone 自带插件带的自动化里的 `chat()`）：前台不对时
    /// 照 [`Caller::Player`] 那条规则（不拦，前台是什么窗就往哪发）。`caller` 照旧记成那条自动化（锁的占用者、日志）。
    pub players_voice: bool,
}

impl ChatRequest {
    /// 这次要的频道：写了照写的；没写、又跟着选的频道（[`Self::follow_chosen`]），照挑出来的方法给这个游戏选的那个。
    pub fn channel_for(&self, method: Option<&Method>, game: &str) -> Option<ChannelPick> {
        if self.channel.is_some() || !self.follow_chosen {
            return self.channel.clone();
        }
        method
            .and_then(|m| m.chosen_channel.clone())
            .map(|id| ChannelPick {
                id,
                for_game: Some(game.to_string()),
            })
    }

    pub fn new(text: impl Into<String>, caller: Caller) -> Self {
        Self {
            text: text.into(),
            channel: None,
            send: true,
            caller,
            restore: None,
            deadline: None,
            cancel: CancelToken::default(),
            strict_target: false,
            follow_chosen: false,
            players_voice: false,
        }
    }

    /// 前台不对时照谁的规则挑游戏（[`pick_game`]）：玩家自己的语音输入（[`Self::players_voice`]）照玩家的。
    fn picks_as(&self) -> Caller {
        if self.players_voice {
            Caller::Player
        } else {
            self.caller.clone()
        }
    }
}

/// 发了（至少一行）以后的结果。
#[derive(Debug, Clone)]
pub struct ChatOutcome {
    pub route: SendRoute,
    /// 提供发法的插件（走插件的发法时，例如 `lol`）；本体的通用发法是 None
    pub plugin: Option<String>,
    /// 用的游戏配置
    pub game: String,
    pub game_name: String,
    /// 实际用的频道
    pub channel: String,
    pub channel_name: String,
    /// 语音输入选的频道属于别的游戏，退回了默认频道。
    pub channel_fell_back: bool,
    /// 整理后的行
    pub lines: Vec<String>,
    /// 发完的行数（`send = false` 时是打进聊天框的行数）
    pub sent_lines: usize,
    /// 全部行都发了
    pub sent: bool,
    /// 发了一部分就停了：为什么
    pub stopped: Option<ChatFailure>,
    /// 排队、等修饰键一共等了多久
    pub waited_ms: u64,
}

impl ChatOutcome {
    /// 给她 / 外部 Agent 的结果（短，原则 10）。
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "sent": self.sent,
            "route": self.route.as_str(),
            "game": self.game,
            "gameName": self.game_name,
            "channel": self.channel,
            "channelName": self.channel_name,
            "lines": self.lines.len(),
            "sentLines": self.sent_lines,
            "waitedMs": self.waited_ms,
        });
        if let Some(plugin) = &self.plugin {
            value["plugin"] = json!(plugin);
        }
        if self.channel_fell_back {
            value["channelFellBack"] = json!(true);
        }
        if let Some(stopped) = &self.stopped {
            value["stopped"] = json!({
                "code": stopped.code(),
                "message": format!(
                    "后面 {} 行没发：{stopped}",
                    self.lines.len() - self.sent_lines
                ),
            });
        }
        value
    }
}

/// 没发出去（或者没发完）的原因。`Display` 是给玩家 / 她看的话，[`Self::code`] 给记录和过程日志。
#[derive(Debug, Clone)]
pub enum ChatFailure {
    EmptyText,
    TooManyLines {
        lines: usize,
        max: usize,
    },
    LineTooLong {
        line: usize,
        max: usize,
    },
    MultiLineWithoutSend,
    NoForeground,
    OwnWindow,
    Desktop,
    /// 替玩家发言时前台不是游戏
    NotAGame {
        process: String,
        game: String,
    },
    /// 游戏配置里没有要的频道（要“所有人”但没有）
    NoSuchChannel {
        channel: String,
        game: String,
    },
    /// Ctrl / Alt / Shift / Win 1 秒内没松开
    ModifiersHeld,
    /// 发到一半前台换了窗口
    ForegroundChanged,
    /// 这个游戏没有发聊天的方法（地基不写死按键：游戏库关着、出错了，又没有别的插件给方法）
    NoMethod {
        game: String,
    },
    /// 排队排到截止时间还没轮到
    Busy(InputBusy),
    /// 输入锁被收回了（ADR 060：“停下”、拿得比上限久）：没发的不补
    Revoked(RevokeReason),
    /// 来不及在截止时间前发完下一行
    TimeUp,
    Cancelled,
    Inject(InjectError),
    /// 插件的发法没发（或没发完）：插件给的原因（[`StopCode`]）。不退回按键
    Provider(ChatStop),
    /// 插件桥登记的工具方法（入口回调，ADR 065）没做成：超时（“插件方法超时”）、被停下、插件没在运行、插件说失败。不换下一个方法
    Method(MethodFailure),
    /// 前台是插件登记的窗口，但插件或它要的开关关着；替玩家发言的不往这个窗口里按键
    ProviderOff {
        process: String,
        /// “英雄联盟插件的「在客户端里发聊天」关着”
        why: String,
    },
    /// 这里经插件的发法发（客户端接口），没法只打进聊天框不发（`send = false`）
    NoDraftHere,
    /// 只发到要发去的那个窗口（[`ChatRequest::strict_target`]）：那个窗口关了，或者切不过去
    WindowGone,
}

impl ChatFailure {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyText => "emptyText",
            Self::TooManyLines { .. } => "tooManyLines",
            Self::LineTooLong { .. } => "lineTooLong",
            Self::MultiLineWithoutSend => "multiLineWithoutSend",
            Self::NoForeground => "noForeground",
            Self::OwnWindow => "ownWindow",
            Self::Desktop => "desktop",
            Self::NotAGame { .. } => "notAGame",
            Self::NoSuchChannel { .. } => "noSuchChannel",
            Self::ModifiersHeld => "modifiersHeld",
            Self::ForegroundChanged => "foregroundChanged",
            Self::NoMethod { .. } => "noMethod",
            Self::Busy(_) => "busy",
            Self::Revoked(RevokeReason::Revoked) => "revoked",
            Self::Revoked(RevokeReason::TimedOut) => "timedOutRevoked",
            Self::TimeUp => "timeUp",
            Self::Cancelled => "cancelled",
            Self::Inject(e) if e.input_blocked => "inputBlocked",
            Self::Inject(e) if e.needs_elevation => "needsElevation",
            Self::Inject(_) => "injectFailed",
            Self::Provider(stop) => stop.code.as_str(),
            Self::Method(failure) => failure.code(),
            Self::ProviderOff { .. } => "providerOff",
            Self::NoDraftHere => "noDraftHere",
            Self::WindowGone => "windowGone",
        }
    }

    /// 参数不对（调用方改参数就能好），其余是执行时的情况。
    pub fn is_invalid_arguments(&self) -> bool {
        matches!(
            self,
            Self::EmptyText
                | Self::TooManyLines { .. }
                | Self::LineTooLong { .. }
                | Self::MultiLineWithoutSend
        )
    }
}

impl std::fmt::Display for ChatFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const SWITCH: &str = "请先切到游戏，再让我替你发言";
        match self {
            Self::EmptyText => write!(f, "要发的话是空的"),
            Self::TooManyLines { lines, max } => {
                write!(f, "一次最多发 {max} 行，这次有 {lines} 行")
            }
            Self::LineTooLong { line, max } => write!(f, "第 {line} 行超过 {max} 字"),
            Self::MultiLineWithoutSend => write!(f, "只打进聊天框、不发送时只能一行"),
            Self::NoForeground => write!(f, "当前没有前台窗口：{SWITCH}"),
            Self::OwnWindow => write!(f, "前台是 Kotone 自己的窗口：{SWITCH}"),
            Self::Desktop => write!(f, "前台是桌面或文件夹，不是游戏：{SWITCH}"),
            Self::NotAGame { process, game } => {
                write!(f, "前台是 {process}，不是「{game}」：{SWITCH}")
            }
            Self::NoSuchChannel { channel, game } => write!(
                f,
                "「{game}」的聊天设置里没有「{channel}」频道，这次没发：可以在游戏列表里给它加一个"
            ),
            Self::ModifiersHeld => write!(
                f,
                "Ctrl、Alt、Shift 或 Win 一直按着（等了 1 秒），这次没发：松开再发"
            ),
            Self::ForegroundChanged => write!(f, "前台换了窗口，没往新窗口里发"),
            Self::NoMethod { game } => write!(
                f,
                "「{game}」没有发聊天的方法（游戏库插件关着或出错了），这次没发：在插件页打开游戏库"
            ),
            Self::Busy(busy) => write!(f, "{busy}"),
            Self::Revoked(reason) => write!(f, "键盘{reason}了，没发的不补"),
            Self::TimeUp => write!(f, "时间不够了（调用的期限快到了），没开始发"),
            Self::Cancelled => write!(f, "发送已取消"),
            Self::Inject(e) => write!(f, "{}", e.message),
            Self::Provider(stop) => write!(f, "{stop}"),
            Self::Method(failure) => write!(f, "{failure}"),
            Self::ProviderOff { process, why } => write!(
                f,
                "前台是 {process}，{why}，这次没替你发：打开它，或者切到游戏里再让我替你发言"
            ),
            Self::NoDraftHere => write!(
                f,
                "这里的聊天经客户端发，没法只打进聊天框不发，这次没发：要直接发，打开“帮忙打字后自动发送”（唤醒 → 快捷指令）"
            ),
            Self::WindowGone => write!(f, "要发去的那个窗口已经关了（或者切不过去），这次没发"),
        }
    }
}

/// 宿主交给编排器（语音输入）和桌面端各处的端口。阻塞执行，异步调用方放进 `spawn_blocking`。
pub trait SendToGame: Send + Sync {
    fn send(&self, request: ChatRequest) -> Result<ChatOutcome, ChatFailure>;
}

/// 时钟（测试不真睡）。
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}

pub struct RealClock;

impl Clock for RealClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

type GameSource = Arc<dyn Fn() -> Vec<KnownGame> + Send + Sync>;
type RunningSource = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type Note = Arc<dyn Fn(&str, EventData) + Send + Sync>;
type LiveMethods = Arc<dyn Fn() -> Vec<Method> + Send + Sync>;

/// 测试拿 [`ChatTarget`] 样例当游戏库数据时（[`GameChat::with_targets`]）方法记在谁名下。
const SAMPLES: &str = "samples";

/// 本体的实现：照方法的按键数据发（开聊天框 → 逐字 Unicode → 发送，D2），聊天键、频道和时序是插件给的（ADR 069 第 2 期）。
pub struct GameChat {
    injector: Arc<dyn Injector>,
    focus: Arc<dyn FocusBackend>,
    lock: Arc<InputLock>,
    settings: Arc<RwLock<Settings>>,
    /// 认得的游戏（生产：游戏库的状态，[`known_games::games`]）。
    games: GameSource,
    /// 在运行的游戏（生产：游戏库的状态，[`known_games::running`]）：前台不是游戏时替玩家发言的照它拦。
    running: RunningSource,
    /// [`Self::with_targets`] 给的按键数据（测试）。
    sample_methods: LiveMethods,
    clock: Arc<dyn Clock>,
    note: Note,
    /// 游戏插件提供的发法（D3，第 2 期；桌面端从内置插件表建）。
    providers: Vec<Arc<dyn ChatProvider>>,
    /// 方法登记（ADR 061）：入口 `game_chat.send` 的那几个从这里挑。缺省是内置的（按键、控制台通道），插件的发法
    /// 在 [`Self::with_providers`] 时登记进来。
    methods: MethodTable,
    /// 插件桥现在登记着的方法（ADR 065 第 3 期：插件停了、出错时撤掉，所以每次挑方法时现取）。
    live: LiveMethods,
    /// 挑中插件的工具方法时回调它（插件桥的宿主）；没有时挑中工具方法只回执失败。
    callback: Option<Arc<dyn MethodCallback>>,
    /// 发出去了（[`SendToGame::send`]）：桌面端放发送音效。
    on_sent: Option<OnSent>,
}

/// 发出去了以后叫的那一位（[`GameChat::with_on_sent`]）。
type OnSent = Arc<dyn Fn(&ChatOutcome) + Send + Sync>;

impl GameChat {
    /// `lock` 必须是宿主那一份（和 `game.act`、按键程序共用）。
    pub fn new(
        injector: Arc<dyn Injector>,
        focus: Arc<dyn FocusBackend>,
        lock: Arc<InputLock>,
        settings: Arc<RwLock<Settings>>,
    ) -> Self {
        Self {
            injector,
            focus,
            lock,
            settings,
            games: Arc::new(known_games::games_or_library),
            running: Arc::new(known_games::running),
            sample_methods: Arc::new(Vec::new),
            clock: Arc::new(RealClock),
            note: Arc::new(|activity, data| crate::process_log::record_activity(activity, data)),
            providers: Vec::new(),
            methods: MethodTable::builtin(),
            live: Arc::new(Vec::new),
            callback: None,
            on_sent: None,
        }
    }

    /// 发出去了以后叫它（谁发的都算：她、外部 Agent、自动化、插件的一键喊话）。桌面端放「设置 → 声音」的发送音效。
    pub fn with_on_sent(mut self, on_sent: impl Fn(&ChatOutcome) + Send + Sync + 'static) -> Self {
        self.on_sent = Some(Arc::new(on_sent));
        self
    }

    /// 插件桥现在登记着的方法（ADR 065 第 3 期）：每次挑方法时现取，和 [`Self::with_methods`] 的那一份合起来挑。
    pub fn with_live_methods(
        mut self,
        live: impl Fn() -> Vec<Method> + Send + Sync + 'static,
    ) -> Self {
        self.live = Arc::new(live);
        self
    }

    /// 挑中插件的工具方法时回调它（ADR 065 的入口回调：宿主拿输入锁、借原语、3 秒硬上限）。
    pub fn with_method_callback(mut self, callback: Arc<dyn MethodCallback>) -> Self {
        self.callback = Some(callback);
        self
    }

    /// 方法登记（桌面端：三个入口共用的那一份，`foundation/output/methods.rs`）。
    pub fn with_methods(mut self, methods: MethodTable) -> Self {
        self.methods = methods;
        self
    }

    /// 游戏插件提供的发法（桌面端：内置插件清单里的 `[[send_to_game]]`）：登记成 `game_chat.send` 的方法
    /// （[`method::Method::chat_client`]：那个游戏、选人阶段；已经登记过的不重复）。
    pub fn with_providers(mut self, providers: Vec<Arc<dyn ChatProvider>>) -> Self {
        for provider in &providers {
            let method = method::Method::chat_client(provider.plugin(), &provider.spec().game);
            if self.methods.get(&method.entry, &method.id).is_none() {
                self.methods.register(method).expect("刚查过不重复");
            }
        }
        self.providers = providers;
        self
    }

    pub fn methods(&self) -> &MethodTable {
        &self.methods
    }

    /// 现在的方法登记：登记时给的那一份，加上插件桥现在登记着的（同 id 的以先登记的为准）。插件桥的选人阶段方法只放登记了
    /// 窗口的（`windows`，第 4 步 8c：前台是那些窗口时经它发，[`Self::window_method_for`]）；没登记窗口的选人阶段方法到不了
    /// 选人阶段那条路，不放（065 第 3 期审查：不挤掉老的客户端发法）。
    pub fn current_methods(&self) -> MethodTable {
        self.methods.clone().with(
            self.live_methods()
                .into_iter()
                .filter(|m| m.scene != Some(Scene::ChampSelect) || !m.windows.is_empty()),
        )
    }

    /// 插件桥现在登记着的；里面没有游戏库的按键数据时，才去取 [`Self::with_targets`] 给的那一份（测试：用不着时不列样例）。
    fn live_methods(&self) -> Vec<Method> {
        let mut live = (self.live)();
        let library = live
            .iter()
            .any(|m| m.entry == method::GAME_CHAT_SEND && m.source == method::Source::GameLibrary);
        if !library {
            live.extend((self.sample_methods)());
        }
        live
    }

    /// 挑 `game_chat.send` 的方法（玩家给这个游戏选过的 > 专门插件 > 游戏库 > 内置默认）。
    fn pick_method(&self, game: &str, scene: Scene) -> Option<Method> {
        let choices = self.settings.read().unwrap().game_methods.clone();
        // 选人阶段（交给插件的客户端发法那条路）只看登记时给的那一份、游戏库的按键数据（玩家给这个游戏选了按键时照按键发）和
        // 插件桥登记了窗口的选人阶段方法（第 4 步 8c）：别的插件桥的方法不进选人阶段
        let table = match scene {
            Scene::ChampSelect => {
                self.methods
                    .clone()
                    .with(self.live_methods().into_iter().filter(|m| {
                        m.source == method::Source::GameLibrary
                            || (m.scene == Some(Scene::ChampSelect) && !m.windows.is_empty())
                    }))
            }
            Scene::InGame => self.current_methods(),
        };
        table
            .pick(
                method::GAME_CHAT_SEND,
                Some(game),
                Some(scene),
                &choices,
                |_| true,
            )
            .cloned()
    }

    /// 切换频道（ADR 070 第 2 期，地基的 `game_chat.channel_next`）：现在要发去的那个游戏（和发聊天同一个认法：前台的窗口，
    /// `caller` 不是玩家时前台要是游戏）→ 对局中挑出来的发法 → 它声明的切频道工具（[`Method::channel_next`]）。返回
    /// (游戏 id, 游戏名, 工具名)；没有游戏、这个游戏的发法没声明切频道的工具时说为什么。本体不写插件名：工具是方法自己带的。
    pub fn channel_next_target(&self, caller: &Caller) -> Result<(String, String, String), String> {
        let fg = self.focus.foreground_info();
        let (games, running) = self.games();
        let game = pick_game(fg.as_ref(), &games, &running, caller).map_err(|e| e.to_string())?;
        let picked = self.pick_method(&game.id, Scene::InGame);
        match picked.and_then(|m| m.channel_next) {
            Some(tool) => Ok((game.id, game.name, tool)),
            None => Err(format!("{} 的聊天发法没有切频道这一步", game.name)),
        }
    }

    /// 这个游戏的按键数据（对局中排第一的那份；不看玩家的选择）：交给工具方法、插件发法时算默认频道、频道名用。
    fn keys_for(&self, game: &str) -> Option<ChatKeys> {
        self.current_methods()
            .candidates(
                method::GAME_CHAT_SEND,
                Some(game),
                Some(Scene::InGame),
                |m| m.keys.is_some(),
            )
            .first()
            .and_then(|m| m.keys.clone())
    }

    /// 这个游戏的频道怎么看（按键数据拼成的一行发法；没有按键数据时只有一个默认频道）。
    fn channel_view(&self, game: &ChatGame) -> ChatTarget {
        self.keys_for(&game.id)
            .unwrap_or(ChatKeys {
                open: String::new(),
                send: String::new(),
                pre_open_ms: 0,
                pre_paste_ms: 0,
                pre_send_ms: 0,
                paste: false,
                channels: Vec::new(),
                console: None,
            })
            .wire(game)
    }

    /// 插件桥登记的工具方法（ADR 065 第 3 期，入口回调）：按前台挑游戏、挑方法（对局中），挑中的是插件的工具就交给
    /// [`MethodCallback`]——宿主拿输入锁、回调它、3 秒硬上限——它的结果就是最终结果（失败只回执，不换按键）。挑中的不是
    /// 工具方法、没有插件桥登记的工具方法、认不出游戏时返回 None，照旧往下走（认不出游戏的原因由下面照旧报）。
    fn send_via_tool_method(
        &self,
        request: &ChatRequest,
        lines: &[String],
        deadline: Instant,
    ) -> Option<Result<ChatOutcome, ChatFailure>> {
        let live = (self.live)();
        if !live
            .iter()
            .any(|m| m.entry == method::GAME_CHAT_SEND && m.tool.is_some())
        {
            return None;
        }
        let fg = request
            .restore
            .and_then(|r| self.focus.window_info(r.window))
            .or_else(|| self.focus.foreground_info());
        let (games, running) = self.games();
        let game = pick_game(fg.as_ref(), &games, &running, &request.picks_as()).ok()?;
        let picked = self.pick_method(&game.id, Scene::InGame)?;
        picked.tool.as_ref()?;
        Some(self.call_tool_method(picked, &game, request, lines, deadline))
    }

    fn call_tool_method(
        &self,
        picked: Method,
        game: &ChatGame,
        request: &ChatRequest,
        lines: &[String],
        deadline: Instant,
    ) -> Result<ChatOutcome, ChatFailure> {
        let Some(callback) = &self.callback else {
            return Err(ChatFailure::Method(MethodFailure::NotRunning(format!(
                "方法 {} 要插件桥回调，这里没有插件桥",
                picked.id
            ))));
        };
        if request.cancel.is_cancelled() {
            return Err(ChatFailure::Cancelled);
        }
        let view = self.channel_view(game);
        let pick = request.channel_for(Some(&picked), &game.id);
        let (channel, channel_fell_back) = requested_channel(&view, pick.as_ref());
        let channel_name = view
            .channels_effective()
            .into_iter()
            .find(|c| c.id == channel)
            .map_or_else(|| channel_label(&channel).to_string(), |c| c.display_name);
        let lock_wait = deadline
            .saturating_duration_since(self.clock.now())
            .min(INPUT_LOCK_WAIT);
        let plugin = picked.plugin_id().map(str::to_string);
        let id = picked.id.clone();
        let windows = picked.windows.clone();
        let mut args = json!({
            "text": lines.join("\n"),
            "lines": lines,
            "channel": channel,
            "send": request.send,
        });
        // 登记了窗口的选人阶段方法多给 `deadlineMs`（第 4 步 8c 评审，只加字段）：离这一次的截止还有多少毫秒（宿主拿到输入锁、
        // 回调插件那一刻再按持锁上限收一次）；插件照它判断“来不及就不开始”（以前客户端发法的规矩）。别的工具方法的参数不变
        if !windows.is_empty() {
            args["deadlineMs"] = json!(deadline
                .saturating_duration_since(self.clock.now())
                .as_millis() as u64);
        }
        let result = callback.call(MethodCall {
            method: picked,
            caller: request.caller.clone(),
            game: Some(game.id.clone()),
            args,
            wait_until: Instant::now() + lock_wait,
            cancel: request.cancel.clone(),
        });
        (self.note)(
            "send_to_game_method",
            EventData {
                detail: Some(format!(
                    "method={id} game={} lines={}",
                    game.id,
                    lines.len()
                )),
                outcome: Some(match &result {
                    Ok(_) => "ok".into(),
                    Err(failure) => failure.code().into(),
                }),
                ..Default::default()
            },
        );
        // 经客户端发的（登记了窗口的选人阶段方法，第 4 步 8c）：回执和以前的客户端发法一样（`client`、同一组 `stopped.code`）
        let client = !windows.is_empty();
        let reply = result.map_err(|failure| match failure {
            // 调用方自己取消的：和别的发法一样回“已取消”
            MethodFailure::Stopped if request.cancel.is_cancelled() => ChatFailure::Cancelled,
            failure if client => window_failure(failure),
            failure => ChatFailure::Method(failure),
        })?;
        // 插件可以说只发了几行（`structuredContent.sentLines`）；没说就是全发了
        let structured = reply.structured.as_ref();
        let sent_lines = structured
            .and_then(|s| s.get("sentLines"))
            .and_then(Value::as_u64)
            .map_or(lines.len(), |n| (n as usize).min(lines.len()));
        // 经客户端发的停在半路：插件在 `structuredContent.stopped` 里写 `{code, message}`（和以前客户端发法的 `stopped` 一样）；
        // 一行都没发成的不算发了（以前的规矩：`Ok` 至少发了一行）
        let stopped = structured
            .filter(|_| client)
            .and_then(|s| s.get("stopped"))
            .and_then(|s| {
                let code = StopCode::from_code(s.get("code")?.as_str()?)?;
                let message = s.get("message").and_then(Value::as_str).unwrap_or_default();
                Some(ChatStop::new(
                    code,
                    message.chars().take(200).collect::<String>(),
                ))
            });
        if client && sent_lines == 0 {
            return Err(ChatFailure::Provider(stopped.unwrap_or_else(|| {
                ChatStop::new(StopCode::ClientRejected, "客户端说一行都没发出去，这次没发")
            })));
        }
        // 实际的频道由客户端定，插件在 `structuredContent` 里写 `channel` / `channelName`（没写照上面算的）
        let text_of = |key: &str| {
            structured
                .filter(|_| client)
                .and_then(|s| s.get(key))
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(|v| v.chars().take(64).collect::<String>())
        };
        let channel = text_of("channel").unwrap_or(channel);
        let channel_name = text_of("channelName").unwrap_or(channel_name);
        Ok(ChatOutcome {
            route: if client {
                SendRoute::Client
            } else {
                SendRoute::Method
            },
            plugin,
            game: game.id.clone(),
            game_name: game.name.clone(),
            channel,
            channel_name,
            channel_fell_back,
            lines: lines.to_vec(),
            sent_lines,
            sent: sent_lines == lines.len() && stopped.is_none(),
            stopped: stopped.map(ChatFailure::Provider),
            waited_ms: 0,
        })
    }

    /// 认得的游戏从哪来（测试给固定的；生产是游戏库的状态 [`known_games::games`]）。
    pub fn with_games(
        mut self,
        games: impl Fn() -> Vec<KnownGame> + Send + Sync + 'static,
    ) -> Self {
        self.games = Arc::new(games);
        self
    }

    /// 在运行的游戏从哪来（测试给固定的；生产是游戏库的状态 [`known_games::running`]）。
    pub fn with_running(
        mut self,
        running: impl Fn() -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        self.running = Arc::new(running);
        self
    }

    /// **测试**：拿 [`ChatTarget`] 样例当游戏库的数据——认游戏照它们的进程名，聊天键当游戏库给的按键数据（id 是
    /// [`NO_GAME_ID`] 的那一份是没对上游戏时的默认）。生产不用它（游戏和按键数据经插件桥从游戏库来）。以前是“旧的游戏配置”
    /// （ADR 069 第 4 期删）。
    pub fn with_targets(
        mut self,
        profiles: impl Fn() -> Vec<ChatTarget> + Send + Sync + 'static,
    ) -> Self {
        let profiles = Arc::new(profiles);
        let listed = profiles.clone();
        self.games = Arc::new(move || {
            listed()
                .iter()
                .filter(|p| p.id != NO_GAME_ID && !p.process_names.is_empty())
                .map(|p| KnownGame {
                    id: p.id.clone(),
                    name: p.display_name.clone(),
                    process_names: p.process_names.clone(),
                    launch_path: String::new(),
                    icon: None,
                    needs_elevated_input: false,
                    exclusive_fullscreen: false,
                    chat_region: None,
                })
                .collect()
        });
        self.sample_methods = Arc::new(move || {
            profiles()
                .iter()
                .map(|p| {
                    let keys = ChatKeys::of_target(p);
                    if p.id == NO_GAME_ID {
                        Method::library_keys(SAMPLES, "chat:*", keys)
                    } else {
                        Method::library_keys(SAMPLES, &format!("chat:{}", p.id), keys)
                            .for_games(&[p.id.as_str()])
                    }
                })
                .collect()
        });
        self
    }

    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// 过程日志写到哪（测试不写盘）。
    pub fn with_note(mut self, note: impl Fn(&str, EventData) + Send + Sync + 'static) -> Self {
        self.note = Arc::new(note);
        self
    }

    pub fn lock(&self) -> &Arc<InputLock> {
        &self.lock
    }

    /// 等 Ctrl / Alt / Shift / Win 松开：最多 1 秒；`reserve` = 松开以后还要留给这一行的时间
    /// （到截止时间不够了就 `TimeUp`）。返回等了多久（毫秒）。
    fn wait_modifiers(
        &self,
        cancel: &CancelToken,
        deadline: Instant,
        reserve: Duration,
    ) -> Result<u64, ChatFailure> {
        if cancel.is_cancelled() {
            return Err(ChatFailure::Cancelled);
        }
        if !self.focus.modifier_keys_down() {
            return Ok(0);
        }
        crate::log::log("inject: waiting for Ctrl/Alt/Shift/Win to release");
        let started = self.clock.now();
        loop {
            if cancel.is_cancelled() {
                return Err(ChatFailure::Cancelled);
            }
            let waited = self.clock.now().saturating_duration_since(started);
            if !self.focus.modifier_keys_down() {
                (self.note)(
                    "inject_wait_modifiers",
                    EventData {
                        detail: Some(format!("waitedMs={}", waited.as_millis())),
                        outcome: Some("ok".into()),
                        ..Default::default()
                    },
                );
                return Ok(waited.as_millis() as u64);
            }
            if waited >= MODIFIER_WAIT {
                crate::log::log("inject: modifiers still down after 1000ms; not sending");
                (self.note)(
                    "inject_wait_modifiers",
                    EventData {
                        detail: Some("timeoutMs=1000".into()),
                        outcome: Some("timeout".into()),
                        ..Default::default()
                    },
                );
                return Err(ChatFailure::ModifiersHeld);
            }
            if self.clock.now() + reserve + MODIFIER_POLL > deadline {
                return Err(ChatFailure::TimeUp);
            }
            self.clock.sleep(MODIFIER_POLL);
        }
    }

    /// 在玩的游戏：在运行的、最早开的那个（和 [`pick_game`] 第 2 条同一个认法）；没有是 None。语音输入的“重发”不知道
    /// 发回哪个窗口时找它的窗口。
    pub fn playing(&self) -> Option<KnownGame> {
        let (games, running) = self.games();
        running
            .iter()
            .find_map(|id| games.iter().find(|g| &g.id == id))
            .cloned()
    }

    /// 认得的游戏和在运行的游戏（游戏库的状态，都在内存里）。
    fn games(&self) -> (Vec<KnownGame>, Vec<String>) {
        ((self.games)(), (self.running)())
    }

    /// 这次的话归不归某个插件的发法（D3）：看语音输入开始收音的那个窗口（窗口没了就看现在的前台），否则看
    /// 现在的前台；它的程序在某个插件登记的窗口里 → (那个发法, 程序名)。Kotone 自己的窗口不归谁。
    fn provider_for(&self, request: &ChatRequest) -> Option<(&Arc<dyn ChatProvider>, String)> {
        if self.providers.is_empty() {
            return None;
        }
        let info = request
            .restore
            .and_then(|r| self.focus.window_info(r.window))
            .or_else(|| self.focus.foreground_info())?;
        if info.own_process {
            return None;
        }
        let process = info.process?;
        self.providers
            .iter()
            .find(|p| p.spec().covers(&process))
            .map(|p| (p, process))
    }

    /// 这次的话归不归插件桥登记了窗口的选人阶段方法（第 4 步 8c）：和 [`Self::provider_for`] 一样看语音输入开始收音的那个窗口
    /// （窗口没了就看现在的前台），它的程序在某个方法的 `windows` 里 → (那个方法, 程序名)。现在用不了的（[`Method::off`]）
    /// 也算（前台是它的窗口时要照“开关关着”回）。Kotone 自己的窗口不归谁。
    fn window_method_for(&self, request: &ChatRequest) -> Option<(Method, String)> {
        let found: Vec<Method> = (self.live)()
            .into_iter()
            .filter(|m| {
                m.entry == method::GAME_CHAT_SEND
                    && m.scene == Some(Scene::ChampSelect)
                    && m.tool.is_some()
                    && !m.windows.is_empty()
            })
            .collect();
        if found.is_empty() {
            return None;
        }
        let info = request
            .restore
            .and_then(|r| self.focus.window_info(r.window))
            .or_else(|| self.focus.foreground_info())?;
        if info.own_process {
            return None;
        }
        let process = info.process?;
        // 几个方法登记了同一个窗口：先挑现在用得了的（登记的先后），都用不了才拿第一个说为什么
        let covering = || found.iter().filter(|m| m.covers_window(&process));
        let picked = covering()
            .find(|m| m.off.is_none())
            .or_else(|| covering().next())?
            .clone();
        Some((picked, process))
    }

    /// 窗口方法给哪个游戏（第 4 步 8c 评审）：它的 `games` 里正开着的那个（总线上看到开了的，[`Self::games`]），都没开着时
    /// 是第一个。
    fn window_game(&self, found: &Method) -> Option<String> {
        let (_, running) = self.games();
        found
            .games
            .iter()
            .find(|g| running.iter().any(|r| r == *g))
            .or_else(|| found.games.first())
            .cloned()
    }

    /// 经登记了窗口的选人阶段方法发（第 4 步 8c）：插件开着、开关开着、这个游戏选人阶段挑出来的就是它 → 交给插件桥回调
    /// （和别的工具方法一样，[`Self::call_tool_method`]），插件的结果就是最终结果，不退回按键；插件或它要的开关关着 → 替玩家
    /// 发言的回 [`ChatFailure::ProviderOff`]，玩家自己的语音输入照旧往下走（按键）。挑出来的不是它（玩家给这个游戏选了别的）
    /// 也照旧往下走。返回 None = 往下走。
    fn send_via_window_method(
        &self,
        request: &ChatRequest,
        lines: &[String],
        deadline: Instant,
    ) -> Option<Result<ChatOutcome, ChatFailure>> {
        let (found, process) = self.window_method_for(request)?;
        let game_id = self.window_game(&found)?;
        if let Some(why) = found.off.clone() {
            // 和以前的客户端发法一样（`provider.off()` 只在挑中它时才看）：玩家给这个游戏选了别的发法、选人阶段挑得出来 → 不归它，
            // 照旧往下走
            let choices = self.settings.read().unwrap().game_methods.clone();
            let chosen = choices
                .get(&game_id)
                .and_then(|by_entry| by_entry.get(method::GAME_CHAT_SEND))
                .filter(|id| **id != found.id);
            if chosen.is_some_and(|id| {
                self.pick_method(&game_id, Scene::ChampSelect)
                    .is_some_and(|picked| &picked.id == id)
            }) {
                return None;
            }
            // 替玩家发言的：不往插件登记的窗口里按键（客户端里按 Enter 可能点到有焦点的按钮）；玩家自己的语音输入：照旧按键
            return (!request.picks_as().is_player())
                .then_some(Err(ChatFailure::ProviderOff { process, why }));
        }
        let picked = self.pick_method(&game_id, Scene::ChampSelect)?;
        if picked.id != found.id || picked.source != found.source {
            return None;
        }
        if !request.send {
            return Some(Err(ChatFailure::NoDraftHere));
        }
        let game = (self.games)()
            .into_iter()
            .find(|g| g.id == game_id)
            .map(|g| chat_game(&g))
            .unwrap_or_else(|| ChatGame {
                id: game_id.clone(),
                name: game_id.clone(),
                process_names: Vec::new(),
            });
        Some(self.call_tool_method(picked, &game, request, lines, deadline))
    }

    /// 交给插件的发法：不拿锁、不等修饰键、不切窗口（不按键）。插件的结果就是最终结果，不退回按键（D6、ADR 032）。
    fn send_via_provider(
        &self,
        provider: &dyn ChatProvider,
        request: &ChatRequest,
        lines: Vec<String>,
        deadline: Instant,
    ) -> Result<ChatOutcome, ChatFailure> {
        if !request.send {
            return Err(ChatFailure::NoDraftHere);
        }
        if request.cancel.is_cancelled() {
            return Err(ChatFailure::Cancelled);
        }
        let spec = provider.spec();
        let game = (self.games)()
            .into_iter()
            .find(|g| g.id == spec.game)
            .map(|g| self.channel_view(&chat_game(&g)));
        let (channel, channel_fell_back) = match &game {
            Some(game) => requested_channel(game, request.channel.as_ref()),
            None => (
                request
                    .channel
                    .as_ref()
                    .map_or(CHANNEL_TEAM.to_string(), |c| c.id.clone()),
                false,
            ),
        };
        let result = provider.send(ChatSend {
            game: spec.game.clone(),
            lines: lines.clone(),
            channel,
            deadline,
            cancel: request.cancel.clone(),
        });
        let result = match result {
            // 守住“Ok 至少发了一行”
            Ok(sent) if sent.sent_lines == 0 => Err(sent.stopped.unwrap_or_else(|| {
                ChatStop::new(StopCode::ClientRejected, "客户端说一行都没发出去，这次没发")
            })),
            other => other,
        };
        (self.note)(
            "send_to_game_provider",
            EventData {
                detail: Some(format!(
                    "plugin={} game={} lines={}",
                    provider.plugin(),
                    spec.game,
                    lines.len()
                )),
                outcome: Some(match &result {
                    Ok(sent) if sent.stopped.is_none() => "ok".into(),
                    Ok(_) => "partial".into(),
                    Err(stop) => stop.code.as_str().into(),
                }),
                ..Default::default()
            },
        );
        let sent = result.map_err(ChatFailure::Provider)?;
        let sent_lines = sent.sent_lines.min(lines.len());
        Ok(ChatOutcome {
            route: SendRoute::Client,
            plugin: Some(provider.plugin().to_string()),
            game: spec.game.clone(),
            game_name: game.map_or_else(|| spec.game.clone(), |g| g.display_name),
            channel: sent.channel,
            channel_name: sent.channel_name,
            channel_fell_back,
            sent: sent_lines == lines.len() && sent.stopped.is_none(),
            stopped: sent.stopped.map(ChatFailure::Provider),
            lines,
            sent_lines,
            waited_ms: 0,
        })
    }
}

/// 登记了窗口的选人阶段方法没做成 → 和以前的客户端发法一样的回执（第 4 步 8c 评审；外部 Agent 认 `stopped.code`，单向门）：
/// 插件在 `structuredContent.code` 里写了认得的种类（[`StopCode`]）的照它回 [`ChatFailure::Provider`]；到点、被“停下”收回的
/// 说可能已经发出去了（`clientNoReply`：插件可能已经交给客户端了，不重发）；别的照旧是插件方法的失败。
fn window_failure(failure: MethodFailure) -> ChatFailure {
    match failure {
        MethodFailure::Refused { code, message } => match StopCode::from_code(&code) {
            Some(code) => ChatFailure::Provider(ChatStop::new(code, message)),
            None => ChatFailure::Method(MethodFailure::Failed(message)),
        },
        MethodFailure::TimedOut => ChatFailure::Provider(ChatStop::new(
            StopCode::ClientNoReply,
            "没在期限内发完：这句可能已经发出去了，先看一眼聊天，别再发一遍",
        )),
        MethodFailure::Stopped => ChatFailure::Provider(ChatStop::new(
            StopCode::ClientNoReply,
            "发到一半被停下了：这句可能已经发出去了，先看一眼聊天，别再发一遍",
        )),
        other => ChatFailure::Method(other),
    }
}

impl SendToGame for GameChat {
    /// 发出去了（按了发送键、至少一行到了）就告诉 [`GameChat::with_on_sent`] 给的那一位（桌面端：放「设置 → 声音」的发送音效，
    /// ADR 070 第 2 期：谁发的都响）。只打进聊天框、一行都没发的不算。
    fn send(&self, request: ChatRequest) -> Result<ChatOutcome, ChatFailure> {
        let send = request.send;
        let result = self.send_once(request);
        if let (Ok(outcome), Some(on_sent)) = (&result, &self.on_sent) {
            if send && outcome.sent_lines > 0 {
                on_sent(outcome);
            }
        }
        result
    }
}

impl GameChat {
    fn send_once(&self, request: ChatRequest) -> Result<ChatOutcome, ChatFailure> {
        let started = self.clock.now();
        let lines = split_lines(&request.text, request.send)?;
        let deadline = request.deadline.unwrap_or(started + DEFAULT_DEADLINE);
        let cancel = request.cancel.clone();

        // 挑方法（D3，第 2 期；ADR 061）：前台是插件登记的窗口（选人阶段）、挑中的是插件的方法 → 交给插件，不按键
        if let Some((provider, process)) = self.provider_for(&request).filter(|(provider, _)| {
            let own = method::Method::chat_client(provider.plugin(), &provider.spec().game).id;
            self.pick_method(&provider.spec().game, Scene::ChampSelect)
                .is_some_and(|picked| picked.id == own)
        }) {
            match provider.off() {
                None => {
                    return self.send_via_provider(provider.as_ref(), &request, lines, deadline)
                }
                // 替玩家发言的：不往插件登记的窗口里按键（客户端里按 Enter 可能点到有焦点的按钮）
                Some(why) if !request.picks_as().is_player() => {
                    return Err(ChatFailure::ProviderOff { process, why })
                }
                // 玩家自己的语音输入：照旧按键（玩家拍板过“前台是什么窗就往哪发”）
                Some(_) => {}
            }
        }

        // 插件桥登记了窗口的选人阶段方法（第 4 步 8c）：前台是它的窗口、挑中的是它 → 交给插件桥回调；开关关着照上面的规矩
        if let Some(result) = self.send_via_window_method(&request, &lines, deadline) {
            return result;
        }

        // 插件桥登记的工具方法（入口回调，ADR 065 第 3 期）：挑中了就交给宿主拿锁、回调插件，不走下面的按键
        if let Some(result) = self.send_via_tool_method(&request, &lines, deadline) {
            return result;
        }

        // 排队：最多 5 秒，不超过截止时间。锁按真实时间等（测试的假时钟只管睡觉）。
        let lock_wait = deadline
            .saturating_duration_since(self.clock.now())
            .min(INPUT_LOCK_WAIT);
        let queued = Instant::now();
        let guard = self
            .lock
            .acquire(
                InputHolder::new(
                    request.caller.clone(),
                    InputUse::Chat { lines: lines.len() },
                ),
                queued + lock_wait,
                &|| cancel.is_cancelled(),
            )
            .map_err(|e| match e {
                LockError::Busy(busy) => ChatFailure::Busy(busy),
                LockError::Cancelled => ChatFailure::Cancelled,
                LockError::Revoked(reason) => ChatFailure::Revoked(reason),
                // 只有 game.act 拿锁会遇到（有自动化程序在跑）；发言照旧排队
                LockError::ProgramRunning => ChatFailure::Busy(InputBusy {
                    holder: None,
                    waited_ms: 0,
                }),
            })?;
        let mut waited_ms = queued.elapsed().as_millis() as u64;

        // 第一行之前先等修饰键（在切回窗口之前：等的时候取消了就不切）
        waited_ms += self.wait_modifiers(&cancel, deadline, Duration::ZERO)?;
        let mut restored = None;
        if let Some(restore) = request.restore {
            let back = self.focus.restore(restore.window);
            if back && !restore.settle.is_zero() {
                self.clock.sleep(restore.settle);
            }
            restored = Some((restore.window, back));
        }
        let fg = self.focus.foreground_info();
        if request.strict_target {
            strict_front(fg.as_ref(), restored)?;
        }
        let (games, running) = self.games();
        let chat_game = pick_game(fg.as_ref(), &games, &running, &request.picks_as())?;
        // 对局中的方法：玩家给这个游戏选过的 > 专门插件（清单里的按键数据，地基照着按，ADR 065）> 游戏库（这个游戏的一份；
        // 没对上游戏时“哪个游戏都行”的那一份）。地基不写死按键（ADR 069 第 2 期）：没有方法就不发
        let picked = self.pick_method(&chat_game.id, Scene::InGame);
        if picked.as_ref().is_some_and(|m| m.tool.is_some()) {
            // 工具方法本该在拿锁以前就交给插件桥（[`Self::send_via_tool_method`]）；走到这里是没有插件桥：只回执，不换按键
            drop(guard);
            let picked = picked.expect("刚看过");
            return self.call_tool_method(picked, &chat_game, &request, &lines, deadline);
        }
        let Some(keys) = picked.as_ref().and_then(|m| m.keys.clone()) else {
            drop(guard);
            return Err(ChatFailure::NoMethod {
                game: chat_game.name,
            });
        };
        let keys_plugin = picked
            .as_ref()
            .and_then(|m| m.plugin_id().map(str::to_string));
        let pick = request.channel_for(picked.as_ref(), &chat_game.id);
        let game = keys.wire(&chat_game);
        let (strategy, channel_fell_back) = pick_channel(&game, pick.as_ref())?;
        let mut wire = game.for_channel(&strategy);
        if !request.send {
            wire.send_key.clear();
        }
        // 按键数据声明了控制台通道：这一行走不走得通每行问一次（[`Injector::console`]）：走得通就走它，走不通照按键发
        let wants_console = wire.console_chat.is_some();
        let keys_wire = ChatTarget {
            console_chat: None,
            ..wire.clone()
        };
        let window = fg.map(|f| f.window);

        let mut outcome = ChatOutcome {
            route: SendRoute::Keys,
            plugin: keys_plugin,
            game: game.id.clone(),
            game_name: game.display_name.clone(),
            channel: strategy.id.clone(),
            channel_name: strategy.display_name.clone(),
            channel_fell_back,
            lines: lines.clone(),
            sent_lines: 0,
            sent: false,
            stopped: None,
            waited_ms: 0,
        };
        for (i, line) in lines.iter().enumerate() {
            let text = format!("{}{line}", strategy.text_prefix);
            let estimate = estimate_line(&wire, &text);
            let result = (|| {
                if cancel.is_cancelled() {
                    return Err(ChatFailure::Cancelled);
                }
                // 锁被收回了（“停下”、拿得太久）：后面的行不发，没发的不补
                if let Some(reason) = guard.revoked() {
                    return Err(ChatFailure::Revoked(reason));
                }
                if i > 0 {
                    // 行与行之间挡键窗口是关的：玩家这时按下的 Shift 会到游戏，不等就是 Shift+Enter
                    waited_ms += self.wait_modifiers(&cancel, deadline, estimate)?;
                    if window.is_some() && self.focus.foreground_window() != window {
                        return Err(ChatFailure::ForegroundChanged);
                    }
                }
                if self.clock.now() + estimate > deadline {
                    return Err(ChatFailure::TimeUp);
                }
                // 等修饰键的时候可能被收回了；这一行经这一次锁打：收回要等这一行打完，锁才交给下一个人，不会交错
                guard
                    .lease()
                    .run(|| {
                        if wants_console {
                            if cancel.is_cancelled() {
                                return Err(InjectError::new("发送已取消"));
                            }
                            match self.injector.console(&wire) {
                                Ok(send) => return send(&text).map(|()| SendRoute::Console),
                                Err(reason) => (self.note)(
                                    "console_chat_skipped",
                                    EventData {
                                        detail: Some(reason.into()),
                                        ..Default::default()
                                    },
                                ),
                            }
                        }
                        self.injector.send_line(&text, &keys_wire, cancel.clone())
                    })
                    .map_err(ChatFailure::Revoked)?
                    .map_err(ChatFailure::Inject)
            })();
            match result {
                Ok(route) => {
                    outcome.route = route;
                    outcome.sent_lines += 1;
                }
                Err(failure) if outcome.sent_lines == 0 => return Err(failure),
                Err(failure) => {
                    outcome.stopped = Some(failure);
                    break;
                }
            }
            if i + 1 < lines.len() {
                self.clock.sleep(LINE_INTERVAL);
            }
        }
        outcome.sent = outcome.sent_lines == lines.len();
        outcome.waited_ms = waited_ms;
        Ok(outcome)
    }
}

/// [`ChatRequest::strict_target`] 的检查（拿到锁、切回窗口以后，按键以前）：要切回的那个窗口切回来了、就在前台；
/// 前台不是 Kotone 自己、不是桌面或文件夹。
fn strict_front(
    fg: Option<&ForegroundInfo>,
    restored: Option<(TargetWindow, bool)>,
) -> Result<(), ChatFailure> {
    if let Some((window, back)) = restored {
        if !back || fg.map(|f| f.window) != Some(window) {
            return Err(ChatFailure::WindowGone);
        }
    }
    let fg = fg.ok_or(ChatFailure::NoForeground)?;
    if fg.own_process {
        return Err(ChatFailure::OwnWindow);
    }
    let process = fg.process.as_deref().unwrap_or("");
    if process.is_empty() || process.eq_ignore_ascii_case("explorer.exe") {
        return Err(ChatFailure::Desktop);
    }
    Ok(())
}

/// 一行一条：`\r\n` / `\n` / `\r` 都算换行，每行去首尾空白，丢掉空行（照 LeagueAkari 的
/// `lines.filter((line) => line.trim().length > 0)`）。
pub fn split_lines(text: &str, send: bool) -> Result<Vec<String>, ChatFailure> {
    let lines: Vec<String> = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    if lines.is_empty() {
        return Err(ChatFailure::EmptyText);
    }
    if lines.len() > MAX_LINES {
        return Err(ChatFailure::TooManyLines {
            lines: lines.len(),
            max: MAX_LINES,
        });
    }
    if let Some(i) = lines
        .iter()
        .position(|l| l.chars().count() > MAX_LINE_CHARS)
    {
        return Err(ChatFailure::LineTooLong {
            line: i + 1,
            max: MAX_LINE_CHARS,
        });
    }
    if !send && lines.len() > 1 {
        return Err(ChatFailure::MultiLineWithoutSend);
    }
    Ok(lines)
}

/// 认出来的游戏 → 发到哪个游戏。
fn chat_game(game: &KnownGame) -> ChatGame {
    ChatGame {
        id: game.id.clone(),
        name: game.name.clone(),
        process_names: game.process_names.clone(),
    }
}

/// 前台不是认得的游戏时：游戏库里“没对上游戏时”的那一份按键数据（回执里写“通用”）。
fn no_game() -> ChatGame {
    ChatGame {
        id: NO_GAME_ID.into(),
        name: NO_GAME_NAME.into(),
        process_names: Vec::new(),
    }
}

/// 按前台认游戏（ADR 041 D3 / D5；ADR 069 第 2 期起认得的游戏、在运行的游戏都是游戏库的状态）：
///
/// 1. 前台程序是游戏库认得的某个游戏 → 用它；
/// 2. 不是 → “现在在玩的游戏”（在运行的，最早开的那个；以前是设置里“选中的游戏配置”，游戏开了就切过去，ADR 069 起由游戏库
///    的状态回答）；也没有 → 没对上游戏（[`NO_GAME_ID`]，游戏库里“没对上游戏时”的按键数据）；
/// 3. 替玩家发言的（她、外部 Agent、自动化）再拦一道：前台是 Kotone 自己、桌面 / 资源管理器，或者有游戏在玩而前台不是它
///    → 不发（2026-11-18 她往桌面打字的教训）。没有游戏在玩时照旧什么前台都行；
/// 4. 玩家自己的语音输入不拦（玩家拍板：前台是什么窗就往哪发，用在玩的那个游戏的按键）。
pub fn pick_game(
    fg: Option<&ForegroundInfo>,
    games: &[KnownGame],
    running: &[String],
    caller: &Caller,
) -> Result<ChatGame, ChatFailure> {
    let process = fg.and_then(|f| f.process.as_deref()).unwrap_or("");
    let on_behalf = !caller.is_player();
    if on_behalf {
        let fg = fg.ok_or(ChatFailure::NoForeground)?;
        if fg.own_process {
            return Err(ChatFailure::OwnWindow);
        }
        if process.is_empty() || process.eq_ignore_ascii_case("explorer.exe") {
            return Err(ChatFailure::Desktop);
        }
    }
    if !process.is_empty() {
        if let Some(game) = games
            .iter()
            .find(|g| !g.process_names.is_empty() && g.matches(process))
        {
            return Ok(chat_game(game));
        }
    }
    match running
        .iter()
        .find_map(|id| games.iter().find(|g| &g.id == id))
    {
        Some(game) if on_behalf => Err(ChatFailure::NotAGame {
            process: process.to_string(),
            game: game.name.clone(),
        }),
        Some(game) => Ok(chat_game(game)),
        None => Ok(no_game()),
    }
}

/// 挑频道（ADR 041 D1）：缺省 = 游戏配置的默认频道。要的频道没有时**发给更多人不退、发给更少人可以退**：
/// 要“队伍”而没有 → 默认频道（单频道的游戏都是这样）；要“所有人”或别的而没有 → 不发。
/// 返回 (频道, 是否因为 `for_game` 不是这个游戏而退回了默认频道)。
pub fn pick_channel(
    game: &ChatTarget,
    pick: Option<&ChannelPick>,
) -> Result<(ChannelStrategy, bool), ChatFailure> {
    let default = game.channel_strategy(None);
    let Some(pick) = pick else {
        return Ok((default, false));
    };
    if pick.for_game.as_deref().is_some_and(|g| g != game.id) {
        // 语音输入：选的频道属于别的游戏（玩家切了游戏）→ 默认频道
        let fell_back = pick.id != default.id;
        return Ok((default, fell_back));
    }
    if let Some(found) = game
        .channels_effective()
        .into_iter()
        .find(|c| c.id == pick.id)
    {
        return Ok((found, false));
    }
    if pick.id == CHANNEL_TEAM && default.id != CHANNEL_ALL {
        return Ok((default, false));
    }
    Err(ChatFailure::NoSuchChannel {
        channel: channel_label(&pick.id).to_string(),
        game: game.display_name.clone(),
    })
}

/// 交给插件的发法时要哪个频道（id）：缺省 = 游戏配置的默认频道；语音输入选的频道属于别的游戏 → 默认频道
/// （和 [`pick_channel`] 前两条一样）。插件那边只有“这里有这个频道就发、没有就不发”（不退，ADR 041 第 2 期）。
/// 返回 (频道 id, 是否因为 `for_game` 不是这个游戏而退回了默认频道)。
pub fn requested_channel(game: &ChatTarget, pick: Option<&ChannelPick>) -> (String, bool) {
    let default = game.channel_strategy(None).id;
    match pick {
        None => (default, false),
        Some(pick) if pick.for_game.as_deref().is_some_and(|g| g != game.id) => {
            let fell_back = pick.id != default;
            (default, fell_back)
        }
        Some(pick) => (pick.id.clone(), false),
    }
}

fn channel_label(id: &str) -> &str {
    match id {
        CHANNEL_TEAM => "队伍",
        CHANNEL_ALL => "所有人",
        other => other,
    }
}

/// 估一行要多久（用来判断截止时间前来不来得及）：按键时长、配置里的延时、打字、挡键尾巴、余量。
pub fn estimate_line(profile: &ChatTarget, text: &str) -> Duration {
    let mut ms = LINE_TAIL_MS + LINE_MARGIN_MS;
    if !profile.open_chat_key.trim().is_empty() {
        ms += KEY_PRESS_MS + u64::from(profile.pre_open_delay_ms);
    }
    if profile.prefer_clipboard_paste {
        ms += u64::from(profile.pre_paste_delay_ms) + KEY_PRESS_MS + CLIPBOARD_RESTORE_MS;
    } else {
        // 64 个 UTF-16 单元一批 SendInput
        ms += (text.encode_utf16().count() as u64).div_ceil(64) * 5;
    }
    if !profile.send_key.trim().is_empty() {
        ms += u64::from(profile.pre_send_delay_ms) + KEY_PRESS_MS;
    }
    Duration::from_millis(ms)
}

#[cfg(test)]
mod tests;
