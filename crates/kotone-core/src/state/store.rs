//! 共享世界状态表本身（ADR 075）：[`StateStore`]。
//!
//! - **命名空间隔离**：写的时候带上是谁（[`Owner`]），只能写自己的命名空间（[`Owner::may_write`]）。`clear` 是宿主的事
//!   （插件停了、崩了、数据源不可用时宿主清，第 2 期接），不分拥有者。
//! - **只收结构化 JSON**：快照的顶层是一个 JSON 对象，序列化后不超过 [`MAX_BYTES`]（256 KB）；图片、声音走产物 id，不进表。
//! - **读零延迟**：[`StateStore::get`] 永远是最新写进来的那份（不跨进程、不调插件）。
//! - **帧和节流**：每次真的变了（和现在的不一样）算一次变化，版本号加一。有人订阅这个命名空间时，变化以“帧”的形式送给
//!   订阅方（[`Change`]）：每个命名空间每秒最多 [`MAX_FRAMES_PER_SEC`] 帧，超了的不马上送，等下一个空档把**最新的那份**送
//!   一帧（中间的合并掉，最新态不丢）。清空不节流、马上送。**没人订阅时不记帧、不建通知、不起线程**（零开销）。
//! - **不上事件总线**：这里不碰 [`crate::bus`]，订阅方各自一个有界的接收端，不阻塞写的一方。接收端满了：这一帧合并掉
//!   （记一笔），给这个订阅方记“这个命名空间落后了”；它腾出位置（取走一帧）时补发一帧**最新的快照**（中间漏掉过清空的，
//!   先补一帧清空），最新态不丢。
//! - 等空档的帧由一个送帧线程到点送（一张表一个，只在有帧在等时才有）；新来的帧比线程正在等的更早到点时叫醒它。
//! - 一个命名空间的读-改-写在一把锁里（[`StateStore::update`]）：第 2 期插件桥在里面查“这个连接还算不算数”、按清单
//!   `[state]` 的 Schema 查，停 / 崩以后在路上的写不会把命名空间写回来。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, Weak};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::schema::NamespaceSchema;
use super::{valid_namespace, Owner};

/// 单个命名空间的快照最多多大（序列化成 JSON 的字节数）。
pub const MAX_BYTES: usize = 256 * 1024;

/// 每个命名空间每秒最多送几帧。
pub const MAX_FRAMES_PER_SEC: usize = 10;

/// 节流的窗口。
const WINDOW: Duration = Duration::from_secs(1);

/// 上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// 单个命名空间的快照最多多少字节。
    pub max_bytes: usize,
    /// 每个命名空间每秒最多几帧。
    pub frames_per_sec: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: MAX_BYTES,
            frames_per_sec: MAX_FRAMES_PER_SEC,
        }
    }
}

/// 写不进去的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    /// 命名空间的名字不对（[`valid_namespace`]）。
    BadNamespace(String),
    /// 写了别人的命名空间。
    NotYours { namespace: String, owner: String },
    /// 快照（或 patch）不是一个 JSON 对象。
    NotObject,
    /// 太大了。
    TooLarge { size: usize, max: usize },
    /// 路径写得不对。
    BadPath(String),
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateError::BadNamespace(ns) => write!(
                f,
                "命名空间 {ns:?} 不对：只能是 kotone 或插件 id（小写字母、数字、连字符，最长 {} 个字）",
                super::MAX_NAMESPACE_LEN
            ),
            StateError::NotYours { namespace, owner } => {
                write!(f, "{owner} 不能写命名空间 {namespace}：只能写自己的")
            }
            StateError::NotObject => write!(f, "状态要是一个 JSON 对象"),
            StateError::TooLarge { size, max } => {
                write!(f, "状态 {size} 字节，超过了上限 {max} 字节")
            }
            StateError::BadPath(path) => write!(
                f,
                "路径 {path:?} 不对：用点分开的字段名，数组用下标（例如 me.gold、players.0.name）"
            ),
        }
    }
}

impl std::error::Error for StateError {}

/// [`StateStore::update`] 的错：表这边拒的，或者调用方自己在锁里拒的（第 2 期：连接作废了、不合清单的 Schema）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError<E> {
    State(StateError),
    Rejected(E),
}

impl<E: std::fmt::Display> std::fmt::Display for UpdateError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::State(e) => e.fmt(f),
            UpdateError::Rejected(e) => e.fmt(f),
        }
    }
}

impl<E: std::fmt::Debug + std::fmt::Display> std::error::Error for UpdateError<E> {}

impl From<UpdateError<Infallible>> for StateError {
    fn from(e: UpdateError<Infallible>) -> Self {
        match e {
            UpdateError::State(e) => e,
            UpdateError::Rejected(never) => match never {},
        }
    }
}

/// 这一帧怎么样了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    /// 没人订阅这个命名空间：不记帧。
    Unwatched,
    /// 马上送给订阅方了。
    Sent,
    /// 这一秒的帧用完了：下一个空档送最新的那份。
    Deferred,
}

/// 写的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// 和现在的一样：版本号不变、不送帧（只记一下写的时间）。
    Unchanged,
    /// 变了。
    Changed { version: u64, frame: Frame },
}

/// 一个命名空间现在的样子。
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub value: Arc<Value>,
    /// 变了几次（清空也算一次）。
    pub version: u64,
    /// 最后一次写的时间（Unix 毫秒；写了一样的也算）。
    pub updated_at_ms: u64,
}

/// 送给订阅方的一帧。
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub namespace: String,
    pub version: u64,
    pub kind: ChangeKind,
    /// 这一帧的快照（清空时是 None）。
    pub value: Option<Arc<Value>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    /// 更新了（put / patch，节流后的最新那份）。
    Updated,
    /// 清空了（插件停了、崩了、数据源不可用）。
    Cleared,
}

/// 一个订阅方的接收端（有界）。drop 了就不再收（下一次送帧时摘掉）。每取走一帧，给这个订阅方补发它落后了的命名空间的最新快照。
pub struct StateSubscription {
    name: String,
    id: u64,
    rx: Receiver<Option<Change>>,
    dropped: Arc<AtomicU64>,
    store: Weak<Inner>,
}

/// 订阅方不要了（接收端 drop）：马上摘掉（ADR 075 第 3 期：`on.when` 换订阅、全关掉时，没人订阅的命名空间立刻回到“连帧都
/// 不记”的零开销，不等下一次送帧时才发现）。
impl Drop for StateSubscription {
    fn drop(&mut self) {
        let Some(inner) = self.store.upgrade() else {
            return;
        };
        let mut data = inner.data.lock().unwrap_or_else(|p| p.into_inner());
        data.subscribers.retain(|s| s.id != self.id);
    }
}

impl StateSubscription {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 现在有没有（不等；叫醒的信号跳过）。
    pub fn try_recv(&self) -> Option<Change> {
        loop {
            match self.poll() {
                Poll::Frame(change) => return Some(change),
                Poll::Woken => continue,
                Poll::Empty => return None,
            }
        }
    }

    /// 最多等 `wait`；表没了、被叫醒（[`StateWaker::wake`]）也返回 None。
    pub fn recv_timeout(&self, wait: Duration) -> Option<Change> {
        match self.poll() {
            Poll::Frame(change) => return Some(change),
            Poll::Woken => return None,
            Poll::Empty => {}
        }
        match self.rx.recv_timeout(wait).ok()? {
            Some(change) => {
                self.catch_up();
                Some(change)
            }
            None => None,
        }
    }

    /// 取一样（不等）：先看攒着的，没有就补上落后了的再看一次。
    fn poll(&self) -> Poll {
        match self.rx.try_recv() {
            Ok(Some(change)) => {
                self.catch_up();
                return Poll::Frame(change);
            }
            Ok(None) => return Poll::Woken,
            Err(_) => {}
        }
        self.catch_up();
        match self.rx.try_recv() {
            Ok(Some(change)) => Poll::Frame(change),
            Ok(None) => Poll::Woken,
            Err(_) => Poll::Empty,
        }
    }

    /// 叫醒正在 [`Self::recv_timeout`] 里等着的那一方（ADR 075 第 3 期审查：自动化存了一条新的 `on.when`，等帧的线程马上醒来
    /// 对表，不等下一帧或到点）。订阅已经被摘掉（表没了）时是 None。
    pub fn waker(&self) -> Option<StateWaker> {
        let inner = self.store.upgrade()?;
        let data = inner.data.lock().unwrap_or_else(|p| p.into_inner());
        data.subscribers
            .iter()
            .find(|s| s.id == self.id)
            .map(|s| StateWaker { tx: s.tx.clone() })
    }

    /// 因为接收端满了合并掉了几帧（之后补发了最新的那份）。
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// 接收端有空位了：把落后了的命名空间的最新快照补上。
    fn catch_up(&self) {
        let Some(inner) = self.store.upgrade() else {
            return;
        };
        let store = StateStore { inner };
        let mut data = store.lock();
        let Data {
            spaces,
            subscribers,
            ..
        } = &mut *data;
        let Some(sub) = subscribers.iter_mut().find(|s| s.id == self.id) else {
            return;
        };
        let behind: Vec<String> = sub.behind.keys().cloned().collect();
        for namespace in behind {
            match spaces.get(&namespace) {
                // 有一帧在等空档：送帧线程到点送（照样补到这个订阅方）
                Some(space) if space.sent < space.version => {}
                Some(space) => {
                    let latest = latest(&namespace, space);
                    if catch_up(sub, &latest) == Offer::Gone {
                        return;
                    }
                }
                None => {
                    sub.behind.remove(&namespace);
                }
            }
        }
    }
}

enum Poll {
    Frame(Change),
    Woken,
    Empty,
}

/// 叫醒一个订阅方（[`StateSubscription::waker`]）：在 [`StateSubscription::recv_timeout`] 里等着的马上返回 None。接收端满着时
/// 不用叫（它本来就不会等）。
#[derive(Clone)]
pub struct StateWaker {
    tx: SyncSender<Option<Change>>,
}

impl StateWaker {
    pub fn wake(&self) {
        let _ = self.tx.try_send(None);
    }
}

impl std::fmt::Debug for StateWaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StateWaker")
    }
}

/// 一个订阅方落后了的命名空间：中间漏掉过清空的话记着那一次清空的版本（补的时候先补清空）。
#[derive(Debug, Clone, Copy, Default)]
struct Behind {
    cleared: Option<u64>,
}

struct Subscriber {
    id: u64,
    /// None = 全部命名空间。
    namespaces: Option<BTreeSet<String>>,
    tx: SyncSender<Option<Change>>,
    dropped: Arc<AtomicU64>,
    /// 接收端满了没送到的命名空间（腾出位置时补发最新的）。
    behind: BTreeMap<String, Behind>,
}

impl Subscriber {
    fn wants(&self, namespace: &str) -> bool {
        self.namespaces
            .as_ref()
            .map_or(true, |set| set.contains(namespace))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offer {
    Sent,
    Full,
    Gone,
}

fn try_send(sub: &Subscriber, change: &Change) -> Offer {
    match sub.tx.try_send(Some(change.clone())) {
        Ok(()) => Offer::Sent,
        Err(TrySendError::Full(_)) => Offer::Full,
        Err(TrySendError::Disconnected(_)) => Offer::Gone,
    }
}

/// 一个命名空间现在的样子当一帧（补发用）。
fn latest(namespace: &str, space: &Space) -> Change {
    Change {
        namespace: namespace.to_string(),
        version: space.version,
        kind: if space.value.is_some() {
            ChangeKind::Updated
        } else {
            ChangeKind::Cleared
        },
        value: space.value.clone(),
    }
}

/// 给落后了的订阅方补：漏掉过清空、现在又有东西了，先补那一次清空；再补 `latest`。送到了就不再落后。
fn catch_up(sub: &mut Subscriber, latest: &Change) -> Offer {
    let Some(behind) = sub.behind.get(&latest.namespace).copied() else {
        return Offer::Sent;
    };
    if let (Some(version), ChangeKind::Updated) = (behind.cleared, latest.kind) {
        let cleared = Change {
            namespace: latest.namespace.clone(),
            version,
            kind: ChangeKind::Cleared,
            value: None,
        };
        match try_send(sub, &cleared) {
            Offer::Sent => {
                if let Some(b) = sub.behind.get_mut(&latest.namespace) {
                    b.cleared = None;
                }
            }
            other => return other,
        }
    }
    let offered = try_send(sub, latest);
    if offered == Offer::Sent {
        sub.behind.remove(&latest.namespace);
    }
    offered
}

#[derive(Default)]
struct Space {
    value: Option<Arc<Value>>,
    version: u64,
    updated_at_ms: u64,
    /// 送到订阅方的最后一个版本（比 `version` 小 = 有一帧在等空档）。
    sent: u64,
    /// 最近一秒里送出去的帧的时间。
    frames: VecDeque<Instant>,
}

#[derive(Default)]
struct Data {
    spaces: BTreeMap<String, Space>,
    subscribers: Vec<Subscriber>,
    /// 等空档送帧的线程在不在跑。
    flusher: bool,
    /// 送帧线程正在等到什么时候（新来的帧更早到点时叫醒它）。
    flusher_due: Option<Instant>,
    /// 下一个订阅方的编号。
    next_id: u64,
}

pub(super) type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;
/// 起送帧线程的办法（测试换成起不来的）。
pub(super) type Spawner = fn(Weak<Inner>) -> std::io::Result<()>;

pub(super) struct Inner {
    limits: Limits,
    clock: Clock,
    /// 有帧在等空档时自己起一个线程到点送（测试用假时钟时关掉，改调 [`StateStore::flush`]）。
    auto_flush: bool,
    /// 起送帧线程（测试换成起不来的）。
    spawner: Spawner,
    data: Mutex<Data>,
    /// 叫醒送帧线程（和 `data` 同一把锁）。
    wake: Condvar,
    schemas: RwLock<BTreeMap<String, NamespaceSchema>>,
}

/// 共享世界状态表。克隆是同一张表的另一个把手。
#[derive(Clone)]
pub struct StateStore {
    inner: Arc<Inner>,
}

impl Default for StateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for StateStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StateStore")
            .field("limits", &self.inner.limits)
            .finish_non_exhaustive()
    }
}

impl StateStore {
    /// 一张新表：默认上限，真时钟。进程里用 [`super::global`] 那一张。
    pub fn new() -> Self {
        Self::build(Limits::default(), Arc::new(Instant::now), true)
    }

    /// 改上限。
    pub fn with_limits(limits: Limits) -> Self {
        Self::build(limits, Arc::new(Instant::now), true)
    }

    /// 用给定的时钟（测试）：不自己起线程送等空档的帧，到点由调用方调 [`StateStore::flush`]。
    pub fn with_clock(limits: Limits, clock: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        Self::build(limits, Arc::new(clock), false)
    }

    fn build(limits: Limits, clock: Clock, auto_flush: bool) -> Self {
        Self::with_spawner(limits, clock, auto_flush, spawn_flusher)
    }

    pub(super) fn with_spawner(
        limits: Limits,
        clock: Clock,
        auto_flush: bool,
        spawner: Spawner,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                limits,
                clock,
                auto_flush,
                spawner,
                data: Mutex::new(Data::default()),
                wake: Condvar::new(),
                schemas: RwLock::new(BTreeMap::new()),
            }),
        }
    }

    pub fn limits(&self) -> Limits {
        self.inner.limits
    }

    // ---------------------------------------------------------------- 写

    /// 整块覆盖（`state.put`）。
    pub fn put(&self, owner: &Owner, namespace: &str, value: Value) -> Result<Written, StateError> {
        Ok(self.update(owner, namespace, |_| Ok::<_, Infallible>(value))?)
    }

    /// 合并进现在的（`state.patch`，JSON Merge Patch，RFC 7386）：`patch` 要是对象，对象逐层合并，值是 null 的键删掉。
    /// 现在没有的从空对象开始合。
    pub fn patch(
        &self,
        owner: &Owner,
        namespace: &str,
        patch: &Value,
    ) -> Result<Written, StateError> {
        if !patch.is_object() {
            return Err(StateError::NotObject);
        }
        Ok(self.update(owner, namespace, |current| {
            let mut next = current
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            merge_patch(&mut next, patch);
            Ok::<_, Infallible>(next)
        })?)
    }

    /// 一把锁里读-改-写：`f` 拿到现在的快照（没有是 None），返回新的一份，或者拒绝的原因（[`UpdateError::Rejected`]）。
    /// 新的一份照样要是对象、不超过上限；和现在的一样时不算变化（[`Written::Unchanged`]）。
    pub fn update<E>(
        &self,
        owner: &Owner,
        namespace: &str,
        f: impl FnOnce(Option<&Value>) -> Result<Value, E>,
    ) -> Result<Written, UpdateError<E>> {
        check_namespace(namespace).map_err(UpdateError::State)?;
        if !owner.may_write(namespace) {
            return Err(UpdateError::State(StateError::NotYours {
                namespace: namespace.to_string(),
                owner: owner.label(),
            }));
        }
        let now_ms = crate::clock::now_ms();
        let mut data = self.lock();
        let current = data.spaces.get(namespace).and_then(|s| s.value.clone());
        let next = f(current.as_deref()).map_err(UpdateError::Rejected)?;
        if !next.is_object() {
            return Err(UpdateError::State(StateError::NotObject));
        }
        let size = serde_json::to_vec(&next).map_or(usize::MAX, |b| b.len());
        if size > self.inner.limits.max_bytes {
            return Err(UpdateError::State(StateError::TooLarge {
                size,
                max: self.inner.limits.max_bytes,
            }));
        }
        let space = data.spaces.entry(namespace.to_string()).or_default();
        space.updated_at_ms = now_ms;
        if current.as_deref() == Some(&next) {
            return Ok(Written::Unchanged);
        }
        space.value = Some(Arc::new(next));
        space.version += 1;
        let version = space.version;
        let frame = self.frame(&mut data, namespace);
        Ok(Written::Changed { version, frame })
    }

    /// 清空一个命名空间（宿主的事：插件停了、崩了、出错了、数据源不可用）。马上给订阅方送一帧 [`ChangeKind::Cleared`]
    /// （不节流），等空档的帧作废。返回之前有没有东西。
    pub fn clear(&self, namespace: &str) -> bool {
        let mut data = self.lock();
        let Some(space) = data.spaces.get_mut(namespace) else {
            return false;
        };
        if space.value.take().is_none() {
            return false;
        }
        space.version += 1;
        space.sent = space.version;
        space.updated_at_ms = crate::clock::now_ms();
        let change = Change {
            namespace: namespace.to_string(),
            version: space.version,
            kind: ChangeKind::Cleared,
            value: None,
        };
        send(&mut data.subscribers, &change);
        true
    }

    // ---------------------------------------------------------------- 读

    /// 读一个命名空间（`path` 是点分路径，数组用下标：`me.gold`、`players.0.name`；键里有点的写成带引号的方括号：
    /// `watches["farm.ripe"].status`，见 [`parse_path`]；None = 整份）。没有这个命名空间、
    /// 清空了、路径上没有这个字段都是 `Ok(None)`。
    pub fn get(&self, namespace: &str, path: Option<&str>) -> Result<Option<Value>, StateError> {
        check_namespace(namespace)?;
        let segments = match path {
            Some(path) => parse_path(path)?,
            None => Vec::new(),
        };
        self.get_at(namespace, &segments)
    }

    /// [`StateStore::get`]，路径已经拆好了（[`parse_path`] / [`split_path`] 拆出来的段）。自动化里的 `state(...)`（ADR 075
    /// 第 3 期）用它：`state("farm.me.gold")` 拆成命名空间 `farm` 和 `["me", "gold"]`。
    pub fn get_at(
        &self,
        namespace: &str,
        segments: &[String],
    ) -> Result<Option<Value>, StateError> {
        check_namespace(namespace)?;
        let data = self.lock();
        let Some(value) = data.spaces.get(namespace).and_then(|s| s.value.as_ref()) else {
            return Ok(None);
        };
        Ok(pick(value, segments).cloned())
    }

    /// 一个命名空间现在的快照（带版本号和写的时间；没有、清空了是 None）。
    pub fn snapshot(&self, namespace: &str) -> Option<Snapshot> {
        let data = self.lock();
        let space = data.spaces.get(namespace)?;
        Some(Snapshot {
            value: space.value.clone()?,
            version: space.version,
            updated_at_ms: space.updated_at_ms,
        })
    }

    /// 现在有东西的命名空间（按名字排）。
    pub fn namespaces(&self) -> Vec<String> {
        self.lock()
            .spaces
            .iter()
            .filter(|(_, s)| s.value.is_some())
            .map(|(ns, _)| ns.clone())
            .collect()
    }

    // ---------------------------------------------------------------- 订阅

    /// 订阅这些命名空间的变化（`namespaces` 空 = 全部）：一个有界的接收端，最多攒 `capacity` 帧，不阻塞写的一方。满了：
    /// 新来的那帧合并掉（[`StateSubscription::dropped`] 记一笔），这个命名空间记成落后了，订阅方取走一帧腾出位置时补发最新的
    /// 快照（漏掉过清空的先补一帧清空）——最新态不丢。只在订阅以后的变化才送（订阅时现在的样子用 [`StateStore::snapshot`] 读）。
    pub fn subscribe(
        &self,
        name: impl Into<String>,
        namespaces: &[&str],
        capacity: usize,
    ) -> StateSubscription {
        let (tx, rx) = mpsc::sync_channel(capacity.max(1));
        let dropped = Arc::new(AtomicU64::new(0));
        let namespaces =
            (!namespaces.is_empty()).then(|| namespaces.iter().map(|ns| ns.to_string()).collect());
        let mut data = self.lock();
        data.next_id += 1;
        let id = data.next_id;
        data.subscribers.push(Subscriber {
            id,
            namespaces,
            tx,
            dropped: dropped.clone(),
            behind: BTreeMap::new(),
        });
        StateSubscription {
            name: name.into(),
            id,
            rx,
            dropped,
            store: Arc::downgrade(&self.inner),
        }
    }

    /// 还挂着几个订阅方（接收端 drop 时就摘掉）。
    pub fn subscribers(&self) -> usize {
        self.lock().subscribers.len()
    }

    /// 把到了空档的帧送出去（每个有帧在等的命名空间送最新的那份）。返回还在等的最早什么时候到点（没有在等的是 None）。
    /// 真时钟的表自己起线程调它；假时钟的表由调用方调。
    pub fn flush(&self) -> Option<Instant> {
        let mut data = self.lock();
        self.flush_locked(&mut data)
    }

    fn flush_locked(&self, data: &mut Data) -> Option<Instant> {
        let now = (self.inner.clock)();
        let limit = self.inner.limits.frames_per_sec.max(1);
        let mut next: Option<Instant> = None;
        let names: Vec<String> = data
            .spaces
            .iter()
            .filter(|(_, s)| s.sent < s.version)
            .map(|(ns, _)| ns.clone())
            .collect();
        for namespace in names {
            if !data.subscribers.iter().any(|s| s.wants(&namespace)) {
                // 没人要了：不送
                if let Some(space) = data.spaces.get_mut(&namespace) {
                    space.sent = space.version;
                }
                continue;
            }
            let Data {
                spaces,
                subscribers,
                ..
            } = &mut *data;
            let Some(space) = spaces.get_mut(&namespace) else {
                continue;
            };
            prune(&mut space.frames, now);
            if space.frames.len() < limit {
                space.frames.push_back(now);
                space.sent = space.version;
                let change = Change {
                    namespace: namespace.clone(),
                    version: space.version,
                    kind: ChangeKind::Updated,
                    value: space.value.clone(),
                };
                send(subscribers, &change);
            } else if let Some(first) = space.frames.front() {
                let due = *first + WINDOW;
                next = Some(next.map_or(due, |n| n.min(due)));
            }
        }
        next
    }

    // ---------------------------------------------------------------- 字段说明

    /// 登记一个命名空间的字段说明（拥有者要对得上：`kotone` 是地基的，别的是同名插件的）。再登记一次换成新的。
    pub fn register_schema(&self, schema: NamespaceSchema) -> Result<(), StateError> {
        check_namespace(&schema.namespace)?;
        if !schema.schema.is_object() {
            return Err(StateError::NotObject);
        }
        if !schema.owner.may_write(&schema.namespace) {
            return Err(StateError::NotYours {
                namespace: schema.namespace.clone(),
                owner: schema.owner.label(),
            });
        }
        self.inner
            .schemas
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(schema.namespace.clone(), schema);
        Ok(())
    }

    /// 去掉一个命名空间的字段说明（插件卸载时，第 2 期接）。返回之前有没有。
    pub fn unregister_schema(&self, namespace: &str) -> bool {
        self.inner
            .schemas
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(namespace)
            .is_some()
    }

    /// 某个命名空间的字段说明。
    pub fn schema(&self, namespace: &str) -> Option<NamespaceSchema> {
        self.inner
            .schemas
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(namespace)
            .cloned()
    }

    /// 登记过说明的全部命名空间（按名字排）。
    pub fn schemas(&self) -> Vec<NamespaceSchema> {
        self.inner
            .schemas
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect()
    }

    // ---------------------------------------------------------------- 内部

    fn lock(&self) -> MutexGuard<'_, Data> {
        self.inner.data.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 刚变了：有人订阅就送一帧（或者等空档），没人订阅什么都不做。
    fn frame(&self, data: &mut Data, namespace: &str) -> Frame {
        if !data.subscribers.iter().any(|s| s.wants(namespace)) {
            if let Some(space) = data.spaces.get_mut(namespace) {
                space.sent = space.version;
                space.frames.clear();
            }
            return Frame::Unwatched;
        }
        let now = (self.inner.clock)();
        let limit = self.inner.limits.frames_per_sec.max(1);
        let Data {
            spaces,
            subscribers,
            flusher,
            flusher_due,
            ..
        } = data;
        let Some(space) = spaces.get_mut(namespace) else {
            return Frame::Unwatched;
        };
        prune(&mut space.frames, now);
        if space.frames.len() < limit {
            space.frames.push_back(now);
            space.sent = space.version;
            let change = Change {
                namespace: namespace.to_string(),
                version: space.version,
                kind: ChangeKind::Updated,
                value: space.value.clone(),
            };
            send(subscribers, &change);
            return Frame::Sent;
        }
        let due = space.frames.front().map(|first| *first + WINDOW);
        if self.inner.auto_flush {
            if !*flusher {
                // 起不来就不记“在跑”：这个命名空间下一次变化时再试（那时有空档就直接送最新的）
                match (self.inner.spawner)(Arc::downgrade(&self.inner)) {
                    Ok(()) => {
                        *flusher = true;
                        *flusher_due = due;
                    }
                    Err(error) => crate::log::log(&format!(
                        "状态表：起不了送帧的线程（{error}）。命名空间 {namespace} 等空档的那一帧要等它下一次变化时再送，那时再试着起线程"
                    )),
                }
            } else if due.is_some_and(|due| flusher_due.map_or(true, |at| due < at)) {
                // 线程在等更晚的那个：叫醒它重新算
                *flusher_due = due;
                self.inner.wake.notify_all();
            }
        }
        Frame::Deferred
    }
}

/// 起送帧的线程。
pub(super) fn spawn_flusher(inner: Weak<Inner>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("kotone-state-flush".into())
        .spawn(move || run_flusher(inner))
        .map(|_| ())
}

/// 送帧的线程：把到点的帧送出去，等到最早的下一个到点（新来的更早到点的帧会叫醒它），没有在等的帧了就退出（表没了也退出）。
fn run_flusher(inner: Weak<Inner>) {
    loop {
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let store = StateStore { inner };
        let mut data = store.lock();
        let Some(due) = store.flush_locked(&mut data) else {
            data.flusher = false;
            data.flusher_due = None;
            return;
        };
        data.flusher_due = Some(due);
        let wait = due
            .saturating_duration_since((store.inner.clock)())
            .max(Duration::from_millis(1));
        let guard = store
            .inner
            .wake
            .wait_timeout(data, wait)
            .map_or_else(|p| p.into_inner().0, |(guard, _)| guard);
        drop(guard);
    }
}

/// 去掉一秒以前的帧。
fn prune(frames: &mut VecDeque<Instant>, now: Instant) {
    while frames
        .front()
        .is_some_and(|first| now.saturating_duration_since(*first) >= WINDOW)
    {
        frames.pop_front();
    }
}

/// 送给要这个命名空间的订阅方；接收端没了的摘掉。满了的：这一帧合并掉、记一笔，记成落后了（腾出位置时补发最新的）。
/// 已经落后了的：这一帧就是现在最新的，照补发的规矩送（漏掉过清空的先补清空）。
fn send(subscribers: &mut Vec<Subscriber>, change: &Change) {
    subscribers.retain_mut(|s| {
        if !s.wants(&change.namespace) {
            return true;
        }
        let offered = if let Some(behind) = s.behind.get_mut(&change.namespace) {
            if change.kind == ChangeKind::Cleared {
                behind.cleared = Some(change.version);
            }
            catch_up(s, change)
        } else {
            try_send(s, change)
        };
        match offered {
            Offer::Sent => true,
            Offer::Full => {
                s.dropped.fetch_add(1, Ordering::Relaxed);
                let behind = s.behind.entry(change.namespace.clone()).or_default();
                if change.kind == ChangeKind::Cleared {
                    behind.cleared = Some(change.version);
                }
                true
            }
            Offer::Gone => false,
        }
    });
}

fn check_namespace(namespace: &str) -> Result<(), StateError> {
    if valid_namespace(namespace) {
        Ok(())
    } else {
        Err(StateError::BadNamespace(namespace.to_string()))
    }
}

/// 路径 → 一段一段。两种写法可以混着用：
/// - 点分：`me.gold`、`players.0.name`（数组用下标）；
/// - 方括号带引号（键里有点的时候用）：`watches["farm.ripe"].status`、`watches['farm.ripe']`；方括号里也可以是下标 `players[0]`。
///
/// 空段（`a..b`、`.a`、`a.`、`a[""]`）、括号没配对、引号里再出现同一种引号、括号后面直接跟名字（`a["b"]c`）、太长（200 字以上）
/// 的拒绝。`state.get` 和自动化里的 `state(...)`（ADR 075 第 3 期）共用这一个。
pub fn parse_path(path: &str) -> Result<Vec<String>, StateError> {
    let path = path.trim();
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let bad = || StateError::BadPath(path.to_string());
    if path.len() > 200 {
        return Err(bad());
    }
    let chars: Vec<char> = path.chars().collect();
    let mut segments = Vec::new();
    let mut i = 0;
    // 下一段从哪种写法开始：开头和 `.` 后面要一个名字，`]` 后面只能是 `.`、`[` 或者结束
    let mut need_name = true;
    while i < chars.len() {
        match chars[i] {
            '[' => {
                let close = chars[i + 1..]
                    .iter()
                    .position(|c| *c == ']')
                    .map(|p| i + 1 + p);
                let (segment, next) = match chars.get(i + 1) {
                    Some(&quote) if quote == '"' || quote == '\'' => {
                        let end = chars[i + 2..]
                            .iter()
                            .position(|c| *c == quote)
                            .map(|p| i + 2 + p)
                            .ok_or_else(bad)?;
                        if chars.get(end + 1) != Some(&']') {
                            return Err(bad());
                        }
                        (chars[i + 2..end].iter().collect::<String>(), end + 2)
                    }
                    _ => {
                        let close = close.ok_or_else(bad)?;
                        let inner: String = chars[i + 1..close].iter().collect();
                        if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_digit()) {
                            return Err(bad());
                        }
                        (inner, close + 1)
                    }
                };
                if segment.is_empty() || (need_name && !segments.is_empty()) {
                    return Err(bad());
                }
                segments.push(segment);
                i = next;
                need_name = false;
                match chars.get(i) {
                    None | Some('[') => {}
                    Some('.') => {
                        i += 1;
                        need_name = true;
                        if i == chars.len() {
                            return Err(bad());
                        }
                    }
                    Some(_) => return Err(bad()),
                }
            }
            '.' | ']' => return Err(bad()),
            _ => {
                if !need_name {
                    return Err(bad());
                }
                let end = chars[i..]
                    .iter()
                    .position(|c| *c == '.' || *c == '[' || *c == ']')
                    .map_or(chars.len(), |p| i + p);
                segments.push(chars[i..end].iter().collect());
                i = end;
                need_name = false;
                match chars.get(i) {
                    None | Some('[') => {}
                    Some('.') => {
                        i += 1;
                        need_name = true;
                        if i == chars.len() || chars[i] == '.' || chars[i] == '[' {
                            return Err(bad());
                        }
                    }
                    Some(_) => return Err(bad()),
                }
            }
        }
    }
    Ok(segments)
}

/// 带命名空间的整条路径 → （命名空间，后面的段）：`farm.me.gold` → `("farm", ["me", "gold"])`，`farm` → `("farm", [])`，
/// `farm.watches["a.b"].status` → `("farm", ["watches", "a.b", "status"])`。和 [`parse_path`] 同一种写法，第一段就是命名空间
/// （命名空间里没有点，[`super::valid_namespace`]），所以第一段要是普通的名字（不能是方括号）。自动化里的 `state(path)`
/// （ADR 075 第 3 期）用它。
pub fn split_path(path: &str) -> Result<(String, Vec<String>), StateError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.starts_with('[') {
        return Err(StateError::BadPath(path.to_string()));
    }
    let mut segments = parse_path(trimmed)?;
    if segments.is_empty() {
        return Err(StateError::BadPath(path.to_string()));
    }
    let namespace = segments.remove(0);
    check_namespace(&namespace)?;
    Ok((namespace, segments))
}

/// 照路径往下走：对象按键，数组按下标（从 0 数）。
fn pick<'a>(value: &'a Value, segments: &[String]) -> Option<&'a Value> {
    segments.iter().try_fold(value, |at, segment| match at {
        Value::Object(map) => map.get(segment),
        Value::Array(items) => segment.parse::<usize>().ok().and_then(|i| items.get(i)),
        _ => None,
    })
}

/// JSON Merge Patch（RFC 7386）：`patch` 是对象就逐层合并（值是 null 的键删掉），不是对象就整个替换。
/// 和插件桥 `kotone-plugin` 的 `json::merge_patch` 同一个语义（那边的默认特性不能依赖地基，这里也不依赖插件桥，各一份，
/// 测试用同一组 RFC 7386 附录 A 的例子）。
pub fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(map) = target else {
        return;
    };
    for (key, value) in patch {
        if value.is_null() {
            map.remove(key);
        } else {
            merge_patch(map.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}
