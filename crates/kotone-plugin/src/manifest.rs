//! 清单 `plugin.toml`（插件标准 0.2，`manifest_version = 2`，ADR 065）的 Rust 类型。
//!
//! - 一份类型两种来源：插件文件夹里的 `plugin.toml`（[`Manifest::from_toml`]），第三方 MCP 服务器的 `kotone://manifest`
//!   资源（JSON，[`Manifest::from_json`]）。字段名两边一样（snake_case）。
//! - **不认识的字段一律报错**（`deny_unknown_fields`）：标准加字段时 `manifest_version` / `bridge_api` 跟着升。
//! - 这里只管“长什么样”（serde 能不能读进来）；命名、引用、取值范围这些在 [`crate::validate`]。
//! - 字段的文档注释会进 JSON Schema（`schema/plugin-manifest-0.2.schema.json`，[`crate::manifest_schema`]），给插件作者的
//!   编辑器用，所以写给作者看。

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

fn yes() -> bool {
    true
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_true(value: &bool) -> bool {
    *value
}

fn one() -> u32 {
    1
}

fn every_default() -> u64 {
    crate::WATCH_DEFAULT_EVERY
}

fn object_schema() -> Value {
    serde_json::json!({"type": "object"})
}

/// Kotone 插件清单（插件标准 0.2）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Kotone 插件清单（插件标准 0.2）")]
pub struct Manifest {
    /// 清单格式，现在是 2。没有这个字段的是 0.1 的清单。
    pub manifest_version: u32,
    /// 最低 Kotone 版本（semver 版本要求，例如 ">=0.2"）。
    pub kotone: String,
    /// 用到的插件桥级别，现在是 1。
    pub bridge_api: u32,
    /// 插件 id：小写字母、数字、连字符，1 到 32 个字。发布后不能改。
    pub id: String,
    /// 给玩家看的名字。
    pub name: String,
    /// 插件自己的版本（semver，例如 "0.2.0"）。
    pub version: String,
    /// 一句话：这个插件能做什么（插件列表里显示）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,

    /// 工具。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Tool>,
    /// 会发的事件。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
    /// 上报到地基共享状态表的状态（ADR 075）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
    /// 给入口的方法（发到游戏聊天、读游戏聊天、说到游戏语音里）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<Method>,
    /// 要用的共享资源（麦克风、扬声器、热键、屏幕区域）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<Resource>,
    /// 什么时候启动："always"、"on_demand"，或 { on_game = [...] }。不写 = 第一次有人用它的工具时启动。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<Activation>,
    /// 关联的游戏（游戏 id，和游戏库里的一样，例如 "farmsim"）：插件信息里的“对应的游戏”；「自动化」页的事件目录照插件信息
    /// 把这个插件的事件分在这些游戏下面；这些游戏新开一局、退出时复位它在状态表里的命名空间；`ask()` 按这些游戏的每局计数。
    /// `activation` 的 `on_game` 写了的游戏本来就算，不用再写。不写 = 只算 `on_game` 的（一直开着、按需启动的插件不挂在哪个游戏上）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<String>,
    /// 硬依赖的插件 id：它们没装或没开，这个插件不启动。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// 软依赖的插件 id：有就用（例如听它的事件），没有也能跑。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,

    /// 整页（MCP App，`fullscreen`，ADR 066）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<Page>,
    /// 卡片（MCP App，`inline`，ADR 066）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<Card>,
    /// 设置（Kotone 照着画表单，ADR 066）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Settings>,
    /// 侧栏底部的小页面（ADR 066）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<Sidebar>,
    /// 页面用的东西（第 4 步 8c）：`assets = true` 时页面的图片等素材经桥向插件要（`ui://<id>/assets/<路径>`）。
    /// **只认 Kotone 自己带的插件**（第三方写了 `plugin validate` 报错，Kotone 也不认）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<Ui>,

    /// 数据开关（各带风险说明）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
    /// 许可和出处。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
    /// 进程层面的事（连哪些网站、写哪些文件、起哪些程序、往外写了什么）。只作公开说明，Kotone 管不住。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declares: Option<Declares>,
    /// 国际化：默认语言；给玩家看的字放 `messages/<BCP47>.json`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i18n: Option<I18n>,
    /// 观察项：桥替插件定时调只读工具，结果变了就发事件。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watches: Vec<Watch>,
    /// 导出诊断包、写日志时要换成 `***` 的字段名（JSON 里任何一层叫这个名字的键：设置、工具参数和结果、事件数据）。
    /// `secret` 类型的设置不用写，自动脱敏。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redact: Vec<String>,
    /// 热词：“听”识别时按当前游戏向插件要热词（ADR 069），调这里写的那个只读工具。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotwords: Option<Hotwords>,
    /// 可选：指向清单 JSON Schema 的地址（给编辑器用，Kotone 不读）。
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
}

// ---------------------------------------------------------------- 工具

/// 影响分级（和 Kotone 能力目录的四档同名：read / local / game / external）。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Effect {
    /// 只读：看状态、读数据。
    Read,
    /// 动本机：改设置、下载、开关程序。
    Local,
    /// 动游戏：往游戏里按键、操作游戏客户端。
    Game,
    /// 对外：发到游戏聊天、联网发东西、花钱。
    External,
}

impl Effect {
    pub fn as_str(self) -> &'static str {
        match self {
            Effect::Read => "read",
            Effect::Local => "local",
            Effect::Game => "game",
            Effect::External => "external",
        }
    }
}

/// 谁看得到这个工具。`companion` / `automation` / `external` 和 Kotone 能力目录的出口同名；`page` 是插件自己的页面。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Audience {
    /// 伙伴（她）。
    Companion,
    /// 自动化（Lua 里的 `tool()`）。
    Automation,
    /// 插件自己的页面（MCP App 里的 `tools/call`）。
    Page,
    /// 外部 Agent。
    External,
}

impl Audience {
    pub fn as_str(self) -> &'static str {
        match self {
            Audience::Companion => "companion",
            Audience::Automation => "automation",
            Audience::Page => "page",
            Audience::External => "external",
        }
    }
}

/// 一个工具。插件的 MCP 服务器用同一个全名提供它。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    /// 全名 `<插件 id>.<名字>`，名字是 snake_case。
    pub name: String,
    /// 界面上的短名（聊天里显示“正在……”）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 说明：做什么、什么时候用（给伙伴和玩家看）。
    pub description: String,
    /// 参数的 JSON Schema（顶层是 object）。不写 = 没有参数。
    #[serde(default = "object_schema")]
    pub input_schema: Value,
    /// 影响分级。
    pub effect: Effect,
    /// 谁看得到。空数组 = 谁都看不到（只给入口方法、观察项、`[settings.test]` 用）。
    pub visible_to: Vec<Audience>,
    /// 结果用本插件的哪张卡片显示（`[[cards]]` 里的地址；第 4 步 7b 审查加的，对应 MCP Apps 工具的 `_meta.ui.resourceUri`）：
    /// 伙伴调了它、结果带了结构化结果（`structuredContent`，卡片的数据）时，聊天里那一行下面出这张卡片，悬浮窗里只显示给她的
    /// 那段字的第一行（一句摘要）。哪一次带不带由插件自己定：这一次不带结构化结果就没有卡片。不写 = 结果只是字。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_card: Option<String>,
}

// ---------------------------------------------------------------- 事件和状态

/// 会发的一种事件。同一个主版本里只许加字段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// 全名 `<插件 id>.<名字>`，名字是一段 snake_case。
    pub name: String,
    /// 主版本（从 1 开始）。删字段、改字段的意思要升主版本。
    #[serde(default = "one")]
    pub version: u32,
    /// 一句说明（界面上的名字，也给伙伴看，不超过 64 个字）。
    pub label: String,
    /// `data` 的 JSON Schema（顶层是 object；字段用 camelCase，各写 description）。
    pub schema: Value,
    /// 要哪些数据开关（`[[sources]]` 的 id）开着才会发。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// 这件事在地基那边当什么信号用（可选，见 [`Signal`]）：例如游戏库的“游戏开了”就是 `game_started`，等游戏的插件
    /// （`activation = { on_game = [...] }`）照它启动、停下。只认 Kotone 自己带的插件声明的。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<Signal>,
    /// 给不给外部 Agent（工具服务的对外事件流，ADR 057 第 2 期；默认给）。写 `external = false` 的只进自动化（第 4 步 3b 加的：
    /// 游戏语音的“她对队友说了一句”照 0.1 不给外部 Agent）。
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub external: bool,
    /// 数据里是别人写的字（第 4 步 6a 加的：同传听到的原话）：总线上标成不可信，她、`ask()` 看到时包成数据、不当指令
    /// （ADR 057 第 4 期）。第三方插件的事件一律算不可信，不用写；默认 `false`。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untrusted: bool,
    /// 这件事是这个游戏新的一局的开始（第 4 步 7a 审查加的：CS2 的“新的一张图”）：自动化的“每局一次”、每局叫她的次数、
    /// 状态条件的复位照它清零（事件目录的 `starts_match`，以前只有老清单能声明）。发的时候要带 `game`。**只认 Kotone 自己带的
    /// 插件声明的**（和 `signal` 一样：第三方声明了不算数，`plugin validate` 提醒）；默认 `false`。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub starts_match: bool,
}

/// 事件当什么信号用（[`Event::signal`]，第 4 步 ADR 069 第 1 期加的）：地基照清单里的声明认“游戏开了 / 关了”，不在 Kotone
/// 里写死哪个插件的哪个事件名（本体源码里不许出现插件的事件名）。**只认 Kotone 自己带的插件声明的**（第三方声明了不算数，
/// `plugin validate` 提醒）；声明了的事件 `schema` 里要有必填的字符串字段 `game`（游戏 id），发的时候也带上 `game`。
/// 有内置插件声明了这两种信号以后，`on_game` 的插件只认它们；一个都没有时（测试、没有游戏库的宿主）照旧认 `game.started` /
/// `game.stopped`。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    /// 游戏开了（`data.game` 是哪个游戏）。
    GameStarted,
    /// 游戏关了（`data.game` 是哪个游戏）。
    GameStopped,
}

impl Signal {
    pub fn as_str(self) -> &'static str {
        match self {
            Signal::GameStarted => "game_started",
            Signal::GameStopped => "game_stopped",
        }
    }
}

/// 本插件在共享状态表里的那一份（ADR 075）。插件经桥 `state.put` / `state.patch` 写，只能写自己的命名空间。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct State {
    /// 状态快照的 JSON Schema（顶层是 object；每个字段写 description，含单位）。伙伴靠它知道有哪些字段。
    pub schema: Value,
}

// ---------------------------------------------------------------- 方法

/// 入口（地基管的，ADR 061）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum Entry {
    /// 发到游戏聊天。
    #[serde(rename = "game_chat.send")]
    GameChatSend,
    /// 读游戏聊天。
    #[serde(rename = "game_chat.read")]
    GameChatRead,
    /// 说到游戏语音里。
    #[serde(rename = "game_voice.say")]
    GameVoiceSay,
}

impl Entry {
    pub fn as_str(self) -> &'static str {
        match self {
            Entry::GameChatSend => "game_chat.send",
            Entry::GameChatRead => "game_chat.read",
            Entry::GameVoiceSay => "game_voice.say",
        }
    }

    /// 这个入口的工具方法是不是整段拿着输入锁回调（ADR 065“入口回调”，插件标准第 6 节）：只有发游戏聊天是（先拿锁再回调，
    /// 持锁硬上限 3 秒）。说到游戏语音、读游戏聊天的回调本身不拿锁、时限按工具调用的算，只在借按键、打字的那一刻拿锁。
    pub fn holds_lock_throughout(self) -> bool {
        matches!(self, Entry::GameChatSend)
    }
}

/// 场景（和 Kotone 的入口登记同名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Scene {
    /// 选人阶段（以及房间里：游戏客户端在前台）。
    ChampSelect,
    /// 对局中（游戏本身在前台）。
    InGame,
}

/// 给一个入口的方法：一段按键数据（地基照着按），或者插件自己的一个工具（地基拿到输入锁后回调它）。二选一。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Method {
    /// 全名 `<插件 id>.<名字>`。
    pub name: String,
    /// 给哪个入口。
    pub entry: Entry,
    /// 给哪些游戏（游戏 id）。空 = 哪个游戏都行。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<String>,
    /// 哪个场景。不写 = 都行。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<Scene>,
    /// 按键数据（只给 `game_chat.send`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<KeySequence>,
    /// 按键数据在本插件状态表（`[state]`）的这一项里，按游戏给（只给 `game_chat.send`）：`{ "<游戏 id>": <和 keys 一样的
    /// 按键数据>, "*": <没对上游戏时的默认> }`。插件随时改（玩家改了聊天键、加了游戏），Kotone 每次挑方法时现读；插件停了、
    /// 崩了状态清空，这些方法跟着撤掉。写了它就不写 `games`（给哪些游戏由那一项的键决定）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys_in_state: Option<String>,
    /// 插件自己的一个工具（`[[tools]]` 里的全名）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// 只给 `game_chat.send`（ADR 070）：玩家给每个游戏选的频道在本插件状态表的这一项里（`{ "<游戏 id>": "<频道 id>" }`）。
    /// 自动化发到游戏聊天、没写频道时照它发（她和外部 Agent 照旧是默认频道）；Kotone 每次挑方法时现读。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_in_state: Option<String>,
    /// 只给 `game_chat.send`（ADR 070）：切到下一个频道的工具（本插件 `[[tools]]` 里的全名，参数 `{ "game": "<游戏 id>" }`）。
    /// 地基的 `game_chat.channel_next`（语音输入的“切换频道”）照现在的游戏挑出这个方法、调它。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_next: Option<String>,
    /// 只给 `game_chat.send` 的选人阶段工具方法（`scene = "champSelect"` + `tool`，第 4 步 8c）：游戏客户端的窗口
    /// （进程名，例如 `LeagueClientUx.exe`）。前台是这些窗口时，替玩家发言经这个方法发（插件经客户端接口发，不按键）；
    /// **只认 Kotone 自己带的插件**。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
    /// 和 `windows` 一起用：发的时候要哪些数据开关（`[[sources]]` 的 id）开着。插件或这些开关关着时，前台是 `windows`
    /// 里的窗口：她、自动化、外部 Agent 替玩家发言回“开关关着”（不往那个窗口里按键），玩家自己的语音输入照旧按键。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
}

/// `keys_in_state` 那一项里“没对上游戏时的默认”用的键。
pub const ANY_GAME: &str = "*";

/// 发一行聊天的按键顺序（和 Kotone 的按键发法一样）：按开聊天框键 → 等 `pre_open_ms` → 逐字打，或者（`paste = true`）写剪贴板 →
/// 等 `pre_paste_ms` → Ctrl+V → 等 `pre_send_ms` → 按发送键。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeySequence {
    /// 开聊天框的键（例如 "Enter"、"Shift+Enter"）；空字符串 = 不按。
    pub open: String,
    /// 发送键；空字符串 = 不按。
    pub send: String,
    /// 按了开聊天框键以后、打字（或粘贴）前等多久（毫秒）。没按开聊天框键时不等。
    #[serde(default)]
    pub pre_open_ms: u32,
    /// 只在 `paste = true` 时用：把字写进剪贴板以后、按 Ctrl+V 前等多久（毫秒）。
    #[serde(default)]
    pub pre_paste_ms: u32,
    /// 打完字、按发送键前等多久（毫秒）。没有发送键时不等。
    #[serde(default)]
    pub pre_send_ms: u32,
    /// true = 用剪贴板粘贴；false = 逐字打（不碰剪贴板）。
    #[serde(default, skip_serializing_if = "is_false")]
    pub paste: bool,
    /// 频道（队伍 / 所有人……）。空 = 只有一个频道。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ChatChannel>,
    /// 可选：Source 2 控制台通道（不开聊天框，把 `say_team "…"` 写进游戏 cfg 目录里的 `kotone_say.cfg`，再按触发键；玩家在
    /// 游戏的 `autoexec.cfg` 里打开了才走得通，走不通照上面的按键发）。频道的 `console` 写这个频道用 `say_team` 还是 `say`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<ConsoleKeys>,
}

/// Source 2 控制台通道（[`KeySequence::console`]）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConsoleKeys {
    /// 游戏的 cfg 目录，相对游戏安装目录（例如 "game/dota/cfg"），以 cfg 结尾。
    pub cfg_dir: String,
    /// 游戏里绑了 `exec kotone_say` 的键：F13–F23。不写是 F23。
    #[serde(default = "default_console_trigger")]
    pub trigger_key: String,
}

fn default_console_trigger() -> String {
    "F23".into()
}

/// 热词（[`Manifest::hotwords`]）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Hotwords {
    /// 给热词的工具（`[[tools]]` 里的全名，`effect = "read"`）。Kotone 开始识别时调它，参数 `{ "game": "<当前游戏 id>" }`
    /// （没有游戏时是 "*"），回 `structuredContent` `{ "words": ["…"] }`；要快（超过 1 秒这一次不用它的）。插件没在运行时不调。
    pub tool: String,
}

/// 一个聊天频道。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatChannel {
    /// 频道 id（"team"、"all"）。
    pub id: String,
    /// 给玩家看的名字。
    pub label: String,
    /// 这个频道专用的开聊天框键；不写 = 用上面的 `open`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
    /// 发之前拼在前面的字（例如 "/all "）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// 默认频道。
    #[serde(default, skip_serializing_if = "is_false")]
    pub default: bool,
    /// 走控制台通道时这个频道用的命令：`say_team`（队伍）或 `say`（所有人）。不写 = 这个频道只按键。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<String>,
}

// ---------------------------------------------------------------- 共享资源

/// 共享资源的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    /// 麦克风。
    Microphone,
    /// 扬声器。
    Speaker,
    /// 热键（玩家在热键页绑键）。
    Hotkey,
    /// 屏幕区域（覆盖层的避让区，例如小地图）。
    ScreenRegion,
}

impl ResourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ResourceKind::Microphone => "microphone",
            ResourceKind::Speaker => "speaker",
            ResourceKind::Hotkey => "hotkey",
            ResourceKind::ScreenRegion => "screen_region",
        }
    }
}

/// 坐标空间（和覆盖层同名，ADR 074）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Space {
    /// 游戏所在显示器的归一化坐标。
    Screen,
    /// 前台游戏窗口客户区的归一化坐标。
    Game,
}

/// 要用的一项共享资源。没声明的拿不到。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    /// 种类。
    pub kind: ResourceKind,
    /// 在这个插件里唯一的短名（小写字母开头，小写字母、数字、-、_）。
    pub id: String,
    /// 为什么要用（装插件时给玩家看）。
    pub description: String,
    /// 给玩家看的名字（热键、屏幕区域显示在界面上）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// 屏幕区域：哪个游戏（游戏 id）。不写 = 哪个游戏都算。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// 屏幕区域：坐标空间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<Space>,
    /// 屏幕区域：[左, 上, 右, 下]，都在 0 到 1 之间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f64; 4]>,
}

// ---------------------------------------------------------------- 启动时机

/// 什么时候启动，三种写法都行：
///
/// - 字符串：`activation = "always"` / `activation = "on_demand"`；
/// - 表：`activation = { on_game = ["<游戏 id>", …] }`，或者写成 `[activation]` 段；
/// - 表里也可以写 `always = true` / `on_demand = true`。表里只能写一种。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Activation {
    /// `"always"`（一直开着）或 `"on_demand"`（第一次有人用它的工具时启动）。
    Mode(ActivationMode),
    /// `{ on_game = [...] }`（或 `always = true` / `on_demand = true`）。
    Table(ActivationTable),
}

// 手写读法：untagged 读不进来时只会说“哪种都对不上”，这里按字符串 / 表分开读，错误里带上写错的值或字段名。
impl<'de> Deserialize<'de> for Activation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Activation;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("\"always\"、\"on_demand\"，或者 { on_game = [...] } 这样的表")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Activation, E> {
                match text {
                    "always" => Ok(Activation::Mode(ActivationMode::Always)),
                    "on_demand" => Ok(Activation::Mode(ActivationMode::OnDemand)),
                    other => Err(E::custom(format!(
                        "activation 写的是 \"{other}\"：字符串只能是 \"always\" 或 \"on_demand\"，按游戏启动写 {{ on_game = [\"<游戏 id>\"] }}"
                    ))),
                }
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Activation, M::Error> {
                ActivationTable::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(Activation::Table)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// 字符串写法的两种启动时机。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActivationMode {
    /// 一直开着。
    Always,
    /// 第一次有人用它的工具时启动。
    OnDemand,
}

/// 表写法：`always = true`、`on_game = ["<游戏 id>", …]`、`on_demand = true` 三选一。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActivationTable {
    /// 一直开着。
    #[serde(default, skip_serializing_if = "is_false")]
    pub always: bool,
    /// 这些游戏开了才启动（等游戏库的“游戏开了”事件），游戏关了过一会儿停。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_game: Option<Vec<String>>,
    /// 第一次有人用它的工具时启动。
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_demand: bool,
}

/// 读出来的启动时机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    Always,
    OnGame(Vec<String>),
    OnDemand,
}

impl Activation {
    /// 读出来；表里写了不止一种或一种都没写是 None（[`crate::validate`] 报错）。
    pub fn start(&self) -> Option<Start> {
        match self {
            Activation::Mode(ActivationMode::Always) => Some(Start::Always),
            Activation::Mode(ActivationMode::OnDemand) => Some(Start::OnDemand),
            Activation::Table(table) => match (table.always, &table.on_game, table.on_demand) {
                (true, None, false) => Some(Start::Always),
                (false, Some(games), false) => Some(Start::OnGame(games.clone())),
                (false, None, true) => Some(Start::OnDemand),
                _ => None,
            },
        }
    }
}

impl Manifest {
    /// 生效的启动时机：没写 `[activation]` 是 [`Start::OnDemand`]。
    pub fn start(&self) -> Option<Start> {
        match &self.activation {
            None => Some(Start::OnDemand),
            Some(activation) => activation.start(),
        }
    }

    /// 关联的游戏：`activation` 的 `on_game` 加上 `games`（去掉重复，照写的顺序）。
    pub fn all_games(&self) -> Vec<String> {
        let mut games = match self.start() {
            Some(Start::OnGame(games)) => games,
            _ => Vec::new(),
        };
        for game in &self.games {
            if !games.contains(game) {
                games.push(game.clone());
            }
        }
        games
    }
}

// ---------------------------------------------------------------- 界面（ADR 066）

/// 一个整页。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// MCP App 资源的地址 `ui://<插件 id>/<路径>`。
    pub uri: String,
    /// 标题。
    pub title: String,
    /// 要哪些数据开关（`[[sources]]` 的 id）开着才显示。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
}

/// 一种卡片（聊天里的小尺寸；悬浮窗和游戏里只显示它的一句话摘要）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Card {
    /// MCP App 资源的地址 `ui://<插件 id>/<路径>`（可以和某个整页是同一个，换尺寸显示）。
    pub uri: String,
    /// 标题。
    pub title: String,
    /// 一句说明：这张卡片什么时候出现、上面有什么。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// 在悬浮窗里点开这张卡片（那里只显示它的一句话摘要）时打开的整页（`[[pages]]` 里的地址，第 4 步 8e）：打开 Kotone、进插件页的
    /// 这一页。不写 = 打开 Kotone、定位到聊天里的这张卡片。0.2.0 只认 Kotone 自己带的插件（第三方插件写了 `plugin validate` 提醒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// 侧栏底部的小页面。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sidebar {
    /// MCP App 资源的地址 `ui://<插件 id>/<路径>`。
    pub uri: String,
}

/// 页面用的东西（第 4 步 8c）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ui {
    /// 页面要的素材（图片）经桥向插件要：页面里写 `assets/<路径>`，Kotone 经 MCP `resources/read` 读
    /// `ui://<插件 id>/assets/<路径>`（插件回 blob）。路径、扩展名、大小有上限（只认 png、jpg、jpeg、webp、gif、svg，最多 8 MiB）。只认 Kotone 自己带的插件。
    #[serde(default, skip_serializing_if = "is_false")]
    pub assets: bool,
    /// 页面自己带导航（顶栏、分页，第 4 步 8e）：插件页不再在上面画一排页面的切换，先放第一页，别处要打开哪一页（设置里的入口、
    /// 悬浮窗里点开的卡片、她的 `ui.open`）再换。几个页面是同一个 App、在 App 里自己换页的插件写它。
    #[serde(default, skip_serializing_if = "is_false")]
    pub app_nav: bool,
}

/// 设置：Kotone 照这些字段画表单，存进 `plugins.<id>.settings`（`secret` 进凭据库）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// 设置格式的版本（从 1 开始）。改了字段的意思就升，宿主升级时先调插件的 migrate。
    #[serde(default = "one")]
    pub version: u32,
    /// 字段（按顺序画）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldSpec>,
    /// 分组（字段的 `group` 指向这里的 id）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<FieldGroup>,
    /// 保存前调一下插件的这个工具，看设置能不能用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<SettingsTest>,
    /// 插件自己的登录流程（第 4 步 ADR 068，网易云）：插件页的“重新登录”调这个工具（扫码窗、轮询、成功写凭据都在插件里），
    /// 不是清空一个输入框让玩家重新填。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<SettingsLogin>,
    /// 插件页「设置」里去插件某一页的入口（第 4 步 8e，英雄联盟的“操作客户端”）：偏好太复杂、放不进字段的，做成插件自己的页面，
    /// 设置里只留一行“打开”。0.2.0 只认 Kotone 自己带的插件（第三方插件写了 `plugin validate` 提醒，设置里不显示）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<SettingsPage>,
}

/// 设置里去插件某一页的入口（[`Settings::pages`]）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsPage {
    /// 要打开的页面（`[[pages]]` 里的地址）。
    pub uri: String,
    /// 这一行的标题。
    pub label: String,
    /// 一句说明：那一页上能改什么。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// 字段的类型（照 MCPB 的几种，加 `enum` 和 `secret`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    String,
    Number,
    Boolean,
    /// 从 `options` 里选一个。
    Enum,
    /// 存进凭据库，表单里遮住，不能有默认值。
    Secret,
    Directory,
    File,
}

impl FieldKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FieldKind::String => "string",
            FieldKind::Number => "number",
            FieldKind::Boolean => "boolean",
            FieldKind::Enum => "enum",
            FieldKind::Secret => "secret",
            FieldKind::Directory => "directory",
            FieldKind::File => "file",
        }
    }
}

/// 一个字段：插件的设置（`[[settings.fields]]`）和插件自带自动化的参数（`[[params]]`，ADR 067）都用它。
///
/// **这是标准这一侧的镜像，不是 Kotone 的那份。** Kotone 这边唯一的 `FieldSpec` 在 `kotone_core::config`（ADR 073，
/// ADR 066 第 2 期建）；`kotone-core` 不能依赖 `kotone-plugin`（`host` 特性依赖 `kotone-core`，反过来就成环），所以
/// 这里照同一个形状写一份，宿主一对一转换：`id` → 配置目录的键 `plugin.<插件 id>.<id>`（自动化参数是
/// `automation.<自动化 id>.<id>`），`type` → `kind`，`label`、`description`、`options`、`default`、`required`、`min`、
/// `max`、`common`、`tags` 原样。`show_if`、`group` 是表单的排版，宿主自己用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldSpec {
    /// 短名（小写字母开头，小写字母、数字、-、_）。全名由 Kotone 拼，不要写插件 id。
    pub id: String,
    /// 类型。
    #[serde(rename = "type")]
    pub kind: FieldKind,
    /// 给玩家看的短名。
    pub label: String,
    /// 给玩家和伙伴读的说明：管什么、调大调小会怎样。必填。
    pub description: String,
    /// `enum` 的选项。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// 默认值（类型要和 `type` 对上；`secret` 不能有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// 必须填。
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    /// `number` 的下限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// `number` 的上限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// 按条件显示：另一个字段等于某个值时才显示。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_if: Option<ShowIf>,
    /// 属于哪个分组（`groups` 里的 id）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// 常用：true（默认）直接画在表单里；false 的收进“更多”，但搜索和伙伴照样找得到（ADR 073）。
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub common: bool,
    /// 关键词，帮伙伴和搜索按口语找到这一项（例如 ["推送", "频率"]，ADR 073）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// 按条件显示。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShowIf {
    /// 同一组里另一个字段的 `id`。
    pub field: String,
    /// 那个字段等于这个值时显示。
    pub equals: Value,
}

/// 一个分组。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldGroup {
    /// 短名。
    pub id: String,
    /// 给玩家看的标题。
    pub label: String,
    /// 一句说明。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// 保存设置前的测试。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsTest {
    /// 插件自己的一个只读工具（`[[tools]]` 里的全名）。
    pub tool: String,
}

/// 插件自己的登录流程（[`Settings::login`]）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsLogin {
    /// 开始登录的工具（`[[tools]]` 里的全名，要给页面：`visible_to` 里有 `page`）。玩家在插件页点“登录”时宿主替页面调它；
    /// 登好了插件自己把凭据存进凭据库（`kotone/secret.set`）。
    pub tool: String,
    /// 扫码、填验证码这类要玩家看着的登录页（`[[pages]]` 里的地址，可选）：有的话“登录”调完工具再打开它。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// 状态表里说“登录了”的那一项（`[state]` 的 schema 里一个 boolean 属性的名字，可选，第 4 步 4b）：写了的话插件页「设置」看它——
    /// 是 true 时不显示“登录”那一条（登着呢），别的时候显示；没写一直显示。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

// ---------------------------------------------------------------- 数据开关、许可

/// 一个数据开关（各带风险说明，放进插件的“风险和许可”弹窗）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// 短名。
    pub id: String,
    /// 给玩家看的名字。
    pub name: String,
    /// 开着时用到什么、做什么。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// 默认开不开。
    #[serde(default = "yes")]
    pub enabled_by_default: bool,
    /// 风险说明（为什么可能有风险、出处）。空 = 没有。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub risk: String,
}

/// 一条许可或出处。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    /// 短名。
    pub id: String,
    /// 标题。
    pub title: String,
    /// 一段话：用了什么、按什么许可、怎么做的。
    pub body: String,
    /// 链接（https://…）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
}

// ---------------------------------------------------------------- 进程层面的事

/// 进程层面的事。只作公开说明：装插件时写明“这些 Kotone 管不住”。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Declares {
    /// 会连的网站（域名，例如 "op.gg"）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<String>,
    /// 会读写的数据目录以外的文件或文件夹。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// 会起的程序。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spawn: Vec<String>,
    /// 会往 Kotone 以外写的东西（例如往游戏的 cfg 里写一行）。写了就要给 `cleanup`。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_writes: Vec<String>,
    /// 清掉 `external_writes` 的工具（`[[tools]]` 里的全名），卸载时调。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<String>,
}

/// 国际化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct I18n {
    /// 默认语言（BCP 47，例如 "zh-CN"）：清单里写的字就是这个语言。
    pub default: String,
}

// ---------------------------------------------------------------- 观察项

/// 观察项的比较方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Compare {
    /// 状态变了：取 `field`，第一次只记底，之后变了（且是 `to` 之一）才发。
    Changed,
    /// 新条目：`list` 是数组，按元素的 `id` 字段去重，第一次只记底。
    New,
}

/// 一个观察项：桥替插件隔一阵子调一次只读工具，比较结果（`structuredContent`），变了就发事件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// 发哪个事件（`[[events]]` 里的全名）。
    pub event: String,
    /// 调哪个工具（`[[tools]]` 里的全名，要是只读的）。
    pub tool: String,
    /// 调工具时带的参数。
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub arguments: Map<String, Value>,
    /// 多久调一次（秒）。实际不低于 Kotone 的下限。
    #[serde(default = "every_default")]
    pub every_seconds: u64,
    /// 比较方式。
    pub compare: Compare,
    /// `changed`：取结果里的哪个字段（点分隔的路径）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// `changed`：只在变成这些值之一时发；空 = 不限。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    /// `new`：数组在结果里的哪个字段（点分隔的路径）；不写 = 结果本身。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    /// `new`：元素里当 id 的字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

// ---------------------------------------------------------------- 读

/// 读清单时出的错（读不进来；读进来以后的问题见 [`crate::validate`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// 没写 `manifest_version`：0.1 的清单（或者 Kotone 0.1 内置插件的 `plugin.toml`）。
    Legacy,
    /// `manifest_version` 不是 2。
    Version(String),
    /// 格式不对（TOML / JSON 语法、类型、缺字段、不认识的字段）。
    Format(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Legacy => write!(
                f,
                "没写 manifest_version：这是插件标准 0.1 的清单（或旧的内置插件清单），要照 docs/plugin-standard.md 升级到 0.2（manifest_version = 2）"
            ),
            ReadError::Version(found) => write!(
                f,
                "manifest_version 是 {found}：这一版 Kotone 只认 {}",
                crate::MANIFEST_VERSION
            ),
            ReadError::Format(e) => write!(f, "清单的格式不对：{e}"),
        }
    }
}

impl std::error::Error for ReadError {}

/// 先只看 `manifest_version`，免得 0.1 的清单报一堆“不认识的字段”。
fn version_gate(value: Option<&Value>) -> Result<(), ReadError> {
    match value {
        None => Err(ReadError::Legacy),
        Some(Value::Number(n)) if n.as_u64() == Some(u64::from(crate::MANIFEST_VERSION)) => Ok(()),
        Some(other) => Err(ReadError::Version(other.to_string())),
    }
}

impl Manifest {
    /// 读 `plugin.toml`。换行先统一成 `\n`（第 4 步 9e-2，老契约读清单时也这样）：仓库没有 `.gitattributes`、Windows 上
    /// `core.autocrlf=true` 签出来的是 `\r\n`，多行字符串里的换行要和 `\n` 的那份读出来一样。
    pub fn from_toml(text: &str) -> Result<Self, ReadError> {
        let text = text.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
        let value: Value = toml::from_str(&text).map_err(|e| ReadError::Format(e.to_string()))?;
        version_gate(value.get("manifest_version"))?;
        // 直接按类型再读一遍：错误里带行号和字段路径
        toml::from_str(&text).map_err(|e| ReadError::Format(e.to_string()))
    }

    /// 读 `kotone://manifest` 资源（JSON）。
    pub fn from_json(text: &str) -> Result<Self, ReadError> {
        let text = text.trim_start_matches('\u{FEFF}');
        let value: Value =
            serde_json::from_str(text).map_err(|e| ReadError::Format(e.to_string()))?;
        if !value.is_object() {
            return Err(ReadError::Format("清单要是一个 JSON 对象".into()));
        }
        version_gate(value.get("manifest_version"))?;
        serde_json::from_str(text).map_err(|e| ReadError::Format(e.to_string()))
    }

    /// 写成 `kotone://manifest` 资源的 JSON（和 `plugin.toml` 同一份内容）。
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// 工具（按全名）。
    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// 事件（按全名）。
    pub fn event(&self, name: &str) -> Option<&Event> {
        self.events.iter().find(|e| e.name == name)
    }

    /// 所有 `ui://` 地址（整页、卡片、侧栏）。
    pub fn ui_uris(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.pages.iter().map(|p| p.uri.as_str()).collect();
        out.extend(self.cards.iter().map(|c| c.uri.as_str()));
        out.extend(self.sidebar.iter().map(|s| s.uri.as_str()));
        out
    }

    /// 每种东西有几个（给 `plugin validate` 的总结行）。
    pub fn counts(&self) -> BTreeMap<&'static str, usize> {
        BTreeMap::from([
            ("tools", self.tools.len()),
            ("events", self.events.len()),
            ("methods", self.methods.len()),
            ("resources", self.resources.len()),
            ("pages", self.pages.len()),
            ("cards", self.cards.len()),
            (
                "settings",
                self.settings.as_ref().map_or(0, |s| s.fields.len()),
            ),
            ("watches", self.watches.len()),
        ])
    }
}
