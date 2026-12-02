//! 对外事件流：Kotone 主动通知 Agent 的反向通道（`GET /v1/events`、`event.read`）。
//!
//! - **它不发事件**（ADR 057 第 2 期）：是事件总线（`kotone_core::bus`）上的一个筛子，订阅总线（[`EventBus::attach`]）、
//!   只留事件目录里标了“给外部 Agent”的（`user.request`、`hearing.status`、游戏事件……）；要发事件就发到总线上；
//! - 序号是这条流自己的，单调递增（总线上不给外部 Agent 的不占号）；`id` 是总线上那件事的 id；
//! - 有界保留（数量上限），读取方用游标续读；游标绑定实例随机数——服务重启后旧游标
//!   返回 `EVENT_CURSOR_STALE`，被容量回收的位置返回 `EVENT_CURSOR_EXPIRED`，绝不静默跳过；
//! - 读取不改变总线状态，多个消费者互不影响（至少一次送达，按事件 ID 去重）；
//! - 等待新事件是异步的，不占用工具执行名额或阻塞线程。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kotone_core::bus::{Bus, Filter, Tap};

use serde::Serialize;
use serde_json::{json, Value};

/// 一条事件。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub seq: u64,
    /// 全局唯一 ID（`evt_<实例随机数>_<序号>`），消费者据此去重。
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub at_unix_ms: u64,
    /// 哪个游戏配置（游戏事件才有）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// 这一局的编号（在一局里的游戏事件才有）。
    #[serde(rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_id: Option<String>,
    pub data: Value,
    /// 里面有别人说的原话 / 别人写的字（`voice.heard`……）：按数据对待。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub untrusted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CursorError {
    Invalid(String),
    /// 游标来自另一个服务实例（桌面端重启过）。
    Stale,
    /// 游标之后的事件已被容量回收。
    Expired {
        oldest_seq: u64,
    },
}

/// 读取起点（无游标时）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFrom {
    Oldest,
    Latest,
}

#[derive(Default)]
struct Inner {
    events: VecDeque<Event>,
    next_seq: u64,
    closed: bool,
    /// 收到这种事（放进来以后）就在同一把锁里关上（[`EventBus::close_on`]）。
    close_on: Option<String>,
}

pub struct EventBus {
    inner: Mutex<Inner>,
    changed: tokio::sync::watch::Sender<u64>,
    nonce: String,
    max: usize,
    /// 挂在总线上的那一下（[`EventBus::attach`]）；drop 了就不再收。
    tap: Mutex<Option<Tap>>,
}

fn nonce() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 事件类型过滤：精确匹配，或以 `.*` 结尾的前缀匹配（`agent.*`）。
pub fn type_matches(filters: &[String], kind: &str) -> bool {
    filters.is_empty()
        || filters.iter().any(|f| match f.strip_suffix(".*") {
            Some(prefix) => kind == prefix || kind.starts_with(&format!("{prefix}.")),
            None => f == kind,
        })
}

impl EventBus {
    pub fn new(max: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                next_seq: 1,
                ..Inner::default()
            }),
            changed: tokio::sync::watch::channel(0).0,
            nonce: nonce(),
            max: max.max(1),
            tap: Mutex::new(None),
        }
    }

    /// 挂到总线上：总线上每件给外部 Agent 的事（[`Filter::external`]）发的那一下放进来。再挂一次换掉上一次的。
    pub fn attach(self: &Arc<Self>, bus: &Bus) {
        let me = Arc::downgrade(self);
        let tap = bus.tap(
            Filter::external(),
            Box::new(move |event| {
                if let Some(me) = me.upgrade() {
                    me.take(event);
                }
            }),
        );
        *self.tap.lock().unwrap() = Some(tap);
    }

    /// 下一件 `kind`（例如 `app.stopping`）放进来时，在同一把锁里关上：等待者被唤醒时一定同时看到这件事和
    /// `closed: true`；分两步做时，长轮询可能读到事件而 `closed` 仍为 false，客户端随即再发一次请求，只能收到
    /// “服务已关闭”。
    pub fn close_on(&self, kind: &str) {
        self.inner.lock().unwrap().close_on = Some(kind.to_string());
    }

    fn cursor_for(&self, seq: u64) -> String {
        format!("ev1.{}.{seq}", self.nonce)
    }

    /// 总线上来了一件给外部 Agent 的事：放进来，返回这条流里的序号；关上以后不收（None）。
    fn take(&self, event: &kotone_core::bus::Event) -> Option<u64> {
        let (seq, last) = {
            let mut inner = self.inner.lock().unwrap();
            if inner.closed {
                return None;
            }
            let seq = inner.next_seq;
            inner.next_seq += 1;
            inner.events.push_back(Event {
                seq,
                id: event.id.clone(),
                kind: event.kind.clone(),
                at_unix_ms: event.time_ms,
                game: event.game.clone(),
                match_id: event.match_id.clone(),
                data: event.data.clone(),
                untrusted: event.untrusted,
            });
            while inner.events.len() > self.max {
                inner.events.pop_front();
            }
            let last = inner.close_on.as_deref() == Some(event.kind.as_str());
            inner.closed = last;
            (seq, last)
        };
        self.changed
            .send_replace(if last { seq.saturating_add(1) } else { seq });
        Some(seq)
    }

    /// 关闭：唤醒所有等待者，之后不再发布。
    pub fn close(&self) {
        self.inner.lock().unwrap().closed = true;
        let head = self.head();
        self.changed.send_replace(head.saturating_add(1));
    }

    pub fn is_closed(&self) -> bool {
        self.inner.lock().unwrap().closed
    }

    /// 正在等新事件的长轮询数（测试用：确认长轮询已经在服务端等着，再触发关闭）。
    #[cfg(test)]
    pub(crate) fn waiters(&self) -> usize {
        self.changed.receiver_count()
    }

    /// 当前最后一个序号（没有事件时为 0）。
    pub fn head(&self) -> u64 {
        self.inner.lock().unwrap().next_seq - 1
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 解析游标，返回“已读到的序号”。
    pub fn resolve(&self, cursor: Option<&str>, from: ReadFrom) -> Result<u64, CursorError> {
        let inner = self.inner.lock().unwrap();
        let head = inner.next_seq - 1;
        let oldest = inner
            .events
            .front()
            .map(|e| e.seq)
            .unwrap_or(inner.next_seq);
        let Some(cursor) = cursor else {
            return Ok(match from {
                ReadFrom::Oldest => oldest.saturating_sub(1),
                ReadFrom::Latest => head,
            });
        };
        let parts: Vec<&str> = cursor.split('.').collect();
        if parts.len() != 3 || parts[0] != "ev1" {
            return Err(CursorError::Invalid("游标格式无效".into()));
        }
        let seq: u64 = parts[2]
            .parse()
            .map_err(|_| CursorError::Invalid("游标序号无效".into()))?;
        if parts[1] != self.nonce {
            return Err(CursorError::Stale);
        }
        if seq > head {
            return Err(CursorError::Invalid(
                "游标来自未来（序号大于当前头部）".into(),
            ));
        }
        if seq + 1 < oldest {
            return Err(CursorError::Expired { oldest_seq: oldest });
        }
        Ok(seq)
    }

    /// 这件总线上的事（按总线上的 id）在这条流里的序号；不在（没给外部 Agent、已被回收、关上以后才发的）为 None。
    pub fn seq_of(&self, bus_id: &str) -> Option<u64> {
        let inner = self.inner.lock().unwrap();
        inner
            .events
            .iter()
            .rev()
            .find(|e| e.id == bus_id)
            .map(|e| e.seq)
    }

    /// 读取 `after` 之后、符合过滤的事件（最多 `limit` 条）。返回 JSON 结果。只在锁里复制这一页，放了锁再拼 JSON：
    /// 总线发事件时在它自己的锁里往这里放（[`Bus::tap`]），读的一方不能挡着发的一方。
    pub fn read_after(&self, after: u64, limit: usize, types: &[String]) -> Value {
        let (head, oldest, closed, page, last_scanned, has_more) = {
            let inner = self.inner.lock().unwrap();
            let head = inner.next_seq - 1;
            let oldest = inner
                .events
                .front()
                .map(|e| e.seq)
                .unwrap_or(inner.next_seq);
            let mut page = Vec::new();
            let mut last_scanned = after;
            let mut has_more = false;
            for event in inner.events.iter().filter(|e| e.seq > after) {
                if page.len() >= limit {
                    has_more = true;
                    break;
                }
                last_scanned = event.seq;
                if type_matches(types, &event.kind) {
                    page.push(event.clone());
                }
            }
            (head, oldest, inner.closed, page, last_scanned, has_more)
        };
        // 没有更多匹配事件时，游标推进到头部（跳过不匹配的事件，不重复扫描）
        let next = if has_more { last_scanned } else { head };
        json!({
            "events": page,
            "cursor": self.cursor_for(next),
            "hasMore": has_more,
            "headSeq": head,
            "oldestSeq": oldest,
            "closed": closed,
        })
    }

    /// 等待序号超过 `after` 的事件出现（或关闭），最多 `wait`。返回是否有新事件。
    pub async fn wait_after(&self, after: u64, wait: Duration) -> bool {
        let mut rx = self.changed.subscribe();
        if self.head() > after || self.is_closed() {
            return true;
        }
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            match tokio::time::timeout_at(deadline, rx.changed()).await {
                Ok(Ok(())) => {
                    if self.head() > after || self.is_closed() {
                        return true;
                    }
                }
                _ => return false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::bus::{self, PublishError};
    use kotone_core::catalog::Caller;
    use serde_json::Map;

    /// 一条总线和挂在上面的对外事件流。
    fn attached(max: usize) -> (Arc<EventBus>, Bus) {
        let bus = Bus::default();
        let events = Arc::new(EventBus::new(max));
        events.attach(&bus);
        (events, bus)
    }

    fn publish(bus: &Bus, kind: &str, data: Value) -> Result<bus::Event, PublishError> {
        let mut event = bus::Event::new(kind, Caller::Kotone).at(1);
        event.data = data;
        bus.publish(event)
    }

    #[test]
    fn the_last_event_and_closed_are_seen_together() {
        let (events, bus) = attached(16);
        publish(&bus, "app.started", json!({})).unwrap();
        events.close_on("app.stopping");
        publish(&bus, "app.stopping", Value::Null).unwrap();
        let seq = events.head();
        let read = events.read_after(seq - 1, 10, &[]);
        assert_eq!(read["events"][0]["type"], "app.stopping");
        assert_eq!(read["closed"], true);
        // 关上以后总线上照样发（别的订阅方照收），这条流不再收
        publish(&bus, "user.request", json!({})).unwrap();
        assert_eq!(events.head(), seq);
    }

    /// 筛子（ADR 057 第 2 期）：只留事件目录里标了给外部 Agent 的；id 是总线上的，序号是这条流自己的；游戏事件带着
    /// 游戏和这一局。
    #[test]
    fn only_events_for_external_agents_pass_the_sieve() {
        let mut catalog = kotone_core::catalog::EventCatalog::generic();
        catalog
            .add(kotone_core::catalog::CatalogEntry {
                spec: kotone_core::catalog::EventSpec {
                    kind: "demo.said".into(),
                    label: "说了一句".into(),
                    data: [("text".to_string(), "原话".to_string())].into(),
                    needs: Vec::new(),
                    untrusted: true,
                    external: false,
                    starts_match: false,
                },
                adapter: "demo".into(),
                plugin: Some(("demo".into(), "示例".into())),
                games: vec!["demo".into()],
                off: None,
                version: kotone_core::catalog::FIRST_VERSION,
                external: false,
                triggers: true,
            })
            .unwrap();
        let bus = Bus::default();
        bus.set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
        let events = Arc::new(EventBus::new(16));
        events.attach(&bus);
        let started = bus
            .publish(
                bus::Event::new("game.started", Caller::plugin("game-library"))
                    .in_game("demo")
                    .in_match("demo-1")
                    .at(5),
            )
            .unwrap();
        let mut said = Map::new();
        said.insert("text".into(), json!("别人说的话"));
        bus.publish(
            bus::Event::new("demo.said", Caller::plugin("demo"))
                .in_game("demo")
                .with_data(said),
        )
        .unwrap();
        let read = events.read_after(0, 10, &[]);
        assert_eq!(kinds(&read), ["game.started"]);
        let first = &read["events"][0];
        assert_eq!(first["id"], started.id.as_str());
        assert_eq!(first["seq"], 1);
        assert_eq!(first["atUnixMs"], 5);
        assert_eq!(first["game"], "demo");
        assert_eq!(first["match"], "demo-1");
        assert_eq!(events.head(), 1, "不给外部 Agent 的不占号");
        assert_eq!(events.seq_of(&started.id), Some(1));
        // 不挂了就摘掉
        assert_eq!(bus.taps(), 1);
        drop(events);
        assert_eq!(bus.taps(), 0, "对外事件流没了，总线上不再挂着它");
    }

    fn kinds(v: &Value) -> Vec<String> {
        v["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["type"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn cursors_resume_filter_and_detect_stale_or_expired_positions() {
        let (events, bus) = attached(3);
        assert_eq!(events.resolve(None, ReadFrom::Oldest), Ok(0));
        for kind in [
            "app.started",
            "user.request",
            "hearing.status",
            "user.request",
        ] {
            publish(&bus, kind, json!({})).unwrap();
        }
        // 容量 3：序号 1 已回收
        let all = events.read_after(events.resolve(None, ReadFrom::Oldest).unwrap(), 10, &[]);
        assert_eq!(
            kinds(&all),
            vec!["user.request", "hearing.status", "user.request"]
        );
        assert_eq!(all["oldestSeq"], 2);
        let only = events.read_after(1, 10, &["user.*".into()]);
        assert_eq!(kinds(&only), vec!["user.request", "user.request"]);
        let cursor = only["cursor"].as_str().unwrap().to_string();
        assert_eq!(
            events.resolve(Some(&cursor), ReadFrom::Oldest),
            Ok(4),
            "过滤后游标推进到头部"
        );
        // 分页
        let page = events.read_after(1, 1, &[]);
        assert_eq!(page["hasMore"], true);
        let next = events
            .resolve(page["cursor"].as_str(), ReadFrom::Oldest)
            .unwrap();
        assert_eq!(next, 2);
        // 过期、陈旧、无效、来自未来
        let stale_seq = format!("ev1.{}.0", events.nonce);
        assert_eq!(
            events.resolve(Some(&stale_seq), ReadFrom::Oldest),
            Err(CursorError::Expired { oldest_seq: 2 })
        );
        assert_eq!(
            events.resolve(Some("ev1.000000000000.3"), ReadFrom::Oldest),
            Err(CursorError::Stale)
        );
        assert!(matches!(
            events.resolve(Some("garbage"), ReadFrom::Oldest),
            Err(CursorError::Invalid(_))
        ));
        let future = format!("ev1.{}.99", events.nonce);
        assert!(matches!(
            events.resolve(Some(&future), ReadFrom::Oldest),
            Err(CursorError::Invalid(_))
        ));
        assert_eq!(events.resolve(None, ReadFrom::Latest), Ok(4));
        assert!(type_matches(&["agent.*".into()], "agent.request.claimed"));
        assert!(!type_matches(&["agent.*".into()], "agentx.y"));
    }

    #[tokio::test]
    async fn waiting_wakes_on_publish_and_on_close() {
        let (events, bus) = attached(10);
        let b = events.clone();
        let waiter = tokio::spawn(async move { b.wait_after(0, Duration::from_secs(5)).await });
        tokio::time::sleep(Duration::from_millis(30)).await;
        publish(&bus, "user.request", json!({"text": "hi"})).unwrap();
        assert!(waiter.await.unwrap());
        assert!(
            !events.wait_after(1, Duration::from_millis(30)).await,
            "无新事件时超时返回 false"
        );
        let b = events.clone();
        let waiter = tokio::spawn(async move { b.wait_after(1, Duration::from_secs(5)).await });
        tokio::time::sleep(Duration::from_millis(30)).await;
        events.close();
        assert!(waiter.await.unwrap(), "关闭唤醒等待者");
        publish(&bus, "user.request", json!({})).unwrap();
        assert_eq!(events.head(), 1, "关上以后不收");
    }
}
