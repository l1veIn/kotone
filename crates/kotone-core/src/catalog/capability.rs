//! 能力目录（ADR 058）：每个能力只定义一次——名字、说明、参数、影响分级、给哪几个出口、谁实现——从四个出口露出去：
//! 给伙伴的工具（`kotone-agent` 的 `Catalog::build`）、给自动化的 Lua（`tool()`）、给插件进程的插件桥（ADR 065，还没有）、
//! 给外部 Agent 的工具服务 / MCP / 命令行（`kotone-tools`）。
//!
//! 第 1 期只是**包一层**：现有的每个工具照原来的定义登记进来（[`Capability`]），四个出口改成从这份目录读，列出的东西
//! 和以前一模一样（快照测试）。`effect` 这一期只登记、不参与“要不要问”的判断——权限还看原来的 `side_effects`
//! （ADR 059 用一张权限表替掉）。外壳在启动时把每块的能力合成一份目录（[`CapabilityCatalog`]）交给各出口。

use serde::Serialize;
use serde_json::Value;

/// 影响分级（锚点权限那一行的四档）。比较大小就是“影响更大”：`Read < Local < Game < External`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Effect {
    /// 只读：看状态、读文件、截屏、OCR、读麦克风。
    Read,
    /// 动本机：改设置、存自动化、下载、开关程序。
    Local,
    /// 动游戏：往游戏里按键、打字、点鼠标，操作游戏客户端。
    Game,
    /// 对外：发到游戏聊天、说到游戏语音里、联网发东西、花钱。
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

/// 现有的自由写的 `sideEffects` 标记 → 影响分级（ADR 058 第 1 期的对应表）。拿不准的照“宁可多问”往高归了一档
/// （[`UNSURE`] 列出来）；表里没有的标记一律算 [`Effect::External`]。
pub const EFFECT_OF: &[(&str, Effect)] = &[
    // 只读
    ("registers-window-references", Effect::Read),
    ("creates-artifact", Effect::Read),
    ("releases-artifact", Effect::Read),
    ("creates-ocr-result", Effect::Read),
    ("mutates-chat-tracking", Effect::Read),
    ("captures-screen", Effect::Read),
    // 动本机
    ("speaks-or-shows-text", Effect::Local),
    ("may-speak", Effect::Local),
    ("quits-application", Effect::Local),
    ("restarts-application", Effect::Local),
    ("shows-uac-prompt", Effect::Local),
    ("loads-local-model", Effect::Local),
    ("unloads-local-model", Effect::Local),
    ("mutates-agent-requests", Effect::Local),
    ("writes-settings", Effect::Local),
    // ADR 073 第 2 期：config.set / config.revert
    ("writes-config", Effect::Local),
    ("may-register-hotkeys", Effect::Local),
    ("writes-credentials", Effect::Local),
    ("deletes-credentials", Effect::Local),
    ("requests-credentials", Effect::Local),
    ("writes-profiles", Effect::Local),
    ("writes-files", Effect::Local),
    ("writes-file", Effect::Local),
    ("deletes-files", Effect::Local),
    ("moves-files", Effect::Local),
    ("downloads-model", Effect::Local),
    ("installs-plugin", Effect::Local),
    ("cancels-download", Effect::Local),
    ("writes-registry", Effect::Local),
    ("deletes-history", Effect::Local),
    ("writes-automations", Effect::Local),
    ("stops-automation", Effect::Local),
    ("records-run", Effect::Local),
    ("creates-reminder", Effect::Local),
    ("focuses-window", Effect::Local),
    ("launches-program", Effect::Local),
    ("closes-program", Effect::Local),
    ("shows-ui", Effect::Local),
    ("writes-memory", Effect::Local),
    ("writes-skills", Effect::Local),
    ("writes-soul", Effect::Local),
    ("stops-task", Effect::Local),
    ("stops-session", Effect::Local),
    ("plays-media", Effect::Local),
    ("installs-driver", Effect::Local),
    ("writes-system-audio", Effect::Local),
    ("third-party-read", Effect::Local),
    ("runs-confirmed-tools", Effect::Local),
    // 动游戏
    ("sends-game-input", Effect::Game),
    ("may-type-into-game", Effect::Game),
    ("controls-game-client", Effect::Game),
    // 对外
    ("llm-request", Effect::External),
    ("web-request", Effect::External),
    ("browses-web", Effect::External),
    ("delegates-task", Effect::External),
    ("submits-assistant-request", Effect::External),
    ("speaks-to-teammates", Effect::External),
    ("third-party-action", Effect::External),
    ("input", Effect::External),
    ("listens-to-game-audio", Effect::External),
    ("listens-to-microphone", Effect::External),
    ("runs-command", Effect::External),
    ("spawns-session", Effect::External),
    ("sends-session", Effect::External),
];

/// [`EFFECT_OF`] 里拿不准、照“宁可多问”往高归了一档的标记：（标记，本来像哪一档，为什么拿不准）。
pub const UNSURE: &[(&str, Effect, &str)] = &[
    (
        "speaks-or-shows-text",
        Effect::Read,
        "对玩家说一句、弹一句：锚点四档里没写，只读模式现在也放行",
    ),
    (
        "may-speak",
        Effect::Read,
        "程序可能说一句（automation.run），同上",
    ),
    (
        "listens-to-game-audio",
        Effect::Read,
        "录某个程序的声音算“听和看”，但用在线识别时每句上传、计费：照锚点“花钱”算对外",
    ),
    (
        "listens-to-microphone",
        Effect::Read,
        "录玩家的麦克风（同传插件的 interpreter.mic.start，第 4 步 6a；ADR 056“读麦克风算只读”，默认直接做）：和听程序的声音同一个标准，用在线识别时每句上传、计费，照锚点“花钱”算对外",
    ),
    (
        "input",
        Effect::Game,
        "往游戏聊天里打字（game_chat.send、插件替玩家发到游戏聊天的工具，例如一键喊话）：按键算动游戏，但锚点“发到游戏聊天”是对外",
    ),
    (
        "runs-command",
        Effect::Local,
        "后台的事执行命令（shell.run）：在本机跑，但命令能联网、花钱",
    ),
    (
        "spawns-session",
        Effect::Local,
        "开一段后台会话：本机上跑，但每一步都调付费模型（和 delegates-task 一样）",
    ),
    (
        "sends-session",
        Effect::Local,
        "给后台会话发一句：会叫起付费模型（和 delegates-task 一样）",
    ),
    (
        "third-party-read",
        Effect::Read,
        "第三方插件自己说只读：第三方的声明一律按宁可多问算",
    ),
    (
        "delegates-task",
        Effect::Local,
        "交给后台的事：本机上跑，但每一步都调付费模型",
    ),
    (
        "submits-assistant-request",
        Effect::Local,
        "替玩家往助手入口交一句：会叫起付费模型",
    ),
];

/// 一组 `sideEffects` 标记的影响分级：取最高的一档；没有标记是只读，表里没有的标记算对外（宁可多问）。
pub fn effect_of<S: AsRef<str>>(side_effects: &[S]) -> Effect {
    side_effects
        .iter()
        .map(|label| {
            EFFECT_OF
                .iter()
                .find(|(known, _)| *known == label.as_ref())
                .map_or(Effect::External, |(_, effect)| *effect)
        })
        .max()
        .unwrap_or(Effect::Read)
}

/// 往游戏里打字、按键的标记（ADR 046 D2：程序自己有 `chat` / `key` / `click`）。
pub const GAME_INPUT_LABELS: &[&str] = &["input", "sends-game-input", "may-type-into-game"];

/// 只读模式下也能用的标记（读屏幕、临时产物、播报；`kotone_agent::permissions` 的只读模式也照它）。
pub const READ_ONLY_LABELS: &[&str] = &[
    "creates-artifact",
    "registers-window-references",
    "releases-artifact",
    "creates-ocr-result",
    "mutates-chat-tracking",
    "captures-screen",
    "speaks-or-shows-text",
];

/// 程序里的 `tool()` 为什么调不了（ADR 046 D2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramRefusal {
    /// 自动化自己的工具（`automation.*`、`saved.*`）：会绕圈，也能绕过确认。
    AutomationTool,
    /// 往游戏里打字、按键（[`GAME_INPUT_LABELS`]）：用程序自己的 `chat()` / `key()` / `click()`。`game.act` 除外（ADR 060
    /// 第 3 期：电脑操作是同一个能力、同一个判断，程序里照权限表判）。
    GameInput,
    /// 结果是别人写的字、又只读（[`READ_ONLY_LABELS`]，第三方插件说的只读也算）：程序只拿得到 `{status}`，白调。
    UntrustedRead,
}

/// 自动化自己的工具（运行、改、停自动化，`saved.<id>` 也是运行自动化）：程序里不能调（ADR 046 D2）。以前在自动化库里
/// （`kotone_script::library` 照旧从这里导出）；ADR 067 第 1 期自动化搬进 `kotone-script` 时，这条名字的规矩留在能力目录。
pub fn is_automation_tool(name: &str) -> bool {
    name.starts_with("automation.") || name.starts_with("saved.")
}

/// 程序里的 `tool()` 能不能调这个工具（ADR 046 D2，只有这一份规则：目录登记 `exits.automation` 和
/// `kotone_agent::permissions::program_callable` 都用它）。
pub fn program_refusal<S: AsRef<str>>(
    name: &str,
    side_effects: &[S],
    untrusted: bool,
) -> Option<ProgramRefusal> {
    let labels = || side_effects.iter().map(|s| s.as_ref());
    if is_automation_tool(name) {
        return Some(ProgramRefusal::AutomationTool);
    }
    // ADR 060 第 3 期：`game.act` 放开（照权限表判：自动化借她那一行，默认要确认；游戏范围禁止就拒）。别的往游戏里打字按键的
    // （`game_chat.send`、`lol.shout`、插件的 `sends-game-input` 工具……）照旧拦
    if name != crate::permissions::GAME_ACT && labels().any(|l| GAME_INPUT_LABELS.contains(&l)) {
        return Some(ProgramRefusal::GameInput);
    }
    // ADR 061 第 4 期：读游戏聊天自动化也能用（影响只读）。程序拿不到字：和 `ocr()` 一样是不透明的句柄（脚本引擎的
    // `GameChatText`，只有布尔和数字），所以不算“调了也白调”
    if name == crate::catalog::output::GAME_CHAT_READ {
        return None;
    }
    let only_reads = labels().all(|l| READ_ONLY_LABELS.contains(&l) || l == "third-party-read");
    (untrusted && only_reads).then_some(ProgramRefusal::UntrustedRead)
}

/// [`program_refusal`] 是不是 None。
pub fn program_may_call<S: AsRef<str>>(name: &str, side_effects: &[S], untrusted: bool) -> bool {
    program_refusal(name, side_effects, untrusted).is_none()
}

/// 一个出口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Exit {
    /// 伙伴的工具。
    Companion,
    /// 自动化的 Lua（`tool()` 和全局函数）。
    Automation,
    /// 插件进程的插件桥（ADR 065；第 1 期先标上，桥做好再接）。
    Plugin,
    /// 外部 Agent 的工具服务 / MCP / 命令行。
    External,
}

/// 给哪几个出口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
pub struct Exits {
    pub companion: bool,
    pub automation: bool,
    pub plugin: bool,
    pub external: bool,
}

impl Exits {
    pub const NONE: Exits = Exits {
        companion: false,
        automation: false,
        plugin: false,
        external: false,
    };
    pub const ALL: Exits = Exits {
        companion: true,
        automation: true,
        plugin: true,
        external: true,
    };
    pub const COMPANION: Exits = Exits {
        companion: true,
        ..Exits::NONE
    };

    pub fn contains(self, exit: Exit) -> bool {
        match exit {
            Exit::Companion => self.companion,
            Exit::Automation => self.automation,
            Exit::Plugin => self.plugin,
            Exit::External => self.external,
        }
    }

    pub fn with(mut self, exit: Exit) -> Self {
        self.set(exit, true);
        self
    }

    pub fn without(mut self, exit: Exit) -> Self {
        self.set(exit, false);
        self
    }

    fn set(&mut self, exit: Exit, on: bool) {
        match exit {
            Exit::Companion => self.companion = on,
            Exit::Automation => self.automation = on,
            Exit::Plugin => self.plugin = on,
            Exit::External => self.external = on,
        }
    }
}

/// 哪一块实现它（锚点第二层：伙伴 / 自动化 / 插件，加上地基）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Block {
    Foundation,
    Companion,
    Automation,
    /// 某个插件（`id` 是插件 id；游戏相关的工具现在还在本体里，归将来的游戏库插件 `game-library`，ADR 069 搬走）。
    Plugin {
        id: String,
    },
}

impl Block {
    pub fn plugin(id: impl Into<String>) -> Self {
        Block::Plugin { id: id.into() }
    }
}

/// 游戏库插件的 id：只给 ADR 057 以前存下的旧事件认来源用（那时进程那一路的事写 `process`，[`super::Caller::from_legacy_source`]）。
/// 游戏库的工具 ADR 069 第 4 期起都经插件桥，本体不再登记。
pub const GAME_LIBRARY: &str = "game-library";

/// 时限（锚点“时限和频率”：工具默认 10 秒，最长 60 秒，超时转成后台的事）。第 1 期只登记，执行还照各出口原来的期限。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeout {
    pub default_ms: u64,
    pub max_ms: u64,
}

impl Default for Timeout {
    fn default() -> Self {
        Self {
            default_ms: 10_000,
            max_ms: 60_000,
        }
    }
}

/// 这一期谁来执行一条能力（第 3 期起换成各块在启动时注册进目录的处理函数）。出口按它决定往哪调、怎么排。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Route {
    /// 工具服务自己实现（窗口、截屏、OCR、聊天跟踪、事件……）。
    ToolService,
    /// 经工具服务交给桌面宿主（设置、模型、游戏、自动化、`kotone.state`……）。
    Host,
    /// 本体用 `ToolSpec` 登记、桌面执行（`game_chat.send`）。
    Body,
    /// 伙伴自己的内置动作，在伙伴里就做完（问玩家、弹幕、提醒、记忆、技能、灵魂、查工具……）。
    Companion,
    /// 伙伴的内置动作，交给桌面执行、要知道是哪个会话调的（`kotone-agent` 的 `BuiltinHost::builtin`：交给后台的事、耳朵、
    /// 联网搜索和读网页、请玩家粘贴 Key、玩家开口那一刻的屏幕）。ADR 058 第 3 期替掉 kotone-agent 里另写的那张名单。
    CompanionHost,
    /// 后台的事用的命令、文件和浏览器（`kotone-exec`、内置浏览器）。
    Exec,
    /// 地基的输出（ADR 061：`say`、`danmaku`、`card`、`game_chat.send`、`game_voice.say`、`ask`、`ask_player` 一个名字一份
    /// 说明和参数，`kotone_core::catalog::output`）：伙伴的经她的内置动作（念出来、`written` 写进聊天），外部 Agent 的经工具服务
    /// （`say` 受理、排地基唯一的说话队列、`say.delivered` 事件；`danmaku`、`card` 交给桌面的 `foundation/output`），自动化程序里
    /// 用 Lua 的简写（[`Capability::lua`]）。
    Output,
    /// 地基·电脑操作的原语（ADR 060：`input.*`、`screen.find` / `screen.ocr` / `screen.color_at`），桌面的
    /// `foundation/computer/` 执行。这一期只经自动化 Lua 的内置函数用（[`Capability::lua`] 列出的 `key`、`click`、`ocr`……
    /// 是它们的简写）、`game.act` 在里面用；程序里 `tool()` 调不了，也不给她和外部 Agent（出口都关着）。
    Computer,
    /// 地基·听的“听一句”（ADR 056 第 4 期：`hearing.listen`，`kotone_core::listen_once`）：这一期只经自动化 Lua 的全局函数
    /// `listen` 用（[`Capability::lua`]），出口都关着；不给她、外部 Agent、插件桥，程序里 `tool()` 也调不了。
    Hearing,
}

/// 目录里的一条。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capability {
    /// 唯一的名字，四个出口都用它。
    pub name: String,
    /// 给模型和给玩家的说明（国际化见 ADR 065）。
    pub description: String,
    /// 参数的 JSON Schema。
    pub input: Value,
    /// 结果的 JSON Schema（有的话）。
    pub output: Option<Value>,
    /// 影响分级。第 1 期只登记，不参与判断。
    pub effect: Effect,
    /// 给哪几个出口。
    pub exits: Exits,
    /// 伙伴自己的东西（记忆、技能、灵魂、后台的事），只给她。
    pub companion_only: bool,
    /// false = 只给界面调（MCP Apps 的 `visibility: ["app"]`）。
    pub visible_to_model: bool,
    pub timeout: Timeout,
    /// 哪一块实现它。
    pub owner: Block,
    /// 谁来执行（见 [`Route`]）。
    pub route: Route,
    // —— 下面是第 1 期“只包一层”带着的原来的标记 ——
    /// 原来自由写的 `sideEffects`：权限还按它判（ADR 059 换成权限表以后删掉）。
    pub side_effects: Vec<String>,
    /// 结果里有别人写的字（屏幕文字、游戏聊天、网页、命令输出）：按不可信数据交出去。
    pub untrusted: bool,
    /// 工具服务的 `dataEgress`：`none` / `backend-dependent` / `connection-dependent`。
    pub data_egress: &'static str,
    /// 工具服务的 `_meta`（MCP Apps 的 `ui`）：本体用 `ToolSpec` 登记的才有。
    pub meta: Option<Value>,
    /// 自动化 Lua 里它的简写（内置函数名，ADR 060：`key`、`click`……是 `input.*` 的简写）。`exits.automation` 说的是程序里
    /// `tool()` 能不能调它，和这里无关。
    pub lua: Vec<String>,
    /// 登记时就不给自动化（ADR 075 能力表：`state.schema` 只给伙伴和外部 Agent）：程序里 `tool()` 调不了，也不能绑热键——
    /// 不是因为 ADR 046 D2 那几条规矩（[`program_refusal`]），是能力表这么定的。她的清单照它（`kotone_agent` 的
    /// `ToolEntry::bindable`）。
    pub not_for_programs: bool,
    /// 只给自动化（程序里的 `tool()`、热键）：不给伙伴、不给外部 Agent（ADR 069 第 3 期审查：`companion.activity` 只是给程序数
    /// 条数的）。出口照 [`Capability::programs_only`]。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub programs_only: bool,
}

impl Capability {
    /// 一条新能力：按 `side_effects` 算影响分级（[`effect_of`]），只给伙伴、给模型看、默认时限、地基实现、不外传数据。
    /// 用下面几个方法改。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input: Value,
        side_effects: &[&str],
        route: Route,
    ) -> Self {
        let side_effects: Vec<String> = side_effects.iter().map(|s| s.to_string()).collect();
        Self {
            name: name.into(),
            description: description.into(),
            input,
            output: None,
            effect: effect_of(&side_effects),
            exits: Exits::COMPANION,
            companion_only: false,
            visible_to_model: true,
            timeout: Timeout::default(),
            owner: Block::Foundation,
            route,
            side_effects,
            untrusted: false,
            data_egress: "none",
            meta: None,
            lua: Vec::new(),
            not_for_programs: false,
            programs_only: false,
        }
    }

    /// 自动化 Lua 里它的简写（见 [`Capability::lua`]）。
    pub fn lua(mut self, functions: &[&str]) -> Self {
        self.lua = functions.iter().map(|f| f.to_string()).collect();
        self
    }

    /// 改谁来执行（见 [`Route`]）。
    pub fn route(mut self, route: Route) -> Self {
        self.route = route;
        self.refresh_automation();
        self
    }

    pub fn output(mut self, schema: Value) -> Self {
        self.output = Some(schema);
        self
    }

    /// 给哪几个出口。登记时就不给自动化的（[`Capability::not_for_programs`]）不会因此重新打开自动化出口。
    pub fn exits(mut self, exits: Exits) -> Self {
        self.exits = exits;
        self.exits.automation = exits.automation && !self.not_for_programs;
        self
    }

    pub fn owner(mut self, owner: Block) -> Self {
        self.owner = owner;
        self
    }

    /// 伙伴自己的东西：只给她（出口只剩伙伴）。
    pub fn companion_only(mut self) -> Self {
        self.companion_only = true;
        self.exits = Exits::COMPANION;
        self.owner = Block::Companion;
        self
    }

    /// 给哪几个出口：伙伴、外部 Agent、插件桥照调用方说的；自动化（程序里的 `tool()`）照 ADR 046 D2 算
    /// （[`program_may_call`]）——只有给伙伴、经工具服务或本体执行的才行。要先设好 `untrusted`。
    pub fn open_to(mut self, companion: bool, external: bool, plugin: bool) -> Self {
        self.exits = Exits {
            companion,
            automation: false,
            plugin,
            external,
        };
        self.refresh_automation();
        self
    }

    /// 不给伙伴（她的清单里没有；程序里也就找不到）。
    pub fn not_for_companion(mut self) -> Self {
        self.exits.companion = false;
        self.refresh_automation();
        self
    }

    /// 登记时就不给自动化（见 [`Capability::not_for_programs`]）：程序里调不了、不能绑热键。
    pub fn not_for_programs(mut self) -> Self {
        self.not_for_programs = true;
        self.exits.automation = false;
        self
    }

    /// 只给自动化（见 [`Capability::programs_only`]）：伙伴、外部 Agent、插件的出口关掉；自动化那一项照 ADR 046 D2 算
    /// （[`program_may_call`]），不要求给伙伴。
    pub fn programs_only(mut self) -> Self {
        self.programs_only = true;
        self.exits = Exits::NONE;
        self.refresh_automation();
        self
    }

    /// 插件桥以后给插件进程（ADR 065；第 1 期只登记）。
    pub fn for_plugins(mut self) -> Self {
        self.exits.plugin = true;
        self
    }

    /// 结果里有别人写的字。给自动化的那一项跟着重算（不可信又只读的程序里调了也白调）。
    pub fn untrusted(mut self, untrusted: bool) -> Self {
        self.untrusted = untrusted;
        self.refresh_automation();
        self
    }

    /// 给自动化：只有给伙伴、经工具服务或本体执行的，再照 ADR 046 D2（[`program_may_call`]）。
    fn refresh_automation(&mut self) {
        let bindable = matches!(self.route, Route::ToolService | Route::Host | Route::Body);
        self.exits.automation = !self.not_for_programs
            && (self.exits.companion || self.programs_only)
            && bindable
            && program_may_call(&self.name, &self.side_effects, self.untrusted);
    }

    /// 工具服务的 `dataEgress`。`connection-dependent`（会用玩家的 AI 连接、服务商的 Key 联网）至少算对外（锚点：
    /// 联网发东西、花钱）；`backend-dependent`（在线 OCR 上传截图）照锚点把 OCR 算只读，不抬。
    pub fn data_egress(mut self, egress: &'static str) -> Self {
        self.data_egress = egress;
        if egress == "connection-dependent" {
            self.effect = self.effect.max(Effect::External);
        }
        self
    }

    /// 影响分级不按标记算、直接定（锚点点名的，例如“发到游戏聊天”是对外）。
    pub fn effect(mut self, effect: Effect) -> Self {
        self.effect = effect;
        self
    }
}

/// 合成好的一份目录（外壳启动时把每块的能力按块的顺序放进来）。名字不能重复。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CapabilityCatalog {
    entries: Vec<Capability>,
}

impl CapabilityCatalog {
    /// 名字重复时报出是哪个（每个能力只定义一次）。
    pub fn new(entries: Vec<Capability>) -> Result<Self, String> {
        let mut seen = std::collections::BTreeSet::new();
        for entry in &entries {
            if !seen.insert(entry.name.as_str()) {
                return Err(format!("能力 {} 登记了两次", entry.name));
            }
            if entry.companion_only && entry.exits != Exits::COMPANION {
                return Err(format!("{} 是伙伴自己的东西，只能给伙伴", entry.name));
            }
        }
        Ok(Self { entries })
    }

    pub fn entries(&self) -> &[Capability] {
        &self.entries
    }

    pub fn get(&self, name: &str) -> Option<&Capability> {
        self.entries.iter().find(|c| c.name == name)
    }

    /// 给这个出口的（目录里的顺序）。
    pub fn for_exit(&self, exit: Exit) -> impl Iterator<Item = &Capability> {
        self.entries.iter().filter(move |c| c.exits.contains(exit))
    }

    /// 去掉一条（测试用：删掉目录里一条，四个出口同时少了它）。
    pub fn without(mut self, name: &str) -> Self {
        self.entries.retain(|c| c.name != name);
        self
    }

    /// 接在后面（另一块的能力）。
    pub fn extend(self, more: Vec<Capability>) -> Result<Self, String> {
        let mut entries = self.entries;
        entries.extend(more);
        Self::new(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn effects_take_the_highest_label_and_unknown_labels_are_external() {
        assert_eq!(effect_of::<&str>(&[]), Effect::Read);
        assert_eq!(effect_of(&["creates-artifact"]), Effect::Read);
        assert_eq!(
            effect_of(&["sends-game-input", "captures-screen", "may-speak"]),
            Effect::Game
        );
        // 往游戏聊天里打字是对外（锚点“发到游戏聊天”）
        assert_eq!(
            effect_of(&["input", "captures-screen", "may-speak"]),
            Effect::External
        );
        assert_eq!(effect_of(&["writes-settings"]), Effect::Local);
        assert_eq!(
            effect_of(&["llm-request", "writes-settings"]),
            Effect::External
        );
        // 宁可多问：不认识的标记算对外
        assert_eq!(effect_of(&["made-up"]), Effect::External);
        assert!(Effect::Read < Effect::Local && Effect::Game < Effect::External);
    }

    /// 对应表里每个标记只出现一次；拿不准的都在表里，而且确实往高归了一档。
    #[test]
    fn the_effect_table_is_unambiguous() {
        let mut seen = std::collections::BTreeSet::new();
        for (label, _) in EFFECT_OF {
            assert!(seen.insert(*label), "{label} 写了两次");
        }
        for (label, guess, why) in UNSURE {
            let (_, effect) = EFFECT_OF.iter().find(|(l, _)| l == label).unwrap();
            assert!(effect > guess, "{label}：{why}");
        }
    }

    #[test]
    fn calls_that_use_the_players_connection_are_external() {
        let test = Capability::new("x.test", "试", json!({}), &[], Route::Host);
        assert_eq!(test.clone().data_egress("none").effect, Effect::Read);
        assert_eq!(
            test.clone().data_egress("backend-dependent").effect,
            Effect::Read
        );
        assert_eq!(
            test.data_egress("connection-dependent").effect,
            Effect::External
        );
    }

    #[test]
    fn program_refusals_follow_adr_046_d2() {
        assert_eq!(
            program_refusal("automation.run", &["input"], false),
            Some(ProgramRefusal::AutomationTool)
        );
        assert_eq!(
            program_refusal("game_chat.send", &["input"], false),
            Some(ProgramRefusal::GameInput)
        );
        assert_eq!(
            program_refusal("game.look", &["captures-screen"], true),
            Some(ProgramRefusal::UntrustedRead)
        );
        assert_eq!(
            program_refusal("demo.read", &["third-party-read"], true),
            Some(ProgramRefusal::UntrustedRead)
        );
        assert_eq!(
            program_refusal("game.focus", &["focuses-window"], true),
            None
        );
        assert_eq!(program_refusal::<&str>("game.state", &[], false), None);
        // ADR 060 第 3 期：只放开 game.act（照权限表判）；别的往游戏里打字按键的照旧拦
        assert_eq!(
            program_refusal("game.act", &["sends-game-input"], true),
            None
        );
        for (name, labels) in [
            ("game_chat.send", &["input"][..]),
            (
                "lol.shout",
                &["sends-game-input", "speaks-to-teammates"][..],
            ),
            ("someplugin.press", &["sends-game-input"][..]),
            ("someplugin.type", &["may-type-into-game"][..]),
        ] {
            assert_eq!(
                program_refusal(name, labels, false),
                Some(ProgramRefusal::GameInput),
                "{name}"
            );
        }
        // 不可信、不给伙伴：给自动化跟着变
        let cap = Capability::new("x.read", "读", json!({}), &[], Route::ToolService)
            .open_to(true, true, false);
        assert!(cap.exits.automation);
        assert!(!cap.clone().untrusted(true).exits.automation);
        assert!(!cap.clone().not_for_companion().exits.automation);
        assert!(cap.for_plugins().exits.plugin);
    }

    #[test]
    fn a_catalog_refuses_duplicates_and_filters_by_exit() {
        let a =
            Capability::new("a.read", "读", json!({}), &[], Route::ToolService).exits(Exits::ALL);
        let b = Capability::new(
            "b.mine",
            "她的",
            json!({}),
            &["writes-memory"],
            Route::Companion,
        )
        .companion_only();
        assert_eq!(b.exits, Exits::COMPANION);
        assert_eq!(b.owner, Block::Companion);
        assert_eq!(b.effect, Effect::Local);
        let catalog = CapabilityCatalog::new(vec![a.clone(), b.clone()]).unwrap();
        let names = |exit| {
            catalog
                .for_exit(exit)
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(Exit::Companion), ["a.read", "b.mine"]);
        assert_eq!(names(Exit::External), ["a.read"]);
        assert!(CapabilityCatalog::new(vec![a.clone(), a.clone()]).is_err());
        let mut wrong = b.clone();
        wrong.exits = Exits::ALL;
        assert!(CapabilityCatalog::new(vec![wrong]).is_err());
        assert!(catalog.clone().without("a.read").get("a.read").is_none());
    }

    /// 登记时就不给自动化的（ADR 075 的 `state.schema`）：之后不管怎么改出口（`exits`、`open_to`、`untrusted`、`route`），
    /// 自动化出口都不会重新打开；别的出口照给。
    #[test]
    fn not_for_programs_stays_closed_whatever_comes_after() {
        let base = || {
            Capability::new("a.schema", "x", json!({"type": "object"}), &[], Route::Host)
                .not_for_programs()
        };
        let all = base().exits(Exits::ALL);
        assert!(!all.exits.automation);
        assert!(all.exits.companion && all.exits.external && all.exits.plugin);
        assert!(!base().open_to(true, true, true).exits.automation);
        assert!(!base().exits(Exits::ALL).untrusted(false).exits.automation);
        assert!(!base().route(Route::ToolService).exits.automation);
        // 没标的照旧：exits(ALL) 打开自动化出口
        let open = Capability::new("a.get", "x", json!({"type": "object"}), &[], Route::Host)
            .exits(Exits::ALL);
        assert!(open.exits.automation && !open.not_for_programs);
    }
}
