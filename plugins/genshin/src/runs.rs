//! BetterGI 的运行：报事件给自动化（ADR 043 D11；ADR 047 第 3 期；ADR 068“推送怎么拆”）。纯逻辑，测试直接调。
//!
//! 两个来源：
//!
//! - **通知 Webhook**（一条龙、配置组）：BetterGI 0.67 的通知事件（`NotificationEvent.cs`）——`dragon.start` / `dragon.end`、
//!   `group.start` / `group.end`（原话“配置组<组名>启动 / 结束”）、`task.error`、`js.error`、`task.cancel`、`notify.test`……
//!   一条龙里每个配置组也会发一次 `dragon.start`（“配置组任务启动”）和 `group.start` / `group.end`：一条龙开着时这些只算“进行到哪”。
//!   取消时 BetterGI 不发 `group.end`。
//! - **计划**（Pulonia）：BetterGI 不为计划发通知，Kotone 启动的计划由插件看它的运行记录（`history/<计划 ID>/`）。
//!
//! 一次运行一个 key（`run:<开始的毫秒>`）。以前插件自己推“BetterGI 的运行”卡片；第 4 步 5a 起插件只报事件（每一件都带着这次运行的
//! 全部数据 `run`），卡片由自带的自动化“BetterGI 任务进度”（`automations/run-progress.luau`）照事件放、照 key 原地更新：
//!
//! - `genshin.run_started`：另起了一次（Kotone 启动时“正在启动”；玩家在 BetterGI 里点的，收到开始的通知时“正在跑”）；
//! - `genshin.run_updated`：中间变了（开始跑、跑到哪个配置组、中途报错），或者等太久当“不知道结果”收起（`timeout`）；
//! - `genshin.run_finished` / `genshin.run_failed`：跑完 / 出错。15 分钟没收到开始的通知、或者跑了 12 小时还没结束，就当“不知道
//!   结果”收起（多半是 Webhook 没指向 Kotone），不报跑完 / 出错（自动化只认真的跑完 / 出错）。
//!
//! 事件只带事实（是什么、现在怎样、BetterGI 的原话、等太久的是哪一种）：给她的那一句是自动化照这些拼的，写在
//! `run-progress.luau` 里，玩家看得到、改得了（ADR 068“每条自动化的说法写在 .luau 里”“插件只给事实”；5a 审查以前插件在这里拼好
//! 一句 `note`）。卡片里的数据（`app/cards/run.html` 照它画）就是 [`Run`]（camelCase）。

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::bgi::{clean, first_line, PlanRun};

/// 另起了一次运行。
pub const EVENT_STARTED: &str = "genshin.run_started";
/// 一次运行中间变了，或者当“不知道结果”收起。
pub const EVENT_UPDATED: &str = "genshin.run_updated";
pub const EVENT_FINISHED: &str = "genshin.run_finished";
pub const EVENT_FAILED: &str = "genshin.run_failed";
/// 事件报在哪个游戏上（游戏库的游戏 id；插件自己的事，宿主不认游戏 id）。
pub const GAME: &str = "genshin";
/// Kotone 启动后多久没收到开始的通知就不等了。
pub const START_WAIT_MS: u64 = 15 * 60 * 1000;
/// 一次运行最长等多久。
pub const RUN_WAIT_MS: u64 = 12 * 60 * 60 * 1000;
/// 记住最近几次。
pub const RECENT_MAX: usize = 20;
/// 等太久收起的：一直没开始（Kotone 启动以后 [`START_WAIT_MS`] 没收到开始）。
pub const TIMEOUT_START: &str = "start";
/// 等太久收起的：跑了 [`RUN_WAIT_MS`] 还没结束。
pub const TIMEOUT_FINISH: &str = "finish";

/// 跑的是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Dragon,
    Group,
    Plan,
    /// 出错时不知道是哪次运行（没有开着的运行）。
    Task,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Dragon => "dragon",
            Kind::Group => "group",
            Kind::Plan => "plan",
            Kind::Task => "task",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Dragon => "一条龙",
            Kind::Group => "配置组",
            Kind::Plan => "计划",
            Kind::Task => "任务",
        }
    }

    pub fn parse(text: &str) -> Option<Kind> {
        match text {
            "dragon" => Some(Kind::Dragon),
            "group" => Some(Kind::Group),
            "plan" => Some(Kind::Plan),
            _ => None,
        }
    }
}

/// 现在怎样。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Kotone 刚启动 BetterGI，还没收到开始的通知
    Starting,
    Running,
    Succeeded,
    Partial,
    Cancelled,
    Failed,
    /// 一直没收到结果
    Unknown,
}

impl Status {
    pub fn active(self) -> bool {
        matches!(self, Status::Starting | Status::Running)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Starting => "starting",
            Status::Running => "running",
            Status::Succeeded => "succeeded",
            Status::Partial => "partial",
            Status::Cancelled => "cancelled",
            Status::Failed => "failed",
            Status::Unknown => "unknown",
        }
    }
}

/// 一次运行（卡片的数据，也存进插件的数据目录）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub key: String,
    pub kind: Kind,
    /// 配置名、组名或计划名；不知道时为空。
    pub name: String,
    pub status: Status,
    /// BetterGI 最后说的话（结束时的原话）。
    #[serde(default)]
    pub message: String,
    /// 进行到哪（一条龙里正在跑的配置组）。
    #[serde(default)]
    pub step: String,
    /// 跑的时候 BetterGI 报的最后一个错。
    #[serde(default)]
    pub error: String,
    /// Kotone 启动的（不是玩家在 BetterGI 里点的）。
    #[serde(default)]
    pub by_kotone: bool,
    pub started_at_ms: u64,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    /// 计划的 ID（计划才有）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan_id: String,
    /// 等太久当“不知道结果”收起的是哪一种（[`TIMEOUT_START`] / [`TIMEOUT_FINISH`]）；别的没有。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub timeout: String,
    /// 配置组：还没结束的组（Kotone 一次启动几个组时，全结束才算跑完）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
}

/// BetterGI 发来的一条通知（Webhook 的 JSON：`event`、`result`、`timestamp`、`message`、`data`、`screenshot`、`send_to`，
/// `WebhookNotifier.cs`；截图不要）。
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub event: String,
    pub result: Outcome,
    pub message: String,
}

/// 通知里的结果（`NotificationEventResult`：放进字典序列化，所以是数字 0 / 1 / 2；写成名字的也认）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Fail,
    Partial,
}

impl Notice {
    pub fn parse(body: &[u8]) -> Result<Notice, String> {
        let v: Value = serde_json::from_slice(body).map_err(|e| format!("不是 JSON：{e}"))?;
        let event = v
            .get("event")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|e| !e.is_empty() && e.len() <= 64)
            .ok_or("没有 event")?
            .to_ascii_lowercase();
        let result = match v.get("result") {
            Some(Value::Number(n)) if n.as_u64() == Some(1) => Outcome::Fail,
            Some(Value::Number(n)) if n.as_u64() == Some(2) => Outcome::Partial,
            Some(Value::String(s)) if s.eq_ignore_ascii_case("fail") => Outcome::Fail,
            Some(Value::String(s)) if s.eq_ignore_ascii_case("partialsuccess") => Outcome::Partial,
            _ => Outcome::Success,
        };
        let message = clean(
            first_line(v.get("message").and_then(Value::as_str).unwrap_or("")),
            300,
        );
        Ok(Notice {
            event,
            result,
            message,
        })
    }
}

/// 一件要报的事：事件全名和数据（数据里总有这次运行的全部 `run`）。
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub event: String,
    pub data: Map<String, Value>,
}

impl Planned {
    /// 这次运行（卡片的数据）。
    pub fn run(&self) -> &Value {
        &self.data["run"]
    }
}

/// 这次变化是哪一种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Started,
    Updated,
    Finished,
}

/// “配置组锄地启动” → “锄地”。
fn group_name(message: &str) -> String {
    let rest = message.trim().strip_prefix("配置组").unwrap_or("");
    rest.strip_suffix("启动")
        .or_else(|| rest.strip_suffix("结束"))
        .unwrap_or("")
        .trim()
        .to_string()
}

/// 运行的记录：开着的那次（Webhook 管的、计划各一次）和最近几次。
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tracker {
    /// 一条龙或配置组（Webhook 管）
    #[serde(default)]
    pub open: Option<Run>,
    /// 计划（看运行记录）
    #[serde(default)]
    pub plan: Option<Run>,
    /// 结束了的，新的在前
    #[serde(default)]
    pub recent: VecDeque<Run>,
    /// 最后一次收到 BetterGI 的通知
    #[serde(default)]
    pub last_notice_ms: Option<u64>,
    /// 最后一次收到测试通知（BetterGI 通知设置里的“测试”）
    #[serde(default)]
    pub last_test_ms: Option<u64>,
}

impl Tracker {
    fn new_run(kind: Kind, name: &str, by_kotone: bool, status: Status, now: u64) -> Run {
        Run {
            key: format!("run:{now}"),
            kind,
            name: clean(name, 80),
            status,
            message: String::new(),
            step: String::new(),
            error: String::new(),
            by_kotone,
            started_at_ms: now,
            finished_at_ms: None,
            plan_id: String::new(),
            timeout: String::new(),
            pending: Vec::new(),
        }
    }

    /// 结束一次：记进最近几次，回卡片和事件。
    fn finish(&mut self, mut run: Run, status: Status, message: &str, now: u64) -> Planned {
        run.status = status;
        if !message.is_empty() {
            run.message = message.to_string();
        }
        run.finished_at_ms = Some(now);
        run.pending.clear();
        let planned = planned(&run, Change::Finished);
        self.recent.push_front(run);
        self.recent.truncate(RECENT_MAX);
        planned
    }

    /// Kotone 启动了 BetterGI：发一张“正在启动”的卡片。一条龙 / 配置组顶掉还开着的那次（BetterGI 没开着才会走到这里，
    /// 那次一定已经结束了，只是没收到）。
    pub fn launched(
        &mut self,
        kind: Kind,
        name: &str,
        groups: &[String],
        plan_id: &str,
        now: u64,
    ) -> Vec<Planned> {
        let mut out = Vec::new();
        let slot = if kind == Kind::Plan {
            &mut self.plan
        } else {
            &mut self.open
        };
        if let Some(old) = slot.take() {
            out.push(self.finish(old, Status::Unknown, "", now));
        }
        let mut run = Self::new_run(kind, name, true, Status::Starting, now);
        run.plan_id = plan_id.to_string();
        run.pending = groups.to_vec();
        out.push(planned(&run, Change::Started));
        if kind == Kind::Plan {
            self.plan = Some(run);
        } else {
            self.open = Some(run);
        }
        out
    }

    /// 收到一条通知。
    pub fn notice(&mut self, notice: &Notice, now: u64) -> Vec<Planned> {
        self.last_notice_ms = Some(now);
        let active = self
            .open
            .as_ref()
            .filter(|r| r.status.active())
            .map(|r| r.kind);
        let message = notice.message.as_str();
        let result = match notice.result {
            Outcome::Success => Status::Succeeded,
            Outcome::Partial => Status::Partial,
            Outcome::Fail => Status::Failed,
        };
        match notice.event.as_str() {
            "dragon.start" => match active {
                Some(Kind::Dragon) => {
                    let run = self.open.as_mut().expect("开着");
                    run.status = Status::Running;
                    vec![planned(run, Change::Updated)]
                }
                _ => self.replace_open(Kind::Dragon, "", now),
            },
            "group.start" => {
                let name = group_name(message);
                match active {
                    Some(Kind::Dragon) => {
                        let run = self.open.as_mut().expect("开着");
                        run.status = Status::Running;
                        run.step = name;
                        vec![planned(run, Change::Updated)]
                    }
                    Some(Kind::Group) => {
                        let run = self.open.as_mut().expect("开着");
                        run.status = Status::Running;
                        run.step = name.clone();
                        if run.pending.is_empty() {
                            run.pending.push(name);
                        }
                        vec![planned(run, Change::Updated)]
                    }
                    _ => self.replace_open(Kind::Group, &name, now),
                }
            }
            "dragon.end" => match active {
                Some(_) => {
                    let run = self.open.take().expect("开着");
                    vec![self.finish(run, result, message, now)]
                }
                None => {
                    let run = Self::new_run(Kind::Dragon, "", false, Status::Running, now);
                    vec![self.finish(run, result, message, now)]
                }
            },
            "group.end" => {
                let name = group_name(message);
                match active {
                    Some(Kind::Dragon) => {
                        let run = self.open.as_mut().expect("开着");
                        run.step = String::new();
                        vec![planned(run, Change::Updated)]
                    }
                    Some(Kind::Group) => {
                        let run = self.open.as_mut().expect("开着");
                        run.pending.retain(|n| n != &name);
                        if run.pending.is_empty() {
                            let run = self.open.take().expect("开着");
                            vec![self.finish(run, result, message, now)]
                        } else {
                            run.step = String::new();
                            vec![planned(run, Change::Updated)]
                        }
                    }
                    _ => {
                        let run = Self::new_run(Kind::Group, &name, false, Status::Running, now);
                        vec![self.finish(run, result, message, now)]
                    }
                }
            }
            "task.error" | "js.error" | "album.error" => match active {
                Some(_) => {
                    let run = self.open.as_mut().expect("开着");
                    run.status = Status::Running;
                    run.error = message.to_string();
                    vec![planned(run, Change::Updated)]
                }
                None => {
                    let run = Self::new_run(Kind::Task, "", false, Status::Running, now);
                    vec![self.finish(run, Status::Failed, message, now)]
                }
            },
            "task.cancel" => match active {
                Some(_) => {
                    let run = self.open.take().expect("开着");
                    vec![self.finish(run, Status::Cancelled, message, now)]
                }
                None => Vec::new(),
            },
            "notify.test" => {
                self.last_test_ms = Some(now);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// 开始的通知来了而没有开着的运行（玩家在 BetterGI 里点的，或者 Kotone 那次早结束了）：另起一次。
    fn replace_open(&mut self, kind: Kind, name: &str, now: u64) -> Vec<Planned> {
        let mut out = Vec::new();
        if let Some(old) = self.open.take() {
            out.push(self.finish(old, Status::Unknown, "", now));
        }
        let mut run = Self::new_run(kind, name, false, Status::Running, now);
        if kind == Kind::Group && !name.is_empty() {
            run.pending = vec![name.to_string()];
        }
        out.push(planned(&run, Change::Started));
        self.open = Some(run);
        out
    }

    /// 计划：看它的运行记录。`newest` 是这个计划最新的一条，`running` = BetterGI 现在正在跑这个计划。
    pub fn plan_progress(
        &mut self,
        newest: Option<&PlanRun>,
        running: bool,
        now: u64,
    ) -> Vec<Planned> {
        let Some(run) = self.plan.as_mut() else {
            return Vec::new();
        };
        if let Some(record) = newest {
            // 记录是这次启动以后写的（留 5 秒误差）
            if record.plan_id == run.plan_id && record.recorded_at_ms + 5000 >= run.started_at_ms {
                let status = match record.status.as_str() {
                    "succeeded" => Some(Status::Succeeded),
                    "cancelled" => Some(Status::Cancelled),
                    "failed" | "timed_out" | "interrupted" | "needs_attention" | "expired" => {
                        Some(Status::Failed)
                    }
                    _ => None,
                };
                if let Some(status) = status {
                    let run = self.plan.take().expect("开着");
                    return vec![self.finish(run, status, &record.message, now)];
                }
            }
        }
        if running && run.status == Status::Starting {
            run.status = Status::Running;
            return vec![planned(run, Change::Updated)];
        }
        Vec::new()
    }

    /// 定时看一眼：太久没开始、跑太久的当“不知道结果”收起。
    pub fn tick(&mut self, now: u64) -> Vec<Planned> {
        let mut out = Vec::new();
        for plan in [false, true] {
            let slot = if plan { &self.plan } else { &self.open };
            let Some(run) = slot.as_ref() else { continue };
            let waited = now.saturating_sub(run.started_at_ms);
            let stale =
                (run.status == Status::Starting && waited > START_WAIT_MS) || waited > RUN_WAIT_MS;
            if !stale {
                continue;
            }
            // 以前这里写一句话进 message（“15 分钟没收到 BetterGI 的通知……”）：现在只记是哪一种，话由自动化、卡片说
            let timeout = if run.status == Status::Starting {
                TIMEOUT_START
            } else {
                TIMEOUT_FINISH
            };
            let mut run = if plan {
                self.plan.take()
            } else {
                self.open.take()
            }
            .expect("刚看过");
            run.timeout = timeout.to_string();
            out.push(self.finish(run, Status::Unknown, "", now));
        }
        out
    }

    /// 开着的（先一条龙 / 配置组，再计划）。
    pub fn current(&self) -> Vec<&Run> {
        self.open.iter().chain(self.plan.iter()).collect()
    }
}

/// 这次运行的一件事：另起的报 `run_started`；中间变了的报 `run_updated`；结束的照结果报 `run_finished` / `run_failed`
/// （不知道结果的报 `run_updated`，状态 `unknown`，带等太久的是哪一种 `timeout`）。只有事实，不拼给她的话。
fn planned(run: &Run, change: Change) -> Planned {
    let mut data = Map::new();
    data.insert("kind".into(), json!(run.kind.as_str()));
    data.insert("name".into(), json!(run.name));
    let reason = if run.message.is_empty() {
        &run.error
    } else {
        &run.message
    };
    let event = match change {
        Change::Started => {
            data.insert("byKotone".into(), json!(run.by_kotone));
            EVENT_STARTED
        }
        Change::Updated => {
            data.insert("status".into(), json!(run.status.as_str()));
            EVENT_UPDATED
        }
        Change::Finished => {
            match run.status {
                Status::Succeeded | Status::Partial | Status::Cancelled => {
                    let result = match run.status {
                        Status::Succeeded => "success",
                        Status::Partial => "partial",
                        _ => "cancelled",
                    };
                    data.insert("result".into(), json!(result));
                    data.insert("message".into(), json!(run.message));
                    EVENT_FINISHED
                }
                Status::Failed => {
                    data.insert("message".into(), json!(reason));
                    EVENT_FAILED
                }
                // 不知道结果的不报跑完 / 出错（自动化只认真的跑完 / 出错）：卡片照“变了”收起
                _ => {
                    data.insert("status".into(), json!(run.status.as_str()));
                    if !run.timeout.is_empty() {
                        data.insert("timeout".into(), json!(run.timeout));
                    }
                    EVENT_UPDATED
                }
            }
        }
    };
    data.insert(
        "run".into(),
        serde_json::to_value(run).unwrap_or(Value::Null),
    );
    Planned {
        event: event.to_string(),
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_800_000_000_000;

    fn notice(event: &str, result: Outcome, message: &str) -> Notice {
        Notice {
            event: event.into(),
            result,
            message: message.into(),
        }
    }

    /// 这次运行（卡片的数据：以前在推送的卡片里，第 4 步 5a 起在事件的 `run` 里，自带的自动化原样放进卡片）。
    fn data(p: &Planned) -> &Value {
        p.run()
    }

    /// 事件的数据去掉 `run`（跑完 / 出错的那几个字段和以前的事件一样）。以前还去掉给她的一句 `note`：5a 审查起事件不带拼好的话
    /// （话在自动化里拼），这里不再去掉——有 `note` 就对不上。
    fn fields(p: &Planned) -> Value {
        let mut data = p.data.clone();
        data.remove("run");
        Value::Object(data)
    }

    /// 事件里没有拼好的话（ADR 068“插件只给事实”：给她的一句在 `run-progress.luau` 里拼，外壳的回放测试
    /// `automation/genshin_tests.rs` 查拼出来的话）。
    fn no_sentence(p: &Planned) -> bool {
        !p.data.contains_key("note")
    }

    #[test]
    fn notices_parse_like_bettergi_sends_them() {
        // 照 WebhookNotifier：snake_case、结果是数字、截图是 base64（不要）
        let body = "{\"send_to\":\"\",\"event\":\"dragon.end\",\"result\":1,\"timestamp\":\"2026-11-28T09:00:00\",\"screenshot\":\"AAAA\",\"message\":\"\u{200b}一条龙出错\\n   at X\",\"data\":null}";
        let n = Notice::parse(body.as_bytes()).unwrap();
        assert_eq!(
            (n.event.as_str(), n.result, n.message.as_str()),
            ("dragon.end", Outcome::Fail, "一条龙出错")
        );
        let n = Notice::parse(br#"{"event":"Group.End","result":"PartialSuccess"}"#).unwrap();
        assert_eq!(
            (n.event.as_str(), n.result),
            ("group.end", Outcome::Partial)
        );
        assert_eq!(
            Notice::parse(br#"{"event":"x"}"#).unwrap().result,
            Outcome::Success
        );
        assert!(Notice::parse(b"{}").is_err());
        assert!(Notice::parse(b"nope").is_err());
    }

    /// Kotone 启动的一条龙：先报“另起了一次”（正在启动），开始的通知报“变了”（正在跑），中间配置组的通知只算进行到哪，结束
    /// 报跑完（结果和 BetterGI 的原话；给她的一句由自动化照它们拼）。整个过程同一个 key（自带的自动化照它原地更新同一张卡片）。
    #[test]
    fn a_dragon_started_by_kotone_is_one_card_from_start_to_end() {
        let mut t = Tracker::default();
        let start = t.launched(Kind::Dragon, "默认配置", &[], "", T);
        assert_eq!(start.len(), 1);
        let key = data(&start[0])["key"].clone();
        assert_eq!(data(&start[0])["status"], "starting");
        assert_eq!(data(&start[0])["name"], "默认配置");
        assert_eq!(data(&start[0])["byKotone"], true);
        // 以前：卡片“BetterGI 的运行”（页面 ui://kotone/genshin/run）、不给她、不报事件。现在：报 run_started（卡片由自带的
        // 自动化放，外壳的回放测试管卡片的样子），不给她、不报跑完 / 出错
        assert!(no_sentence(&start[0]));
        assert_eq!(start[0].event, EVENT_STARTED);
        assert_eq!(
            fields(&start[0]),
            json!({"kind": "dragon", "name": "默认配置", "byKotone": true})
        );

        let running = t.notice(
            &notice("dragon.start", Outcome::Success, "一条龙启动"),
            T + 10,
        );
        assert_eq!(
            (
                &data(&running[0])["key"],
                data(&running[0])["status"].as_str()
            ),
            (&key, Some("running"))
        );
        assert_eq!(running[0].event, EVENT_UPDATED);
        assert!(no_sentence(&running[0]));
        let step = t.notice(
            &notice("group.start", Outcome::Success, "配置组锄地启动"),
            T + 20,
        );
        assert_eq!(data(&step[0])["step"], "锄地");
        assert_eq!(
            t.notice(
                &notice("dragon.start", Outcome::Success, "配置组任务启动"),
                T + 25
            )[0]
            .event,
            EVENT_UPDATED
        );
        let err = t.notice(&notice("task.error", Outcome::Fail, "传送失败"), T + 30);
        assert_eq!(data(&err[0])["error"], "传送失败");
        assert_eq!(err[0].event, EVENT_UPDATED, "跑的中间出错不算结束");
        assert!(no_sentence(&err[0]));
        t.notice(
            &notice("group.end", Outcome::Success, "配置组锄地结束"),
            T + 40,
        );

        let end = t.notice(
            &notice("dragon.end", Outcome::Success, "一条龙和配置组任务结束"),
            T + 50,
        );
        assert_eq!(end.len(), 1);
        assert_eq!(data(&end[0])["key"], key);
        assert_eq!(data(&end[0])["status"], "succeeded");
        assert_eq!(data(&end[0])["finishedAtMs"], T + 50);
        // 以前这里查给她的一句“BetterGI 的一条龙「默认配置」跑完了：一条龙和配置组任务结束”：话搬进了自动化，同一句由外壳的回放
        // 测试查（`one_card_per_run_updated_in_place_like_the_old_push`）；这里查事件只带事实（下面的 fields 一个不多）
        assert!(no_sentence(&end[0]));
        assert_eq!(end[0].event, EVENT_FINISHED);
        assert_eq!(
            fields(&end[0]),
            json!({"kind": "dragon", "name": "默认配置", "result": "success", "message": "一条龙和配置组任务结束"})
        );
        assert!(t.open.is_none());
        assert_eq!(t.recent.len(), 1);
        assert_eq!(t.last_notice_ms, Some(T + 50));
    }

    #[test]
    fn a_failed_dragon_reports_run_failed_with_the_reason() {
        let mut t = Tracker::default();
        t.launched(Kind::Dragon, "", &[], "", T);
        t.notice(
            &notice("dragon.start", Outcome::Success, "一条龙启动"),
            T + 1,
        );
        let end = t.notice(&notice("dragon.end", Outcome::Fail, "进不去游戏"), T + 2);
        assert_eq!(data(&end[0])["status"], "failed");
        // 给她的一句“BetterGI 的一条龙出错了：进不去游戏”由外壳的回放测试查（`her_sentences_are_built_in_the_automation`）
        assert!(no_sentence(&end[0]));
        assert_eq!(
            data(&end[0])["message"],
            "进不去游戏",
            "卡片的数据带着完整的原因"
        );
        assert_eq!(end[0].event, EVENT_FAILED);
        assert_eq!(
            fields(&end[0]),
            json!({"kind": "dragon", "name": "", "message": "进不去游戏"})
        );
    }

    /// 一次启动几个配置组：全结束才算跑完；取消时 BetterGI 不发 group.end，task.cancel 收起。
    #[test]
    fn several_groups_finish_together_and_cancel_closes_them() {
        let mut t = Tracker::default();
        t.launched(
            Kind::Group,
            "锄地、钓鱼",
            &["锄地".into(), "钓鱼".into()],
            "",
            T,
        );
        t.notice(
            &notice("group.start", Outcome::Success, "配置组锄地启动"),
            T + 1,
        );
        let half = t.notice(
            &notice("group.end", Outcome::Success, "配置组锄地结束"),
            T + 2,
        );
        assert_eq!(half[0].event, EVENT_UPDATED);
        assert_eq!(data(&half[0])["pending"], json!(["钓鱼"]));
        t.notice(
            &notice("group.start", Outcome::Success, "配置组钓鱼启动"),
            T + 3,
        );
        let done = t.notice(
            &notice("group.end", Outcome::Success, "配置组钓鱼结束"),
            T + 4,
        );
        assert_eq!(done[0].event, EVENT_FINISHED);
        assert_eq!(done[0].data["kind"], "group");

        t.launched(Kind::Group, "锄地", &["锄地".into()], "", T + 10);
        t.notice(
            &notice("group.start", Outcome::Success, "配置组锄地启动"),
            T + 11,
        );
        let cancelled = t.notice(&notice("task.cancel", Outcome::Success, ""), T + 12);
        assert_eq!(data(&cancelled[0])["status"], "cancelled");
        assert_eq!(cancelled[0].event, EVENT_FINISHED);
        assert_eq!(cancelled[0].data["result"], "cancelled");
        // 给她的一句“BetterGI 的配置组「锄地」取消了”由外壳的回放测试查（`her_sentences_are_built_in_the_automation`）
        assert!(no_sentence(&cancelled[0]));
    }

    /// 玩家自己在 BetterGI 里点的：收到开始就另起一张（名字从原话里取），出错时没有开着的就单独报一次。
    #[test]
    fn runs_the_player_started_in_bettergi_are_tracked_too() {
        let mut t = Tracker::default();
        let start = t.notice(
            &notice("group.start", Outcome::Success, "配置组每日启动"),
            T,
        );
        assert_eq!(data(&start[0])["name"], "每日");
        assert_eq!(data(&start[0])["byKotone"], false);
        assert_eq!(start[0].event, EVENT_STARTED);
        let end = t.notice(
            &notice("group.end", Outcome::Success, "配置组每日结束"),
            T + 1,
        );
        assert_eq!(data(&end[0])["key"], data(&start[0])["key"]);
        assert_eq!(end[0].event, EVENT_FINISHED);
        assert_eq!(end[0].data["name"], "每日");

        let lone = t.notice(&notice("js.error", Outcome::Fail, "脚本出错"), T + 2);
        assert_eq!(lone[0].event, EVENT_FAILED);
        assert_eq!(lone[0].data["kind"], "task");
        // 没开着的结束：也记一次
        let end = t.notice(&notice("dragon.end", Outcome::Success, ""), T + 3);
        assert_eq!(end[0].event, EVENT_FINISHED);
        assert_eq!(end[0].data["kind"], "dragon");
        // 测试通知、别的通知：不推
        assert!(t
            .notice(&notice("notify.test", Outcome::Success, ""), T + 4)
            .is_empty());
        assert_eq!(t.last_test_ms, Some(T + 4));
        assert!(t
            .notice(&notice("domain.reward", Outcome::Success, ""), T + 5)
            .is_empty());
        assert_eq!(t.recent.len(), 3);
    }

    /// 计划：看运行记录。这次启动以前的记录不算；正在跑时改成“正在跑”；结束原地更新。
    #[test]
    fn plans_follow_their_history_records() {
        let mut t = Tracker::default();
        let start = t.launched(Kind::Plan, "早上", &[], "pln_a", T);
        let record = |status: &str, recorded_at_ms: u64| PlanRun {
            plan_id: "pln_a".into(),
            plan_name: "早上".into(),
            status: status.into(),
            message: "完成".into(),
            submitted_at: String::new(),
            finished_at: String::new(),
            recorded_at_ms,
        };
        let old = record("succeeded", T - 60_000);
        assert!(
            t.plan_progress(Some(&old), false, T + 1).is_empty(),
            "上一次的记录"
        );
        let running = t.plan_progress(None, true, T + 2);
        assert_eq!(data(&running[0])["status"], "running");
        assert_eq!(running[0].event, EVENT_UPDATED);
        assert!(t.plan_progress(None, true, T + 3).is_empty(), "没变就不推");
        let failed = record("timed_out", T + 100);
        let end = t.plan_progress(Some(&failed), false, T + 101);
        assert_eq!(data(&end[0])["key"], data(&start[0])["key"]);
        assert_eq!(data(&end[0])["status"], "failed");
        assert_eq!(end[0].event, EVENT_FAILED);
        assert_eq!(end[0].data["kind"], "plan");
        assert!(t.plan.is_none());
        // 计划和一条龙互不顶掉
        t.launched(Kind::Dragon, "", &[], "", T + 200);
        t.launched(Kind::Plan, "晚上", &[], "pln_b", T + 201);
        assert_eq!(t.current().len(), 2);
    }

    #[test]
    fn stale_runs_are_closed_as_unknown_without_events() {
        let mut t = Tracker::default();
        t.launched(Kind::Dragon, "", &[], "", T);
        assert!(t.tick(T + START_WAIT_MS).is_empty());
        let closed = t.tick(T + START_WAIT_MS + 1);
        assert_eq!(data(&closed[0])["status"], "unknown");
        // 不报跑完 / 出错（以前：只推卡片，不报事件）；卡片照“变了”收起。以前带给她的一句（“15 分钟没收到 BetterGI 的通知：看看
        // 它的通知 Webhook……”）、也写进 message：现在只带等太久的是哪一种，话由自动化拼（外壳的回放测试查它说到 Webhook）
        assert_eq!(closed[0].event, EVENT_UPDATED);
        assert_eq!(closed[0].data["status"], "unknown");
        assert_eq!(closed[0].data["timeout"], TIMEOUT_START);
        assert_eq!(data(&closed[0])["timeout"], TIMEOUT_START);
        assert_eq!(data(&closed[0])["message"], "", "BetterGI 没说过话");
        assert!(no_sentence(&closed[0]));
        t.notice(&notice("dragon.start", Outcome::Success, ""), T);
        assert!(t.tick(T + RUN_WAIT_MS).is_empty());
        let long = t.tick(T + RUN_WAIT_MS + 1);
        assert_eq!(long.len(), 1);
        assert_eq!(long[0].data["timeout"], TIMEOUT_FINISH);
        // 记录存得下、读得回
        let saved = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<Tracker>(&saved).unwrap(), t);
        // 最近几次最多 20 次
        for i in 0..30 {
            t.notice(&notice("dragon.end", Outcome::Success, ""), T + 10 + i);
        }
        assert_eq!(t.recent.len(), RECENT_MAX);
    }
}
