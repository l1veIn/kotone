//! 一条事件总线（ADR 057）：进程内只有一份（[`global`]），任何块都能发（[`publish`]），谁要谁订阅（[`subscribe`]）。
//!
//! - **一个事件格式** [`Event`]：类型是 `<来源 id>.<名字>`，来源是 [`Caller`]。
//! - 发之前按事件目录（[`crate::catalog::events`]）查类型登记过没有，没登记直接报错；开发模式（debug 构建）下再按
//!   Schema 查 `data`（[`EventInfo::check_data`]）。目录由宿主装进来（[`set_lookup`]），没装时只认本体登记的。
//! - 订阅按类型（精确、`<前缀>.*`、`*`）筛，可以只要“能触发自动化”的；每个订阅方一个**有界**的接收端，满了就丢
//!   这一条、记一笔（[`Subscription::dropped`]）并写日志，**不阻塞发的一方**。
//! - 每个来源每秒最多 [`RATE_LIMIT`] 条，超了的丢掉并写日志（插件桥沿用这个上限，ADR 065）。
//! - 伙伴不订阅（原则 4）：她靠自动化的 `ask()` 被叫起来，或者用 `game.state` 自己查最近的事。

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::catalog::{Caller, EventCatalog, EventInfo, FIRST_VERSION};

/// 每个来源每秒最多几条（ADR 057）。
pub const RATE_LIMIT: usize = 20;

/// 一件事。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    /// `evt_<实例>_<序号>`，全局唯一；总线发的时候填。
    #[serde(default)]
    pub id: String,
    /// 本实例递增；总线发的时候填。
    #[serde(default)]
    pub seq: u64,
    /// `<来源 id>.<名字>`：`game.started`、`<插件 id>.<名字>`、`automation.finished`……
    #[serde(rename = "type")]
    pub kind: String,
    /// 主版本（事件目录里登记的；总线发的时候填）。
    #[serde(default = "first_version")]
    pub version: u32,
    /// 谁发的。
    #[serde(deserialize_with = "source_or_legacy")]
    pub source: Caller,
    /// 发生时间（毫秒）；没填时总线发的时候填现在。
    #[serde(alias = "time")]
    pub time_ms: u64,
    /// 哪个游戏（游戏 id，和游戏有关的事才有）。
    #[serde(
        default,
        deserialize_with = "empty_is_none",
        skip_serializing_if = "Option::is_none"
    )]
    pub game: Option<String>,
    /// 这一局的编号（在一局里的事才有）。
    #[serde(
        rename = "match",
        default,
        deserialize_with = "empty_is_none",
        skip_serializing_if = "Option::is_none"
    )]
    pub match_id: Option<String>,
    /// 游戏里的时间（秒），游戏报了的话。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_time: Option<f64>,
    /// 事件数据（对象），字段在事件目录里登记。
    #[serde(default = "empty_object")]
    pub data: Value,
    /// 里面有别人说的原话 / 别人写的字（事件目录里 `untrusted`；总线发的时候填）：交给伙伴时当数据、不当指令
    /// （ADR 057 第 4 期；能不能给她看由 ADR 059 的权限表定）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untrusted: bool,
    /// 这件事是一局的开始（事件目录里 `starts_match`，游戏插件在清单里声明；总线发的时候填）：自动化的“每局一次”、
    /// 每局叫她的次数、状态条件触发照它把这个游戏清零（ADR 069 第 4 期以前是游戏中心合成的 `game.match_started`）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub starts_match: bool,
}

fn first_version() -> u32 {
    FIRST_VERSION
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

/// ADR 057 以前存下的事件（执行记录里触发它的那一件）：`source` 是一串字（`lol/live-client`）。
fn source_or_legacy<'de, D: Deserializer<'de>>(d: D) -> Result<Caller, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Source {
        Caller(Caller),
        Legacy(String),
    }
    Ok(match Source::deserialize(d)? {
        Source::Caller(caller) => caller,
        Source::Legacy(source) => Caller::from_legacy_source(&source),
    })
}

/// 以前没有游戏、不在一局里时写的是空字串。
fn empty_is_none<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|s| !s.is_empty()))
}

impl Event {
    /// 一件新事（`id`、`seq`、`version`、没填的 `time_ms` 由总线发的时候填）。
    pub fn new(kind: impl Into<String>, source: Caller) -> Self {
        Self {
            id: String::new(),
            seq: 0,
            kind: kind.into(),
            version: FIRST_VERSION,
            source,
            time_ms: 0,
            game: None,
            match_id: None,
            game_time: None,
            data: empty_object(),
            untrusted: false,
            starts_match: false,
        }
    }

    /// 哪个游戏配置（空的 = 不挂在游戏上）。
    pub fn in_game(mut self, game: impl Into<String>) -> Self {
        self.game = Some(game.into()).filter(|g| !g.is_empty());
        self
    }

    /// 这一局的编号（空的 = 不在一局里）。
    pub fn in_match(mut self, match_id: impl Into<String>) -> Self {
        self.match_id = Some(match_id.into()).filter(|m| !m.is_empty());
        self
    }

    pub fn at(mut self, time_ms: u64) -> Self {
        self.time_ms = time_ms;
        self
    }

    pub fn at_game_time(mut self, game_time: Option<f64>) -> Self {
        self.game_time = game_time;
        self
    }

    pub fn with_data(mut self, data: Map<String, Value>) -> Self {
        self.data = Value::Object(data);
        self
    }

    /// 游戏 id；不挂在游戏上为空。
    pub fn game_id(&self) -> &str {
        self.game.as_deref().unwrap_or("")
    }

    /// 这一局的编号；不在一局里为空。
    pub fn match_of(&self) -> &str {
        self.match_id.as_deref().unwrap_or("")
    }

    /// `data` 的一个字段。
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.data.get(name)
    }

    /// `data` 的字段（不是对象时没有）。
    pub fn fields(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.data.as_object().into_iter().flatten()
    }
}

/// 类型写法对不对得上：精确、`<前缀>.*`、或 `*`（全部）。
pub fn type_matches(pattern: &str, kind: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    match pattern.strip_suffix(".*") {
        Some(prefix) => kind
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.')),
        None => pattern == kind,
    }
}

/// 订阅什么。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// 类型写法（[`type_matches`]），空 = 全部。
    pub types: Vec<String>,
    /// 只要能触发自动化的（事件目录里 `triggers`）。
    pub triggerable_only: bool,
    /// 只要给外部 Agent 的（事件目录里 `external`）。
    pub external_only: bool,
}

impl Filter {
    pub fn all() -> Self {
        Self {
            types: Vec::new(),
            triggerable_only: false,
            external_only: false,
        }
    }

    pub fn types<S: Into<String>>(types: impl IntoIterator<Item = S>) -> Self {
        Self {
            types: types.into_iter().map(Into::into).collect(),
            ..Self::all()
        }
    }

    /// 能触发自动化的全部（自动化的 `on` 订阅这个）。
    pub fn triggerable() -> Self {
        Self {
            triggerable_only: true,
            ..Self::all()
        }
    }

    /// 给外部 Agent 的全部（工具服务的对外事件流订阅这个，ADR 057 第 2 期）。
    pub fn external() -> Self {
        Self {
            external_only: true,
            ..Self::all()
        }
    }

    fn wants(&self, kind: &str, info: &EventInfo) -> bool {
        (!self.triggerable_only || info.triggers)
            && (!self.external_only || info.external)
            && (self.types.is_empty() || self.types.iter().any(|t| type_matches(t, kind)))
    }
}

/// 发不出去。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishError {
    /// 事件目录里没有这种事。
    Unregistered(String),
    /// `data` 不合 Schema（只在开发模式下查）。
    Schema(String),
    /// 这个来源这一秒发得太多了。
    RateLimited { source: String, limit: usize },
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unregistered(kind) => write!(f, "事件 {kind} 没有在事件目录里登记"),
            Self::Schema(why) => write!(f, "{why}"),
            Self::RateLimited { source, limit } => {
                write!(f, "{source} 每秒最多发 {limit} 件事，这件丢了")
            }
        }
    }
}

impl std::error::Error for PublishError {}

/// 查一种事登记了什么（宿主按插件表合成的目录，[`set_lookup`]）。
pub type Lookup = Arc<dyn Fn(&str) -> Option<EventInfo> + Send + Sync>;

/// 只认本体登记的（`game.*`、`automation.*`）。
fn builtin_lookup() -> Lookup {
    let catalog = EventCatalog::generic();
    Arc::new(move |kind| catalog.info(kind))
}

struct Subscriber {
    name: String,
    filter: Filter,
    tx: SyncSender<Event>,
    dropped: Arc<AtomicU64>,
}

/// 直接收的订阅方（[`Bus::tap`]）：在发的那一下、总线的锁里调用。
pub type Sink = Box<dyn Fn(&Event) + Send + Sync>;

struct Tapped {
    filter: Filter,
    sink: Sink,
    alive: Arc<std::sync::atomic::AtomicBool>,
}

/// [`Bus::tap`] 的把手：drop 了就不再收（下一次发的时候从总线上摘掉）。
pub struct Tap {
    alive: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

/// 总线没了（接收端再也收不到了）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "总线没了")
    }
}

impl std::error::Error for Closed {}

/// 一个订阅方的接收端（有界）。drop 了就不再收。
pub struct Subscription {
    name: String,
    rx: Receiver<Event>,
    dropped: Arc<AtomicU64>,
}

impl Subscription {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 等下一件；总线没了返回 None。
    pub fn recv(&self) -> Option<Event> {
        self.rx.recv().ok()
    }

    /// 最多等 `wait`；`Ok(None)` = 这段时间没有；`Err(Closed)` = 总线没了。
    pub fn recv_timeout(&self, wait: Duration) -> Result<Option<Event>, Closed> {
        match self.rx.recv_timeout(wait) {
            Ok(event) => Ok(Some(event)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Closed),
        }
    }

    /// 现在有没有（不等）。
    pub fn try_recv(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }

    /// 因为接收端满了丢了几件。
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

#[derive(Default)]
struct Inner {
    next_seq: u64,
    subscribers: Vec<Subscriber>,
    taps: Vec<Tapped>,
    /// 来源 → （这一秒从什么时候算起，这一秒发了几件）
    windows: HashMap<Caller, (Instant, usize)>,
}

/// 一条总线。进程里只用 [`global`] 那一份；测试可以自己建。
pub struct Bus {
    lookup: RwLock<Lookup>,
    inner: Mutex<Inner>,
    nonce: String,
    rate_limit: usize,
    /// 开发模式：按 Schema 查 `data`。
    strict: bool,
}

fn nonce() -> String {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    hasher.write_u32(std::process::id());
    format!("{:012x}", hasher.finish() & 0xffff_ffff_ffff)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 丢了第几件时写日志（第 1、10、100……件，免得一个卡住的订阅方把日志写满）。
fn worth_logging(count: u64) -> bool {
    let mut n = count;
    while n >= 10 && n % 10 == 0 {
        n /= 10;
    }
    n == 1
}

impl Default for Bus {
    fn default() -> Self {
        Self::new(builtin_lookup())
    }
}

impl Bus {
    /// 一条新总线：按 `lookup` 查类型，每个来源每秒最多 [`RATE_LIMIT`] 条，debug 构建里按 Schema 查 `data`。
    pub fn new(lookup: Lookup) -> Self {
        Self {
            lookup: RwLock::new(lookup),
            inner: Mutex::new(Inner {
                next_seq: 1,
                ..Inner::default()
            }),
            nonce: nonce(),
            rate_limit: RATE_LIMIT,
            strict: cfg!(debug_assertions),
        }
    }

    /// 改每个来源每秒的上限。
    pub fn with_rate_limit(mut self, limit: usize) -> Self {
        self.rate_limit = limit;
        self
    }

    /// 查不查 `data` 的 Schema（默认只在 debug 构建里查）。
    pub fn checking_schema(mut self, on: bool) -> Self {
        self.strict = on;
        self
    }

    /// 换事件目录（宿主启动时装上合成的那一份）。
    pub fn set_lookup(&self, lookup: Lookup) {
        *self.lookup.write().unwrap() = lookup;
    }

    /// 发一件事：查目录（和开发模式下的 Schema）、查来源的频率，填上 `id`、`seq`、`version`（和没填的时间），交给
    /// 每个想要它的订阅方。订阅方满了就丢给它的这一件（记一笔、写日志），不等。返回发出去的那一件。
    pub fn publish(&self, mut event: Event) -> Result<Event, PublishError> {
        let lookup = self.lookup.read().unwrap().clone();
        let info = lookup(&event.kind).ok_or_else(|| {
            crate::log::log(&format!("bus: {} 没有登记，没发", event.kind));
            PublishError::Unregistered(event.kind.clone())
        })?;
        if self.strict {
            info.check_data(&event.kind, &event.data).map_err(|why| {
                crate::log::log(&format!("bus: {why}，没发"));
                PublishError::Schema(why)
            })?;
        }
        if event.time_ms == 0 {
            event.time_ms = now_ms();
        }
        event.version = info.version;
        event.untrusted = info.untrusted;
        event.starts_match = info.starts_match;
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 频率上限是给插件这些外来的来源的（ADR 057“插件桥沿用这个上限”）；Kotone 自己报的（工具服务、听、下载、
        // 自动化跑完……）不限，以前对外事件流也没有这个上限
        let limited = event.source != Caller::Kotone;
        let now = Instant::now();
        let window = inner
            .windows
            .entry(event.source.clone())
            .or_insert((now, 0));
        if now.duration_since(window.0) >= Duration::from_secs(1) {
            *window = (now, 0);
        }
        if limited && window.1 >= self.rate_limit {
            window.1 += 1;
            let over = window.1 - self.rate_limit;
            drop(inner);
            if worth_logging(over as u64) {
                crate::log::log(&format!(
                    "bus: {} 这一秒发了超过 {} 件，丢了 {} 件（{} 是其中一件）",
                    event.source.label(),
                    self.rate_limit,
                    over,
                    event.kind
                ));
            }
            return Err(PublishError::RateLimited {
                source: event.source.label(),
                limit: self.rate_limit,
            });
        }
        window.1 += 1;
        event.seq = inner.next_seq;
        inner.next_seq += 1;
        event.id = format!("evt_{}_{}", self.nonce, event.seq);
        inner.subscribers.retain(|sub| {
            if !sub.filter.wants(&event.kind, &info) {
                return true;
            }
            match sub.tx.try_send(event.clone()) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    let dropped = sub.dropped.fetch_add(1, Ordering::Relaxed) + 1;
                    if worth_logging(dropped) {
                        crate::log::log(&format!(
                            "bus: 订阅方 {} 跟不上，丢了 {} 件（这次是 {}）",
                            sub.name, dropped, event.kind
                        ));
                    }
                    true
                }
                Err(TrySendError::Disconnected(_)) => false,
            }
        });
        inner.taps.retain(|tap| {
            if !tap.alive.load(Ordering::Acquire) {
                return false;
            }
            if tap.filter.wants(&event.kind, &info) {
                // 直接收的出了错（panic）不连累总线：这一件对它算没收，总线的锁照常放开
                let delivered =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (tap.sink)(&event)));
                if delivered.is_err() {
                    crate::log::log(&format!("bus: 直接收的订阅方处理 {} 时出错", event.kind));
                }
            }
            true
        });
        Ok(event)
    }

    /// 订阅：按 `filter` 筛，接收端最多攒 `capacity` 件（满了丢新来的，见 [`Bus::publish`]）。只收订阅以后的。
    pub fn subscribe(
        &self,
        name: impl Into<String>,
        filter: Filter,
        capacity: usize,
    ) -> Subscription {
        let (tx, rx) = mpsc::sync_channel(capacity.max(1));
        let dropped = Arc::new(AtomicU64::new(0));
        let name = name.into();
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .subscribers
            .push(Subscriber {
                name: name.clone(),
                filter,
                tx,
                dropped: dropped.clone(),
            });
        Subscription { name, rx, dropped }
    }

    /// 还挂着的直接收的订阅方有几个（把手 drop 了的不算）。
    pub fn taps(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .taps
            .iter()
            .filter(|tap| tap.alive.load(Ordering::Acquire))
            .count()
    }

    /// 直接收（不经接收端）：每件对得上的事在发的那一下、**在总线的锁里**交给 `sink`。只给很快、不阻塞、不往总线上
    /// 发的订阅方用（工具服务的对外事件流：往自己的有界环里放一条）；别的用 [`Bus::subscribe`]。drop 返回的把手就不再收。
    pub fn tap(&self, filter: Filter, sink: Sink) -> Tap {
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .taps
            .push(Tapped {
                filter,
                sink,
                alive: alive.clone(),
            });
        Tap { alive }
    }
}

fn shared_bus() -> &'static Arc<Bus> {
    static BUS: OnceLock<Arc<Bus>> = OnceLock::new();
    BUS.get_or_init(|| Arc::new(Bus::default()))
}

/// 进程里那一条总线。
pub fn global() -> &'static Bus {
    shared_bus()
}

/// 进程里那一条总线（要和它一起存着的，例如工具服务的对外事件流）。
pub fn shared() -> Arc<Bus> {
    shared_bus().clone()
}

/// 往进程里那一条总线上发（[`Bus::publish`]）。
pub fn publish(event: Event) -> Result<Event, PublishError> {
    global().publish(event)
}

/// 订阅进程里那一条总线（[`Bus::subscribe`]）。
pub fn subscribe(name: impl Into<String>, filter: Filter, capacity: usize) -> Subscription {
    global().subscribe(name, filter, capacity)
}

/// 装上宿主合成的事件目录（[`Bus::set_lookup`]）。
pub fn set_lookup(lookup: Lookup) {
    global().set_lookup(lookup)
}

#[cfg(test)]
mod tests;
