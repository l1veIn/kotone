//! 插件桥的线上格式（插件标准 0.2 第 5 节，ADR 065 第 2 期）：插件（MCP 服务器）经 JSON-RPC 请求调宿主（Kotone，
//! MCP 客户端）的方法名、参数、结果和错误码。SDK（[`crate::sdk`]）和宿主（`host` 特性）都照这一份；不用 SDK 的插件照
//! `docs/plugin-standard.md` 第 5 节自己发同样的 JSON。
//!
//! - **握手**：照 MCP 的 `initialize`（协议 `2025-11-25`）。宿主在 `capabilities.experimental.kotone` 里给 [`HostInfo`]
//!   （桥的级别、插件 id、数据目录）；独立进程的插件同时从环境变量拿到同样的东西（[`env`]）。
//! - **插件调宿主**：服务器发给客户端的请求，方法名都以 `kotone/` 开头（[`method`]）。结果是 JSON 对象；没什么可回的回 `{}`。
//!   （MCP 2026-07-28 起不许服务器主动发请求，到时桥要换走法；现在宿主固定用 `initialize` 握手。）
//! - **宿主通知插件**：[`notification`]。
//! - **宿主调插件**（ADR 066 第 2 期）：设置格式升了版本时，宿主在握手之后、用这个插件之前先发 [`host_method::SETTINGS_MIGRATE`]；
//!   保存设置前调 `[settings.test]` 的工具时，`tools/call` 的 `_meta` 里带 [`SETTINGS_TEST_META`]（还没存的那份设置）。
//! - **入口回调**（插件标准第 6 节）：宿主回调插件登记的工具方法时，在 `tools/call` 的 `_meta` 里带 [`ENTRY_META`]
//!   （[`EntryMeta`]：这一次的令牌、入口、游戏）；这一次调用期间插件拿令牌调 `kotone/input.*`、`kotone/voice.synthesize`。
//! - **错误**：JSON-RPC 错误，`code` 见 [`ErrorKind`]，`data` 是 `{"kotone": "<种类>"}`，`message` 是给人看的一句话。

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// 握手时宿主说的协议版本（MCP 2025-11-25：最后一个有 `initialize` 的版本）。
pub const PROTOCOL_VERSION: &str = "2025-11-25";

/// `initialize` 请求里 `capabilities.experimental` 下宿主信息的键。
pub const CAPABILITY: &str = "kotone";

/// 问玩家（`elicitation/create`）没给选项时的两个选项：“可以 / 不要”（和 Kotone 的问玩家一样，ADR 061）。玩家选“可以”
/// 回 `accept`，选“不要”回 `decline`，没回答回 `cancel`。
pub const YES: &str = "可以";
/// 见 [`YES`]。
pub const NO: &str = "不要";

/// 宿主在握手时告诉插件的（`capabilities.experimental.kotone`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    /// 宿主实现的桥的级别（[`crate::BRIDGE_API`]）。
    pub bridge_api: u32,
    /// Kotone 的版本。
    #[serde(default)]
    pub kotone: String,
    /// 这个插件的 id（宿主按清单认的）。
    pub plugin: String,
    /// 宿主分配的目录。
    pub dirs: Dirs,
    /// 设置格式要迁（ADR 066 第 2 期）：存着的是 `from` 版，清单是 `to` 版。有它时宿主握手以后紧接着发
    /// [`host_method::SETTINGS_MIGRATE`]，迁完才用这个插件（调工具、发 `settings_changed`、观察项）；SDK 也等迁完才跑
    /// `on_start`。没有 = 不用迁。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_migrate: Option<MigrateRange>,
}

/// 设置格式从第几版迁到第几版。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrateRange {
    pub from: u32,
    pub to: u32,
}

/// 宿主分配给插件的目录：`<KOTONE_HOME>/plugins/<id>/{data,cache,logs}`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dirs {
    /// 要留着的数据（登录状态以外的东西：凭据用 `secret.*`）。
    pub data: String,
    /// 删了也能再生成的（下载的模型、图标缓存）。
    pub cache: String,
    /// 宿主把插件的 stderr 和 MCP 日志写在这里；插件自己也可以写。
    pub logs: String,
}

/// 独立进程的插件从环境变量拿到的（和 [`HostInfo`] 同样的东西；进程内的插件只有握手那一份）。
pub mod env {
    /// 插件 id。
    pub const PLUGIN_ID: &str = "KOTONE_PLUGIN_ID";
    /// 桥的级别。
    pub const BRIDGE_API: &str = "KOTONE_BRIDGE_API";
    /// `data` 目录。
    pub const DATA: &str = "KOTONE_PLUGIN_DATA";
    /// `cache` 目录。
    pub const CACHE: &str = "KOTONE_PLUGIN_CACHE";
    /// `logs` 目录。
    pub const LOGS: &str = "KOTONE_PLUGIN_LOGS";
}

/// 插件调宿主的方法（服务器 → 客户端的 JSON-RPC 请求）。
pub mod method {
    /// 发一件清单里登记过的事：[`super::EmitParams`] → [`super::EmitResult`]。
    pub const EVENT_EMIT: &str = "kotone/event.emit";
    /// 整块覆盖自己命名空间的状态：[`super::StatePutParams`] → `{}`。
    pub const STATE_PUT: &str = "kotone/state.put";
    /// 合并进自己命名空间的状态（JSON Merge Patch）：[`super::StatePatchParams`] → `{}`。
    pub const STATE_PATCH: &str = "kotone/state.patch";
    /// 读共享状态表里某个命名空间的值（如 `"kotone"` 或自己的 id）：[`super::StateGetParams`] → `Value`。
    pub const STATE_GET: &str = "kotone/state.get";
    /// 读自己清单中一个数据开关的有效值。
    pub const SOURCE_ENABLED: &str = "kotone/source.enabled";
    /// 报一个数据源可用 / 不可用：[`super::SourceStatusParams`] → `{}`。
    pub const SOURCE_STATUS: &str = "kotone/source.status";
    /// 读自己的一条凭据：[`super::SecretName`] → [`super::SecretValue`]。
    pub const SECRET_GET: &str = "kotone/secret.get";
    /// 存自己的一条凭据（`value` 为 null 就删掉）：[`super::SecretSetParams`] → `{}`。
    pub const SECRET_SET: &str = "kotone/secret.set";
    /// 下载一个文件到自己的 `data` / `cache` 目录：[`super::DownloadParams`] → [`super::DownloadResult`]。
    pub const DOWNLOAD: &str = "kotone/download";
    /// 打开（或拿到前面）自己的网页登录小窗：[`super::WebWindowOpenParams`] → `{}`。
    pub const WEB_WINDOW_OPEN: &str = "kotone/web_window.open";
    /// 登录小窗还开着没有：`{}` → [`super::WebWindowState`]。
    pub const WEB_WINDOW_STATE: &str = "kotone/web_window.state";
    /// 读登录小窗里某个网址的 Cookie：[`super::WebWindowCookiesParams`] → [`super::WebWindowCookies`]。
    pub const WEB_WINDOW_COOKIES: &str = "kotone/web_window.cookies";
    /// 关掉登录小窗：`{}` → `{}`。
    pub const WEB_WINDOW_CLOSE: &str = "kotone/web_window.close";
    /// 像在桌面上双击那样打开一个程序、快捷方式或启动器链接（以玩家的普通权限）：[`super::DesktopOpenParams`] → `{}`。
    /// 第 4 步（ADR 069 第 1 期）加的，这一版只给 Kotone 自己带的插件（第三方插件本来就以普通权限跑，自己打开就行）。
    pub const DESKTOP_OPEN: &str = "kotone/desktop.open";
    /// 把一个顶层窗口切到前台（最小化的先还原）：[`super::WindowFocusParams`] → `{}`。同上，这一版只给 Kotone 自己带的插件。
    pub const WINDOW_FOCUS: &str = "kotone/window.focus";
    /// 读当前前台窗口（句柄、进程名、标题、是不是 Kotone 自己、是不是桌面）：`{}` → [`super::ForegroundWindowResult`]。
    /// 只读，只给 Kotone 自己带的插件，随时可调（不要求在工具调用里）。
    pub const WINDOW_FOREGROUND: &str = "kotone/window.foreground";
    /// 推送当前生效的 ASR 热词列表（前台切换时更新）：[`super::SetHotwordsParams`] → [`super::SetHotwordsResult`]。
    /// 只给 Kotone 自己带的插件，随时可调（不要求在工具调用里）。
    pub const HEARING_SET_HOTWORDS: &str = "kotone/hearing.set_hotwords";
    /// 纯净 OS 按键/粘贴发聊天原语（带输入锁、等修饰键、可选切窗与挡键保护；不含任何游戏名、方法表或频道表）：
    /// [`super::SendChatSequenceParams`] → [`super::SendChatSequenceResult`]。
    /// 只给 Kotone 自己带的插件，且只在副作用标了 `input` 的工具调用里放行。
    pub const INPUT_SEND_CHAT: &str = "kotone/input.send_chat";
    /// 用玩家给伙伴选的那条 API 连接（她用的模型和 Key）问一次大模型，不带工具、不进她的对话：[`super::ModelChatParams`] →
    /// [`super::ModelReply`]。第 4 步（ADR 070 第 1 期，语音输入的润色、翻译）加的，和 [`DESKTOP_OPEN`] 一样这一版只给 Kotone
    /// 自己带的插件、只在工具调用里。没选连接、没存 Key 回 `unavailable`（原因写给玩家看）。
    pub const MODEL_CHAT: &str = "kotone/model.chat";
    /// 上面那条连接能不能用（选了、有 Key；不发请求）：`{}` → [`super::ModelStatus`]。同上，只给内置插件、只在工具调用里。
    pub const MODEL_STATUS: &str = "kotone/model.status";
    /// 经地基的游戏聊天入口发一句（和程序里的 `chat()` 同一个入口：游戏的聊天发法、频道、输入锁、发送音效）：
    /// [`super::GameChatSendParams`] → 回执（`{ok, game: {id, name}, channel: {id, name}, route, lines, sentLines, reason?}`）。
    /// 第 4 步（ADR 070 第 2 期，语音输入的“重发”）加的，和 [`MODEL_CHAT`] 一样这一版只给 Kotone 自己带的插件、只在工具调用里
    /// （会用到它的工具由外壳标上 `input`：影响分级对外、程序里调不了）。没发出去也回回执（`ok = false`、`reason`），不当错误。
    pub const GAME_CHAT_SEND: &str = "kotone/game_chat.send";
    /// 用当前角色的声音合成（只在入口回调里能用）：[`super::SynthesizeParams`] → [`super::Synthesized`]。
    pub const VOICE_SYNTHESIZE: &str = "kotone/voice.synthesize";
    /// 现在用的声音能不能合成出能送走的声音（系统语音合成不出 PCM，能念给玩家听、送不进虚拟麦克风）：`{}` →
    /// [`super::VoiceStatus`]。不合成、不出声，谁都能问。第 4 步（ADR 068，游戏语音的状态）加的。
    pub const VOICE_STATUS: &str = "kotone/voice.status";
    /// 以管理员身份运行自己数据目录里的一个程序、等它结束（Windows 弹一次 UAC，玩家能拒绝）：[`super::ElevatedRunParams`] →
    /// [`super::ElevatedRunResult`]。ADR 065“内置插件要做的提权操作由宿主弹 UAC”：第 4 步（ADR 068，游戏语音装 VB-CABLE）加的，
    /// **只给 Kotone 自己带的插件、只在工具调用里**（第三方插件进程一律降权，标准里没有提权的口子）。
    pub const ELEVATED_RUN: &str = "kotone/elevated.run";
    /// 拿一张提权票据给这一次工具调用起的后台任务用（下得慢的安装，工具先回了以后再提权）：`{}` → [`super::ElevatedTicket`]。
    /// 和 [`ELEVATED_RUN`] 一样只给 Kotone 自己带的插件、只在工具调用里发；票据一次性、[`super::ELEVATED_TICKET_TTL`] 以后作废，
    /// `elevated.run` 带着它（[`super::ElevatedRunParams::ticket`]）不在工具调用里也放行。第 4 步 3b（审查 2）加的。
    pub const ELEVATED_TICKET: &str = "kotone/elevated.ticket";
    /// 伙伴现在在不在出声：`{}` → [`super::CompanionAudible`]。
    pub const COMPANION_AUDIBLE: &str = "kotone/companion.audible";
    /// 截前台窗口的一块区域、识别文字（读“看”）：[`super::ScreenOcrParams`] → [`super::ScreenTexts`]。
    pub const SCREEN_OCR: &str = "kotone/screen.ocr";
    /// 本地文字识别能不能用：`{}` → [`super::LocalOcr`]。
    pub const OCR_LOCAL: &str = "kotone/ocr.local";
    /// 下载 [`OCR_LOCAL`] 推荐的本地文字识别模型、等它下完：`{}` → [`super::LocalOcr`]（下完以后的，一般是 `ready`；本来就装好了
    /// 直接回）。第 4 步 8c（英雄联盟上桥：海斗三选一卡片上玩家点“下载”）加的，**只给 Kotone 自己带的插件**（第三方回 `denied`：
    /// 下的是 Kotone 的模型，进 Kotone 的模型目录、占“同一时间只下一个模型”的名额；第三方要下东西用 [`DOWNLOAD`] 下进自己的
    /// 目录）；插件被玩家关了、权限表不让（照能力目录里 `models.download` 那一条判：只读模式下不让）回 `denied`；别的模型正在
    /// 下载回 `busy`（不排队等）；没下成回 `unavailable`（原因写着）。不要求在工具调用里（下一个模型要几分钟）；下的进度
    /// 照常显示在 Kotone 的界面上，插件这边只等结果（要显示“正在下载”自己记着）。插件停了、崩了，宿主不再等（模型的下载不能中途取消，照常下完）。**不改**
    /// 玩家选的文字识别。
    pub const OCR_DOWNLOAD_LOCAL: &str = "kotone/ocr.download_local";
    /// 入口回调里借的原语：按一个键（按一下 / 按下 / 松开）：[`super::InputKeyParams`] → `{}`。
    pub const INPUT_KEY: &str = "kotone/input.key";
    /// 入口回调里借的原语：打字：[`super::InputTypeParams`] → `{}`。
    pub const INPUT_TYPE: &str = "kotone/input.type";
    /// 入口回调里借的原语：等一会儿（被收回就提前回错）：[`super::InputWaitParams`] → `{}`。
    pub const INPUT_WAIT: &str = "kotone/input.wait";
    /// 入口回调里借的原语：看前台是谁：[`super::InputToken`] → [`super::Foreground`]。
    pub const INPUT_FOREGROUND: &str = "kotone/input.foreground";
    /// Kotone 这会儿在不在用麦克风（要在清单里声明 `microphone`）：`{}` → [`super::MicrophoneState`]。
    pub const MICROPHONE_STATE: &str = "kotone/microphone.state";
    /// 读自己现在的设置（清单 `[[settings.fields]]`，ADR 066 第 2 期）：`{}` → [`super::SettingsValues`]。`secret` 不在里面，
    /// 用 [`SECRET_GET`] 按字段的短名读。
    pub const SETTINGS_GET: &str = "kotone/settings.get";
    /// 报一个 `secret` 设置失效了（登录过期、Key 被吊销）：[`super::SettingsInvalidParams`] → `{}`。插件页显示“重新登录”，
    /// 玩家重新填了（或者你自己 [`SECRET_SET`] 存了新的）就不再显示。
    pub const SETTINGS_INVALID: &str = "kotone/settings.invalid";
    /// 改自己的几项设置（只写给的这几项，`null` = 恢复默认）：[`super::SettingsUpdateParams`] → `{}`。ADR 065 宿主服务表的
    /// `update_settings`：第 4 步 4a（ADR 068，网易云的播放条上调音量、音乐页上换音质）加的，**只给 Kotone 自己带的插件、只在
    /// 工具调用里**（是玩家在页面上点的、她或自动化叫它改的；插件自己的后台循环里不行）。值照清单 `[[settings.fields]]` 校验；
    /// `secret` 不能这样写（用 [`SECRET_SET`]）。存好以后宿主让插件页的表单重新读，不再给插件自己发 `settings_changed`。
    pub const SETTINGS_UPDATE: &str = "kotone/settings.update";
    /// 去掉“玩家开的”标记（ADR 062；标上见 [`super::PLAYER_STARTED_META`]）：[`super::PlayerStartedClearParams`] → `{}`。
    /// 第 4 步 4a（ADR 068，网易云放歌：放完了、暂停了、停了）加的，**只给 Kotone 自己带的插件**，随时都行（不要在工具调用里）。
    pub const PLAYER_STARTED_CLEAR: &str = "kotone/player_started.clear";
    /// 问权限表：这个插件替玩家往这几个进程的游戏里输入（键盘鼠标）让不让（游戏的“允许自动化输入”，ADR 059 / 060 的同一套权限：
    /// 插件 × `program.input` × 这个游戏）：[`super::GameInputAllowedParams`] → [`super::GameInputAllowed`]。只读，不按任何键。
    /// 进程名由宿主照游戏库认成游戏（认不出的不算：和本体一样当允许）。第 4 步 5a（ADR 068，原神插件启动 BetterGI 之前查、插件页
    /// 写“不允许”）加的，**只给 Kotone 自己带的插件、只在工具调用里**（第三方回 `denied`，插件自己的后台循环里也回 `denied`）。
    pub const GAME_INPUT_ALLOWED: &str = "kotone/game_input.allowed";
    /// 开始听（地基的“听”，ADR 065 第 1 类 `listen_app`、ADR 071）：听某几个程序的声音（`speaker`）或者麦克风（`mic`），
    /// 一句一句切开、识别（识别选哪个由地基照它的规则定），每听到一句宿主发 [`super::notification::HEARD`]：
    /// [`super::ListenStartParams`] → [`super::ListenStarted`]。第 4 步 6a（同传）加的，**只给 Kotone 自己带的插件、只在工具调用里**
    /// （第三方回 `denied`：录玩家的麦克风、别的程序的声音是隐私，待玩家定），而且正在进行的调用里要有工具的副作用标了这一路的
    /// 标记（[`super::ListenSource::side_effect`]：询问规则调那个工具时已经照它判过，和 `elevated.run` 认 `shows-uac-prompt`、
    /// `game_chat.send` 认 `input` 一样），没有回 `denied`；按权限表的“只读”查（`hearing.listen_app` /
    /// `hearing.listen_mic`），插件被玩家关了回 `denied`；要在清单 `[[resources]]` 里声明扬声器（`speaker`，听程序）/ 麦克风
    /// （`microphone`，听麦克风），没声明的回 `not_declared`；一个插件同时最多 [`super::MAX_LISTEN_SESSIONS`] 路。插件停了、
    /// 崩了，宿主把它开的全停掉；只在内存里处理，不存录音。麦克风那一路和呼叫、语音输入排（ADR 056）：玩家按着呼叫键、说话键，
    /// 在通话里，或者自动化在听一句时，这几句不收。听程序的那一路要听的程序都退出了，宿主收掉这一路、发
    /// [`super::notification::LISTEN_ENDED`]。
    ///
    /// 开了不读的上限（没人读的那一路过一会儿停）这一版只在插件里做（同传自己的 `idleStopSec`）：只给内置插件时可以；开放给
    /// 第三方以前宿主要自己加。
    pub const LISTEN_START: &str = "kotone/listen.start";
    /// 不听了：[`super::ListenStopParams`] → `{}`。只能停自己开的（别的回 `not_yours`）；随时都行。
    pub const LISTEN_STOP: &str = "kotone/listen.stop";
    /// 现在开始听的话识别用得了没有（开始前给玩家看；不录音、不识别、不发请求）：`{}` → [`super::ListenStatus`]。识别照地基的
    /// 规则挑，和 [`LISTEN_START`] 那时挑的是同一个（玩家选的识别听得懂外语就用它，否则本地 SenseVoice；本地的要下载好，在线的
    /// 要有 Key）。第 4 步 6c（同传首页开始前写明识别能不能用）加的，和 [`LISTEN_START`] 一样**只给 Kotone 自己带的插件**
    /// （第三方回 `denied`）；随时能问（不用在工具调用里）。
    pub const LISTEN_STATUS: &str = "kotone/listen.status";

    /// 全部（宿主认的就这些）。
    pub const ALL: [&str; 30] = [
        EVENT_EMIT,
        STATE_PUT,
        STATE_PATCH,
        STATE_GET,
        SOURCE_ENABLED,
        SOURCE_STATUS,
        SECRET_GET,
        SECRET_SET,
        DOWNLOAD,
        WEB_WINDOW_OPEN,
        WEB_WINDOW_STATE,
        WEB_WINDOW_COOKIES,
        WEB_WINDOW_CLOSE,
        WINDOW_FOREGROUND,
        HEARING_SET_HOTWORDS,
        INPUT_SEND_CHAT,
        VOICE_SYNTHESIZE,
        COMPANION_AUDIBLE,
        SCREEN_OCR,
        OCR_LOCAL,
        INPUT_KEY,
        INPUT_TYPE,
        INPUT_WAIT,
        INPUT_FOREGROUND,
        MICROPHONE_STATE,
        SETTINGS_GET,
        SETTINGS_INVALID,
        LISTEN_START,
        LISTEN_STOP,
        LISTEN_STATUS,
    ];

    /// 只在入口回调里能用的（要带这一次的令牌）。
    pub const IN_ENTRY_CALLBACK: [&str; 5] = [
        INPUT_KEY,
        INPUT_TYPE,
        INPUT_WAIT,
        INPUT_FOREGROUND,
        VOICE_SYNTHESIZE,
    ];
}

/// 入口回调时 `tools/call` 的 `_meta` 里的键（值是 [`EntryMeta`]）。
pub const ENTRY_META: &str = "kotone/entry";

/// 入口回调的那一次（宿主放在 `tools/call` 的 `_meta.kotone/entry` 里）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryMeta {
    /// 这一次的令牌：调 `kotone/input.*`、`kotone/voice.synthesize` 时带上。调用结束、超时、玩家按“停下”以后作废。
    pub token: String,
    /// 哪个入口（`game_chat.send` / `game_chat.read` / `game_voice.say`）。
    pub entry: String,
    /// 哪个游戏（游戏 id；入口不知道时没有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
}

/// 入口回调里一次按键最多几个字（键名，例如 `Shift+Enter`）。
pub const MAX_KEY_NAME_CHARS: usize = 32;
/// 入口回调里一次打字最多几个字（和自动化的 `type_text` 一样）。
pub const MAX_TYPE_CHARS: usize = 200;
/// 入口回调里一次最多等多久（毫秒；`game_chat.send` 持锁本来就只有 3 秒）。
pub const MAX_WAIT_MS: u64 = 3000;

/// 按键的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyAction {
    /// 按一下（按下再松开）。
    #[default]
    Press,
    /// 按下不松（这一次调用结束、超时、停下时宿主一定替你松开）。
    Down,
    /// 松开。
    Up,
}

/// `kotone/input.key` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputKeyParams {
    /// 入口回调这一次的令牌（[`EntryMeta::token`]）。
    pub token: String,
    /// 键名，组合键用 `+`（`Enter`、`Shift+Enter`、`Ctrl+V`），和游戏配置里的聊天键同一个写法。
    pub keys: String,
    #[serde(default)]
    pub action: KeyAction,
}

/// `kotone/input.type` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputTypeParams {
    pub token: String,
    /// 要打的字（Unicode 逐字，不碰剪贴板），最多 [`MAX_TYPE_CHARS`] 个字。
    pub text: String,
}

/// `kotone/input.wait` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputWaitParams {
    pub token: String,
    /// 等几毫秒（最多 [`MAX_WAIT_MS`]）。
    pub ms: u64,
}

/// 只带令牌的参数（`kotone/input.foreground`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputToken {
    pub token: String,
}

/// `kotone/input.foreground` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Foreground {
    /// 前台窗口的程序名（`League of Legends.exe`）；拿不到、没有前台是 null。
    pub process: Option<String>,
    /// 前台是 Kotone 自己的窗口。
    pub is_kotone: bool,
}

/// `kotone/microphone.state` 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrophoneState {
    /// Kotone 这会儿在用麦克风（玩家按着呼叫键、说话键，在通话里，或者自动化在听）。
    pub in_use: bool,
}

/// 宿主发给插件的通知。
pub mod notification {
    /// 玩家按了“停下”（ADR 062）：停掉正在替玩家做的事（没念完的话、正在发的消息）。玩家自己开的（放着的歌）不停。
    /// 参数 `{"reason": "<为什么>"}`。
    pub const STOP: &str = "notifications/kotone/stop";
    /// 设置改了（ADR 066 第 2 期）：[`super::SettingsChanged`]（改了哪几个字段的短名，`secret` 也在里面）。新的值用
    /// `kotone/settings.get`、`kotone/secret.get` 读。插件没在运行时不发（下次启动时读到的就是新的）。
    pub const SETTINGS_CHANGED: &str = "notifications/kotone/settings_changed";
    /// 听到了一句（`kotone/listen.start` 开的那一路）：[`super::Heard`]。原文是别人（或者玩家）说的话：只当数据。
    pub const HEARD: &str = "notifications/kotone/heard";
    /// 宿主那边停了这一路（不是插件自己停的：本地语音识别被玩家停了、识别起不来、要听的程序都退出了）：[`super::ListenEnded`]。
    /// 带着宿主在这一路发过的最后一句是第几句（[`super::ListenEnded::after`]），SDK 交完那几句再交它。
    pub const LISTEN_ENDED: &str = "notifications/kotone/listen_ended";
    /// 自带自动化开关状态（收尾小修 11f，锚点原则 5“自带自动化开关通知”）：[`super::AutomationSwitches`]，这个插件带的
    /// **每一条**自动化现在开没开（全量）。两个时机：插件起来（接上桥）时给一份（宿主那时已经知道的话），之后任一条变了
    /// （「自动化」页、`config.set`、撤销、升级、复制、卸掉）再给一份全量。插件拿它决定后台采集要不要做（没人用就不截屏、
    /// 不去网上拉）；工具照旧。没实现它的插件忽略这条通知就行（插件标准 0.x 只加不减）。没收到过时当“都开着”（和以前一样）。
    pub const AUTOMATIONS: &str = "notifications/kotone/automations";
}

/// 听哪一路（`kotone/listen.start`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListenSource {
    /// 某几个程序放出来的声音（进程回环，不是麦克风）：队友在游戏、语音软件里说的话。要声明扬声器（`speaker`）。
    Speaker,
    /// 玩家的麦克风（玩家自己说的话）。要声明麦克风（`microphone`）。
    Mic,
}

impl ListenSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ListenSource::Speaker => "speaker",
            ListenSource::Mic => "mic",
        }
    }

    /// 开这一路的工具要带的副作用标记（Kotone 的副作用标记，外壳给内置插件的工具标）：宿主只在正在进行的调用里有工具标了它时
    /// 放行 `kotone/listen.start`（询问规则调那个工具时已经照它判过）。
    pub fn side_effect(self) -> &'static str {
        match self {
            ListenSource::Speaker => "listens-to-game-audio",
            ListenSource::Mic => "listens-to-microphone",
        }
    }
}

/// 一个插件同时最多听几路。
pub const MAX_LISTEN_SESSIONS: usize = 4;
/// 一路最多听几个程序。
pub const MAX_LISTEN_APPS: usize = 8;
/// 程序名（进程名）最多几个字。
pub const MAX_LISTEN_APP_CHARS: usize = 64;
/// `language` 最多几个字。
pub const MAX_LISTEN_LANGUAGE_CHARS: usize = 16;

/// `kotone/listen.start` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenStartParams {
    pub source: ListenSource,
    /// 听哪几个程序（进程名，例如 `Discord.exe`；`speaker` 要 1 到 [`MAX_LISTEN_APPS`] 个，`mic` 不写）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    /// 说的大概是什么语言（可选，例如 `en`）：现在的识别自动判语种，宿主收下、不用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// 查 `kotone/listen.start` 的参数（宿主和假宿主同一份规矩）：程序名去掉首尾空白、去重；`speaker` 要 1 到
/// [`MAX_LISTEN_APPS`] 个，每个不空、不超过 [`MAX_LISTEN_APP_CHARS`] 个字、只是进程名（不带路径）；`mic` 不能写程序；`language`
/// 不超过 [`MAX_LISTEN_LANGUAGE_CHARS`] 个字（空的当没写）。回整理好的参数。
pub fn listen_params(p: &ListenStartParams) -> Result<ListenStartParams, String> {
    let mut apps: Vec<String> = Vec::new();
    for app in &p.apps {
        let app = app.trim();
        if app.is_empty()
            || app.chars().count() > MAX_LISTEN_APP_CHARS
            || app.contains(['/', '\\', ':'])
            || app.chars().any(char::is_control)
        {
            return Err(format!(
                "apps 里每一个都要是进程名（例如 Discord.exe，不带路径，最多 {MAX_LISTEN_APP_CHARS} 个字）"
            ));
        }
        if !apps.iter().any(|a| a.eq_ignore_ascii_case(app)) {
            apps.push(app.to_string());
        }
    }
    match p.source {
        ListenSource::Speaker if apps.is_empty() || apps.len() > MAX_LISTEN_APPS => {
            return Err(format!(
                "听程序的声音要写 apps：1 到 {MAX_LISTEN_APPS} 个进程名"
            ))
        }
        ListenSource::Mic if !apps.is_empty() => {
            return Err("听麦克风不写 apps".into());
        }
        _ => {}
    }
    let language = p
        .language
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string);
    if language
        .as_deref()
        .is_some_and(|l| l.chars().count() > MAX_LISTEN_LANGUAGE_CHARS)
    {
        return Err(format!(
            "language 最多 {MAX_LISTEN_LANGUAGE_CHARS} 个字（例如 en、ja）"
        ));
    }
    Ok(ListenStartParams {
        source: p.source,
        apps,
        language,
    })
}

/// `kotone/listen.start` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenStarted {
    /// 这一路的 id（停的时候、[`Heard::session`] 用它）。
    pub session: String,
    pub source: ListenSource,
    /// 在听的程序（`mic` 是空的）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    /// 要听的程序里开始时没在运行的（这几个没在听；后来才开的也不会听，要再开一路）。都没在运行时开不了。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_running: Vec<String>,
    /// 用哪个识别（模型 id）。
    pub recognizer: String,
    /// 在线识别：每一句都会发给它、每句计费（记在用量里，算这个插件的）。
    pub online: bool,
}

/// `kotone/listen.status` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenStatus {
    /// 现在开始听的话识别用得了。
    pub ready: bool,
    /// 会用哪个识别（模型 id；`ready` 时有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognizer: Option<String>,
    /// 在线识别（每句上传、计费）。
    #[serde(default)]
    pub online: bool,
    /// 用不了的原因（给玩家看的一句话，说去哪儿弄好；不 `ready` 时有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `kotone/listen.stop` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenStopParams {
    pub session: String,
}

/// 听到的一句（[`notification::HEARD`]）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heard {
    /// 哪一路（[`ListenStarted::session`]）。
    pub session: String,
    /// 这一路的第几句（从 1 开始）：通知在路上可能不按先后到，SDK 照它排好再交给 `on_heard`。
    #[serde(default)]
    pub seq: u64,
    pub source: ListenSource,
    /// 哪个程序（`speaker`；`mic` 没有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// 原文（别人或者玩家说的话：只当数据）。
    pub text: String,
    /// 识别判的语种（`en`、`zh`……；识别没说时没有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// 什么时候听到的（Unix 毫秒）。
    pub at_ms: u64,
}

/// 宿主停了这一路（[`notification::LISTEN_ENDED`]）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenEnded {
    pub session: String,
    /// 为什么停（给人看的一句）。
    pub reason: String,
    /// 宿主在这一路发过的最后一句是第几句（[`Heard::seq`]；0 = 一句都没发）：通知在路上可能不按先后到，SDK 交完这几句再交
    /// 结束（等不到的过 500 毫秒不等）。
    #[serde(default)]
    pub after: u64,
}

/// 宿主发给插件的请求（客户端 → 服务器的 JSON-RPC 请求，方法名也以 `kotone/` 开头；插件不认的回 `method_not_found`）。
pub mod host_method {
    /// 迁设置格式（ADR 066 第 2 期）：[`super::MigrateParams`] → [`super::MigrateResult`]。只在握手里
    /// [`super::HostInfo::settings_migrate`] 有值时发，发完、回了才用这个插件。
    pub const SETTINGS_MIGRATE: &str = "kotone/settings.migrate";
}

/// 保存设置前调 `[settings.test]` 的工具时，`tools/call` 的 `_meta` 里的键（值是 [`SettingsTestMeta`]）。
pub const SETTINGS_TEST_META: &str = "kotone/settingsTest";

/// `kotone/settings.get` 的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsValues {
    /// 清单 `[settings] version`。
    pub version: u32,
    /// 字段短名 → 现在的值（玩家存过的；没存过的是清单的 `default`；没有默认值又没存过的不在里面）。`secret` 不在里面。
    pub values: Map<String, Value>,
}

/// `kotone/settings.invalid` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsInvalidParams {
    /// 清单里一个 `secret` 字段的短名。
    pub field: String,
    /// 给玩家看的一句话（“登录过期了”）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `kotone/settings.update` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsUpdateParams {
    /// 字段短名 → 新值（null = 恢复默认）。
    pub values: serde_json::Map<String, Value>,
}

/// `kotone/player_started.clear` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerStartedClearParams {
    /// 哪件事（插件自己起的名字，例如网易云的 `playing`；最多 [`MAX_PLAYER_STARTED_KEY_CHARS`] 个字）。
    pub key: String,
}

/// 标上“玩家开的”（ADR 062，第 4 步 4a）：工具结果的 `_meta` 里写这个键，值是这一次开始的几件事的名字（字符串数组，最多
/// [`MAX_PLAYER_STARTED_KEYS`] 个，每个最多 [`MAX_PLAYER_STARTED_KEY_CHARS`] 个字；SDK 是 `Context::player_started`）。
/// **宿主照这一次调用的来历认**（玩家刚在你的页面上点了的那一次页面调用、伙伴处理玩家亲口的话的那一轮里调的），不是这两种就
/// 标不上、反而去掉同名的旧标记（这一次开始的事不是玩家要的了）。按调用记账：同时进行的别的调用（例如页面隔一会儿读一次状态）
/// 拿不走、也借不到这一次的。只认 Kotone 自己带的插件，第三方写了宿主不理（记一笔日志）。
pub const PLAYER_STARTED_META: &str = "kotone/playerStarted";

/// 一次工具调用最多标几件“玩家开的”。
pub const MAX_PLAYER_STARTED_KEYS: usize = 8;

/// “玩家开的”标记的名字能不能用：去掉首尾空白以后不空、不超过 [`MAX_PLAYER_STARTED_KEY_CHARS`] 个字。宿主、假宿主同一个判断。
pub fn player_started_key(key: &str) -> Option<&str> {
    let key = key.trim();
    (!key.is_empty() && key.chars().count() <= MAX_PLAYER_STARTED_KEY_CHARS).then_some(key)
}

/// 工具结果（MCP 原样的 `CallToolResult`）里声明的“玩家开的”（[`PLAYER_STARTED_META`]）：能用的名字，去重、最多
/// [`MAX_PLAYER_STARTED_KEYS`] 个；没写、写得不对的是空的。宿主、假宿主同一个读法。
pub fn player_started_in(result: &Value) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for key in result
        .get("_meta")
        .and_then(|meta| meta.get(PLAYER_STARTED_META))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(player_started_key)
    {
        if keys.len() < MAX_PLAYER_STARTED_KEYS && !keys.iter().any(|k| k == key) {
            keys.push(key.to_string());
        }
    }
    keys
}

/// `kotone/settings.update` 存的时候写哪个版本号：存着的格式比清单旧、又还没迁成（[`MigrateRange`] 那种情况：存过、版本比清单
/// 小）就照旧的版本号存（下次启动再迁），没存过（0）或者已经是现在的照清单的。宿主、假宿主同一条规矩。
pub fn settings_update_version(stored: u32, declared: u32) -> u32 {
    if stored != 0 && stored < declared {
        stored
    } else {
        declared
    }
}

/// “玩家开的”标记的名字最多几个字。
pub const MAX_PLAYER_STARTED_KEY_CHARS: usize = 32;

/// `notifications/kotone/settings_changed` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SettingsChanged {
    /// 改了的字段（短名）。
    pub changed: Vec<String>,
}

/// `notifications/kotone/automations` 的参数（收尾小修 11f）：这个插件带的每条自动化（`automations/<名>.luau` 的文件名，
/// 不带 `.luau`）→ 开着没有。**开着** = 那条自带的自动化开着，或者玩家从它复制出来的那条（改过源码、不再跟着插件升级的）
/// 开着——两样都关着才算关（复制的那条还在用同样的事件）。宿主没交来的（插件没带的、宿主还不知道的）当开着。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AutomationSwitches {
    pub automations: std::collections::BTreeMap<String, bool>,
}

/// `kotone/settings.migrate` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigrateParams {
    /// 存着的是第几版。
    pub from: u32,
    /// 清单现在是第几版。
    pub to: u32,
    /// 存着的值（短名 → 值，照 `from` 版存的；`secret` 不在里面，要搬凭据自己用 `kotone/secret.*`）。
    pub values: Map<String, Value>,
}

/// `kotone/settings.migrate` 的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigrateResult {
    /// 照 `to` 版的新值（短名 → 值）。宿主按新清单逐个查，放不进的丢掉（用默认值）。
    pub values: Map<String, Value>,
}

/// 保存前测试时 `_meta.kotone/settingsTest` 里的东西：这次要存、还没存的设置。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SettingsTestMeta {
    /// 存了以后的全部值（同 [`SettingsValues::values`]）。
    pub values: Map<String, Value>,
    /// 这次改了的 `secret`（短名 → 新值；null = 这次清掉）。没改的照旧用 `kotone/secret.get` 读。
    #[serde(default)]
    pub secrets: Map<String, Value>,
}

/// `kotone/event.emit` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EmitParams {
    /// 事件全名（`<id>.<名字>`，清单 `[[events]]` 里的）。
    pub event: String,
    /// 事件数据（对象），按清单里这个事件的 `schema` 校验。
    #[serde(default = "empty_object")]
    pub data: Value,
    /// 哪个游戏（游戏配置 id；和游戏有关的事才写）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// 这一局的编号（在一局里的事才写）。
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_id: Option<String>,
    /// 游戏里的时间（秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_time: Option<f64>,
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

/// `kotone/event.emit` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmitResult {
    /// 总线给的事件 id（`evt_…`）。
    pub id: String,
    /// 本次运行里的序号。
    pub seq: u64,
}

/// `kotone/state.put` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatePutParams {
    /// 写哪个命名空间：只能是自己的 id（不写 = 自己的）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// 整块新状态（JSON 对象）。
    pub value: Value,
}

/// `kotone/state.patch` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatePatchParams {
    /// 写哪个命名空间：只能是自己的 id（不写 = 自己的）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// 合并进去的部分（JSON 对象，RFC 7386：值是 null 的键删掉）。
    pub patch: Value,
}

/// `kotone/state.get` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateGetParams {
    /// 要读取的命名空间（如 `"kotone"` 或插件自己的 id）。
    pub namespace: String,
}

/// 只允许查询本插件声明的数据源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEnabledParams {
    pub source: String,
}

/// `kotone/source.status` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceStatusParams {
    /// 清单 `[[sources]]` 里的 id。
    pub source: String,
    /// 现在能不能用。
    pub available: bool,
    /// 不能用的原因（给伙伴和玩家看的一句话）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `kotone/secret.get` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretName {
    /// 凭据的短名（小写字母开头，小写字母、数字、`-`、`_`，不超过 32 个字；不带插件 id）。
    pub name: String,
}

/// `kotone/secret.get` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretValue {
    /// 没存过是 null。
    pub value: Option<String>,
}

/// `kotone/secret.set` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSetParams {
    pub name: String,
    /// null = 删掉。
    pub value: Option<String>,
}

/// `kotone/download` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadParams {
    /// `https://` 地址。
    pub url: String,
    /// 存到哪：相对插件目录的路径，以 `data/` 或 `cache/` 开头（例如 `cache/models/a.bin`），不许有 `..`。
    pub dest: String,
    /// 给了就校验（64 位十六进制）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// `kotone/download` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadResult {
    /// 下好的文件的完整路径。
    pub path: String,
}

/// `kotone/desktop.open` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopOpenParams {
    /// 要打开的：程序路径（以引号开头时引号里是程序、后面是参数，例如 `"C:\Riot\RiotClientServices.exe" --launch-product=x`）、
    /// 快捷方式，或启动器链接（`steam://rungameid/570`）。工作目录是程序所在的文件夹。
    pub command: String,
}

/// `kotone/game_input.allowed` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameInputAllowedParams {
    /// 游戏的进程名（`YuanShen.exe` 这样，不带路径；1 到 [`GAME_INPUT_PROCESSES_MAX`] 个）。宿主照游戏库认成游戏，再照权限表里
    /// 那个游戏的“允许自动化输入”判。
    pub processes: Vec<String>,
}

/// [`GameInputAllowedParams::processes`] 最多几个。
pub const GAME_INPUT_PROCESSES_MAX: usize = 8;

/// `kotone/game_input.allowed` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameInputAllowed {
    /// 让不让（这几个进程认出来的游戏没有一个设成“不允许自动化输入”；游戏库认不出的不算）。
    pub allowed: bool,
    /// 不让的时候：是哪个游戏（游戏库里的 id 和名字，写给玩家看“去「设置 → 权限」里打开”用）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameRef>,
}

/// 查 [`GameInputAllowedParams::processes`]（Kotone 和假宿主同一份规矩）：1 到 [`GAME_INPUT_PROCESSES_MAX`] 个，每个是不带路径的
/// 进程名（不空、最多 64 字、没有 `\` `/` `:`）。回去掉首尾空白的进程名。
pub fn game_input_processes(processes: &[String]) -> Result<Vec<String>, String> {
    if processes.is_empty() || processes.len() > GAME_INPUT_PROCESSES_MAX {
        return Err(format!(
            "processes 要写 1 到 {GAME_INPUT_PROCESSES_MAX} 个进程名"
        ));
    }
    processes
        .iter()
        .map(|p| {
            let p = p.trim();
            if p.is_empty() || p.chars().count() > 64 || p.contains(['\\', '/', ':']) {
                Err(format!("进程名要是不带路径的文件名（最多 64 字）：{p:?}"))
            } else {
                Ok(p.to_string())
            }
        })
        .collect()
}

/// 游戏库里的一个游戏（id 和给玩家看的名字）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameRef {
    pub id: String,
    pub name: String,
}

/// `kotone/model.chat` 里的一条消息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelMessage {
    /// `system` / `user` / `assistant`。
    pub role: String,
    pub content: String,
}

/// `kotone/model.chat` 的参数（OpenAI 兼容的 chat completions 的一小部分）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelChatParams {
    /// 至少一条，最多 [`MAX_MODEL_MESSAGES`] 条，加起来最多 [`MAX_MODEL_CHARS`] 个字。
    pub messages: Vec<ModelMessage>,
    /// 0 到 2；不给是服务商的默认。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// 最多回几个 token（1 到 [`MAX_MODEL_TOKENS`]）；不给是服务商的默认。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

/// `kotone/model.chat` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelReply {
    /// 模型回的字（第一条候选的 `content`，没去空白）。
    pub text: String,
}

/// `kotone/model.status` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelStatus {
    /// 选了连接、存了 Key。
    pub ready: bool,
    /// 不能用的原因（给玩家看的一句话）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `kotone/voice.status` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceStatus {
    /// 现在的声音合成得出 PCM（`voice.synthesize` 用得了）。系统语音是 false。
    pub can_synthesize: bool,
}

/// `kotone/elevated.run` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElevatedRunParams {
    /// 要运行的程序：自己目录里的相对路径 `data/…` 或 `cache/…`（和下载的 `dest` 一样，不能有 `..`），要是一个 `.exe`。
    pub program: String,
    /// 命令行参数（原样交给程序）。
    #[serde(default)]
    pub args: String,
    /// 工具调用里拿的提权票据（`kotone/elevated.ticket`）：带着它不在工具调用里也放行，用一次就作废（玩家拒绝了也算用过）；
    /// 带了却不认（别人的、用过的、过期的）回 `denied`。不带就照旧只在工具调用里放行。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
}

/// `kotone/elevated.ticket` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElevatedTicket {
    /// 票据（交给 `elevated.run` 的 `ticket`）。
    pub ticket: String,
    /// 多久以后作废（毫秒，[`ELEVATED_TICKET_TTL`]）。
    pub expires_in_ms: u64,
}

/// 提权票据多久作废（够下载、解压一个安装包再等 UAC 弹出来）。
pub const ELEVATED_TICKET_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// 一个插件同时最多几张没用的提权票据（多了丢最早的）。
pub const ELEVATED_TICKETS_MAX: usize = 4;

/// `kotone/elevated.run` 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElevatedRunResult {
    /// 程序的退出码。
    pub exit_code: u32,
}

/// `kotone/elevated.run` 最多等程序多久（到点回 `unavailable`，程序不杀）。
pub const ELEVATED_RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// `kotone/model.chat` 最多几条消息。
pub const MAX_MODEL_MESSAGES: usize = 16;
/// `kotone/model.chat` 的消息加起来最多几个字。
pub const MAX_MODEL_CHARS: usize = 16_000;
/// `kotone/model.chat` 的 `maxTokens` 最多多少。
pub const MAX_MODEL_TOKENS: u32 = 4096;

/// 查 `kotone/model.chat` 的参数：没毛病回 None，有毛病回给插件看的原因。
pub fn model_params_problem(p: &ModelChatParams) -> Option<&'static str> {
    if p.messages.is_empty() || p.messages.len() > MAX_MODEL_MESSAGES {
        return Some("messages 要有 1 到 16 条");
    }
    if p.messages
        .iter()
        .any(|m| !matches!(m.role.as_str(), "system" | "user" | "assistant"))
    {
        return Some("role 只能是 system、user、assistant");
    }
    if p.messages
        .iter()
        .map(|m| m.content.chars().count())
        .sum::<usize>()
        > MAX_MODEL_CHARS
    {
        return Some("messages 加起来太长了（最多 16000 个字）");
    }
    if p.temperature.is_some_and(|t| !(0.0..=2.0).contains(&t)) {
        return Some("temperature 要在 0 到 2 之间");
    }
    if p.max_tokens.is_some_and(|t| t == 0 || t > MAX_MODEL_TOKENS) {
        return Some("maxTokens 要在 1 到 4096 之间");
    }
    None
}

/// `kotone/game_chat.send` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameChatSendParams {
    /// 要发的话（1 到 [`MAX_GAME_CHAT_CHARS`] 字；多行时一行发一条）。
    pub text: String,
    /// 频道 id（`team` / `all` 或游戏声明的别的频道）；不给是游戏的默认频道。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// 只发到这个窗口（HWND 的数值，回执里的 `window`）：切不回去就不发，不退回“发到现在的前台”（点卡片上的按钮时前台是
    /// Kotone 自己）。不给是现在的前台。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
}

/// `kotone/game_chat.send` 一次最多几个字（和地基的游戏聊天入口一样）。
pub const MAX_GAME_CHAT_CHARS: usize = 1000;

/// `kotone/window.focus` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowFocusParams {
    /// 窗口句柄（`EnumWindows` 拿到的 HWND 的数值）。不能是 Kotone 自己的窗口。
    pub window: u64,
}

/// `kotone/window.foreground` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForegroundWindowResult {
    /// 前台窗口句柄（HWND 数值）；没有前台窗口时为 null。
    #[serde(default)]
    pub handle: Option<u64>,
    /// 前台窗口进程名（如 `notepad.exe`）；拿不到时为 null。
    #[serde(default)]
    pub process: Option<String>,
    /// 前台窗口标题；空或拿不到时为 null。
    #[serde(default)]
    pub title: Option<String>,
    /// 前台是否是 Kotone 自己的窗口。
    #[serde(default)]
    pub is_kotone: bool,
    /// 前台是否是桌面 / 资源管理器（或无进程名）。
    #[serde(default)]
    pub is_desktop: bool,
}

/// `kotone/hearing.set_hotwords` 一次最多保留的热词条数（与 `kotone_core::hotwords::MAX_PUSHED_WORDS` 一致）。
pub const MAX_HOTWORDS_PUSHED: usize = 500;
/// 单条热词的最大字符数（与 `kotone_core::hotwords::MAX_WORD_CHARS` 一致）。
pub const MAX_HOTWORD_LEN: usize = 128;

/// `kotone/hearing.set_hotwords` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetHotwordsParams {
    pub words: Vec<String>,
}

/// `kotone/hearing.set_hotwords` 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetHotwordsResult {
    /// 当前生效的 ASR 引擎是否支持热词。
    pub supported: bool,
    /// 清洗去重后实际生效的热词条数。
    pub count: usize,
}

/// 清洗热词列表（与 `kotone_core::hotwords::set` 同一份规矩，供假宿主使用）。
pub fn clean_hotwords(words: Vec<String>) -> Vec<String> {
    let mut cleaned = Vec::with_capacity(words.len().min(MAX_HOTWORDS_PUSHED));
    let mut seen = std::collections::HashSet::with_capacity(words.len().min(MAX_HOTWORDS_PUSHED));
    for word in words {
        let word = word.trim();
        if word.is_empty()
            || word.chars().count() > MAX_HOTWORD_LEN
            || word.chars().any(char::is_control)
        {
            continue;
        }
        if seen.insert(word.to_string()) {
            cleaned.push(word.to_string());
            if cleaned.len() >= MAX_HOTWORDS_PUSHED {
                break;
            }
        }
    }
    cleaned
}

/// `kotone/input.send_chat` 一次最多几行。
pub const MAX_CHAT_SEQUENCE_LINES: usize = 10;
/// `kotone/input.send_chat` 每行最多几个字。
pub const MAX_CHAT_SEQUENCE_LINE_CHARS: usize = 200;
/// `kotone/input.send_chat` 单阶段延时上限（毫秒）。
pub const MAX_CHAT_SEQUENCE_DELAY_MS: u32 = 3000;
/// `kotone/input.send_chat` 总期限上限（毫秒）。
pub const MAX_CHAT_SEQUENCE_DEADLINE_MS: u64 = 30_000;

/// `kotone/input.send_chat` 的参数（纯净 OS 原语：不含游戏名、方法表、频道表）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendChatSequenceParams {
    /// 要发送的文本行（1 到 [`MAX_CHAT_SEQUENCE_LINES`] 行，每行最多 [`MAX_CHAT_SEQUENCE_LINE_CHARS`] 字）。
    pub lines: Vec<String>,
    /// 开聊天框按键；空字符串 = 不按开框键，直接打到当前光标。
    #[serde(default)]
    pub open_key: String,
    /// 发送按键；空字符串 = 不按发送键。
    #[serde(default)]
    pub send_key: String,
    /// 按完开框键后等待毫秒数。
    #[serde(default)]
    pub pre_open_ms: u32,
    /// 写入剪贴板后、按 Ctrl+V 前等待毫秒数。
    #[serde(default)]
    pub pre_paste_ms: u32,
    /// 输入文字后、按发送键前等待毫秒数。
    #[serde(default)]
    pub pre_send_ms: u32,
    /// true = 剪贴板粘贴（自动备份与恢复），false = Unicode 逐字输入。
    #[serde(default)]
    pub prefer_clipboard_paste: bool,
    /// 发送前切回目标窗口（HWND 数值）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_window: Option<u64>,
    /// true = 严格校验目标窗口切回成功且前台非 Kotone / 桌面。
    #[serde(default)]
    pub strict_target: bool,
    /// 总截止时长（毫秒）；None 使用默认上限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
}

/// `kotone/input.send_chat` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendChatSequenceResult {
    pub ok: bool,
    pub sent_lines: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 校验 `kotone/input.send_chat` 参数（真宿主和假宿主共用）：没毛病回 None，有毛病回原因。
pub fn send_chat_sequence_problem(p: &SendChatSequenceParams) -> Option<String> {
    if p.lines.is_empty() || p.lines.len() > MAX_CHAT_SEQUENCE_LINES {
        return Some(format!("lines 要有 1 到 {MAX_CHAT_SEQUENCE_LINES} 行"));
    }
    for (i, line) in p.lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Some(format!("第 {} 行为空", i + 1));
        }
        if line.chars().count() > MAX_CHAT_SEQUENCE_LINE_CHARS {
            return Some(format!(
                "第 {} 行超过 {MAX_CHAT_SEQUENCE_LINE_CHARS} 字",
                i + 1
            ));
        }
    }
    let open = p.open_key.trim();
    if !open.is_empty() && !key_known(open) {
        return Some(format!("不认识的 openKey “{}”", p.open_key));
    }
    let send = p.send_key.trim();
    if !send.is_empty() && !key_known(send) {
        return Some(format!("不认识的 sendKey “{}”", p.send_key));
    }
    if p.pre_open_ms > MAX_CHAT_SEQUENCE_DELAY_MS
        || p.pre_paste_ms > MAX_CHAT_SEQUENCE_DELAY_MS
        || p.pre_send_ms > MAX_CHAT_SEQUENCE_DELAY_MS
    {
        return Some(format!(
            "preOpenMs / prePasteMs / preSendMs 不能超过 {MAX_CHAT_SEQUENCE_DELAY_MS} 毫秒"
        ));
    }
    if p.deadline_ms
        .is_some_and(|ms| ms == 0 || ms > MAX_CHAT_SEQUENCE_DEADLINE_MS)
    {
        return Some(format!(
            "deadlineMs 要在 1 到 {MAX_CHAT_SEQUENCE_DEADLINE_MS} 毫秒之间"
        ));
    }
    None
}

/// `kotone/web_window.open` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebWindowOpenParams {
    /// `https://` 地址。
    pub url: String,
    /// 窗口标题。
    pub title: String,
}

/// `kotone/web_window.state` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebWindowState {
    /// 还开着（玩家可能自己关了）。
    #[serde(rename = "isOpen")]
    pub is_open: bool,
}

/// `kotone/web_window.cookies` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebWindowCookiesParams {
    pub url: String,
}

/// 一个 Cookie。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
}

/// `kotone/web_window.cookies` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebWindowCookies {
    pub cookies: Vec<Cookie>,
}

/// `kotone/voice.synthesize` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SynthesizeParams {
    pub text: String,
    /// 入口回调这一次的令牌（只有 `game_voice.say` 的方法在回调里能合成；没有令牌一律 `not_here`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// `kotone/voice.synthesize` 的结果：单声道 PCM。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Synthesized {
    /// 采样率（Hz）。
    pub sample_rate: u32,
    /// 32 位浮点小端的采样，base64。
    pub pcm: String,
}

/// `kotone/companion.audible` 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionAudible {
    /// 伙伴这会儿在出声（边生成边念的回答、应答、提醒）。
    pub audible: bool,
}

/// `kotone/screen.ocr` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenOcrParams {
    /// 只截这个进程的窗口（`LeagueClientUx.exe`，不分大小写）：前台不是它就不截。
    pub process: String,
    /// 客户区比例 `[x, y, w, h]`（0 到 1）。
    pub region: [f64; 4],
    /// true：固定用本地模型（和玩家在设置里选的无关）；false：用玩家选的（可能是在线的）。
    #[serde(default)]
    pub local_only: bool,
}

/// 认出来的一段字。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenText {
    pub text: String,
    /// 在截的那块区域里的位置（比例 `[x, y, w, h]`）。
    pub rect: [f64; 4],
}

/// `kotone/screen.ocr` 的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenTexts {
    pub texts: Vec<ScreenText>,
}

/// `kotone/ocr.local` 的结果：本地文字识别能不能用（`localOnly` 的 `screen.ocr` 用哪个模型）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum LocalOcr {
    /// 能用：用的是这个本地模型。
    #[serde(rename_all = "camelCase")]
    Ready { model: String, name: String },
    /// 一个能用的本地模型都没装：推荐下载这个（玩家在 Kotone 里下，插件不能替他下）。
    #[serde(rename_all = "camelCase")]
    Missing {
        model: String,
        name: String,
        bytes: u64,
    },
    /// 用不了（原因）。
    #[serde(rename_all = "camelCase")]
    Failed { reason: String },
}

/// 桥的错误种类（JSON-RPC 错误码，加上 `data.kotone` 里的名字）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// 参数不对（JSON-RPC 标准的 -32602）。
    InvalidParams,
    /// 宿主不认这个方法（JSON-RPC 标准的 -32601）。
    MethodNotFound,
    /// 清单里没登记（事件、`[state]`、数据源、共享资源）。
    NotDeclared,
    /// 数据不合清单里的 Schema。
    Schema,
    /// 太快了（每个插件每秒 20 件事）。写状态不用它：超频只留最新一帧（[`STATE_WRITES_PER_SECOND`]）。
    RateLimited,
    /// 不是自己的（别人的命名空间、凭据名里带别的插件）。
    NotYours,
    /// 太大了（状态快照超过上限）。
    TooLarge,
    /// 这里不能用：只在入口回调里能用的（`input.*`、合成），令牌不对、这一次已经结束、超时或者被停下了。
    NotHere,
    /// 要的数据开关关着。
    SourceOff,
    /// 宿主这边做不了（没有这项服务、下载失败、窗口打不开）。
    Unavailable,
    /// 不让做：权限表不允许、插件被玩家关了、还没开放（第三方插件问玩家要等 ADR 067）、同一时间只能有一个的已经有了。
    Denied,
    /// 这个连接已经作废（插件停了、崩了以后还在路上的请求）。
    Stale,
    /// 忙：同一时间只能做一件的事正在做（第 4 步 8c 起：别的模型正在下载，`kotone/ocr.download_local`）。等它做完再试，不用
    /// 跟玩家说“不让”。
    Busy,
}

impl ErrorKind {
    pub const ALL: [ErrorKind; 13] = [
        ErrorKind::InvalidParams,
        ErrorKind::MethodNotFound,
        ErrorKind::NotDeclared,
        ErrorKind::Schema,
        ErrorKind::RateLimited,
        ErrorKind::NotYours,
        ErrorKind::TooLarge,
        ErrorKind::NotHere,
        ErrorKind::SourceOff,
        ErrorKind::Unavailable,
        ErrorKind::Denied,
        ErrorKind::Stale,
        ErrorKind::Busy,
    ];

    /// JSON-RPC 错误码。
    pub fn code(self) -> i32 {
        match self {
            ErrorKind::InvalidParams => -32602,
            ErrorKind::MethodNotFound => -32601,
            ErrorKind::NotDeclared => -32051,
            ErrorKind::Schema => -32052,
            ErrorKind::RateLimited => -32053,
            ErrorKind::NotYours => -32054,
            ErrorKind::TooLarge => -32055,
            ErrorKind::NotHere => -32056,
            ErrorKind::SourceOff => -32057,
            ErrorKind::Unavailable => -32058,
            ErrorKind::Denied => -32059,
            ErrorKind::Stale => -32060,
            ErrorKind::Busy => -32061,
        }
    }

    /// `data.kotone` 里的名字。
    pub fn name(self) -> &'static str {
        match self {
            ErrorKind::InvalidParams => "invalid_params",
            ErrorKind::MethodNotFound => "method_not_found",
            ErrorKind::NotDeclared => "not_declared",
            ErrorKind::Schema => "schema",
            ErrorKind::RateLimited => "rate_limited",
            ErrorKind::NotYours => "not_yours",
            ErrorKind::TooLarge => "too_large",
            ErrorKind::NotHere => "not_here",
            ErrorKind::SourceOff => "source_off",
            ErrorKind::Unavailable => "unavailable",
            ErrorKind::Denied => "denied",
            ErrorKind::Stale => "stale",
            ErrorKind::Busy => "busy",
        }
    }

    /// 按错误码认回来（不认识的是 None）。
    pub fn from_code(code: i32) -> Option<ErrorKind> {
        ErrorKind::ALL.into_iter().find(|k| k.code() == code)
    }

    /// 错误的 `data`。
    pub fn data(self) -> Value {
        json!({ CAPABILITY: self.name() })
    }
}

/// 桥上的一个错误（宿主回的，或者 SDK 自己发现的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeError {
    /// 认得出来的种类；别的错误码（连接断了、宿主出错）是 None。
    pub kind: Option<ErrorKind>,
    pub message: String,
}

impl BridgeError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind: Some(kind),
            message: message.into(),
        }
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self {
            kind: None,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            Some(kind) => write!(f, "{}（{}）", self.message, kind.name()),
            None => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for BridgeError {}

/// 凭据短名对不对（和设置字段的短名同一个规矩，[`crate::naming::valid_key`]）。
pub fn valid_secret_name(name: &str) -> bool {
    crate::naming::valid_key(name)
}

/// 每个插件每秒最多发几件事（和 Kotone 总线每个来源的上限一样，`kotone_core::bus::RATE_LIMIT`；宿主的测试锁住）。按“从这一秒
/// 的第一件起算 1 秒”数，超了的回 [`ErrorKind::RateLimited`]。
pub const EVENTS_PER_SECOND: usize = 20;

/// 每个插件每秒最多直接写几次状态（`state.put` 和 `state.patch` 一起算，ADR 075 第 2 期“插件写入频率保护”；宿主写的观察项
/// 结果不算）。按“从这一秒的第一次起算 1 秒”数；超了**不拒绝**、照样回 ok，只留最新一帧（尾沿合并：`put` 替换、`patch`
/// 合并进待写的那份，窗口到点时写进去；到点时查不过 Schema、大小的写进插件日志）。真宿主和假宿主用这同一个数和同一份做法。
pub const STATE_WRITES_PER_SECOND: usize = 10;

/// 入口回调里借的按键认得的键名（不分大小写）：组合键用 `+` 连（`Shift+Enter`、`Ctrl+V`），每一段是这里的一个，或者一个
/// 字母 / 数字，或者 `F1`–`F24`。和 Kotone 发键那一处认的一样（外壳的测试锁住）。
pub const KEY_NAMES: &[&str] = &[
    "enter",
    "return",
    "esc",
    "escape",
    "tab",
    "space",
    "backspace",
    "delete",
    "del",
    "shift",
    "ctrl",
    "control",
    "alt",
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pageup",
    "pgup",
    "pagedown",
    "pgdn",
    "insert",
    "ins",
    "capslock",
    "win",
    "windows",
    "`",
    "backquote",
    "-",
    "minus",
    "=",
    "equal",
    "equals",
    "[",
    "bracketleft",
    "]",
    "bracketright",
    "\\",
    "backslash",
    ";",
    "semicolon",
    "'",
    "apostrophe",
    "quote",
    ",",
    "comma",
    ".",
    "period",
    "/",
    "slash",
];

/// 一段键名认不认识（[`KEY_NAMES`]、字母、数字、`F1`–`F24`）。
fn key_part_known(part: &str) -> bool {
    let mut chars = part.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphanumeric() {
            return true;
        }
    }
    let lower = part.to_ascii_lowercase();
    if KEY_NAMES.contains(&lower.as_str()) {
        return true;
    }
    lower.len() <= 3
        && lower
            .strip_prefix('f')
            .and_then(|n| n.parse::<u16>().ok())
            .is_some_and(|n| (1..=24).contains(&n))
}

/// `kotone/input.key` 的 `keys` 对不对（真宿主、假宿主共用）：不空、两头没有空白、不超过 [`MAX_KEY_NAME_CHARS`] 个字，
/// 每一段都认识。
pub fn key_known(keys: &str) -> bool {
    if keys.trim().is_empty() || keys.trim() != keys || keys.chars().count() > MAX_KEY_NAME_CHARS {
        return false;
    }
    let parts: Vec<&str> = keys
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    !parts.is_empty() && parts.iter().all(|p| key_part_known(p))
}

/// 问玩家那句话最多几个字（和 Kotone 的“问玩家”一样，`kotone_core::output::args`；宿主的测试锁住）。
pub const MAX_ASK_CHARS: usize = 120;
/// 问玩家最多几个选项。
pub const MAX_ASK_CHOICES: usize = 4;
/// 一个选项最多几个字。
pub const MAX_ASK_CHOICE_CHARS: usize = 12;

/// `elicitation/create` 的表单换成的“问玩家”（按钮上的选择题）：真宿主、假宿主共用这一份规矩（插件标准 5.2“问玩家”）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// 问的那句话。
    pub text: String,
    /// 按钮（没有字段时是“可以 / 不要”，布尔字段是“是 / 否”）。
    pub choices: Vec<String>,
    /// 回答填进哪个字段：`(字段名, 是不是布尔)`；没有字段时 None。
    pub field: Option<(String, bool)>,
}

/// 问玩家的表单里不许出现的（插件标准：表单里不许要密码和 Key）。
const SECRET_WORDS: [&str; 10] = [
    "password", "passwd", "secret", "token", "apikey", "api_key", "api key", "密码", "密钥", "口令",
];

/// 拆成小写的英文词（下划线、空格、驼峰都拆开）。
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut prev_lower = false;
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && prev_lower && !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            prev_lower = c.is_ascii_lowercase();
            word.push(c.to_ascii_lowercase());
        } else {
            prev_lower = false;
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn asks_for_secret(text: &str) -> bool {
    let lower = text.to_lowercase();
    SECRET_WORDS.iter().any(|w| lower.contains(w)) || words(text).iter().any(|w| w == "key")
}

/// `elicitation/create` 的参数 → [`Question`]。能映射的：
/// - 没有字段：按钮“可以 / 不要”，选“可以”算 `accept`（内容是空对象），“不要”算 `decline`；
/// - 一个字段，是 `enum`（最多 [`MAX_ASK_CHOICES`] 个、每个不超过 [`MAX_ASK_CHOICE_CHARS`] 个字）：按钮就是这几项，
///   `accept` 的内容是 `{字段: 选的}`；
/// - 一个布尔字段：按钮“是 / 否”，`accept` 的内容是 `{字段: true / false}`。
///
/// 别的（要玩家打字的）这一版不支持。字段名、标题、说明里像是要密码、Key 的，一律拒绝。`Err` 是给插件看的原因
/// （宿主回 `invalid_params`）。
pub fn question_from_elicitation(request: &Value) -> Result<Question, String> {
    if request.get("mode").and_then(Value::as_str) == Some("url") {
        return Err("插件桥不支持 URL 方式的问玩家".into());
    }
    let text = request
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if text.is_empty() || text.chars().count() > MAX_ASK_CHARS {
        return Err(format!("问玩家的话要 1–{MAX_ASK_CHARS} 个字"));
    }
    let props = request
        .pointer("/requestedSchema/properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (name, prop) in &props {
        let said = |key: &str| prop.get(key).and_then(Value::as_str).unwrap_or_default();
        let all = format!(
            "{name} {} {} {}",
            said("title"),
            said("description"),
            said("format")
        );
        if asks_for_secret(&all) {
            return Err("表单里不许要密码和 Key（要凭据用清单 [settings] 的 secret 字段）".into());
        }
    }
    match props.len() {
        0 => Ok(Question {
            text,
            choices: vec![YES.to_string(), NO.to_string()],
            field: None,
        }),
        1 => {
            let (name, prop) = props.iter().next().expect("刚数过");
            if prop.get("type").and_then(Value::as_str) == Some("boolean") {
                return Ok(Question {
                    text,
                    choices: vec![BOOL_YES.to_string(), BOOL_NO.to_string()],
                    field: Some((name.clone(), true)),
                });
            }
            let options: Vec<String> = prop
                .get("enum")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let ok = !options.is_empty()
                && options.len() <= MAX_ASK_CHOICES
                && options
                    .iter()
                    .all(|o| !o.trim().is_empty() && o.chars().count() <= MAX_ASK_CHOICE_CHARS);
            if !ok {
                return Err(format!(
                    "问玩家只支持选择题：一个 enum 字段（最多 {MAX_ASK_CHOICES} 项、每项不超过 {MAX_ASK_CHOICE_CHARS} 个字），或者一个布尔字段"
                ));
            }
            Ok(Question {
                text,
                choices: options,
                field: Some((name.clone(), false)),
            })
        }
        _ => Err("问玩家只支持一个字段的选择题".into()),
    }
}

/// 布尔字段的两个按钮。
pub const BOOL_YES: &str = "是";
/// 见 [`BOOL_YES`]。
pub const BOOL_NO: &str = "否";

impl Question {
    /// 玩家选了哪个按钮（None = 没回答、被收掉）→ `elicitation/create` 的结果（`action`、`content`）。
    pub fn answer(&self, choice: Option<&str>) -> Value {
        match (choice, &self.field) {
            (None, _) => json!({"action": "cancel"}),
            (Some(choice), None) if choice == YES => json!({"action": "accept", "content": {}}),
            (Some(_), None) => json!({"action": "decline"}),
            (Some(choice), Some((name, true))) => {
                json!({"action": "accept", "content": {name.as_str(): choice == BOOL_YES}})
            }
            (Some(choice), Some((name, false))) => {
                json!({"action": "accept", "content": {name.as_str(): choice}})
            }
        }
    }
}

/// `kotone/download` 的 `dest` 对不对：相对路径，第一段是 `data` 或 `cache`，后面至少一段，没有 `..`、`.`、空段、
/// 盘符和反斜杠以外的奇怪写法。返回拆好的段。
pub fn split_download_dest(dest: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = dest.split(['/', '\\']).collect();
    if parts.len() < 2 || !matches!(parts[0], "data" | "cache") {
        return None;
    }
    let ok = parts.iter().all(|p| {
        !p.is_empty()
            && *p != "."
            && *p != ".."
            && !p.contains(':')
            && !p.chars().any(|c| c.is_control())
    });
    ok.then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本地文字识别的状态是 `{state, ...}`（camelCase）。ADR 068 收尾第 9d 期从老插件契约的
    /// `overlays_are_gone_and_local_ocr_status_serializes` 搬来这一半（外壳以前用那边抄的 `LocalOcr`，现在用这一个），断言一条
    /// 没改；另一半（清单里写 `[[overlays]]` 读不进来）测的是老清单，跟着它删了。
    #[test]
    fn local_ocr_status_serializes() {
        let missing = LocalOcr::Missing {
            model: "ppocrv5-ch-mobile".into(),
            name: "PP-OCRv5 mobile".into(),
            bytes: 21_450_882,
        };
        assert_eq!(
            serde_json::to_value(&missing).unwrap(),
            serde_json::json!({"state": "missing", "model": "ppocrv5-ch-mobile", "name": "PP-OCRv5 mobile", "bytes": 21_450_882})
        );
        let failed: LocalOcr =
            serde_json::from_value(serde_json::json!({"state": "failed", "reason": "坏了"}))
                .unwrap();
        assert_eq!(
            failed,
            LocalOcr::Failed {
                reason: "坏了".into()
            }
        );
    }

    #[test]
    fn error_codes_are_distinct_and_round_trip() {
        let mut codes = std::collections::BTreeSet::new();
        for kind in ErrorKind::ALL {
            assert!(codes.insert(kind.code()), "{kind:?}");
            assert_eq!(ErrorKind::from_code(kind.code()), Some(kind));
            assert_eq!(kind.data()["kotone"], kind.name());
        }
        assert_eq!(ErrorKind::from_code(-32000), None);
    }

    #[test]
    fn every_method_is_under_the_kotone_prefix() {
        for m in method::ALL {
            assert!(m.starts_with("kotone/"), "{m}");
        }
        assert!(notification::STOP.starts_with("notifications/kotone/"));
        assert!(notification::HEARD.starts_with("notifications/kotone/"));
        assert!(notification::LISTEN_ENDED.starts_with("notifications/kotone/"));
    }

    /// 听的参数（宿主和假宿主同一份）：程序名去空白、去重（大小写不敏感），不能带路径；扬声器 1–8 个、麦克风不写；language
    /// 空的当没写、太长不行。
    #[test]
    fn listen_params_are_tidied_or_refused() {
        let speaker = |apps: Value| {
            serde_json::from_value::<ListenStartParams>(json!({"source": "speaker", "apps": apps}))
                .unwrap()
        };
        let tidy = listen_params(&speaker(json!([
            " Discord.exe ",
            "discord.EXE",
            "KOOK.exe"
        ])))
        .unwrap();
        assert_eq!(tidy.apps, ["Discord.exe", "KOOK.exe"]);
        assert_eq!(tidy.language, None);
        for bad in [
            json!([]),
            json!([" "]),
            json!(["C:\\x.exe"]),
            json!(["a/b.exe"]),
            json!([format!("{}.exe", "a".repeat(61))]),
            json!(["1", "2", "3", "4", "5", "6", "7", "8", "9"]),
        ] {
            assert!(listen_params(&speaker(bad.clone())).is_err(), "{bad}");
        }
        let mic: ListenStartParams =
            serde_json::from_value(json!({"source": "mic", "language": " en "})).unwrap();
        assert_eq!(listen_params(&mic).unwrap().language.as_deref(), Some("en"));
        let mic: ListenStartParams =
            serde_json::from_value(json!({"source": "mic", "apps": ["a.exe"]})).unwrap();
        assert!(listen_params(&mic).is_err());
        let mic: ListenStartParams =
            serde_json::from_value(json!({"source": "mic", "language": "x".repeat(17)})).unwrap();
        assert!(listen_params(&mic).is_err());
        assert!(serde_json::from_value::<ListenStartParams>(json!({"source": "tv"})).is_err());
    }

    #[test]
    fn download_destinations_stay_inside_the_plugin_dirs() {
        assert_eq!(
            split_download_dest("cache/models/a.bin"),
            Some(vec!["cache", "models", "a.bin"])
        );
        assert!(split_download_dest("data/x").is_some());
        for bad in [
            "logs/x",
            "cache",
            "cache/../x",
            "cache//x",
            "/cache/x",
            "C:/x",
            "cache/C:x",
            "data/./x",
            "",
        ] {
            assert_eq!(split_download_dest(bad), None, "{bad}");
        }
    }

    #[test]
    fn emit_params_use_the_bus_field_names() {
        let params: EmitParams = serde_json::from_value(json!({
            "event": "farm.harvested", "data": {"plot": 1}, "game": "farmsim", "match": "m1", "gameTime": 12.5
        }))
        .unwrap();
        assert_eq!(params.match_id.as_deref(), Some("m1"));
        assert_eq!(params.game_time, Some(12.5));
        let bare: EmitParams = serde_json::from_value(json!({"event": "farm.x"})).unwrap();
        assert_eq!(bare.data, json!({}));
        assert!(serde_json::from_value::<EmitParams>(json!({"event": "a.b", "extra": 1})).is_err());
    }

    #[test]
    fn key_names_follow_the_one_table() {
        for ok in [
            "Enter",
            "Shift+Enter",
            "Ctrl+V",
            "a",
            "7",
            "F13",
            "f24",
            "Alt + Tab",
            "\\",
            "Ctrl+`",
        ] {
            assert!(key_known(ok), "{ok}");
        }
        for bad in [
            "",
            " Enter",
            "Nope",
            "F25",
            "F0",
            "+",
            "Shift+Nope",
            "ab",
            "Enter\n",
        ] {
            assert!(!key_known(bad), "{bad:?}");
        }
        assert!(!key_known(&"a+".repeat(20)), "太长");
        // 和发键那一处一样：空的段不算（`Ctrl+` 就是 Ctrl）
        assert!(key_known("Ctrl+"));
    }

    #[test]
    fn elicitation_maps_to_choice_questions_only() {
        let q = question_from_elicitation(&json!({
            "mode": "form", "message": "现在开始吗", "requestedSchema": {"type": "object", "properties": {}}
        }))
        .unwrap();
        assert_eq!(q.choices, vec!["可以", "不要"]);
        assert!(q.field.is_none());
        assert_eq!(
            q.answer(Some("可以")),
            json!({"action": "accept", "content": {}})
        );
        assert_eq!(q.answer(Some("不要")), json!({"action": "decline"}));
        assert_eq!(q.answer(None), json!({"action": "cancel"}));
        let q = question_from_elicitation(&json!({
            "mode": "form", "message": "选一个", "requestedSchema": {"type": "object", "properties": {
                "lane": {"type": "string", "enum": ["上路", "下路"]}
            }}
        }))
        .unwrap();
        assert_eq!(q.choices, vec!["上路", "下路"]);
        assert_eq!(
            q.answer(Some("下路")),
            json!({"action": "accept", "content": {"lane": "下路"}})
        );
        // 布尔字段回 true / false，不是按钮上的字
        let q = question_from_elicitation(&json!({
            "message": "开吗", "requestedSchema": {"type": "object", "properties": {"on": {"type": "boolean"}}}
        }))
        .unwrap();
        assert_eq!(q.choices, vec!["是", "否"]);
        assert_eq!(
            q.answer(Some("是")),
            json!({"action": "accept", "content": {"on": true}})
        );
        assert_eq!(
            q.answer(Some("否")),
            json!({"action": "accept", "content": {"on": false}})
        );
        // 要打字的、太多字段的、空的、URL 方式的不支持
        for bad in [
            json!({"message": "名字？", "requestedSchema": {"type": "object", "properties": {"name": {"type": "string"}}}}),
            json!({"message": "", "requestedSchema": {}}),
            json!({"mode": "url", "message": "看看"}),
            json!({"message": "两个", "requestedSchema": {"type": "object", "properties": {
                "a": {"type": "boolean"}, "b": {"type": "boolean"}}}}),
        ] {
            assert!(question_from_elicitation(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn elicitation_never_asks_for_passwords_or_keys() {
        for (name, title) in [
            ("password", ""),
            ("apiKey", ""),
            ("x", "你的 API Key"),
            ("x", "账号密码"),
            ("token", ""),
            ("steam_key", ""),
        ] {
            let request = json!({"message": "填一下", "requestedSchema": {"type": "object", "properties": {
                name: {"type": "string", "title": title, "enum": ["a"]}
            }}});
            let error = question_from_elicitation(&request).unwrap_err();
            assert!(error.contains("密码和 Key"), "{name} {title}: {error}");
        }
        // 普通的词不误伤
        assert!(question_from_elicitation(
            &json!({"message": "选", "requestedSchema": {"type": "object", "properties": {
                "monkey": {"type": "string", "enum": ["a"]}
            }}})
        )
        .is_ok());
    }
}
