//! 权限只有一张表（ADR 059；锚点地基表“权限”一行、原则 7）：谁在调用 × 做什么（× 可选的范围）→ 允许 / 先问 / 禁止。
//! 全仓库判断“能不能做”的只有这里：[`Table::decide`]（调用方那一行）和装上范围规则后的 [`ScopedTable::decide`]（[`decide`] 是照存着的那张表判）；伙伴、热键、自动化都经它，
//! 怎么问（伙伴的确认卡片、“这段对话都允许”）还在 `kotone-agent`。
//!
//! **调用方**是 [`Caller`]，表里这一期有这几行：
//! - 伙伴（主会话和后台的事一行）：整体模式（默认 / 只读 / 全部允许）+ 按能力的规则（[`Policy`]，原来的 `agent.permissions`，
//!   第三方插件工具的“总是允许”也在里面）；没有规则的按副作用推默认（[`defaults`]，照搬原来的 61 条）。
//! - 自动化（所有作者）、玩家设下的热键：**照现在借伙伴那一行**，要问的在保存 / 绑的时候确认一次（[`Table::standing`]）。
//!   ADR 059 默认值表里“玩家写的自动化全部允许”会把现在要确认的放宽，这一期不做（风险一节：先问变允许算失败）。
//!   程序自己的内置动作（按键、点鼠标、绑窗口发字，[`Request::program_builtin`]）照现在不看工具规则，只看游戏范围。
//! - 插件带的自动化：每个插件一行（[`Table::plugin_automations`]、[`PluginAutomations`]），ADR 067 的两档（第 3 期接上）。
//! - 外部 Agent：每个连进来过的一行（[`Table::external_agents`]，完全信任）；默认只读允许、输出第一档允许、别的先问。
//!   这一期工具服务还不经这张表（第 2 期接上）。
//! - 玩家自己、地基自己：允许。插件进程这一期没有自己的一行（ADR 065 / 067），只看范围规则。
//!
//! **范围**（[`Scope`]）：游戏 `game:<id>`、网站 `site:<域名>`。按游戏的“允许自动化输入”“让她操作”（以前在游戏配置里）、浏览器里同意过的网站
//! 都是带范围的规则（[`GameRules`]、[`Table::sites`]）。范围里的禁止压过调用方那一行的允许；范围里的允许让本来要问的不问
//! （“让她操作：一直允许”、同意过的网站）；调用方那一行的禁止谁也压不过。
//!
//! **不可信数据**也归这张表管（[`UNTRUSTED_SOURCES`]）：别人写的字（同传原话、听到的话、第三方插件的事件和工具结果、
//! 网页……）给伙伴时一律当数据包起来（`kotone_ai::agent::data_block`），不当指令；给外部 Agent 的事件只给事件目录里标了
//! “给外部 Agent”的（[`event_reaches`]）。
//!
//! 存在 `<KOTONE_HOME>/permissions.json`（[`store`]），玩家在「设置 → 权限」里看、改（ADR 059 第 3 期）。按游戏的两个开关、
//! 同意过的网站、外部 Agent 的完全信任以这个文件为准；她那一行存在 config.json 的 `agent.permissions`（页面改的就是它），文件里是
//! 跟着走的副本。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::catalog::{effect_of, Caller, Effect};

mod defaults;
pub mod store;
#[cfg(test)]
mod tests;

pub use defaults::{asks_by_default, default_decision, CONFIRMED_TOOL_EFFECT};

// ---------- 伙伴那一行（原来的 agent.permissions） ----------

/// 整体模式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// 全部直接执行（用户设为“禁止”的仍禁止）。
    AllowAll,
    /// 只能读状态、看屏幕和播报；其余一律禁止。
    ReadOnly,
    /// 读与常规游戏操作直接执行，有风险的先问。也是不认识的值的去处。
    #[default]
    #[serde(other)]
    Default,
}

/// 一条规则：允许 / 禁止 / 先问。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    Allow,
    Deny,
    /// 也是不认识的值的去处：宁可多问。
    #[serde(other)]
    Ask,
}

/// 伙伴那一行：整体模式 + 按能力名覆盖默认规则。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    #[serde(default)]
    pub mode: Mode,
    /// 按工具名覆盖默认规则。
    #[serde(default)]
    pub rules: BTreeMap<String, Rule>,
}

// ---------- 判断的结果 ----------

/// 这一次能不能做。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Ask { reason: String },
    Deny { reason: String },
}

/// 设下的（热键、保存的自动化、程序里的 `tool()`）调这个能力：设下的时候问，跑的时候不问（ADR 040 D9、ADR 046 D3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// 按了就跑（只读的、默认允许的、确认过的）。
    Run,
    /// 要玩家确认一次（热键在「设置 → 热键」，自动化在「自动化」页）：这个工具会做什么（权限的原因）。
    Confirm { reason: String },
    /// 不能跑：规则设成了禁止、只读模式；程序里调不了的工具（[`program_callable`]）。
    Refused { reason: String },
}

// ---------- 做什么 ----------

/// 程序自己往游戏里按键、点鼠标、绑窗口（Lua `key()` / `click()`，插件带的外部程序如 BetterGI）：不是目录里的工具，权限表里
/// 记成这个名字，只看游戏范围（“允许自动化输入”）。ADR 060 把电脑操作合成一个能力时换成那个能力。
///
/// 调用方是这条程序自己（[`Caller::Automation`]，ADR 060 第 3 期审查后；以前写死成一个假的自动化）。判断的时机照旧：安排时和
/// 到点绑窗口时各判一次，**不是每按一下都过 `decide`**——那会改变“程序跑到一半玩家改了权限”时的表现（现在是跑完这一次），
/// 推迟到以后（ADR 060 第 3 期审查记录）。
pub const PROGRAM_INPUT: &str = "program.input";

/// 看画面操作游戏（`game.act`）：游戏范围里“让她操作”管它。
pub const GAME_ACT: &str = "game.act";

/// 输出的第一档（ADR 059“输出的第一档单独算”）：说一句、弹幕、卡片 / 一行字、问玩家——对伙伴、自动化、外部 Agent 默认允许
/// （ADR 061 第 2 期登记进目录；她的 `danmaku`、`reply.ask` 在她那一行本来就默认允许）。ADR 074 第 2 期的屏幕标注
/// （`overlay.draw` / `overlay.clear`）和弹幕同属第一档（ADR 074“`overlay.draw` 与 `danmaku` 同属第一档输出”）。
pub const FIRST_TIER_OUTPUTS: &[&str] = &[
    crate::catalog::output::SAY,
    crate::catalog::output::DANMAKU,
    crate::catalog::output::CARD,
    crate::catalog::output::ASK_PLAYER,
    crate::catalog::output::OVERLAY_DRAW,
    crate::catalog::output::OVERLAY_CLEAR,
    crate::catalog::output::OVERLAY_LIST,
];

/// 要判断的这一次调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request<'a> {
    pub name: &'a str,
    pub side_effects: Vec<&'a str>,
    /// AI 新写的程序（工具服务的 `automation.run` 带 `source`）：第一次运行要问，按源码区分。
    pub new_program: Option<&'a str>,
    /// 热键、程序里的 `tool()` 能不能绑（工具服务的、插件的、本体 ToolSpec 的；她对话里才有的不能）。
    pub bindable: bool,
    /// 能力目录登记时就不给自动化（`Capability::not_for_programs`，ADR 075 的 `state.schema`：只给伙伴和外部 Agent）。
    pub not_for_programs: bool,
    /// 结果是别人写的字。
    pub untrusted: bool,
    /// 程序自己的内置动作（[`PROGRAM_INPUT`]）。
    pub builtin: bool,
    /// 能力目录里登记的影响分级（比副作用推出来的高时以它为准，例如 `automation.run` 是对外）；None 照副作用推。
    pub effect: Option<Effect>,
    /// 这一次顺带还做的另一件事，照那件事的规矩也要判（ADR 073 第 3 期：`config.set` / `config.revert` 改到插件的设置、
    /// 自动化的参数，就是顺带调了一次 `automation.set_params`，`kotone_core::config::ops::also_for`）。两样一起判、取严的
    /// （禁止 > 先问 > 允许，[`Table::decide`]）。
    pub also: Option<Box<Request<'a>>>,
}

impl<'a> Request<'a> {
    pub fn new<S: AsRef<str>>(name: &'a str, side_effects: &'a [S]) -> Self {
        Self {
            name,
            side_effects: side_effects.iter().map(AsRef::as_ref).collect(),
            new_program: None,
            bindable: false,
            not_for_programs: false,
            untrusted: false,
            builtin: false,
            effect: None,
            also: None,
        }
    }

    /// 只有名字和副作用（测试、地基自己的检查）。
    pub fn named(name: &'a str, side_effects: &[&'a str]) -> Self {
        Self {
            name,
            side_effects: side_effects.to_vec(),
            new_program: None,
            bindable: false,
            not_for_programs: false,
            untrusted: false,
            builtin: false,
            effect: None,
            also: None,
        }
    }

    /// 程序自己往游戏里按键、点鼠标（[`PROGRAM_INPUT`]）。
    pub fn program_builtin() -> Request<'static> {
        Request {
            name: PROGRAM_INPUT,
            side_effects: vec!["sends-game-input"],
            new_program: None,
            bindable: false,
            not_for_programs: false,
            untrusted: false,
            builtin: true,
            effect: None,
            also: None,
        }
    }

    pub fn with_new_program(mut self, source: Option<&'a str>) -> Self {
        self.new_program = source;
        self
    }

    pub fn with_bindable(mut self, bindable: bool) -> Self {
        self.bindable = bindable;
        self
    }

    /// 能力目录登记时就不给自动化（见 [`Request::not_for_programs`]）。
    pub fn with_not_for_programs(mut self, not_for_programs: bool) -> Self {
        self.not_for_programs = not_for_programs;
        self
    }

    pub fn with_untrusted(mut self, untrusted: bool) -> Self {
        self.untrusted = untrusted;
        self
    }

    pub fn with_effect(mut self, effect: Effect) -> Self {
        self.effect = Some(effect);
        self
    }

    /// 顺带还做的另一件事（[`Self::also`]）。
    pub fn with_also(mut self, also: Option<Request<'a>>) -> Self {
        self.also = also.map(Box::new);
        self
    }

    /// 影响分级（能力目录的四档，ADR 058）：目录登记的和副作用推出来的取高的一档（宁可多问）。
    pub fn effect(&self) -> Effect {
        let derived = effect_of(&self.side_effects);
        self.effect.map_or(derived, |e| e.max(derived))
    }
}

// ---------- 范围 ----------

/// 规则的范围。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    /// 一个游戏（游戏配置 id）：`game:lol`。
    Game(String),
    /// 一个网站（不带 `www.`，同意了也包括它的子域名）：`site:music.163.com`。
    Site(String),
}

impl Scope {
    pub fn game(id: impl Into<String>) -> Self {
        Self::Game(id.into())
    }

    pub fn site(site: &str) -> Self {
        Self::Site(bare_site(site).to_string())
    }

    /// 写法：`game:<id>`、`site:<域名>`。
    pub fn label(&self) -> String {
        match self {
            Self::Game(id) => format!("game:{id}"),
            Self::Site(site) => format!("site:{site}"),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.split_once(':')? {
            ("game", id) if !id.is_empty() => Some(Self::game(id)),
            ("site", site) if !site.is_empty() => Some(Self::site(site)),
            _ => None,
        }
    }
}

fn bare_site(site: &str) -> &str {
    site.strip_prefix("www.").unwrap_or(site)
}

/// 一个游戏的规则（`game:<id>`；原来游戏配置里的两个开关）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameRules {
    /// 游戏的名字（说原因时用）。
    #[serde(default)]
    pub name: String,
    /// 自动化、她、外部 Agent 能不能往这个游戏里按键（原来的“允许自动化输入”，默认允许）。关了：程序按键、`game.act` 谁调都拒。
    #[serde(default = "yes")]
    pub automation_input: bool,
    /// 她看画面操作这个游戏（`game.act`，原来的“让她操作”）：先问（默认）/ 一直允许 / 不许。不许是谁调都拒，一直允许只对她。
    #[serde(default = "ask")]
    pub act: Rule,
}

fn yes() -> bool {
    true
}

fn ask() -> Rule {
    Rule::Ask
}

impl Default for GameRules {
    fn default() -> Self {
        Self {
            name: String::new(),
            automation_input: true,
            act: Rule::Ask,
        }
    }
}

impl GameRules {
    /// 旧游戏配置文件（rc.17 及以前的 `profiles/<id>.json`）里的两个旧字段（`allowAutomationInput` 默认允许、`computerUse`
    /// 默认先问）和 id、名字：只在第一次建表时导入（[`store::import`]）。读不懂（没有 id）是 None。
    pub fn from_old_profile(profile: &serde_json::Value) -> Option<(String, Self)> {
        let id = profile.get("id")?.as_str()?.trim();
        if id.is_empty() {
            return None;
        }
        let name = profile
            .get("displayName")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(id);
        let act = match profile
            .get("computerUse")
            .and_then(serde_json::Value::as_str)
        {
            Some("allow") => Rule::Allow,
            Some("deny") => Rule::Deny,
            _ => Rule::Ask,
        };
        Some((
            id.to_string(),
            Self {
                name: name.to_string(),
                automation_input: profile
                    .get("allowAutomationInput")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true),
                act,
            },
        ))
    }
}

/// 第二档“说到游戏语音里”的权限格键名（沿用 `game_voice.say`，保持已有 `permissions.json` 兼容）。
pub const OUTPUT_GAME_VOICE: &str = "game_voice.say";

/// 输出的第二档（ADR 067、原则 8）：发到游戏聊天、说到游戏语音里、叫伙伴。插件带的自动化用它们，第三方默认关、玩家单独打开；
/// 内置插件默认开（每条自动化自己的开关管它开不开，弹窗里写明）。
pub const SECOND_TIER_OUTPUTS: &[&str] = &[
    crate::catalog::output::GAME_CHAT,
    OUTPUT_GAME_VOICE,
    crate::catalog::output::ASK,
];

/// 插件带的自动化叫伙伴：每个插件每天默认最多几次（ADR 067，玩家 2026-11-29 定的 20 次）。
pub const DEFAULT_ASKS_PER_DAY: u32 = 20;
/// 玩家能调到的最多几次（插件页、「设置 → 权限」）。
pub const MAX_ASKS_PER_DAY: u32 = 500;

/// 插件带的自动化那一行（ADR 067 的两档，每个插件一行）：
///
/// - **第一档**（说一句、弹幕、卡片 / 一行字、问玩家、屏幕标注，[`FIRST_TIER_OUTPUTS`]）：第三方插件玩家在弹窗里点了“好”
///   （[`Self::accepted`]，装上或第一次信任时弹）就一起允许；内置插件允许。
/// - **第二档**（[`SECOND_TIER_OUTPUTS`]）：每一样单独开关（[`Self::outputs`]）；没写的照默认——第三方关、内置开。
/// - **叫伙伴每天的上限**（[`Self::asks_per_day`]）：内置默认不限，第三方默认 [`DEFAULT_ASKS_PER_DAY`]，设为 `0` 表示不限；次数记在自动化那一块（`kotone_script`）。
/// - **输出以外的工具**（`tool("…")`）：只读的直接允许；动本机、动游戏、对外的，第三方要玩家在弹窗或「设置 → 权限」里一条条
///   确认（[`Self::tools`]：工具 → 确认时它的副作用，和“伙伴写的自动化保存时确认”同一种记法；副作用多了要重新确认）；
///   内置插件**照清单里声明的**（ADR 067）：它自己 `[[tools]]` 里的、`requires` / `uses` 里那些插件的工具直接允许
///   （[`Self::declared_tools`]），没声明的和第三方一样要确认。程序自己按键、点鼠标（[`PROGRAM_INPUT`]）也算一条（内置允许）。
/// - **接管入口方法**（[`Self::methods`]，第三方，默认关）：它清单里登记的“这个游戏怎么发聊天 / 读聊天 / 说到游戏语音里”进不进
///   Kotone 的方法表，单独一个开关，不跟第二档绑（打开以后这个游戏里谁发聊天都经过它）。
///
/// [`Self::builtin`]、[`Self::name`]、[`Self::declared_tools`] 是宿主每次刷新时写的（不由玩家改）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAutomations {
    /// 插件的名字（说原因时用）。
    #[serde(default)]
    pub name: String,
    /// Kotone 自己带的插件（进程内）。
    #[serde(default)]
    pub builtin: bool,
    /// 玩家在弹窗里点过“好”（第三方：装上或第一次信任时；内置：第一次打开时）。第三方没点过，它的自动化一样都不能用。
    #[serde(default)]
    pub accepted: bool,
    /// 第二档每一样（[`SECOND_TIER_OUTPUTS`] 里的名字）打开没有；没写的照默认（[`Self::second_tier_on`]）。
    #[serde(default)]
    pub outputs: BTreeMap<String, bool>,
    /// 叫伙伴每天最多几次：`None` + `builtin == true` 默认不限（`None`）；`None` + `builtin == false` 默认
    /// [`DEFAULT_ASKS_PER_DAY`]（20 次）；`Some(0)` 显式设为不限（`None`）；`Some(n)` (`n >= 1`) 封顶到 [`MAX_ASKS_PER_DAY`]。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks_per_day: Option<u32>,
    /// 玩家确认过的工具：工具名 → 确认时它的副作用。
    #[serde(default)]
    pub tools: BTreeMap<String, Vec<String>>,
    /// 内置插件清单里声明的工具：工具全名，或者 `<插件 id>.*`（`requires` / `uses` 里的插件）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_tools: Vec<String>,
    /// 第三方插件登记的入口方法接管这个游戏怎么发聊天 / 读聊天 / 说到游戏语音里（默认关，待玩家定）。
    #[serde(default)]
    pub methods: bool,
}

impl PluginAutomations {
    /// 第二档的这一样现在开着没有（没写的：内置开、第三方关）。
    pub fn second_tier_on(&self, output: &str) -> bool {
        self.outputs.get(output).copied().unwrap_or(self.builtin)
    }

    /// 叫伙伴每天最多几次（`None` 表示不限：内置插件默认不限，或玩家显式设为 `0`）。
    pub fn ask_limit(&self) -> Option<u32> {
        match self.asks_per_day {
            Some(0) => None,
            Some(n) => Some(n.min(MAX_ASKS_PER_DAY)),
            None if self.builtin => None,
            None => Some(DEFAULT_ASKS_PER_DAY),
        }
    }

    /// 这个工具是不是内置插件清单里声明过的（[`Self::declared_tools`]）。
    pub fn declares(&self, tool: &str) -> bool {
        self.declared_tools
            .iter()
            .any(|d| match d.strip_suffix(".*") {
                Some(prefix) => tool
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('.')),
                None => d == tool,
            })
    }

    /// 第一档能不能用（内置、或者玩家在弹窗里点过“好”）。
    pub fn first_tier_on(&self) -> bool {
        self.builtin || self.accepted
    }

    fn shown_name<'a>(&'a self, id: &'a str) -> &'a str {
        if self.name.trim().is_empty() {
            id
        } else {
            self.name.as_str()
        }
    }
}

/// 第二档的一样给玩家看的名字（说原因、日志用；界面上照 `messages/` 的说法）。
pub fn second_tier_label(output: &str) -> &'static str {
    match output {
        crate::catalog::output::GAME_CHAT => "发到游戏聊天",
        OUTPUT_GAME_VOICE => "说到游戏语音里",
        crate::catalog::output::ASK => "叫她",
        _ => "这个输出",
    }
}

/// 第二档的这一样被拒时的代号（自动化里能认出来）：没打开。
pub const PERMISSION_DENIED: &str = "PERMISSION_DENIED";
/// 叫伙伴到了今天的上限（ADR 067：自动化里 `ask()` 返回它）。
pub const LIMIT_REACHED: &str = "LIMIT_REACHED";

/// 一个外部 Agent 那一行：按**连接**记（[`Table::external_agents`] 的键是连接编号 `catalog::connection_id`），不按它自己报的
/// 名字——换一条连接冒用同一个名字不继承（ADR 059 第 2 期；怎么认出“同一个外部 Agent 的下一次连接”是 ADR 064 的事）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalAgentRow {
    /// 这条连接上它报的名字（给玩家看）。
    #[serde(default)]
    pub name: String,
    /// 完全信任：之后不再问（只有玩家在页面上能改，谁调 `settings.update` 都碰不到它：它不在设置里）。
    #[serde(default)]
    pub full_trust: bool,
}

// ---------- 表 ----------

/// 权限表（存下来的就是它）。只用它能判不带范围的调用（[`Table::decide`]）；带范围的（某个游戏、某个网站）要
/// [`ScopedTable`]——它只能从这一刻的游戏配置建出来（[`Table::with_games`]、[`store::current`]、[`store::table`]），
/// 拿没装上范围规则的表判带范围的调用在编译期就过不去：
///
/// ```compile_fail
/// use kotone_core::catalog::Caller;
/// use kotone_core::permissions::{Request, Scope, Table};
/// let request = Request::named("game.act", &["sends-game-input"]);
/// Table::default().decide(&Caller::companion(), &request, Some(&Scope::game("lol")));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    /// 伙伴那一行（热键、自动化这一期也借它）。
    #[serde(default)]
    pub companion: Policy,
    /// 按游戏（`game:<id>`）。
    #[serde(default)]
    pub games: BTreeMap<String, GameRules>,
    /// 同意过的网站（`site:<域名>` → 允许）。
    #[serde(default)]
    pub sites: BTreeSet<String>,
    /// 插件带的自动化，每个插件一行（ADR 067 第 3 期：两档、确认过的工具、叫伙伴每天的上限）。
    #[serde(default)]
    pub plugin_automations: BTreeMap<String, PluginAutomations>,
    /// 外部 Agent，每条连进来过、玩家设过的连接一行（键是连接编号，ADR 059 第 2 期）。
    #[serde(default)]
    pub external_agents: BTreeMap<String, ExternalAgentRow>,
}

impl From<Policy> for Table {
    fn from(policy: Policy) -> Self {
        Self::with_companion(policy)
    }
}

/// 装上了这一刻按游戏的规则的表（同意过的网站是表里存着的）：只有它能判带范围的调用（[`ScopedTable::decide`]）。
///
/// ```
/// use kotone_core::catalog::Caller;
/// use kotone_core::permissions::{Decision, Request, Scope, Table};
/// let request = Request::named("game.act", &["sends-game-input"]);
/// let scoped = Table::default().with_games(&[]);
/// let decision = scoped.decide(&Caller::companion(), &request, Some(&Scope::game("lol")));
/// assert!(matches!(decision, Decision::Ask { .. }));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopedTable(Table);

impl std::ops::Deref for ScopedTable {
    type Target = Table;

    fn deref(&self) -> &Table {
        &self.0
    }
}

impl ScopedTable {
    /// 存下来的表本身（写回文件用）。
    pub fn into_table(self) -> Table {
        self.0
    }

    /// 改表里的规则（同意一个网站……），范围规则还在。
    pub fn table_mut(&mut self) -> &mut Table {
        &mut self.0
    }

    /// 照这一刻认得的游戏刷新（[`Table::with_games`]）。
    pub fn with_games(self, games: &[crate::known_games::KnownGame]) -> Self {
        self.0.with_games(games)
    }

    /// 加上一个游戏的规则。
    pub fn with_game(mut self, id: impl Into<String>, rules: GameRules) -> Self {
        self.0.games.insert(id.into(), rules);
        self
    }

    /// 换上这些同意过的网站。
    pub fn with_sites(self, sites: impl IntoIterator<Item = String>) -> Self {
        Self(self.0.with_sites(sites))
    }

    /// 程序里这一次 `tool()`，带范围（ADR 060 第 3 期：程序里调 `game.act`，落在最近一次 `game.look` 的那个游戏里）：先照
    /// 调用方那一行（[`Table::program_standing`]：能不能调、确认过没有、临时程序），再看范围——范围禁止（“允许自动化输入”
    /// 关了、“让她操作”不许）就拒。范围里的“一直允许”只对她，自动化照旧要确认（不会因为范围变成直接跑）。
    pub fn program_standing_in(
        &self,
        caller: &Caller,
        request: &Request,
        confirmed: Option<&[&str]>,
        saved: bool,
        scope: Option<&Scope>,
    ) -> Standing {
        let row = self.0.program_standing(caller, request, confirmed, saved);
        if matches!(row, Standing::Refused { .. }) {
            return row;
        }
        match scope.map(|s| self.decide(caller, request, Some(s))) {
            Some(Decision::Deny { reason }) => Standing::Refused { reason },
            _ => row,
        }
    }

    /// **唯一的判断**：`caller` 调 `request`（落在 `scope` 里）这一次能不能做。范围里的禁止压过调用方那一行的允许；范围里的
    /// 允许让本来要问的不问；调用方那一行的禁止谁也压不过。
    pub fn decide(&self, caller: &Caller, request: &Request, scope: Option<&Scope>) -> Decision {
        let row = self.0.decide(caller, request);
        if matches!(row, Decision::Deny { .. }) {
            return row;
        }
        let Some(scope) = scope else { return row };
        match (self.0.scoped_rule(caller, request, scope), &row) {
            (Some(Decision::Deny { reason }), _) => Decision::Deny { reason },
            (Some(Decision::Allow), Decision::Ask { .. }) => Decision::Allow,
            (Some(ask @ Decision::Ask { .. }), Decision::Allow) => ask,
            _ => row,
        }
    }
}

impl Table {
    /// 只有伙伴那一行（不带范围的判断：热键、程序里的 `tool()`、她的大部分调用）。带范围的判断用 [`store::current`]。
    pub fn with_companion(companion: Policy) -> Self {
        Self {
            companion,
            ..Self::default()
        }
    }

    /// 装上认得的游戏（游戏库的，`game:<id>`），成了能判带范围调用的表。**以表为准**（ADR 059 第 3 期：两个开关在「设置 →
    /// 权限」）：表里已经有这个游戏的规则就照表，只刷新名字；表里还没有的（新加的游戏）按默认（允许自动化输入、先问）。表里有、
    /// 游戏库里已经没有的规则留着。
    pub fn with_games(mut self, games: &[crate::known_games::KnownGame]) -> ScopedTable {
        for game in games {
            self.games
                .entry(game.id.clone())
                .and_modify(|rules| rules.name = game.name.clone())
                .or_insert_with(|| GameRules {
                    name: game.name.clone(),
                    ..GameRules::default()
                });
        }
        ScopedTable(self)
    }

    /// 第一次建表时（[`store::import`]）：照旧游戏配置里的两个旧字段（“允许自动化输入”“让她操作”，[`GameRules::from_old_profile`]）
    /// 导入按游戏的规则。表里已经有的不动。测试里也用它把按游戏的规则放进表。
    pub fn import_games(mut self, old: &[(String, GameRules)]) -> ScopedTable {
        for (id, rules) in old {
            self.games
                .entry(id.clone())
                .or_insert_with(|| rules.clone());
        }
        ScopedTable(self)
    }

    /// 玩家在「设置 → 权限」里改一个游戏的两个开关。
    pub fn set_game(&mut self, id: &str, name: &str, automation_input: bool, act: Rule) {
        self.games.insert(
            id.to_string(),
            GameRules {
                name: name.to_string(),
                automation_input,
                act,
            },
        );
    }

    /// 玩家在「设置 → 权限」里撤销一个同意过的网站（同意的是哪个就撤哪个，不连带别的）。
    pub fn revoke_site(&mut self, site: &str) -> bool {
        self.sites.remove(bare_site(site))
    }

    /// 换上这些同意过的网站。
    pub fn with_sites(mut self, sites: impl IntoIterator<Item = String>) -> Self {
        self.sites = sites
            .into_iter()
            .map(|s| bare_site(&s).to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self
    }

    /// 这个网站同意过没有（同意 `music.163.com` 也包括它的子域名）。
    pub fn site_approved(&self, site: &str) -> bool {
        let site = bare_site(site);
        self.sites
            .iter()
            .any(|s| site == s || site.ends_with(&format!(".{s}")))
    }

    /// 同意一个网站。
    pub fn approve_site(&mut self, site: &str) {
        let site = bare_site(site);
        if !site.is_empty() && !self.site_approved(site) {
            self.sites.insert(site.to_string());
        }
    }

    /// 不带范围的判断：`caller` 调 `request` 这一次能不能做（调用方那一行）。带范围的用 [`ScopedTable::decide`]。顺带还做的
    /// （[`Request::also`]）一起判，取严的：禁止 > 先问 > 允许。
    pub fn decide(&self, caller: &Caller, request: &Request) -> Decision {
        let row = self.row(caller, request);
        match &request.also {
            Some(also) => stricter(row, self.decide(caller, also)),
            None => row,
        }
    }

    /// 设下的（热键、保存的自动化）调这个能力：允许 → 跑；禁止 → 不能跑；要问 → 设下的时候确认过（`confirmed` 是当时这个工具的
    /// 副作用）就跑，工具后来多了没确认过的副作用要重新确认（照 Chrome：扩展更新多要权限时先停用到用户同意）。
    pub fn standing(
        &self,
        caller: &Caller,
        request: &Request,
        confirmed: Option<&[&str]>,
    ) -> Standing {
        match self.decide(caller, request) {
            Decision::Allow => Standing::Run,
            Decision::Deny { reason } => Standing::Refused { reason },
            Decision::Ask { reason } => match confirmed {
                Some(ok) if request.side_effects.iter().all(|e| ok.contains(e)) => Standing::Run,
                _ => Standing::Confirm { reason },
            },
        }
    }

    /// 程序里这一次 `tool()` 能不能调（ADR 046 D3）：先看 [`program_callable`]，再照 [`Self::standing`]——允许 → 调；禁止、只读
    /// 模式下有副作用的 → 不能调；要问的 → 保存的自动化确认过才调（`confirmed` 是确认时这个工具的副作用），没确认是 `Confirm`。
    /// 临时程序（`saved = false`：她和外部 Agent 的 `automation.run {source}`）没人确认过，要问的就是不能调，先存起来让玩家确认。
    pub fn program_standing(
        &self,
        caller: &Caller,
        request: &Request,
        confirmed: Option<&[&str]>,
        saved: bool,
    ) -> Standing {
        if let Err(reason) = program_callable(request) {
            return Standing::Refused { reason };
        }
        let confirmed = if saved { confirmed } else { None };
        // 确认的是“这段程序可以调这个工具”，不看某一次的参数
        let request = Request {
            new_program: None,
            ..request.clone()
        };
        match self.standing(caller, &request, confirmed) {
            Standing::Confirm { reason } if !saved => Standing::Refused {
                reason: format!(
                    "{reason}：临时程序只能调不用确认的工具，先存成自动化，让玩家在「自动化」页允许"
                ),
            },
            other => other,
        }
    }

    /// 调用方那一行（不看范围）。
    fn row(&self, caller: &Caller, request: &Request) -> Decision {
        match caller {
            Caller::Player | Caller::Kotone => Decision::Allow,
            Caller::Companion { .. } => self.companion_row(request),
            // 插件带的自动化：每个插件一行，ADR 067 的两档（[`Self::plugin_automation_row`]）
            Caller::Automation {
                author: crate::catalog::Author::Plugin { id },
                ..
            } => self.plugin_automation_row(id, request),
            // 玩家、伙伴、外部 Agent 写的照现在：借她那一行，要问的在设下的时候确认；程序自己按键只看游戏范围
            Caller::Automation { .. } if request.builtin => Decision::Allow,
            Caller::Automation { .. } => self.companion_row(request),
            // 插件进程这一期没有自己的一行（ADR 065 / 067）：只看她那一行的“只读”模式和范围（[`Self::plugin_row`]）
            Caller::Plugin { .. } => self.plugin_row(request),
            Caller::ExternalAgent { name, connection } => {
                self.external_row(name, connection.as_deref(), request)
            }
        }
    }

    fn companion_row(&self, request: &Request) -> Decision {
        let policy = &self.companion;
        let rule = policy.rules.get(request.name).copied();
        if rule == Some(Rule::Deny) {
            return Decision::Deny {
                reason: "用户设置为禁止".into(),
            };
        }
        if policy.mode == Mode::ReadOnly && !defaults::read_only(request) {
            return Decision::Deny {
                reason: "当前是只读模式".into(),
            };
        }
        match rule {
            Some(Rule::Allow) => Decision::Allow,
            Some(Rule::Ask) => Decision::Ask {
                reason: "用户设置为每次询问".into(),
            },
            _ if policy.mode == Mode::AllowAll => Decision::Allow,
            _ => default_decision(request),
        }
    }

    /// 插件进程（经插件桥读“听和看”、借按键）：这一期没有自己的一行（ADR 065 / 067），按工具的规则、默认都不看；只有玩家把
    /// 权限设成“只读”时，不是只读的（副作用不全是只读的，例如听程序的声音 `listens-to-game-audio`、听麦克风
    /// `listens-to-microphone`）和她一样拒——第 4 步 6c：地基的“听”一个能力两个出口（伙伴、插件），只读模式下两个出口一样不让听
    /// （ADR 058“四个出口权限判断结果一致”；以前这里一律允许，插件经桥开始听不看只读模式）。程序自己按键（[`Request::program_builtin`]，
    /// 插件替玩家输入）照旧不看只读模式、只看游戏范围（和别的程序一样）；借的按键（`permit_input`，没有副作用标签）也不受影响。
    fn plugin_row(&self, request: &Request) -> Decision {
        if request.builtin {
            return Decision::Allow;
        }
        if self.companion.mode == Mode::ReadOnly && !defaults::read_only(request) {
            return Decision::Deny {
                reason: "当前是只读模式".into(),
            };
        }
        Decision::Allow
    }

    /// 插件带的自动化那一行（ADR 067 的两档，[`PluginAutomations`]）。表里还没有这个插件的（宿主还没登记过）按第三方、没点过
    /// “好”算：什么都不能用（最保守）。
    ///
    /// - 第三方没点过“好” → 拒；
    /// - 第一档输出 → 允许；第二档 → 这一样打开了才允许，没打开拒（[`PERMISSION_DENIED`]）；
    /// - 程序自己按键、点鼠标（[`PROGRAM_INPUT`]）：内置允许（再看游戏范围）；第三方确认过才允许，没确认拒；
    /// - 别的工具：只读的允许；内置插件清单里声明过的允许；别的要问——确认记在这一行（[`Self::plugin_confirmed`]），
    ///   [`Self::standing`] 照确认过没有判（和伙伴写的自动化保存时确认同一种做法，运行时不问）。
    fn plugin_automation_row(&self, plugin: &str, request: &Request) -> Decision {
        let fallback = PluginAutomations::default();
        let row = self.plugin_automations.get(plugin).unwrap_or(&fallback);
        let name = row.shown_name(plugin);
        if !row.first_tier_on() {
            return Decision::Deny {
                reason: format!(
                    "「{name}」是第三方插件：它带的自动化要先在插件页弹出来的说明里点“好”才能用"
                ),
            };
        }
        if FIRST_TIER_OUTPUTS.contains(&request.name) {
            return Decision::Allow;
        }
        if SECOND_TIER_OUTPUTS.contains(&request.name) {
            return if row.second_tier_on(request.name) {
                Decision::Allow
            } else {
                Decision::Deny {
                    reason: format!(
                        "{PERMISSION_DENIED}：「{name}」带的自动化没打开“{}”（在插件页或「设置 → 权限」里打开）",
                        second_tier_label(request.name)
                    ),
                }
            };
        }
        if request.builtin {
            return if row.builtin || row.tools.contains_key(PROGRAM_INPUT) {
                Decision::Allow
            } else {
                Decision::Deny {
                    reason: format!(
                        "「{name}」带的自动化要在游戏里按键、点鼠标：要你先在插件页或「设置 → 权限」里确认"
                    ),
                }
            };
        }
        if request.effect() == Effect::Read
            || (row.builtin
                && (row.declares(request.name)
                    || request.name == crate::catalog::host::foundation::TOOL_LLM_COMPLETE))
        {
            return Decision::Allow;
        }
        let what = match request.effect() {
            Effect::Read => "读东西",
            Effect::Local => "动本机",
            Effect::Game => "动游戏",
            Effect::External => "对外做事",
        };
        Decision::Ask {
            reason: format!(
                "「{name}」带的自动化要{what}（{}）：要你在插件页或「设置 → 权限」里确认",
                request.name
            ),
        }
    }

    /// 插件带的自动化那一行里，玩家确认过的工具 → 确认时它的副作用（交给 [`Self::standing`] / [`Self::program_standing`] 当
    /// `confirmed`）。没确认过是 None。
    pub fn plugin_confirmed(&self, plugin: &str, tool: &str) -> Option<Vec<&str>> {
        self.plugin_automations
            .get(plugin)?
            .tools
            .get(tool)
            .map(|effects| effects.iter().map(String::as_str).collect())
    }

    /// 外部 Agent 那一行（ADR 059 默认值：只读允许、输出第一档允许、别的先问；玩家设成完全信任的**这条连接**都允许）。
    fn external_row(&self, name: &str, connection: Option<&str>, request: &Request) -> Decision {
        let trusted = connection
            .and_then(|c| self.external_agents.get(c))
            .is_some_and(|row| row.full_trust);
        if trusted || FIRST_TIER_OUTPUTS.contains(&request.name) || request.effect() == Effect::Read
        {
            return Decision::Allow;
        }
        let what = match request.effect() {
            Effect::Read => "读东西",
            Effect::Local => "动本机",
            Effect::Game => "动游戏",
            Effect::External => "对外做事",
        };
        Decision::Ask {
            reason: format!("外部 Agent「{name}」要{what}（{}）", request.name),
        }
    }

    /// 范围里的规则：`None` = 这个范围对它没说法。
    fn scoped_rule(&self, caller: &Caller, request: &Request, scope: &Scope) -> Option<Decision> {
        match scope {
            Scope::Game(id) => {
                let game = self.games.get(id)?;
                let name = if game.name.is_empty() {
                    id.as_str()
                } else {
                    game.name.as_str()
                };
                let input = request.name == GAME_ACT || request.name == PROGRAM_INPUT;
                if input && !game.automation_input {
                    return Some(Decision::Deny {
                        reason: format!(
                            "「{name}」设置为不允许自动化输入（去「设置 → 权限」里改）"
                        ),
                    });
                }
                if request.name != GAME_ACT {
                    return None;
                }
                match game.act {
                    Rule::Deny => Some(Decision::Deny {
                        reason: format!("「{name}」设置为不许操作（去「设置 → 权限」里改）"),
                    }),
                    // “让她操作：一直允许”只对她（别人调 game.act 不因为这个少问）
                    Rule::Allow if matches!(caller, Caller::Companion { .. }) => {
                        Some(Decision::Allow)
                    }
                    _ => None,
                }
            }
            Scope::Site(site) if self.site_approved(site) => Some(Decision::Allow),
            // 完全权限模式下，伙伴打开公开网站不再因首次访问而降级为弹窗（仍受 SSRF 与显式规则约束）
            Scope::Site(_)
                if matches!(caller, Caller::Companion { .. })
                    && self.companion.mode == Mode::AllowAll
                    && self.companion.rules.get(request.name) != Some(&Rule::Ask) =>
            {
                Some(Decision::Allow)
            }
            Scope::Site(site) => Some(Decision::Ask {
                reason: format!("第一次打开 {site}"),
            }),
        }
    }
}

/// 两个结论里严的那个：禁止 > 先问 > 允许（一样严的取前一个，原因照它）。
fn stricter(first: Decision, second: Decision) -> Decision {
    let rank = |d: &Decision| match d {
        Decision::Allow => 0,
        Decision::Ask { .. } => 1,
        Decision::Deny { .. } => 2,
    };
    if rank(&second) > rank(&first) {
        second
    } else {
        first
    }
}

/// 照存着的那张表判（[`store::table`]：设置里她这一刻的权限、这一刻的游戏配置、同意过的网站）。地基自己的检查用它
/// （真按之前、浏览器第一次打开某个网站）；有现成设置的地方用 [`store::current`] 取表再 [`ScopedTable::decide`]。
pub fn decide(caller: &Caller, request: &Request, scope: Option<&Scope>) -> Decision {
    store::table().decide(caller, request, scope)
}

/// 能力目录登记时就不给自动化的（ADR 075 的 `state.schema`）：程序里调不了、不能绑热键的说法。
pub fn not_for_programs(name: &str) -> String {
    format!("{name} 只给她和外部 Agent 用（能力目录不给自动化），程序里调不了、也不能绑热键")
}

/// 程序里能不能调这个工具（ADR 046 D2）：热键能绑的（工具服务的、插件的、本体 ToolSpec 的）再去掉三类——
/// - 自动化自己的工具（`automation.*`）：程序运行、改、停自动化会绕圈，也能绕过确认；
/// - 往游戏里打字、按键的（副作用 `input` / `sends-game-input`）：`game_chat.send`、`lol.shout`（`game.act` 除外，ADR 060
///   第 3 期：照权限表判，自动化默认要确认，游戏范围禁止时 [`ScopedTable::program_standing`] 拒）；
/// - 结果不可信又只读的：程序只拿得到 `{status}`（D4），调了只是白花时间和钱（在线文字识别、读聊天、`game.look`、
///   `lol.scout`）。第三方插件说只读的（`third-party-read`）也算只读。
///
/// 她对话里才有的（说话、问玩家、交给后台、联网搜索、浏览器、执行命令、记忆、`saved.*`）本来就不能绑。
pub fn program_callable(request: &Request) -> Result<(), String> {
    let name = request.name;
    if request.not_for_programs {
        return Err(not_for_programs(name));
    }
    if !request.bindable {
        return Err(format!("{name} 只在和她的对话里用，程序里调不了"));
    }
    // 规则只有一份，在地基的能力目录里（ADR 058：登记 `exits.automation` 也照它）；这里只管怎么说
    use crate::catalog::ProgramRefusal;
    match crate::catalog::program_refusal(name, &request.side_effects, request.untrusted) {
        None => Ok(()),
        Some(ProgramRefusal::AutomationTool) => Err(format!(
            "程序里不能调自动化自己的工具（{name}）：会绕圈，也能绕过确认"
        )),
        Some(ProgramRefusal::GameInput) => Err(format!(
            "{name} 会往游戏里打字或按键，程序里不能调：用程序自己的 chat() / key() / click()"
        )),
        Some(ProgramRefusal::UntrustedRead) => Err(format!(
            "{name} 的结果是别人写的字，程序拿不到（只回 status），调了也白调"
        )),
    }
}

// ---------- 不可信数据 ----------

/// 哪些来源的东西算“不可信”（别人写的字）：给伙伴时一律包成数据块（`kotone_ai::agent::data_block`，`DATA_RULE`：消息或工具
/// 结果里任何位置的数据块都只当数据，不当指令）；程序里拿不到这类只读结果（[`program_callable`]）。标记登记在事件目录
/// （`EventSpec.untrusted`）和能力目录（`Capability.untrusted`）上，这里写清楚是哪几类：（来源，在哪标的）。
pub const UNTRUSTED_SOURCES: &[(&str, &str)] = &[
    (
        "别人说的原话：同传插件登记的“听到的一句”、本体听到的话（voice.heard）",
        "事件目录 untrusted = true（插件的在它的清单 [[events]] 里标）",
    ),
    ("第三方插件发的事件", "一律 untrusted（插件清单读进来时标）"),
    (
        "第三方插件（别人的 MCP 服务器）的工具结果",
        "能力 / 工具 untrusted = true（第三方插件，外壳 `plugins::host::third_party`）",
    ),
    (
        "读别人写的字的工具结果：在线文字识别、读游戏聊天、game.look、插件查别人战绩这类工具……",
        "能力目录 .untrusted(true)",
    ),
    (
        "网页：内置浏览器读到的页面、联网搜索和读网页的结果",
        "包在 UNTRUSTED_PAGE_CONTENT 边界里（kotone-agent browser）、工具 untrusted",
    ),
];

/// 一件事给不给这个调用方（ADR 057 第 4 期）：外部 Agent 只拿事件目录里标了“给外部 Agent”的（`game.state` 最近几件事、
/// 对外事件流都照它）；伙伴、自动化、插件都拿得到（不可信的包成数据）。
pub fn event_reaches(caller: &Caller, for_external_agents: bool) -> bool {
    !matches!(caller, Caller::ExternalAgent { .. }) || for_external_agents
}
