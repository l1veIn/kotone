//! 自动化的第四种触发：`on.when`（状态边沿触发，ADR 075 第 3 期）。
//!
//! ```lua
//! --[[kotone
//! on = { state = "farm", when = "me.gold >= 3000 and me.alive", for_secs = 3, reset_when = "me.gold < 2500" }
//! ]]
//! ```
//!
//! - **样子**（[`StateTrigger`]）：`state` 是共享世界状态表（`kotone_core::state`）里的一个命名空间（`kotone` 或插件 id），`when`
//!   是一条只读条件（Luau 表达式，快照的顶层字段是全局名字，`crate::when`）；`for_secs` 条件要连续成立多少秒才算（默认 0）；
//!   `reset_when` 回差：触发以后要等它成立才复位（不写 = 条件变假就复位）。保存时查（[`validate_state_trigger`]）：命名空间的
//!   名字、条件用求值器先 `check`（不是表达式、调了有副作用的函数、拿空快照试跑被中止的都存不进去）。
//! - **边沿**（[`WhenEdges`]）：每条记 `{ was_true, true_since }`。条件从“不成立”变成“成立”、并连续成立满 `for_secs` 的那一刻
//!   触发一次；之后一直成立不再触发，复位以后才会再触发。**复位以后要先看到条件不成立、再成立**才触发下一次（回差放开的那一帧
//!   条件还成立的不触发，结果也不取决于之后有没有下一帧）。条件求值出错、超时（不知道成不成立）时不改状态（只把还没满
//!   `for_secs` 的那一段计时作废：要的是“连续成立”）。
//! - **保存时**（[`WhenEdges::prime`]、[`check_now`]）：存的那一刻照现在的快照求一次，已经成立的当“已经触发过”（照 Home
//!   Assistant 的模板触发：存的时候已经成立不算“刚成立”，要先变假、复位以后再成立才触发）；线程装上时（[`WhenEdges::arm`]）
//!   用这个初始状态、再照装上那一刻的快照走一步——保存以后、装上以前条件变真的照样触发。启动时、插件带的刚打开的没有保存这
//!   一步：照装上时的快照判。没有快照、求不出来的当不成立。
//! - **超时太多次先停掉**：同一条连续 [`MAX_OVERRUNS`] 次算超时（保存时拿空快照试跑查不出“有数据才死循环”的条件）就先停掉
//!   这一条（只停这一条），原因给调用方写日志；超时过的排到一批的最后，不挤掉别的条件。
//! - **定向评估**：只在订阅的命名空间收到帧时求值（[`WhenWatch`] 只订阅至少有一条开着的 `on.when` 用到的命名空间；一条都没有就
//!   不订阅，状态表写的时候连帧都不记，零开销）；同一个命名空间的条件一批求（同一份快照只注入一次）。
//! - **`for_secs` 自己计时**：状态表“写同样的值不算变化、不发帧”，所以等满 N 秒不能等下一帧——到点由 [`WhenEdges::tick`] 拿现在的
//!   快照再求一次（[`WhenEdges::next_due`] 告诉调用方什么时候到点）。
//! - **复位**（[`WhenEdges::reset`]）：命名空间清空（`Cleared` 帧：插件停了、崩了、数据源不可用）、对局切换时，这个命名空间下
//!   每一条的状态位都复位，不把上一局带进下一局。对局切换照现有的通用游戏事件判（桌面端订阅总线）：`game.match_started`（一局
//!   开始）、`game.stopped`（游戏退出）复位**管这个游戏的插件**的命名空间（[`GamePlugins`]：宿主照插件清单写的游戏给；插件 id
//!   和游戏 id 不同名也认，和游戏同名的命名空间也算）。一局结束（`game.match_ended`）不复位：局后结算的快照多半还满足条件，
//!   复位了会在局后多报一次；下一局开始时再复位。复位以后等**下一帧**才求值：新一局的第一帧比 `game.match_started` 先到时，
//!   那一帧照上一局的状态算（不触发），换局事件来了复位，再下一帧成立才触发——两种先后都是一局触发一次。
//! - **`ask()` 的次数**（[`WhenAsks`]）：分局的命名空间每局最多 3 次（清空、换局清零），不分局的（`kotone` 等）每小时最多 3 次。
//!
//! 照搬的做法：Home Assistant 的模板触发（假变真才触发、`for` 防抖、装上时已经成立不算），回差照温控器的上下限。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use kotone_core::bus::Event;
use kotone_core::state::{
    valid_namespace, Change, ChangeKind, EvalError, Evaluator, StateStore, StateSubscription,
    StateWaker,
};

/// `for_secs` 最多多少秒（和 `on.for` 一样）。
pub const MAX_FOR_SECS: u32 = super::MAX_FOR_SECONDS;

/// 订阅状态表的接收端最多攒几帧（满了状态表合并掉、腾出位置时补最新的，最新态不丢）。
pub const CAPACITY: usize = 64;

fn yes() -> bool {
    true
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `on.when`：哪个命名空间的什么条件刚成立时运行。JSON 里是 camelCase（`forSecs`、`resetWhen`、`oncePerMatch`、`cooldownSeconds`），
/// 自动化开头说明（TOML）和伙伴照 ADR 写的 `for_secs`、`reset_when`、`once_per_match`、`cooldown_seconds` 也认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StateTrigger {
    /// 共享世界状态表里的命名空间：`kotone`（Kotone 自己）或插件 id。
    pub state: String,
    /// 条件（Luau 表达式，快照的顶层字段是全局名字，例如 `me.gold >= 3000 and me.alive`）。
    pub when: String,
    /// 条件要连续成立多少秒才算（0 = 一成立就算）。
    #[serde(default, alias = "for_secs", skip_serializing_if = "is_zero")]
    pub for_secs: u32,
    /// 回差：触发以后要等这条成立才复位（不写 = 条件变假就复位）。
    #[serde(default, alias = "reset_when", skip_serializing_if = "Option::is_none")]
    pub reset_when: Option<String>,
    /// 每局（或命名空间清空前）最多触发一次。
    #[serde(default, alias = "once_per_match", skip_serializing_if = "is_false")]
    pub once_per_match: bool,
    /// 两次触发之间至少隔多少秒（0 = 不冷却）。
    #[serde(default, alias = "cooldown_seconds", skip_serializing_if = "is_zero")]
    pub cooldown_seconds: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl StateTrigger {
    /// 同一个触发（不看开没开）：改了命名空间、条件、秒数、回差或冷却/每局一次的，边沿状态重来。
    fn same_rule(&self, other: &StateTrigger) -> bool {
        self.state == other.state
            && self.when == other.when
            && self.for_secs == other.for_secs
            && self.reset_when == other.reset_when
            && self.once_per_match == other.once_per_match
            && self.cooldown_seconds == other.cooldown_seconds
    }

    /// 给执行记录的“是哪个条件触发的”。
    pub fn cause(&self) -> WhenCause {
        WhenCause {
            state: self.state.clone(),
            when: self.when.clone(),
            for_secs: self.for_secs,
        }
    }
}

/// 保存前检查并整理（去空白）：命名空间的名字对不对，`when` / `reset_when` 用求值器先查（[`Evaluator::check`]：是一个表达式、
/// 只调纯函数、拿空快照试跑不被中止）。命名空间现在有没有东西不管（插件没开时照样能存，开了以后照常触发）。
pub fn validate_state_trigger(
    trigger: &StateTrigger,
    evaluator: &dyn Evaluator,
) -> Result<StateTrigger, String> {
    let mut out = trigger.clone();
    out.state = trigger.state.trim().to_string();
    if !valid_namespace(&out.state) {
        return Err(format!(
            "on.state 要写状态表里的命名空间：kotone（Kotone 自己）或插件 id（用 state.schema 看有哪些），“{}”不对",
            out.state.chars().take(40).collect::<String>()
        ));
    }
    out.when = trigger.when.trim().to_string();
    evaluator
        .check(&out.when)
        .map_err(|e| format!("on.when 写得不对：{e}"))?;
    out.reset_when = trigger
        .reset_when
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string);
    if let Some(reset) = &out.reset_when {
        evaluator
            .check(reset)
            .map_err(|e| format!("on.reset_when 写得不对：{e}"))?;
    }
    if out.for_secs > MAX_FOR_SECS {
        return Err(format!("on.for_secs 最多 {MAX_FOR_SECS} 秒"));
    }
    if out.cooldown_seconds > super::MAX_COOLDOWN_SECONDS {
        return Err(format!(
            "on.cooldown_seconds 最多 {} 秒",
            super::MAX_COOLDOWN_SECONDS
        ));
    }
    Ok(out)
}

/// 游戏 → 管这个游戏的插件（命名空间）：插件清单写的 `games`（内置插件、第三方插件）或 `[activation] on_game`（插件桥）。宿主
/// 每次对表时照现在装着的插件给一份（ADR 075 第 3 期审查：插件 id 和游戏 id 不一定同名，第三方的 `lol-helper` 管 `lol`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GamePlugins {
    by_game: BTreeMap<String, BTreeSet<String>>,
}

impl GamePlugins {
    /// `(插件 id, 它清单里写的游戏)`。没写游戏的插件不进来。
    pub fn new(plugins: impl IntoIterator<Item = (String, Vec<String>)>) -> Self {
        let mut by_game: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (plugin, games) in plugins {
            for game in games {
                by_game.entry(game).or_default().insert(plugin.clone());
            }
        }
        Self { by_game }
    }

    /// 这个游戏换局时要复位的命名空间：管它的插件，加上和游戏同名的那一个（游戏插件的 id 常常就是游戏 id）。
    pub fn namespaces(&self, game: &str) -> Vec<String> {
        let mut out: BTreeSet<String> = self.by_game.get(game).cloned().unwrap_or_default();
        if valid_namespace(game) {
            out.insert(game.to_string());
        }
        out.into_iter().collect()
    }

    /// 这个命名空间是不是“分局的”（某个游戏换局时会复位它）：`ask()` 的次数按局算；别的（`kotone`、音乐这类一直开着的）
    /// 按时间窗算（[`WhenAsks`]）。
    pub fn per_match(&self, namespace: &str) -> bool {
        self.by_game.contains_key(namespace)
            || self
                .by_game
                .values()
                .any(|plugins| plugins.contains(namespace))
    }
}

/// 对局切换（ADR 075 第 3 期）：这件事要复位哪些命名空间下的 `on.when`。一局开始（游戏插件在清单里声明的
/// [`Event::starts_match`]；ADR 069 第 4 期以前是游戏中心合成的 `game.match_started`）复位管这个游戏的插件的命名空间
/// （[`GamePlugins::namespaces`]）；游戏退出由外壳照游戏库的“游戏关了”信号另外复位（本体不写插件的事件名）。
/// 一局结束不复位：局后结算的快照多半还满足条件，复位了局后会多报一次；下一局开始时再复位。
pub fn match_switched(event: &Event, games: &GamePlugins) -> Vec<String> {
    if event.starts_match && !event.game_id().is_empty() {
        games.namespaces(event.game_id())
    } else {
        Vec::new()
    }
}

/// 状态条件触发的执行里 `ask()`（叫她）最多几次的记账（ADR 075 第 3 期审查）：分局的命名空间（[`GamePlugins::per_match`]）
/// 每局最多 [`super::ASKS_PER_MATCH`] 次，命名空间清空、换局时清零（[`Self::reset`]）；不分局的（`kotone`、一直开着的插件）
/// 每 [`ASK_WINDOW_MS`]（一小时）最多这么多次。按（自动化，命名空间）各记各的。
#[derive(Debug, Default)]
pub struct WhenAsks {
    taken: HashMap<(String, String), Vec<u64>>,
}

/// 不分局的命名空间：`ask()` 的次数按多长的时间窗算（毫秒，一小时）。
pub const ASK_WINDOW_MS: u64 = 60 * 60 * 1000;

impl WhenAsks {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记一次；到了上限返回为什么（写进这一次执行的日志）。
    pub fn take(
        &mut self,
        automation: &str,
        namespace: &str,
        per_match: bool,
        now: u64,
    ) -> Result<(), String> {
        let limit = super::ASKS_PER_MATCH as usize;
        let taken = self
            .taken
            .entry((automation.to_string(), namespace.to_string()))
            .or_default();
        if !per_match {
            taken.retain(|at| now.saturating_sub(*at) < ASK_WINDOW_MS);
        }
        if taken.len() >= limit {
            return Err(if per_match {
                format!("没叫她：这一局已经叫过她 {limit} 次（状态条件触发的每局最多 {limit} 次，换局或“{namespace}”清空后重新算）")
            } else {
                format!("没叫她：这一小时已经叫过她 {limit} 次（“{namespace}”不分局，状态条件触发的每小时最多 {limit} 次）")
            });
        }
        taken.push(now);
        Ok(())
    }

    /// 命名空间清空、换局：这个命名空间的次数清零。
    pub fn reset(&mut self, namespace: &str) {
        self.taken.retain(|(_, ns), _| ns != namespace);
    }
}

/// 一条有 `on.when` 的自动化。
#[derive(Debug, Clone, PartialEq)]
pub struct ArmedWhen<'a> {
    pub id: &'a str,
    pub trigger: &'a StateTrigger,
}

/// 是哪个状态条件触发的（随执行记录存，运行记录里看得出来）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhenCause {
    /// 命名空间。
    pub state: String,
    /// 条件。
    pub when: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub for_secs: u32,
}

/// 该运行了：哪个自动化、因为哪个状态条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhenFire {
    pub automation: String,
    pub cause: WhenCause,
}

/// 连续几次算超时（步数、时间、内存）就先停掉这一条（ADR 075 第 3 期审查：保存时拿空快照试跑查不出“有数据才死循环”的条件，
/// 运行时每帧吃满步数会把同一批后面的条件挤掉）。
pub const MAX_OVERRUNS: u32 = 5;

/// 保存时记下的初始状态（[`WhenEdges::prime`]）等线程装上最多留多久（毫秒）。
pub const PENDING_TTL_MS: u64 = 60_000;

/// 保存那一刻照现在的快照求一次的结果（[`check_now`]）：给装上时的初始状态（[`WhenEdges::prime`]）和保存结果里的提醒共用。
#[derive(Debug, Clone, PartialEq)]
pub enum SaveCheck {
    /// 状态表里现在没有这个命名空间。
    NoSnapshot,
    True,
    False,
    /// 求不出来（字段名写错、比较了 nil……）。
    Error(EvalError),
}

impl SaveCheck {
    /// 当“已经成立”（装上时不触发）。
    pub fn was_true(&self) -> bool {
        matches!(self, SaveCheck::True)
    }
}

/// 保存那一刻：拿 `snapshot`（命名空间现在的快照，没有是 None）求一次 `when`。
pub fn check_now(
    trigger: &StateTrigger,
    snapshot: Option<&Value>,
    evaluator: &dyn Evaluator,
) -> SaveCheck {
    let Some(snapshot) = snapshot else {
        return SaveCheck::NoSnapshot;
    };
    match evaluator.eval(snapshot, &trigger.when) {
        Ok(true) => SaveCheck::True,
        Ok(false) => SaveCheck::False,
        Err(error) => SaveCheck::Error(error),
    }
}

/// 一条 `on.when` 的边沿状态。
#[derive(Debug, Clone, PartialEq)]
struct Edge {
    /// 装上时的样子（改了就重来）。
    trigger: StateTrigger,
    /// 已经触发过、还没复位。
    was_true: bool,
    /// 条件从什么时候开始连续成立（还没触发、在等 `for_secs`；毫秒）。
    true_since: Option<u64>,
    /// 回差放开的那一刻条件还成立：要先看到它不成立，才能再触发（“先变假再变真”，不会放开那一下就接着响）。
    need_false: bool,
    /// 本局（本次复位周期）是否已经触发过（给 `once_per_match` 用）。
    fired_this_match: bool,
    /// 上一次真正触发的时间（毫秒，给 `cooldown_seconds` 用）。
    last_fired_at: Option<u64>,
    /// 连续几次算超时。
    overruns: u32,
    /// 连续超时 [`MAX_OVERRUNS`] 次先停掉了：为什么（再存一次、改了条件、关了再开都重新算）。
    paused: Option<String>,
}

impl Edge {
    fn new(trigger: &StateTrigger, was_true: bool) -> Self {
        Self {
            trigger: trigger.clone(),
            was_true,
            true_since: None,
            need_false: false,
            fired_this_match: false,
            last_fired_at: None,
            overruns: 0,
            paused: None,
        }
    }

    fn due(&self) -> Option<u64> {
        if self.paused.is_some() {
            return None;
        }
        self.true_since
            .map(|since| since.saturating_add(u64::from(self.trigger.for_secs) * 1000))
    }

    fn reset(&mut self) {
        self.was_true = false;
        self.true_since = None;
        self.need_false = false;
        self.fired_this_match = false;
        self.last_fired_at = None;
    }
}

/// 求值的结果：成立、不成立、不知道（出错、超时、这次没算）。
fn known(result: &Result<bool, EvalError>) -> Option<bool> {
    result.as_ref().ok().copied()
}

/// 全部 `on.when` 的边沿状态（纯逻辑：时间由调用方给，毫秒）。
#[derive(Debug, Default)]
pub struct WhenEdges {
    edges: HashMap<String, Edge>,
    /// 保存时记下、线程还没装上的（[`Self::prime`]）：id → (边沿, 记下的时间)。
    pending: HashMap<String, (Edge, u64)>,
    /// 刚被停掉的（[`Self::take_paused`] 取走）。
    newly_paused: Vec<(String, String)>,
}

impl WhenEdges {
    pub fn new() -> Self {
        Self::default()
    }

    /// 开着的 `on.when` 用到的命名空间（要订阅的）。
    pub fn namespaces(armed: &[ArmedWhen]) -> BTreeSet<String> {
        armed
            .iter()
            .filter(|a| a.trigger.enabled)
            .map(|a| a.trigger.state.clone())
            .collect()
    }

    /// 刚存好一条（ADR 075 第 3 期审查）：照保存那一刻的快照记下初始状态（`was_true`，[`check_now`]），等线程对表时装上，
    /// 装上那一刻再照现在的快照走一步——保存以后、装上以前条件从不成立变成成立的照样触发。已经装着、规则没变的（改了名字、
    /// 程序再存一次）不动边沿，只把“超时太多次停掉”取消（再存一次 = 再试一次）；返回停掉的原因（有的话）。
    pub fn prime(
        &mut self,
        id: &str,
        trigger: &StateTrigger,
        was_true: bool,
        now: u64,
    ) -> Option<String> {
        if let Some(edge) = self
            .edges
            .get_mut(id)
            .filter(|e| e.trigger.same_rule(trigger))
        {
            edge.overruns = 0;
            return edge.paused.take();
        }
        self.edges.remove(id);
        self.pending
            .insert(id.to_string(), (Edge::new(trigger, was_true), now));
        None
    }

    /// 照现在有哪些开着的 `on.when` 对一遍：删掉、关掉、改了的扔掉边沿状态。新的：保存时记下过初始状态的（[`Self::prime`]）
    /// 用它，并照现在的快照补走一步（返回要运行的）；没记过的（启动时、插件带的刚打开）照现在的快照求一次，已经成立的当已经
    /// 触发过、不触发；没有快照、求不出来的当不成立。`snapshot_of` 给一个命名空间现在的快照（没有是 None）。
    pub fn arm(
        &mut self,
        armed: &[ArmedWhen],
        snapshot_of: impl Fn(&str) -> Option<Arc<Value>>,
        evaluator: &dyn Evaluator,
        now: u64,
    ) -> Vec<WhenFire> {
        let live: HashMap<&str, &StateTrigger> = armed
            .iter()
            .filter(|a| a.trigger.enabled)
            .map(|a| (a.id, a.trigger))
            .collect();
        self.edges.retain(|id, edge| {
            live.get(id.as_str())
                .is_some_and(|t| t.same_rule(&edge.trigger))
        });
        // 还没进列表的（线程手上的列表比保存早一点）留着，过期的、规则对不上的扔掉
        self.pending.retain(|id, (edge, at)| {
            now.saturating_sub(*at) < PENDING_TTL_MS
                && live
                    .get(id.as_str())
                    .map_or(true, |t| t.same_rule(&edge.trigger))
        });
        let mut fresh: BTreeMap<&str, Vec<(&str, &StateTrigger)>> = BTreeMap::new();
        let mut primed: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (id, trigger) in &live {
            if self.edges.contains_key(*id) {
                continue;
            }
            if let Some((edge, _)) = self.pending.remove(*id) {
                self.edges.insert(id.to_string(), edge);
                primed
                    .entry(trigger.state.clone())
                    .or_default()
                    .push(id.to_string());
                continue;
            }
            fresh
                .entry(trigger.state.as_str())
                .or_default()
                .push((id, trigger));
        }
        for (namespace, triggers) in fresh {
            let snapshot = snapshot_of(namespace);
            let conditions: Vec<&str> = triggers.iter().map(|(_, t)| t.when.as_str()).collect();
            let results = match &snapshot {
                Some(snapshot) => evaluator.eval_all(snapshot, &conditions),
                None => conditions.iter().map(|_| Ok(false)).collect(),
            };
            for ((id, trigger), result) in triggers.into_iter().zip(results) {
                self.edges.insert(
                    id.to_string(),
                    Edge::new(trigger, known(&result) == Some(true)),
                );
            }
        }
        // 保存时记下的：照现在的快照补走一步
        let mut fires = Vec::new();
        for (namespace, mut ids) in primed {
            ids.sort();
            if let Some(snapshot) = snapshot_of(&namespace) {
                let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                fires.extend(self.evaluate_ids(&ids, &snapshot, evaluator, now));
            }
        }
        fires
    }

    /// 状态表来了一帧：清空了就复位这个命名空间；更新了就拿新快照求这个命名空间下的每一条。返回要运行的。
    pub fn on_change(
        &mut self,
        armed: &[ArmedWhen],
        change: &Change,
        evaluator: &dyn Evaluator,
        now: u64,
    ) -> Vec<WhenFire> {
        match (change.kind, &change.value) {
            (ChangeKind::Updated, Some(value)) => {
                self.evaluate(armed, &change.namespace, value, evaluator, now)
            }
            _ => {
                self.reset(&change.namespace);
                Vec::new()
            }
        }
    }

    /// 拿 `snapshot` 求 `namespace` 下的每一条（只求装上了的、没被停掉的：还没 [`Self::arm`] 的下一次对一遍时再说）。
    pub fn evaluate(
        &mut self,
        armed: &[ArmedWhen],
        namespace: &str,
        snapshot: &Value,
        evaluator: &dyn Evaluator,
        now: u64,
    ) -> Vec<WhenFire> {
        let ids: Vec<&str> = armed
            .iter()
            .filter(|a| a.trigger.state == namespace && a.trigger.enabled)
            .filter(|a| {
                self.edges
                    .get(a.id)
                    .is_some_and(|e| e.trigger.same_rule(a.trigger))
            })
            .map(|a| a.id)
            .collect();
        self.evaluate_ids(&ids, snapshot, evaluator, now)
    }

    /// 一批求这几条（同一个命名空间、同一份快照）。超时过的排到批尾（不挤掉别的）；被停掉的不求。
    fn evaluate_ids(
        &mut self,
        ids: &[&str],
        snapshot: &Value,
        evaluator: &dyn Evaluator,
        now: u64,
    ) -> Vec<WhenFire> {
        let mut ids: Vec<&str> = ids
            .iter()
            .copied()
            .filter(|id| self.edges.get(*id).is_some_and(|e| e.paused.is_none()))
            .collect();
        if ids.is_empty() {
            return Vec::new();
        }
        ids.sort_by_key(|id| self.edges[*id].overruns > 0);
        // 一批：每条的 when，已经触发过、有回差的再加 reset_when
        let mut conditions: Vec<String> = Vec::new();
        let mut slots: Vec<(usize, Option<usize>)> = Vec::new();
        for id in &ids {
            let edge = &self.edges[*id];
            let when = conditions.len();
            conditions.push(edge.trigger.when.clone());
            let reset = match (&edge.trigger.reset_when, edge.was_true) {
                (Some(reset), true) => {
                    conditions.push(reset.clone());
                    Some(conditions.len() - 1)
                }
                _ => None,
            };
            slots.push((when, reset));
        }
        let refs: Vec<&str> = conditions.iter().map(String::as_str).collect();
        let results = evaluator.eval_all(snapshot, &refs);
        let mut fires = Vec::new();
        for (id, (when, reset)) in ids.into_iter().zip(slots) {
            let Some(edge) = self.edges.get_mut(id) else {
                continue;
            };
            let mine = std::iter::once(&results[when]).chain(reset.map(|r| &results[r]));
            let mut over = None;
            let mut counted = false;
            for result in mine {
                match result {
                    Err(EvalError::Budget(why)) => over = Some(why.clone()),
                    Err(EvalError::Skipped(_)) => {}
                    _ => counted = true,
                }
            }
            match over {
                Some(why) => {
                    edge.overruns += 1;
                    if edge.overruns >= MAX_OVERRUNS {
                        let reason = format!(
                            "状态条件“{}”连续 {MAX_OVERRUNS} 次算超时（{why}），这一条先停了：改一下条件再存（或关了再开）就重新算",
                            edge.trigger.when
                        );
                        edge.paused = Some(reason.clone());
                        edge.true_since = None;
                        self.newly_paused.push((id.to_string(), reason));
                        continue;
                    }
                }
                None if counted => edge.overruns = 0,
                None => {}
            }
            let cond = known(&results[when]);
            let reset = reset.map(|r| known(&results[r]));
            if step(edge, cond, reset, now) {
                fires.push(WhenFire {
                    automation: id.to_string(),
                    cause: edge.trigger.cause(),
                });
            }
        }
        fires
    }

    /// 复位一个命名空间下的每一条（清空了、对局切换）：当没触发过、计时作废、不用再等“先变假”。复位以后要等**下一帧**才求值
    /// （不拿手上的快照马上求：换局事件可能比新一局的第一帧先到，手上的还是上一局的样子）。
    pub fn reset(&mut self, namespace: &str) {
        for edge in self.edges.values_mut() {
            if edge.trigger.state == namespace {
                edge.reset();
            }
        }
        for (edge, _) in self.pending.values_mut() {
            if edge.trigger.state == namespace {
                edge.reset();
            }
        }
    }

    /// `for_secs` 到点的：拿现在的快照再求一次（状态表写同样的值不发帧，不能等下一帧）。
    pub fn tick(
        &mut self,
        armed: &[ArmedWhen],
        snapshot_of: impl Fn(&str) -> Option<Arc<Value>>,
        evaluator: &dyn Evaluator,
        now: u64,
    ) -> Vec<WhenFire> {
        let due: BTreeSet<String> = self
            .edges
            .values()
            .filter(|e| e.due().is_some_and(|due| due <= now))
            .map(|e| e.trigger.state.clone())
            .collect();
        let mut fires = Vec::new();
        for namespace in due {
            match snapshot_of(&namespace) {
                Some(snapshot) => {
                    fires.extend(self.evaluate(armed, &namespace, &snapshot, evaluator, now))
                }
                // 已经没有快照了（清空帧还在路上）：当清空
                None => self.reset(&namespace),
            }
        }
        fires
    }

    /// 最早什么时候有 `for_secs` 到点（毫秒；没有在等的是 None）。
    pub fn next_due(&self) -> Option<u64> {
        self.edges.values().filter_map(Edge::due).min()
    }

    /// 这条自动化现在的边沿状态 `(was_true, true_since)`（测试、诊断）。
    pub fn state_of(&self, automation: &str) -> Option<(bool, Option<u64>)> {
        self.edges
            .get(automation)
            .map(|e| (e.was_true, e.true_since))
    }

    /// 这条在等“先变假”没有（回差放开时条件还成立）。
    pub fn waits_for_false(&self, automation: &str) -> bool {
        self.edges.get(automation).is_some_and(|e| e.need_false)
    }

    /// 这条被停掉了没有、为什么。
    pub fn paused(&self, automation: &str) -> Option<&str> {
        self.edges.get(automation)?.paused.as_deref()
    }

    /// 刚被停掉的（自动化 id，原因），取走（写日志）。
    pub fn take_paused(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.newly_paused)
    }
}

/// 一条边沿走一步。`cond`：条件成立没有（None = 不知道）；`reset`：已经触发过、有回差时回差成立没有。返回这一步要不要触发。
///
/// 定死的语义（ADR 075 第 3 期审查）：触发以后，复位（回差成立；没写回差就是条件变假）以后要**先看到条件不成立、再成立**才
/// 触发下一次——回差放开的那一帧条件还成立的，不触发，也不因为“有没有下一帧”而变。
fn step(edge: &mut Edge, cond: Option<bool>, reset: Option<Option<bool>>, now: u64) -> bool {
    if edge.was_true {
        let release = match (&edge.trigger.reset_when, reset) {
            // 有回差：等回差成立
            (Some(_), Some(reset)) => reset == Some(true),
            (Some(_), None) => false,
            // 没有回差：条件变假就复位
            (None, _) => cond == Some(false),
        };
        if release {
            edge.was_true = false;
            edge.need_false = cond != Some(false);
        }
        edge.true_since = None;
        return false;
    }
    if edge.need_false {
        if cond == Some(false) {
            edge.need_false = false;
        }
        edge.true_since = None;
        return false;
    }
    match cond {
        Some(true) => {
            let since = *edge.true_since.get_or_insert(now);
            if now.saturating_sub(since) >= u64::from(edge.trigger.for_secs) * 1000 {
                edge.was_true = true;
                edge.true_since = None;
                if edge.trigger.once_per_match && edge.fired_this_match {
                    return false;
                }
                if edge.trigger.cooldown_seconds > 0
                    && edge.last_fired_at.is_some_and(|at| {
                        now.saturating_sub(at) < u64::from(edge.trigger.cooldown_seconds) * 1000
                    })
                {
                    return false;
                }
                edge.fired_this_match = true;
                edge.last_fired_at = Some(now);
                return true;
            }
            false
        }
        // 不成立、不知道：要的是“连续成立”，计时作废
        _ => {
            edge.true_since = None;
            false
        }
    }
}

/// 订阅状态表里开着的 `on.when` 用到的命名空间（定向评估）：一条都没有就不订阅（零开销）；用到的命名空间变了就换一个订阅
/// （先订新的，再把旧订阅里还没取的帧取干净交给调用方，最后放掉旧的：中间不漏帧）。
pub struct WhenWatch {
    name: String,
    namespaces: BTreeSet<String>,
    subscription: Option<StateSubscription>,
}

impl WhenWatch {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            namespaces: BTreeSet::new(),
            subscription: None,
        }
    }

    /// 照要订阅的命名空间换订阅。没换返回 None；换了返回旧订阅里还没取的帧（调用方照常交给 [`WhenEdges::on_change`]）。
    pub fn follow(
        &mut self,
        store: &StateStore,
        namespaces: BTreeSet<String>,
    ) -> Option<Vec<Change>> {
        if namespaces == self.namespaces {
            return None;
        }
        let next = (!namespaces.is_empty()).then(|| {
            let refs: Vec<&str> = namespaces.iter().map(String::as_str).collect();
            store.subscribe(self.name.clone(), &refs, CAPACITY)
        });
        let old = std::mem::replace(&mut self.subscription, next);
        let left: Vec<Change> = old
            .as_ref()
            .map(|old| std::iter::from_fn(|| old.try_recv()).collect())
            .unwrap_or_default();
        drop(old);
        self.namespaces = namespaces;
        Some(left)
    }

    /// 现在订阅着的命名空间。
    pub fn namespaces(&self) -> &BTreeSet<String> {
        &self.namespaces
    }

    /// 订阅着没有。
    pub fn watching(&self) -> bool {
        self.subscription.is_some()
    }

    /// 叫醒正在 [`Self::recv_timeout`] 里等的（没订阅时 None）。
    pub fn waker(&self) -> Option<StateWaker> {
        self.subscription.as_ref()?.waker()
    }

    /// 等一帧，最多 `wait`（没订阅时马上返回 None，由调用方自己等；被叫醒也返回 None）。
    pub fn recv_timeout(&self, wait: Duration) -> Option<Change> {
        self.subscription.as_ref()?.recv_timeout(wait)
    }

    /// 现在有没有（不等）。
    pub fn try_recv(&self) -> Option<Change> {
        self.subscription.as_ref()?.try_recv()
    }
}
