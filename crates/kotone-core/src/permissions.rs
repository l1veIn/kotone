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
//! - 插件带的自动化：每个插件一行（[`Table::plugin_automations`]），ADR 067 的两档；这一期只留位置。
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
    /// 结果是别人写的字。
    pub untrusted: bool,
    /// 程序自己的内置动作（[`PROGRAM_INPUT`]）。
    pub builtin: bool,
    /// 能力目录里登记的影响分级（比副作用推出来的高时以它为准，例如 `automation.run` 是对外）；None 照副作用推。
    pub effect: Option<Effect>,
}

impl<'a> Request<'a> {
    pub fn new<S: AsRef<str>>(name: &'a str, side_effects: &'a [S]) -> Self {
        Self {
            name,
            side_effects: side_effects.iter().map(AsRef::as_ref).collect(),
            new_program: None,
            bindable: false,
            untrusted: false,
            builtin: false,
            effect: None,
        }
    }

    /// 只有名字和副作用（测试、地基自己的检查）。
    pub fn named(name: &'a str, side_effects: &[&'a str]) -> Self {
        Self {
            name,
            side_effects: side_effects.to_vec(),
            new_program: None,
            bindable: false,
            untrusted: false,
            builtin: false,
            effect: None,
        }
    }

    /// 程序自己往游戏里按键、点鼠标（[`PROGRAM_INPUT`]）。
    pub fn program_builtin() -> Request<'static> {
        Request {
            name: PROGRAM_INPUT,
            side_effects: vec!["sends-game-input"],
            new_program: None,
            bindable: false,
            untrusted: false,
            builtin: true,
            effect: None,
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

    pub fn with_untrusted(mut self, untrusted: bool) -> Self {
        self.untrusted = untrusted;
        self
    }

    pub fn with_effect(mut self, effect: Effect) -> Self {
        self.effect = Some(effect);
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
    /// 照一份游戏配置（第 1 期两个开关还在游戏配置里改）。
    pub fn of(profile: &crate::profile::GameProfile) -> Self {
        Self {
            name: profile.display_name.clone(),
            automation_input: profile.allow_automation_input,
            act: match profile.computer_use {
                crate::profile::ComputerUse::Ask => Rule::Ask,
                crate::profile::ComputerUse::Allow => Rule::Allow,
                crate::profile::ComputerUse::Deny => Rule::Deny,
            },
        }
    }
}

/// 插件带的自动化那一行（ADR 067 的两档）：第一档装插件时一起允许；第二档（发到游戏聊天、说到游戏语音里、叫伙伴）默认关。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAutomations {
    #[serde(default)]
    pub second_tier: bool,
}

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
    /// 插件带的自动化，每个插件一行（ADR 067，这一期空着）。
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

    /// 换上这一刻游戏配置的规则（第 1 期两个开关还在游戏配置里改）。
    pub fn with_games(self, profiles: &[crate::profile::GameProfile]) -> Self {
        self.0.with_games(profiles)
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

    /// 装上这几份游戏配置（`game:<id>`），成了能判带范围调用的表。**以表为准**（ADR 059 第 3 期：两个开关挪进「设置 → 权限」）：
    /// 表里已经有这个游戏的规则就照表，只刷新名字；表里还没有的（新建的、导入别人的配置包的）按默认（允许自动化输入、先问）——
    /// 游戏配置里的旧字段不再读（只在第一次建表时导入一次，[`Self::import_games`]）。表里有、游戏配置已经删了的规则留着。
    pub fn with_games(mut self, profiles: &[crate::profile::GameProfile]) -> ScopedTable {
        for profile in profiles {
            self.games
                .entry(profile.id.clone())
                .and_modify(|rules| rules.name = profile.display_name.clone())
                .or_insert_with(|| GameRules {
                    name: profile.display_name.clone(),
                    ..GameRules::default()
                });
        }
        ScopedTable(self)
    }

    /// 第一次建表时（[`store::import`]）：照这几份游戏配置里的旧字段（“允许自动化输入”“让她操作”）导入按游戏的规则。表里已经有的
    /// 不动。测试里也用它把游戏配置的样子变成表。
    pub fn import_games(mut self, profiles: &[crate::profile::GameProfile]) -> ScopedTable {
        for profile in profiles {
            self.games
                .entry(profile.id.clone())
                .or_insert_with(|| GameRules::of(profile));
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

    /// 不带范围的判断：`caller` 调 `request` 这一次能不能做（调用方那一行）。带范围的用 [`ScopedTable::decide`]。
    pub fn decide(&self, caller: &Caller, request: &Request) -> Decision {
        self.row(caller, request)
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
            // 这一期照现在：自动化（不分作者）和热键借她那一行，要问的在设下的时候确认；程序自己按键只看游戏范围
            Caller::Automation { .. } if request.builtin => Decision::Allow,
            Caller::Automation { .. } => self.companion_row(request),
            // 插件进程这一期没有自己的一行（ADR 065 / 067）：照现在不拦，只看范围
            Caller::Plugin { .. } => Decision::Allow,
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
            Scope::Site(site) => Some(Decision::Ask {
                reason: format!("第一次打开 {site}"),
            }),
        }
    }
}

/// 照存着的那张表判（[`store::table`]：设置里她这一刻的权限、这一刻的游戏配置、同意过的网站）。地基自己的检查用它
/// （真按之前、浏览器第一次打开某个网站）；有现成设置的地方用 [`store::current`] 取表再 [`ScopedTable::decide`]。
pub fn decide(caller: &Caller, request: &Request, scope: Option<&Scope>) -> Decision {
    store::table().decide(caller, request, scope)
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

/// 游戏配置里还留着的两个旧字段（“允许自动化输入”“让她操作”，`allowAutomationInput` / `computerUse`）：规则以权限表为准（ADR 059
/// 第 3 期），旧字段只在第一次建表时导入一次，之后不再读。除了玩家，谁经 `profiles.save` 把它们**改成**既不是存着的、也不是
/// 表里的值，就拒（不让人以为改了它就改了权限；原样带回、改成和表一样的照常存）。`profiles.delete` 不拦：删了配置，表里那个
/// 游戏的规则还在，规则一点没变。有则返回原因。
pub fn profile_change_violation(
    caller: &Caller,
    table: &Table,
    before: Option<&crate::profile::GameProfile>,
    after: Option<&crate::profile::GameProfile>,
) -> Option<String> {
    if caller.is_player() {
        return None;
    }
    let after = after?;
    let wanted = GameRules::of(after);
    let in_table = table.games.get(&after.id).cloned().unwrap_or_default();
    let stored = before.map(GameRules::of);
    let same =
        |a: &GameRules, b: &GameRules| a.automation_input == b.automation_input && a.act == b.act;
    if same(&wanted, &in_table) || stored.as_ref().is_some_and(|s| same(&wanted, s)) {
        return None;
    }
    Some(format!(
        "「{}」的“允许自动化输入”“让她操作”是权限，只能由玩家自己在「设置 → 权限」里改",
        after.display_name
    ))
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
        "读别人写的字的工具结果：在线文字识别、读游戏聊天、game.look、lol.scout……",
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
