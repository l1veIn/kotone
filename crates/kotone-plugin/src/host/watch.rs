//! 观察项（清单 `[[watches]]`，插件标准 3.14，ADR 065 第 5 期“观察项挪进插件桥”）：宿主替插件隔一阵子调一次它的只读工具，
//! 比较结果，变了就发清单里登记的事件（只进自动化，和插件经桥发的同一条路：登记、数据开关、Schema、每秒 20 件），结果顺便
//! 写进这个插件在地基共享状态表里的命名空间（`watches.<事件全名>`，ADR 075 第 2 期，和 `state.put` 同一份）。
//!
//! - **什么时候查**：插件在跑、玩家没在插件页关掉它，并且 [`WatchPolicy`] 允许（第三方插件：服务器被信任过；挂在游戏上的
//!   观察项：那些游戏开着，或者关了不到 [`super::Limits::watch_game_grace`]）。能查时马上查一次（**第一次只记底，不发**），
//!   之后每 `every_seconds` 秒（不低于下限：[`super::Limits::watch_floor`]，或者策略给的下限，第三方非本机网址 60 秒）。
//! - **一个插件一个循环**：同一轮里几个观察项调同一个工具、同样的参数，只调一次（0.1 时的做法）。
//! - **比较**（[`changed`]、[`fresh`]，纯函数，照 0.1 时的做法）：`changed` 取 `field`，变了（且是 `to` 之一）才发，
//!   事件里总带 `from` / `to`，再加结果顶层里、事件 Schema 里登记过的标量字段；`new` 按元素的 `id` 去重，新出现的每个发
//!   一件，数据是元素里 Schema 登记过的字段。记底的 id 最多 [`MAX_SEEN_IDS`] 个（列表也只看前这么多个）。字符串按不可信处理。
//! - **拿什么比**：工具结果的 `structuredContent`；没有时第一段文字是 JSON 也认（Kotone 带的适配清单要用，例如绝区零一条龙）。
//! - **失败**：工具出错、结果里没有那个字段，记一次失败、退避（间隔 ×2^次数，最多 [`super::Limits::watch_max_backoff`]），写进
//!   插件日志；连续失败 [`super::Limits::watch_max_failures`] 次就停下，等插件重新起来或者玩家点“重试”。

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::{Managed, Shared, Status, WatchRun, WatchState};
use crate::{Compare, Watch};

/// `new` 记底的 id 最多几个（列表也只看前这么多个）。
pub const MAX_SEEN_IDS: usize = 500;
/// 事件里一个字符串最多几个字。
pub const MAX_EVENT_TEXT: usize = 500;

/// 插件刚起来（`generation` 这一次启动）：有观察项就起一个循环。
pub(crate) fn spawn(shared: &Arc<Shared>, managed: &Arc<Managed>, generation: u64) {
    if managed.manifest.watches.is_empty() {
        return;
    }
    let shared = shared.clone();
    let managed = managed.clone();
    shared.runtime.clone().spawn(async move {
        run(shared, managed, generation).await;
    });
}

fn current(managed: &Managed, generation: u64) -> bool {
    let life = managed.life();
    life.generation == generation && life.status == Status::Running
}

/// 比较的底。
enum Baseline {
    Changed(Option<Value>),
    New(Seen),
}

/// 一个观察项这一次启动里的样子。
struct Slot {
    watch: Watch,
    fields: Vec<String>,
    baseline: Baseline,
    due: Instant,
    failures: u32,
    stopped: Option<String>,
    sent: u64,
    last_error: Option<String>,
}

/// 现在能不能查：不能的回“为什么”（`Some(Some(原因))` = 不让查，`Some(None)` = 等着），能查回 None。
fn gate(shared: &Shared, managed: &Managed) -> Option<Option<String>> {
    if !shared.services.plugin_enabled(managed.id()) {
        return Some(None);
    }
    let policy = managed
        .watch_policy
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if let Some(reason) = policy.blocked {
        return Some(Some(reason));
    }
    if !policy.games.is_empty()
        && !shared.games_live(&policy.games, shared.config.limits.watch_game_grace)
    {
        return Some(None);
    }
    None
}

fn floor(shared: &Shared, managed: &Managed) -> Duration {
    let limits = &shared.config.limits;
    managed
        .watch_policy
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .floor
        .map_or(limits.watch_floor, |f| f.max(limits.watch_floor))
}

/// 把每个观察项现在的样子交给宿主（插件页看）。
fn publish_runs(managed: &Managed, slots: &[Slot], waiting: &Option<Option<String>>) {
    let runs: BTreeMap<String, WatchRun> = slots
        .iter()
        .map(|s| {
            let state = match (&s.stopped, waiting) {
                (Some(reason), _) => WatchState::Stopped(reason.clone()),
                (None, Some(Some(reason))) => WatchState::Blocked(reason.clone()),
                (None, Some(None)) => WatchState::Waiting,
                (None, None) => WatchState::Polling,
            };
            (
                s.watch.event.clone(),
                WatchRun {
                    state,
                    failures: s.failures,
                    last_error: s.last_error.clone(),
                    sent: s.sent,
                },
            )
        })
        .collect();
    *managed.watch_runs.lock().unwrap_or_else(|p| p.into_inner()) = runs;
}

async fn run(shared: Arc<Shared>, managed: Arc<Managed>, generation: u64) {
    let limits = shared.config.limits.clone();
    let now = Instant::now();
    let mut slots: Vec<Slot> = managed
        .manifest
        .watches
        .iter()
        .map(|watch| Slot {
            fields: registered_fields(&managed, &watch.event),
            baseline: match watch.compare {
                Compare::Changed => Baseline::Changed(None),
                Compare::New => Baseline::New(Seen::default()),
            },
            due: now,
            failures: 0,
            stopped: None,
            sent: 0,
            last_error: None,
            watch: watch.clone(),
        })
        .collect();
    loop {
        if !current(&managed, generation) {
            managed
                .watch_runs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
            return;
        }
        // 玩家点了重试：停下的重新开始
        let retry: Vec<String> = std::mem::take(
            &mut *managed
                .watch_retry
                .lock()
                .unwrap_or_else(|p| p.into_inner()),
        );
        for slot in slots.iter_mut().filter(|s| retry.contains(&s.watch.event)) {
            slot.stopped = None;
            slot.failures = 0;
            slot.due = Instant::now();
        }
        let waiting = gate(&shared, &managed);
        if waiting.is_none() {
            check_due(&shared, &managed, generation, &mut slots, &limits).await;
        }
        publish_runs(&managed, &slots, &waiting);
        let now = Instant::now();
        let next = if waiting.is_none() {
            slots
                .iter()
                .filter(|s| s.stopped.is_none())
                .map(|s| s.due.saturating_duration_since(now))
                .min()
                .unwrap_or(limits.watch_idle)
        } else {
            limits.watch_idle
        };
        tokio::select! {
            _ = tokio::time::sleep(next) => {}
            _ = managed.watch_wake.notified() => {}
        }
    }
}

/// 这一轮到点的观察项：同一个工具、同样的参数只调一次。
async fn check_due(
    shared: &Arc<Shared>,
    managed: &Arc<Managed>,
    generation: u64,
    slots: &mut [Slot],
    limits: &super::Limits,
) {
    let now = Instant::now();
    let floor = floor(shared, managed);
    let due: Vec<usize> = (0..slots.len())
        .filter(|&i| slots[i].stopped.is_none() && slots[i].due <= now)
        .collect();
    let mut groups: Vec<(String, Value, Vec<usize>)> = Vec::new();
    for i in due {
        let args = Value::Object(slots[i].watch.arguments.clone());
        let tool = slots[i].watch.tool.clone();
        match groups.iter_mut().find(|(t, a, _)| *t == tool && *a == args) {
            Some(group) => group.2.push(i),
            None => groups.push((tool, args, vec![i])),
        }
    }
    for (tool, args, members) in groups {
        if !current(managed, generation) {
            return;
        }
        let result = call(shared, managed, generation, &tool, args).await;
        for i in members {
            let slot = &mut slots[i];
            let interval = interval(&slot.watch, limits.watch_second, floor);
            let outcome = match &result {
                Ok(Some(value)) => apply(shared, managed, generation, slot, value),
                Ok(None) => return,
                Err(why) => Err(why.clone()),
            };
            match outcome {
                Ok(()) => {
                    slot.failures = 0;
                    slot.last_error = None;
                    slot.due = Instant::now() + interval;
                }
                Err(why) => {
                    slot.failures = slot.failures.saturating_add(1);
                    slot.last_error = Some(why.clone());
                    managed.log.line(
                        "watch",
                        &format!(
                            "观察项 {} 这一次没查成（第 {} 次）：{why}",
                            slot.watch.event, slot.failures
                        ),
                    );
                    if slot.failures >= limits.watch_max_failures {
                        let reason = format!("连续 {} 次没查成，停下了：{why}", slot.failures);
                        managed
                            .log
                            .line("watch", &format!("观察项 {} {reason}", slot.watch.event));
                        slot.stopped = Some(reason);
                    } else {
                        let wait = interval
                            .saturating_mul(1u32 << slot.failures.min(16))
                            .min(limits.watch_max_backoff.max(interval));
                        slot.due = Instant::now() + wait;
                    }
                }
            }
        }
    }
}

/// 调一次工具，拿比较用的值。`Ok(None)` = 这条连接已经不算数了（停了、崩了）。
async fn call(
    shared: &Arc<Shared>,
    managed: &Arc<Managed>,
    generation: u64,
    tool: &str,
    args: Value,
) -> Result<Option<Value>, String> {
    let Some(conn) = managed.conn().filter(|c| c.generation == generation) else {
        return Ok(None);
    };
    let outcome = conn
        .call_tool(managed.wire_name(tool), args, &shared.config.limits)
        .await
        .map_err(|e| e.to_string())?;
    if outcome.is_error {
        let said: String = outcome.text.chars().take(200).collect();
        return Err(if said.trim().is_empty() {
            "工具说出错了，没说原因".into()
        } else {
            format!("工具说出错了：{said}")
        });
    }
    match outcome.structured {
        Some(value) => Ok(Some(value)),
        None => serde_json::from_str::<Value>(outcome.text.trim())
            .map(Some)
            .map_err(|_| {
                "工具没有给结构化结果（structuredContent），第一段文字也不是 JSON：观察项要它返回 structuredContent"
                    .to_string()
            }),
    }
}

/// 一个观察项拿到结果：写进状态、比较、发事件。
fn apply(
    shared: &Arc<Shared>,
    managed: &Arc<Managed>,
    generation: u64,
    slot: &mut Slot,
    value: &Value,
) -> Result<(), String> {
    write_state(shared, managed, generation, &slot.watch.event, value);
    let sends = match &mut slot.baseline {
        Baseline::Changed(last) => {
            let field = slot.watch.field.as_deref().unwrap_or_default();
            changed(last, value, field, &slot.watch.to, &slot.fields)?
                .into_iter()
                .collect::<Vec<_>>()
        }
        Baseline::New(seen) => fresh(
            seen,
            value,
            slot.watch.list.as_deref(),
            slot.watch.id.as_deref().unwrap_or("id"),
            &slot.fields,
        )?,
    };
    let game = {
        let games = managed.games.lock().unwrap_or_else(|p| p.into_inner());
        games.0.first().cloned()
    }
    .or_else(|| {
        // 适配清单挂在游戏上的：开着的那个游戏
        let policy = managed
            .watch_policy
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .games
            .clone();
        let running = shared.running_games();
        policy.into_iter().find(|g| running.contains(g))
    });
    for data in sends {
        if !current(managed, generation) {
            return Ok(());
        }
        let placement = game.clone().map(|game| super::connection::Placement {
            game: Some(game),
            match_id: None,
            game_time: None,
        });
        match super::connection::publish(
            shared,
            managed,
            &slot.watch.event,
            Value::Object(data),
            placement,
        ) {
            Ok(_) => slot.sent += 1,
            // 数据开关关着：这一件就算了（不算失败）
            Err((crate::bridge::ErrorKind::SourceOff, _)) => {}
            Err((_, why)) => managed.log.line(
                "watch",
                &format!("观察项 {} 的事件没发出去：{why}", slot.watch.event),
            ),
        }
    }
    Ok(())
}

/// 观察项的结果写进插件的状态快照 `watches.<事件全名>`（宿主写的，不按插件 `[state]` 的 Schema 查；大小上限照旧）。插件停了、
/// 崩了以后在路上的写不会把快照写回来（和 `state.put` 一样在锁里查连接还算不算数）。插件报了有数据源不可用时不写（直到它
/// 报回可用）：那时命名空间刚清空，旧结果不能当真（ADR 075 第 2 期审查）。也在表的锁里查——插件报不可用时先记下、再清空。
fn write_state(shared: &Shared, managed: &Managed, generation: u64, event: &str, value: &Value) {
    let max = shared.config.limits.state_max_bytes;
    let clean_value = clean(value);
    // 用这个插件的身份写它自己的命名空间（地基共享状态表，ADR 075 第 2 期：和 `state.put` 同一份，`state.get` 读得到）
    let owner = super::state::owner(managed.id());
    let _ = shared.state.update(&owner, managed.id(), |current| {
        if !current_conn(managed, generation) || source_down(managed) {
            return Err(());
        }
        let mut next = current
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| Value::Object(Map::new()));
        let watches = next
            .as_object_mut()
            .expect("上面保证是对象")
            .entry(STATE_KEY)
            .or_insert_with(|| Value::Object(Map::new()));
        if !watches.is_object() {
            *watches = Value::Object(Map::new());
        }
        watches
            .as_object_mut()
            .expect("上面保证是对象")
            .insert(event.to_string(), clean_value);
        let size = serde_json::to_vec(&next).map_or(usize::MAX, |b| b.len());
        if size > max {
            return Err(());
        }
        Ok(next)
    });
}

/// 插件报了有数据源不可用（还没报回可用）。
fn source_down(managed: &Managed) -> bool {
    managed
        .sources
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .any(|s| !s.available)
}

/// 写状态时查连接：这一次启动的、还在跑。
fn current_conn(managed: &Managed, generation: u64) -> bool {
    current(managed, generation) && managed.conn().is_some_and(|c| c.generation == generation)
}

/// 观察项的结果在状态快照里的键（`watches.<事件全名>`）。
pub const STATE_KEY: &str = "watches";

/// 事件 Schema 里登记的字段（`properties` 的键）。
fn registered_fields(managed: &Managed, event: &str) -> Vec<String> {
    managed
        .manifest
        .event(event)
        .and_then(|e| e.schema.get("properties"))
        .and_then(Value::as_object)
        .map(|props| props.keys().cloned().collect())
        .unwrap_or_default()
}

// ---------- 比较（纯函数） ----------

/// 取点分隔的路径（空 = 本身）。
pub fn lookup<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(value);
    }
    path.split('.').try_fold(value, |v, key| match v {
        Value::Object(map) => map.get(key),
        Value::Array(items) => key.parse::<usize>().ok().and_then(|i| items.get(i)),
        _ => None,
    })
}

/// `last_status` → `lastStatus`（结果里的字段名按 camelCase 对上事件里登记的字段）。
pub fn camel(key: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in key.chars() {
        if c == '_' || c == '-' {
            upper = !out.is_empty();
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// 结果里的这个键对上事件里登记的哪个字段（一样，或者 camelCase 以后一样）。
fn registered(fields: &[String], key: &str) -> Option<String> {
    if fields.iter().any(|f| f == key) {
        return Some(key.to_string());
    }
    let camel = camel(key);
    fields.contains(&camel).then_some(camel)
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// 去掉看不见的字符（零宽、方向控制、标签字符……）。
fn strip_invisible(text: &str) -> String {
    super::third_party::sanitize::strip_invisible(text)
}

/// 事件内容按不可信处理：字符串剥掉看不见的字符、截到 [`MAX_EVENT_TEXT`] 字；嵌套最多 4 层、每层最多 50 项。
pub fn clean(value: &Value) -> Value {
    clean_at(value, 0)
}

fn clean_at(value: &Value, depth: usize) -> Value {
    match value {
        Value::String(s) => Value::String(truncate(&strip_invisible(s), MAX_EVENT_TEXT)),
        Value::Array(items) if depth < 4 => Value::Array(
            items
                .iter()
                .take(50)
                .map(|v| clean_at(v, depth + 1))
                .collect(),
        ),
        Value::Object(map) if depth < 4 => Value::Object(
            map.iter()
                .take(50)
                .map(|(k, v)| (truncate(&strip_invisible(k), 64), clean_at(v, depth + 1)))
                .collect(),
        ),
        Value::Array(_) | Value::Object(_) => Value::Null,
        other => other.clone(),
    }
}

/// `to` 按文字比：字符串是它本身，别的是 JSON 写法（`true`、`3`）。
fn as_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn scalar(value: &Value) -> bool {
    matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_))
}

/// **changed**：取 `field`；第一次只记底；变了且是 `to` 之一（`to` 空 = 不限）才发。`data` = `{from, to}`，再加结果顶层里、
/// 事件里登记过的标量字段（`from` / `to` 以比较出来的为准）。结果里没有这个字段算没查成（底不动）。
pub fn changed(
    last: &mut Option<Value>,
    result: &Value,
    field: &str,
    to: &[String],
    fields: &[String],
) -> Result<Option<Map<String, Value>>, String> {
    let now = lookup(result, field)
        .ok_or_else(|| format!("结果里没有字段 {field}"))?
        .clone();
    let Some(before) = last.replace(now.clone()) else {
        return Ok(None);
    };
    if before == now || (!to.is_empty() && !to.contains(&as_text(&now))) {
        return Ok(None);
    }
    let mut data = Map::new();
    if let Value::Object(top) = result {
        for (key, value) in top {
            if let Some(name) = registered(fields, key) {
                if scalar(value) && name != "from" && name != "to" {
                    data.insert(name, clean(value));
                }
            }
        }
    }
    data.insert("from".into(), clean(&before));
    data.insert("to".into(), clean(&now));
    Ok(Some(data))
}

/// **new** 记下的 id（最多 [`MAX_SEEN_IDS`] 个，最久没见的先丢）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    primed: bool,
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl Seen {
    fn remember(&mut self, id: String) {
        if self.set.contains(&id) {
            if let Some(i) = self.order.iter().position(|x| *x == id) {
                self.order.remove(i);
            }
        } else {
            self.set.insert(id.clone());
        }
        self.order.push_back(id);
        while self.order.len() > MAX_SEEN_IDS {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
    }
}

fn id_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(truncate(&strip_invisible(s), 200)),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// **new**：`list`（路径，空 = 结果本身）是数组，按元素的 `id` 字段去重；第一次只记底；之后新出现的每个发一件，`data` = 元素里
/// 事件登记过的字段。只看列表的前 [`MAX_SEEN_IDS`] 个；没有 id 的元素不管。
pub fn fresh(
    seen: &mut Seen,
    result: &Value,
    list: Option<&str>,
    id: &str,
    fields: &[String],
) -> Result<Vec<Map<String, Value>>, String> {
    let path = list.unwrap_or("");
    let items = lookup(result, path)
        .and_then(Value::as_array)
        .ok_or_else(|| {
            if path.is_empty() {
                "结果不是数组（观察项写了 compare = \"new\"，没写 list）".to_string()
            } else {
                format!("结果里的 {path} 不是数组")
            }
        })?;
    let mut out = Vec::new();
    for item in items.iter().take(MAX_SEEN_IDS) {
        let Some(key) = lookup(item, id).and_then(id_text) else {
            continue;
        };
        if seen.primed && !seen.set.contains(&key) {
            let mut data = Map::new();
            if let Value::Object(map) = item {
                for (k, v) in map {
                    if let Some(name) = registered(fields, k) {
                        data.insert(name, clean(v));
                    }
                }
            }
            out.push(data);
        }
        seen.remember(key);
    }
    seen.primed = true;
    Ok(out)
}

/// 真用的间隔（`every_seconds` 乘“一秒”，不低于下限）。
pub fn interval(watch: &Watch, second: Duration, floor: Duration) -> Duration {
    let every = u32::try_from(watch.every_seconds).unwrap_or(u32::MAX);
    second.saturating_mul(every).max(floor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// changed：第一次只记底；变了才发（带 from / to 和登记过的顶层字段，camelCase 也认）；`to` 限定变成哪些值。
    #[test]
    fn changed_fires_on_a_change_into_the_wanted_values() {
        let f = fields(&["from", "to", "app", "lastStatus"]);
        let mut last = None;
        let r =
            |state: &str| json!({"state": state, "app": "x", "last_status": "ok", "big": {"a": 1}});
        assert_eq!(
            changed(&mut last, &r("running"), "state", &[], &f).unwrap(),
            None
        );
        let data = changed(&mut last, &r("success"), "state", &[], &f)
            .unwrap()
            .unwrap();
        assert_eq!(
            Value::Object(data),
            json!({"app": "x", "lastStatus": "ok", "from": "running", "to": "success"})
        );
        let only = ["failed".to_string()];
        assert_eq!(
            changed(&mut last, &r("running"), "state", &only, &f).unwrap(),
            None
        );
        assert!(changed(&mut last, &r("failed"), "state", &only, &f)
            .unwrap()
            .is_some());
        assert!(changed(&mut last, &json!({}), "state", &[], &f).is_err());
    }

    /// new：第一次只记底；新出现的每个一件，只带登记过的字段；没有 id 的不管。
    #[test]
    fn fresh_fires_once_per_new_item() {
        let f = fields(&["name", "unlockedAt"]);
        let mut seen = Seen::default();
        let r = |ids: &[&str]| json!({"items": ids.iter().map(|id| json!({"id": id, "name": id, "unlocked_at": 1, "x": 2})).collect::<Vec<_>>()});
        assert!(fresh(&mut seen, &r(&["a"]), Some("items"), "id", &f)
            .unwrap()
            .is_empty());
        let out = fresh(&mut seen, &r(&["b", "a"]), Some("items"), "id", &f).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(
            Value::Object(out[0].clone()),
            json!({"name": "b", "unlockedAt": 1})
        );
        assert!(fresh(&mut seen, &r(&["b", "a"]), Some("items"), "id", &f)
            .unwrap()
            .is_empty());
        assert!(fresh(&mut seen, &json!({"items": 3}), Some("items"), "id", &f).is_err());
    }

    /// new 记底的 id 最多 MAX_SEEN_IDS 个、列表只看前这么多个（照 0.1 时：旧的被挤掉不会又算成新的）。
    #[test]
    fn fresh_remembers_at_most_max_seen_ids() {
        let f = fields(&["id"]);
        let list = |range: std::ops::Range<usize>| {
            json!(range
                .map(|i| json!({"id": format!("a{i}")}))
                .collect::<Vec<_>>())
        };
        let mut seen = Seen::default();
        // 列表比上限长：只看前 MAX_SEEN_IDS 个
        assert!(
            fresh(&mut seen, &list(0..MAX_SEEN_IDS + 50), None, "id", &f)
                .unwrap()
                .is_empty()
        );
        assert_eq!(seen.order.len(), MAX_SEEN_IDS);
        assert!(!seen.set.contains("a510"), "超出的没看");
        // 后面的 50 个挪到前面：算新的，发 50 件；记着的还是最多 MAX_SEEN_IDS 个，最久没见的先丢
        let out = fresh(
            &mut seen,
            &list(MAX_SEEN_IDS..MAX_SEEN_IDS + 50),
            None,
            "id",
            &f,
        )
        .unwrap();
        assert_eq!(out.len(), 50);
        assert_eq!(seen.order.len(), MAX_SEEN_IDS);
        assert!(!seen.set.contains("a0"), "最久没见的丢了");
        assert!(seen.set.contains("a499"));
    }

    /// 间隔不低于下限；字符串剥掉看不见的字符、限长。
    #[test]
    fn intervals_have_a_floor_and_text_is_cleaned() {
        let watch: Watch = serde_json::from_value(json!({
            "event": "x.e", "tool": "x.t", "every_seconds": 1, "compare": "changed", "field": "a"
        }))
        .unwrap();
        assert_eq!(
            interval(&watch, Duration::from_secs(1), Duration::from_secs(10)),
            Duration::from_secs(10)
        );
        let long = "a\u{200b}".repeat(MAX_EVENT_TEXT + 10);
        let cleaned = clean(&json!(long));
        assert_eq!(cleaned.as_str().unwrap().chars().count(), MAX_EVENT_TEXT);
        assert!(!cleaned.as_str().unwrap().contains('\u{200b}'));
    }
}
