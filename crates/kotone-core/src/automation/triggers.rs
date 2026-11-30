//! 自动化的事件触发（`on`，ADR 036 D6，ADR 057 从游戏中心搬来）：校验、匹配；`for` / 每局次数 / 冷却 / 每局叫她几次的
//! 记账（[`Triggers`]）。桌面端的触发订阅总线上“能触发自动化”的事（[`crate::bus::Filter::triggerable`]），交给这里。
//! 随 ADR 067 进 `kotone-script`。
//!
//! 照搬的做法：`from` / `to` / `for`（Home Assistant）；事件数据的子集匹配、数组表示“或”（AWS EventBridge）。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::bus::{type_matches, Event};
use crate::catalog::EventCatalog;

/// 同一个自动化还在跑时又触发了怎么办（照 Home Assistant 的 mode）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum RunMode {
    /// 正在跑就不管新的（默认）。
    #[default]
    Single,
    /// 停掉正在跑的，重新开始。
    Restart,
    /// 排队，跑完一个再跑下一个。
    Queued,
}

/// 自动化的 `on`：哪些事发生时运行。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventTrigger {
    /// 一个或几个事件类型（“或”），也可以写前缀 `lol.*`。
    pub event: Vec<String>,
    /// 只在这个游戏配置上触发；不写 = 任何游戏。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// 对事件的 `data` 做子集匹配：没写的字段不管，数组表示“或”。
    #[serde(rename = "match", default, skip_serializing_if = "Map::is_empty")]
    pub matches: Map<String, Value>,
    /// 阶段进入后保持这么多秒才触发（只用于 `game.phase_changed`）。
    #[serde(rename = "for", default)]
    pub for_seconds: u32,
    #[serde(default)]
    pub mode: RunMode,
    /// 一局最多一次。
    #[serde(default)]
    pub once_per_match: bool,
    /// 两次触发之间至少隔多少秒。
    #[serde(default)]
    pub cooldown_seconds: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

pub const MAX_TRIGGER_EVENTS: usize = 8;
pub const MAX_MATCH_KEYS: usize = 16;
pub const MAX_FOR_SECONDS: u32 = 3600;
pub const MAX_COOLDOWN_SECONDS: u32 = 86_400;

fn scalar(v: &Value) -> bool {
    matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_))
}

/// 保存前检查并整理（去空白）。事件名按合并后的目录 `events` 认（本体的 `game.*` 加插件登记的，插件关着的也认得；
/// 现在不会发生的由 [`EventCatalog::notes`] 提醒，不算错）。
pub fn validate_trigger(
    trigger: &EventTrigger,
    events: &EventCatalog,
) -> Result<EventTrigger, String> {
    let mut out = trigger.clone();
    out.event = trigger
        .event
        .iter()
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect();
    if out.event.is_empty() {
        return Err("on.event 至少要写一种游戏事件".into());
    }
    if out.event.len() > MAX_TRIGGER_EVENTS {
        return Err(format!("on.event 最多 {MAX_TRIGGER_EVENTS} 种"));
    }
    if let Some(bad) = out.event.iter().find(|e| !events.knows(e)) {
        return Err(format!(
            "没有“{bad}”这种游戏事件（用 game.state 看每个游戏能给哪些事）"
        ));
    }
    // Kotone 替自动化发的 `automation.*` 不能触发自动化（ADR 057“玩家定的”：不会互相触发转圈）
    if let Some(bad) = out.event.iter().find(|e| !events.can_trigger(e)) {
        return Err(format!(
            "“{bad}”是 Kotone 自己发的事，不能触发自动化（免得自动化互相触发转圈）"
        ));
    }
    out.game = trigger
        .game
        .as_deref()
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(str::to_string);
    if out.game.as_ref().is_some_and(|g| g.chars().count() > 64) {
        return Err("on.game 太长".into());
    }
    if out.matches.len() > MAX_MATCH_KEYS {
        return Err(format!("on.match 最多 {MAX_MATCH_KEYS} 个字段"));
    }
    for (key, value) in &out.matches {
        let ok = key.chars().count() <= 32
            && match value {
                Value::Array(list) => {
                    !list.is_empty() && list.len() <= 16 && list.iter().all(scalar)
                }
                v => scalar(v),
            };
        if !ok {
            return Err(format!(
                "on.match.{key} 只能是文字、数字、true / false，或它们的数组（表示“或”）"
            ));
        }
    }
    if out.for_seconds > MAX_FOR_SECONDS {
        return Err(format!("on.for 最多 {MAX_FOR_SECONDS} 秒"));
    }
    if out.for_seconds > 0 && out.event.iter().any(|e| e != "game.phase_changed") {
        return Err("on.for 只能和 game.phase_changed 一起用（阶段保持多久）".into());
    }
    if out.cooldown_seconds > MAX_COOLDOWN_SECONDS {
        return Err(format!("on.cooldownSeconds 最多 {MAX_COOLDOWN_SECONDS} 秒"));
    }
    Ok(out)
}

fn value_matches(want: &Value, got: Option<&Value>) -> bool {
    let Some(got) = got else {
        return false;
    };
    match want {
        Value::Array(any) => any.iter().any(|w| value_matches(w, Some(got))),
        // 数字按数值比（1 和 1.0 一样）
        Value::Number(w) => got.as_f64().is_some_and(|g| w.as_f64() == Some(g)),
        w => w == got,
    }
}

/// 这件事对得上这个触发吗（不看 `for`、次数、冷却，那些见 [`Triggers`]）。
pub fn trigger_matches(trigger: &EventTrigger, event: &Event) -> bool {
    trigger.enabled
        && trigger
            .event
            .iter()
            .any(|p| p != "*" && type_matches(p, &event.kind))
        && trigger
            .game
            .as_deref()
            .map_or(true, |g| g == event.game_id())
        && trigger
            .matches
            .iter()
            .all(|(k, want)| value_matches(want, event.field(k)))
}

/// 一个自动化的事件触发。每局叫她几次不挂在这里，看程序里的 `ask()`（[`Triggers::take_ask`]，ADR 045 D2）。
#[derive(Debug, Clone, PartialEq)]
pub struct Armed<'a> {
    pub id: &'a str,
    pub trigger: &'a EventTrigger,
}

/// 该运行了：哪个自动化、因为哪件事。
#[derive(Debug, Clone, PartialEq)]
pub struct Fire {
    pub automation: String,
    pub event: Event,
}

#[derive(Debug, Clone)]
struct Waiting {
    automation: String,
    event: Event,
    due: u64,
}

/// 按游戏事件触发的执行里，每个自动化每局最多叫她几次（`ask()`，每次花一次 AI 调用，ADR 045 D2）。
pub const ASKS_PER_MATCH: u32 = 3;

/// `for` 的等待、每局次数、冷却、每局叫她几次的记账。一局结束（或游戏退出）时这个游戏的次数清零。
#[derive(Debug, Default)]
pub struct Triggers {
    waiting: Vec<Waiting>,
    /// （自动化，游戏）→ 这一局触发了几次。
    counts: HashMap<(String, String), u32>,
    /// （自动化，游戏）→ 这一局按事件触发的执行里叫了她几次。
    asks: HashMap<(String, String), u32>,
    /// 自动化 → 上次触发的时间（毫秒）。
    last: HashMap<String, u64>,
}

impl Triggers {
    fn allowed(&self, armed: &Armed, game: &str, now: u64) -> bool {
        let used = self
            .counts
            .get(&(armed.id.to_string(), game.to_string()))
            .copied()
            .unwrap_or(0);
        let cooled = self.last.get(armed.id).map_or(true, |t| {
            now.saturating_sub(*t) >= u64::from(armed.trigger.cooldown_seconds) * 1000
        });
        (!armed.trigger.once_per_match || used < 1) && cooled
    }

    /// 按游戏事件触发的执行要叫她一次（`ask()`）：这一局这个自动化在这个游戏上还没到 `limit` 次就记一次、
    /// 返回 true；到了返回 false（这次不交给她）。手动、热键、定时运行的不走这里（不限）。和触发次数同处清零。
    pub fn take_ask(&mut self, automation: &str, game: &str, limit: u32) -> bool {
        let used = self
            .asks
            .entry((automation.to_string(), game.to_string()))
            .or_default();
        if *used >= limit {
            return false;
        }
        *used += 1;
        true
    }

    fn fired(&mut self, automation: &str, event: &Event, now: u64) -> Fire {
        *self
            .counts
            .entry((automation.to_string(), event.game_id().to_string()))
            .or_default() += 1;
        self.last.insert(automation.to_string(), now);
        Fire {
            automation: automation.to_string(),
            event: event.clone(),
        }
    }

    /// 一件事来了：返回马上要运行的；有 `for` 的先记下等着（[`Triggers::tick`]）。
    pub fn on_event(&mut self, armed: &[Armed], event: &Event, now: u64) -> Vec<Fire> {
        if event.kind == "game.phase_changed" {
            // 阶段又变了：这个游戏还在等的都作废
            self.waiting.retain(|w| w.event.game != event.game);
        }
        let mut out = Vec::new();
        for a in armed {
            if !trigger_matches(a.trigger, event) {
                continue;
            }
            if a.trigger.for_seconds > 0 {
                self.waiting.push(Waiting {
                    automation: a.id.to_string(),
                    event: event.clone(),
                    due: now + u64::from(a.trigger.for_seconds) * 1000,
                });
            } else if self.allowed(a, event.game_id(), now) {
                out.push(self.fired(a.id, event, now));
            }
        }
        if matches!(event.kind.as_str(), "game.match_ended" | "game.stopped") {
            self.counts.retain(|(_, game), _| game != event.game_id());
            self.asks.retain(|(_, game), _| game != event.game_id());
        }
        out
    }

    /// 到点的 `for`：阶段一直没变（等的时候变了会在 [`Triggers::on_event`] 作废）就运行。
    pub fn tick(&mut self, armed: &[Armed], now: u64) -> Vec<Fire> {
        let (due, rest): (Vec<Waiting>, Vec<Waiting>) =
            self.waiting.drain(..).partition(|w| w.due <= now);
        self.waiting = rest;
        let mut out = Vec::new();
        for w in due {
            // 等的时候自动化被删了或改了就不跑
            let Some(a) = armed
                .iter()
                .find(|a| a.id == w.automation && trigger_matches(a.trigger, &w.event))
            else {
                continue;
            };
            if self.allowed(a, w.event.game_id(), now) {
                out.push(self.fired(&w.automation, &w.event, now));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;
