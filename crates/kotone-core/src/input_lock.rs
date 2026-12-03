//! 一把输入锁（ADR 041 D4、ADR 060）：往游戏里打字的所有发话人（语音输入、她、外部 Agent、自动化的 `chat()`）、
//! `game.act`、按键程序（以后还有插件方法，ADR 065）共用，后来的按先来后到排队，不交错。
//!
//! - **实例只有一份，由宿主（桌面端）建**，交给入口（[`crate::output::game_chat::GameChat`]）、`game.act`、按键程序；
//!   不做成 `static`：插件链接了本 crate 也拿不到宿主那一份，只能经宿主给的入口按键（ADR 038、原则 13）。
//! - 占用者是调用方（[`Caller`]，ADR 057）加上“这一次是什么”（[`InputUse`]：一条发言几行、一批 `game.act` 几个动作、
//!   程序的一下、插件方法）。粒度由拿锁的一方定。松开键不拿锁。
//! - 等到截止时间还没轮到就返回 [`LockError::Busy`]（说谁占着），不丢不重发（ADR 032）。
//! - 不可重入：同一线程已经拿着时再拿，直接返回 `Busy`，不会把自己锁死。
//! - **能收回**（ADR 060 第 2 期）：
//!   - [`InputLock::revoke`]：立刻收回正拿着的那一次、正在等的全部取消（[`LockError::Revoked`]）；
//!     [`InputGuard::revoke`] 只收回这一次（`game.act` 时玩家按 Esc）。
//!   - 持有上限：每次拿锁照“这一次是什么”声明最多拿多久（[`InputUse::hold_limit`]：发言按行数、`game.act` 按动作数、
//!     程序的一下和插件方法 3 秒），到时自动收回，回执写“超时被收回”（[`RevokeReason::TimedOut`]）。
//!   - 收回时统一松开所有按着的键和鼠标键：拿锁的一方经 [`Lease::on_revoke`] 登记怎么松（电脑操作的 `Hands`），
//!     收回那一刻就松；之后它经这一次（[`Lease::run`]）再按都失败。**没送出去的按键不补按**：直接丢掉。
//!     收回要等正在发的那一下（一个按键、发言的一行）发完；**在 [`Lease::run`] 里面不能收回同一次**（会等自己）。
//! - **自动化程序和 `game.act` 互斥**由锁本身保证（[`InputLock::start_program`]）：绑了游戏窗口的程序在跑时 `game.act`
//!   马上失败（[`LockError::ProgramRunning`]，说法和以前一样；排着队时程序开始跑了，轮到时也失败）；她正在操作游戏、
//!   或者她的 `game.act` 正排着队时程序不启动。程序自己 `tool("game.act")` 不被自己挡（ADR 060 第 3 期：它这时正等着
//!   `tool()` 回来；程序每按一下拿一次锁、按完就放，等 `tool()` 时手里没有锁，不会自己等自己）。
//! - 内部的 `Mutex` 只在改队列时短暂持有；拿着输入锁去按键是这把锁的本意（它就是“谁的手在键盘上”）。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use crate::catalog::Caller;

/// 正常情况下排队最多等多久（ADR 041 第 1 期设计 3.12）：正常最长的占用者是另一条 10 行的发言
/// （约 3.1 秒）加它等修饰键（最多 1 秒）；比这还久，这句话也过时了。
pub const INPUT_LOCK_WAIT: Duration = Duration::from_secs(5);

/// 排队时多久看一次取消。
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// 看持有上限的那个线程最多隔多久醒一次（锁没了就退出）。
const WATCH_POLL: Duration = Duration::from_millis(200);

/// 程序的一下按键 / 打字 / 点击最多拿多久。
pub const KEYS_HOLD: Duration = Duration::from_secs(3);
/// 插件方法默认最多拿多久（ADR 065：入口回调借原语的硬上限）。
pub const PLUGIN_METHOD_HOLD: Duration = Duration::from_secs(3);
/// 一条发言：基础 + 每行（一行约 0.3 秒，加等修饰键最多 1 秒；宽松，正常发言碰不到）。
pub const CHAT_HOLD_BASE: Duration = Duration::from_secs(5);
pub const CHAT_HOLD_PER_LINE: Duration = Duration::from_secs(2);
/// 一批 `game.act`：基础（`hold_key` 和 `wait` 合计最多 20 秒）+ 每个动作（等游戏回到前台最多 5 秒，加上做的时间）。
pub const ACT_HOLD_BASE: Duration = Duration::from_secs(25);
pub const ACT_HOLD_PER_ACTION: Duration = Duration::from_secs(6);
/// 持有上限算出来的截止时间溢出时（上限大得离谱），按这个封顶。
const HOLD_CAP: Duration = Duration::from_secs(60 * 60);

/// 里面的数据在 panic 后也照用（只是队列和几个标记，不会半改）：锁中毒不该让“谁的手在键盘上”整个坏掉。
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 拿着键盘鼠标在做什么（“谁”是 [`Caller`]，ADR 057）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputUse {
    /// 往游戏聊天里发一句（经入口），一共几行。
    Chat { lines: usize },
    /// 操作游戏（`game.act` 一整批），几个动作。
    GameAct { actions: usize },
    /// 自动化程序的一下按键 / 打字 / 点击。
    Keys,
    /// 插件方法在入口回调里借按键原语（ADR 065，桥做好以后才有）。
    PluginMethod,
}

impl InputUse {
    /// 这一次最多拿多久，到时自动收回。
    pub fn hold_limit(self) -> Duration {
        let times =
            |unit: Duration, n: usize| unit.saturating_mul(u32::try_from(n).unwrap_or(u32::MAX));
        match self {
            Self::Chat { lines } => CHAT_HOLD_BASE.saturating_add(times(CHAT_HOLD_PER_LINE, lines)),
            Self::GameAct { actions } => {
                ACT_HOLD_BASE.saturating_add(times(ACT_HOLD_PER_ACTION, actions))
            }
            Self::Keys => KEYS_HOLD,
            Self::PluginMethod => PLUGIN_METHOD_HOLD,
        }
    }

    fn is_game_act(self) -> bool {
        matches!(self, Self::GameAct { .. })
    }
}

/// 谁在占着键盘鼠标、在做什么（排不上时告诉玩家 / 她是谁占着）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputHolder {
    pub caller: Caller,
    pub doing: InputUse,
}

impl InputHolder {
    pub fn new(caller: Caller, doing: InputUse) -> Self {
        Self { caller, doing }
    }

    /// 给玩家 / 她看的说法。
    pub fn describe(&self) -> &'static str {
        match (self.doing, &self.caller) {
            (InputUse::Chat { .. }, Caller::Player) => "正在发你用语音输入说的话",
            (InputUse::Chat { .. }, Caller::Companion { .. }) => "她正在往游戏聊天里发字",
            (InputUse::Chat { .. }, Caller::ExternalAgent { .. }) => {
                "外部 Agent 正在往游戏聊天里发字"
            }
            (InputUse::Chat { .. }, Caller::Automation { .. }) => "自动化正在往游戏聊天里发字",
            (InputUse::Chat { .. }, Caller::Kotone | Caller::Plugin { .. }) => {
                "Kotone 正在往游戏聊天里发字"
            }
            // 自动化程序自己 `tool("game.act")`（ADR 060 第 3 期起才有）如实说是自动化；她的、外部 Agent 的说法一字不变
            // （057 起测试锁着）
            (InputUse::GameAct { .. }, Caller::Automation { .. }) => "自动化正在操作游戏",
            (InputUse::GameAct { .. }, Caller::Plugin { .. }) => "插件正在操作游戏",
            (InputUse::GameAct { .. }, _) => "她正在操作游戏",
            (InputUse::Keys, _) => "自动化程序正在按键",
            (InputUse::PluginMethod, _) => "插件正在操作游戏",
        }
    }
}

/// 等到截止时间还没轮到。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputBusy {
    /// 截止时占着锁的一方（极少数情况下刚好放开，为 None）。
    pub holder: Option<InputHolder>,
    pub waited_ms: u64,
}

impl std::fmt::Display for InputBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let who = self
            .holder
            .as_ref()
            .map_or("键盘正被占着", InputHolder::describe);
        let seconds = self.waited_ms.div_ceil(1000).max(1);
        write!(
            f,
            "{who}，等了 {seconds} 秒还没轮到，这次没发；等它做完再来"
        )
    }
}

/// 为什么被收回。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeReason {
    /// 收回（“停下”、`game.act` 时玩家按 Esc）。
    Revoked,
    /// 拿得比声明的上限久，到时自动收回。
    TimedOut,
}

impl RevokeReason {
    fn code(self) -> u8 {
        match self {
            Self::Revoked => 1,
            Self::TimedOut => 2,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Revoked),
            2 => Some(Self::TimedOut),
            _ => None,
        }
    }
}

impl std::fmt::Display for RevokeReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Revoked => "被收回",
            Self::TimedOut => "超时被收回",
        })
    }
}

/// `game.act` 拿锁时有绑了游戏窗口的自动化程序在跑（以前 `prepare` 里的那句，一字不变）。
pub const PROGRAM_RUNNING: &str = "有自动化程序正在运行，不能同时操作：先等它结束或停止它";

/// 拿锁失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    Busy(InputBusy),
    Cancelled,
    /// 排着队的时候被收回了（[`InputLock::revoke`]）。
    Revoked(RevokeReason),
    /// `game.act` 拿锁时有自动化程序在跑（[`InputLock::start_program`]）：马上失败，不排队。
    ProgramRunning,
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy(busy) => write!(f, "{busy}"),
            Self::Cancelled => f.write_str("已取消"),
            Self::Revoked(reason) => write!(f, "{reason}"),
            Self::ProgramRunning => f.write_str(PROGRAM_RUNNING),
        }
    }
}

/// 拿着锁的这一次：被收回没有、收回时怎么松开按着的键。按键的一方每按一下都经 [`Lease::run`]，收回以后再按都失败。
#[derive(Default)]
pub struct Lease {
    /// 收回一开始就记下（[`RevokeReason::code`]，0 = 没收回）：正在发的那一下发完以前，新的一下已经不让发了。
    revoking: AtomicU8,
    state: Mutex<LeaseState>,
    /// 收回做完（按着的都松开了）时叫醒等着的（[`InputGuard::finish`]）。
    released: Condvar,
}

type Release = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct LeaseState {
    revoked: Option<RevokeReason>,
    releases: Vec<Release>,
}

impl Lease {
    /// 被收回了没有（为什么）。收回刚开始、还在等正在发的那一下时也算。
    pub fn revoked(&self) -> Option<RevokeReason> {
        RevokeReason::from_code(self.revoking.load(Ordering::SeqCst))
    }

    /// 没被收回就做 `f`（发一下按键、发言的一行）；收回要等正在做的这一下做完，所以收回以后不会再有按键出去。
    /// `f` 里面不能收回这同一次（会等自己）。
    pub fn run<T>(&self, f: impl FnOnce() -> T) -> Result<T, RevokeReason> {
        if let Some(reason) = self.revoked() {
            return Err(reason);
        }
        let state = locked(&self.state);
        if let Some(reason) = state.revoked {
            return Err(reason);
        }
        let out = f();
        drop(state);
        Ok(out)
    }

    /// 收回时要做的（松开按着的键和鼠标键）。已经收回了就马上做。
    pub fn on_revoke(&self, release: Release) {
        let mut state = locked(&self.state);
        if state.revoked.is_some() {
            drop(state);
            release();
            return;
        }
        state.releases.push(release);
    }

    /// 收回：记下原因，统一松开（正在发的那一下发完以后）。已经收回过的不再做。
    fn revoke(&self, reason: RevokeReason) -> bool {
        if self
            .revoking
            .compare_exchange(0, reason.code(), Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        let mut state = locked(&self.state);
        state.revoked = Some(reason);
        for release in &state.releases {
            release();
        }
        drop(state);
        self.released.notify_all();
        true
    }

    /// 等到收回做完（`revoked` 记下了、按着的都松开了：两件事在同一把小锁里做完才放）。
    fn wait_released(&self) {
        let mut state = locked(&self.state);
        while state.revoked.is_none() {
            state = self
                .released
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

struct Held {
    ticket: u64,
    who: InputHolder,
    /// 在哪条线程拿的（防同一线程重入）；守卫要跨 `await` 留着的（[`InputLock::acquire_detached`]）不记。
    thread: Option<ThreadId>,
    lease: Arc<Lease>,
    until: Instant,
}

/// 排着队的一张票。
struct Waiting {
    ticket: u64,
    who: InputHolder,
}

#[derive(Default)]
struct State {
    /// 当前持有者
    holder: Option<Held>,
    /// 排队的票，先来后到
    queue: VecDeque<Waiting>,
    next: u64,
    /// 票号小于它的（收回那一刻在排队的）都被取消
    revoked_below: u64,
    /// 正在跑的、绑了游戏窗口的自动化程序（每一次执行一条；[`InputLock::start_program`]）
    programs: Vec<Running>,
    next_program: u64,
    /// “停下”（ADR 062）还没做完：新来拿锁的一律马上“被收回”（[`InputLock::close`]）。
    closed: usize,
}

impl State {
    fn leave_queue(&mut self, ticket: u64) {
        self.queue.retain(|w| w.ticket != ticket);
    }

    /// `who` 拿锁做 `game.act` 会不会和程序同时动手：有程序在跑，或者程序的一下正拿着。按**这一次执行**认豁免（ADR 060
    /// 第 3 期）：正在等自己的 `tool("game.act")` 回来的那一次执行（[`ProgramPresence::lend`]）不挡它自己——它这时不会按键；
    /// 同一条自动化的另一次执行、别的程序照样挡。程序的一下正拿着锁的一律挡（等着 `tool()` 的那一次手里没有锁）。
    fn other_program_running(&self, who: &InputHolder) -> bool {
        who.doing.is_game_act()
            && (self
                .programs
                .iter()
                .any(|p| !(p.waiting_in_tool && p.owner == who.caller))
                || self
                    .holder
                    .as_ref()
                    .is_some_and(|h| h.who.doing == InputUse::Keys))
    }
}

pub struct InputLock {
    state: Mutex<State>,
    changed: Condvar,
}

/// 拿着输入锁。drop 时放开并叫醒排在后面的（可以在别的线程 drop）。
pub struct InputGuard {
    lock: Arc<InputLock>,
    ticket: u64,
    lease: Arc<Lease>,
}

impl std::fmt::Debug for InputGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputGuard")
            .field("ticket", &self.ticket)
            .field("revoked", &self.lease.revoked())
            .finish()
    }
}

impl InputGuard {
    /// 这一次（按键经它，收回以后再按都失败）。
    pub fn lease(&self) -> &Arc<Lease> {
        &self.lease
    }

    /// 被收回了没有（为什么）。
    pub fn revoked(&self) -> Option<RevokeReason> {
        self.lease.revoked()
    }

    /// 只收回这一次（`game.act` 时玩家按 Esc）：松开按着的键，锁让给排在后面的。
    pub fn revoke(&self) {
        self.lock.revoke_ticket(self.ticket, RevokeReason::Revoked);
    }

    /// 这一次做完了（插件方法的入口回调结束，ADR 065）：松开经这一次按着的键（在路上的那一下按完才松），之后经这一次再按
    /// 都失败，再放开锁。正常结束，不算收回、不记日志。
    pub fn finish(self) {
        if !self.lease.revoke(RevokeReason::Revoked) {
            // 已经在收回（到点、停下）：等那边把按着的键松完再放锁——下一位拿到锁之前，按着的键一定已经松开
            self.lease.wait_released();
        }
        drop(self);
    }
}

impl Drop for InputGuard {
    fn drop(&mut self) {
        let mut state = locked(&self.lock.state);
        if state
            .holder
            .as_ref()
            .is_some_and(|h| h.ticket == self.ticket)
        {
            state.holder = None;
        }
        drop(state);
        self.lock.changed.notify_all();
    }
}

/// 在锁上登记着的一次执行。
struct Running {
    /// 登记号（每次执行一个）
    id: u64,
    /// 这段程序算谁
    owner: Caller,
    /// 正在等自己的 `tool("game.act")` 回来（[`ProgramPresence::lend`]）
    waiting_in_tool: bool,
}

/// 一个绑了游戏窗口的自动化程序在跑（这一次执行，[`InputLock::start_program`]）。drop 时不再算。
pub struct ProgramPresence {
    lock: Arc<InputLock>,
    id: u64,
}

impl ProgramPresence {
    /// 这一次执行要调 `tool("game.act")`，等它回来（ADR 060 第 3 期）：在 [`Lent`] 放掉之前，同一个调用方的 `game.act` 不被
    /// **这一次**的登记挡（它这时不会按键）；同一条自动化的另一次执行、别的程序照样挡。
    pub fn lend(&self) -> Lent<'_> {
        self.set_waiting(true);
        Lent(self)
    }

    fn set_waiting(&self, waiting: bool) {
        let mut state = locked(&self.lock.state);
        if let Some(p) = state.programs.iter_mut().find(|p| p.id == self.id) {
            p.waiting_in_tool = waiting;
        }
    }
}

impl Drop for ProgramPresence {
    fn drop(&mut self) {
        let mut state = locked(&self.lock.state);
        state.programs.retain(|p| p.id != self.id);
    }
}

/// [`ProgramPresence::lend`]：drop 时这一次执行又挡所有 `game.act`。
pub struct Lent<'a>(&'a ProgramPresence);

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        self.0.set_waiting(false);
    }
}

impl InputLock {
    pub fn new() -> Arc<Self> {
        let lock = Arc::new(Self {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        });
        let weak = Arc::downgrade(&lock);
        if let Err(e) = std::thread::Builder::new()
            .name("kotone-input-lock".into())
            .spawn(move || watch(weak))
        {
            crate::log::log(&format!(
                "input lock: hold-limit watcher did not start ({e}); holds will not time out"
            ));
        }
        lock
    }

    /// 现在谁占着。
    pub fn holder(&self) -> Option<InputHolder> {
        locked(&self.state).holder.as_ref().map(|h| h.who.clone())
    }

    /// 阻塞等到轮到自己，最多拿 `who.doing` 声明的时长（[`InputUse::hold_limit`]）。`deadline` 到了还没轮到 → `Busy`
    /// （自己从队列里退出，不影响后面的人）；每 50 毫秒看一次 `cancelled()`，取消了返回 `Cancelled`；排队时被收回返回
    /// `Revoked`。
    pub fn acquire(
        self: &Arc<Self>,
        who: InputHolder,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<InputGuard, LockError> {
        let limit = who.doing.hold_limit();
        self.acquire_limited(who, deadline, cancelled, limit)
    }

    /// 同 [`acquire`](Self::acquire)，持有上限由调用方给（测试、以后插件方法自己声明的时长）。
    pub fn acquire_limited(
        self: &Arc<Self>,
        who: InputHolder,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
        limit: Duration,
    ) -> Result<InputGuard, LockError> {
        let me = std::thread::current().id();
        self.acquire_as(who, deadline, cancelled, limit, Some(me))
    }

    /// 同 [`acquire_limited`](Self::acquire_limited)，但**不按线程防重入**：给守卫要跨 `await` 留着、在阻塞线程池里拿锁的
    /// 调用方（插件宿主的入口回调，ADR 065）。池线程还回去以后会被别的任务再用，按线程号会把下一个排队的错当成重入、马上回
    /// `Busy`；这里拿到的那一次不记线程，下一个照常排队。调用方自己保证不在拿着时再拿（会等到截止时间）。
    pub fn acquire_detached(
        self: &Arc<Self>,
        who: InputHolder,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
        limit: Duration,
    ) -> Result<InputGuard, LockError> {
        self.acquire_as(who, deadline, cancelled, limit, None)
    }

    fn acquire_as(
        self: &Arc<Self>,
        who: InputHolder,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
        limit: Duration,
        me: Option<ThreadId>,
    ) -> Result<InputGuard, LockError> {
        let started = Instant::now();
        let mut state = locked(&self.state);
        if let Some(held) = &state.holder {
            if me.is_some() && held.thread == me {
                // 不可重入：同一线程再拿会把自己锁死，直接说占着
                return Err(LockError::Busy(InputBusy {
                    holder: Some(held.who.clone()),
                    waited_ms: 0,
                }));
            }
        }
        // “停下”还没做完：谁都不让拿（收回以后、停下程序以前，不让它们又按下一下）
        if state.closed > 0 {
            return Err(LockError::Revoked(RevokeReason::Revoked));
        }
        // 自动化程序和 game.act 互斥（以前两边各自查）：有（别的）程序在跑、或者它的一下正拿着，game.act 马上失败
        if state.other_program_running(&who) {
            return Err(LockError::ProgramRunning);
        }
        let ticket = state.next;
        state.next += 1;
        state.queue.push_back(Waiting {
            ticket,
            who: who.clone(),
        });
        loop {
            if ticket < state.revoked_below {
                state.leave_queue(ticket);
                drop(state);
                self.changed.notify_all();
                return Err(LockError::Revoked(RevokeReason::Revoked));
            }
            if state.holder.is_none() && state.queue.front().map(|w| w.ticket) == Some(ticket) {
                state.queue.pop_front();
                if state.other_program_running(&who) {
                    // 排队时有程序开始跑了（start_program 只挡得住排着的 game.act 之前登记的）：轮到也不动手
                    drop(state);
                    self.changed.notify_all();
                    return Err(LockError::ProgramRunning);
                }
                let lease = Arc::new(Lease::default());
                let now = Instant::now();
                state.holder = Some(Held {
                    ticket,
                    who: who.clone(),
                    thread: me,
                    lease: lease.clone(),
                    until: now.checked_add(limit).unwrap_or(now + HOLD_CAP),
                });
                drop(state);
                // 看上限的线程照新的截止时间睡
                self.changed.notify_all();
                return Ok(InputGuard {
                    lock: self.clone(),
                    ticket,
                    lease,
                });
            }
            let now = Instant::now();
            let leave = if cancelled() {
                Some(LockError::Cancelled)
            } else if now >= deadline {
                Some(LockError::Busy(InputBusy {
                    holder: state.holder.as_ref().map(|h| h.who.clone()),
                    waited_ms: started.elapsed().as_millis() as u64,
                }))
            } else {
                None
            };
            if let Some(error) = leave {
                state.leave_queue(ticket);
                drop(state);
                // 排在我后面的可能正等着我让开
                self.changed.notify_all();
                return Err(error);
            }
            let wait = deadline.saturating_duration_since(now).min(CANCEL_POLL);
            state = self
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// 最多等 [`INPUT_LOCK_WAIT`]，不可取消（`game.act`、按键程序用）。
    pub fn acquire_for(self: &Arc<Self>, who: InputHolder) -> Result<InputGuard, LockError> {
        self.acquire(who, Instant::now() + INPUT_LOCK_WAIT, &|| false)
    }

    /// 收回（ADR 062 的“停下”用）：正拿着的那一次收回、松开它按着的键（之后它再按都失败），正在排队的全部取消
    /// （[`LockError::Revoked`]）。收回以后再来拿的照常排队。返回刚才有没有人拿着。
    pub fn revoke(&self) -> bool {
        let held = {
            let mut state = locked(&self.state);
            state.revoked_below = state.next;
            state.holder.as_ref().map(|h| (h.ticket, h.lease.clone()))
        };
        self.changed.notify_all();
        match held {
            Some((ticket, lease)) => {
                self.finish_revoke(ticket, &lease, RevokeReason::Revoked);
                true
            }
            None => false,
        }
    }

    /// “停下”（ADR 062）期间关上门：守卫拿着时新来拿锁的一律马上返回“被收回”（[`LockError::Revoked`]），排着队的不受影响
    /// （由 [`InputLock::revoke`] 取消）。先关门再收回：收回以后、停下程序以前，谁都拿不到锁按下一下。丢掉守卫（panic 也算）
    /// 就开门。
    pub fn close(self: &Arc<Self>) -> InputClosed {
        locked(&self.state).closed += 1;
        InputClosed(self.clone())
    }

    /// 只收回这一张票（到时自动收回、`game.act` 的 Esc）；排队的不动。
    fn revoke_ticket(&self, ticket: u64, reason: RevokeReason) {
        let lease = {
            let state = locked(&self.state);
            match &state.holder {
                Some(h) if h.ticket == ticket => h.lease.clone(),
                _ => return,
            }
        };
        self.finish_revoke(ticket, &lease, reason);
    }

    /// 先松开（等正在发的那一下发完），再把锁让出去：后面的人拿到锁时，前面按着的已经松开了。
    fn finish_revoke(&self, ticket: u64, lease: &Lease, reason: RevokeReason) {
        if lease.revoke(reason) {
            crate::log::log(&format!("input lock: {reason}"));
        }
        let mut state = locked(&self.state);
        if state.holder.as_ref().is_some_and(|h| h.ticket == ticket) {
            state.holder = None;
        }
        drop(state);
        self.changed.notify_all();
    }

    /// 一个绑了游戏窗口的自动化程序（`owner`：这段程序算谁）开始跑：她（或外部 Agent）正在操作游戏、或者 `game.act` 正排着队时
    /// 不许，返回那一方；否则在它结束（drop）之前，别人的 `game.act` 拿锁都马上失败（[`LockError::ProgramRunning`]）。程序自己
    /// `tool("game.act")` 照常排队（ADR 060 第 3 期：它是同一段程序，这时正等着 `tool()` 回来，不会同时按键）。
    pub fn start_program(self: &Arc<Self>, owner: Caller) -> Result<ProgramPresence, InputHolder> {
        let mut state = locked(&self.state);
        if let Some(held) = &state.holder {
            if held.who.doing.is_game_act() {
                return Err(held.who.clone());
            }
        }
        if let Some(waiting) = state.queue.iter().find(|w| w.who.doing.is_game_act()) {
            return Err(waiting.who.clone());
        }
        let id = state.next_program;
        state.next_program += 1;
        state.programs.push(Running {
            id,
            owner,
            waiting_in_tool: false,
        });
        Ok(ProgramPresence {
            lock: self.clone(),
            id,
        })
    }
}

/// “停下”期间关着输入锁的门（[`InputLock::close`]）：丢掉就开门。
pub struct InputClosed(Arc<InputLock>);

impl Drop for InputClosed {
    fn drop(&mut self) {
        let mut state = locked(&self.0.state);
        state.closed = state.closed.saturating_sub(1);
        drop(state);
        self.0.changed.notify_all();
    }
}

/// 看持有上限：拿着的那一次到点了就收回（[`RevokeReason::TimedOut`]）。锁没了（只剩这个线程的弱引用）就退出。
fn watch(weak: Weak<InputLock>) {
    loop {
        let Some(lock) = weak.upgrade() else {
            return;
        };
        let expired = {
            let state = locked(&lock.state);
            let now = Instant::now();
            let wait = match &state.holder {
                Some(held) if now >= held.until => None,
                Some(held) => Some((held.until - now).min(WATCH_POLL)),
                None => Some(WATCH_POLL),
            };
            match wait {
                None => state.holder.as_ref().map(|h| h.ticket),
                Some(wait) => {
                    drop(
                        lock.changed
                            .wait_timeout(state, wait)
                            .unwrap_or_else(PoisonError::into_inner),
                    );
                    None
                }
            }
        };
        if let Some(ticket) = expired {
            lock.revoke_ticket(ticket, RevokeReason::TimedOut);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn act() -> InputHolder {
        InputHolder::new(Caller::companion(), InputUse::GameAct { actions: 1 })
    }

    fn keys() -> InputHolder {
        InputHolder::new(
            Caller::automation("a-1", crate::catalog::Author::Player),
            InputUse::Keys,
        )
    }

    fn chat(caller: Caller) -> InputHolder {
        InputHolder::new(caller, InputUse::Chat { lines: 1 })
    }

    fn soon(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn second_waits_for_the_first_and_order_is_first_come_first_served() {
        let lock = InputLock::new();
        let first = lock.acquire(act(), soon(100), &|| false).unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut workers = Vec::new();
        for i in 0..3 {
            let lock = lock.clone();
            let order = order.clone();
            workers.push(std::thread::spawn(move || {
                let _g = lock.acquire(keys(), soon(2_000), &|| false).unwrap();
                order.lock().unwrap().push(i);
                std::thread::sleep(Duration::from_millis(10));
            }));
            // 让它们按 0、1、2 的顺序排进队
            std::thread::sleep(Duration::from_millis(30));
        }
        assert_eq!(lock.holder(), Some(act()));
        assert!(order.lock().unwrap().is_empty(), "第一个没放，谁也拿不到");
        drop(first);
        for w in workers {
            w.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2]);
        assert_eq!(lock.holder(), None);
    }

    #[test]
    fn waiting_past_the_deadline_is_busy_and_names_the_holder() {
        let lock = InputLock::new();
        let _held = lock
            .acquire(chat(Caller::companion()), soon(100), &|| false)
            .unwrap();
        let other = lock.clone();
        let busy = std::thread::spawn(move || {
            other
                .acquire(chat(Caller::Player), soon(80), &|| false)
                .unwrap_err()
        })
        .join()
        .unwrap();
        let LockError::Busy(busy) = busy else {
            panic!("{busy:?}")
        };
        assert_eq!(busy.holder, Some(chat(Caller::companion())));
        assert!(busy.waited_ms >= 70, "{busy:?}");
        assert!(
            busy.to_string().contains("她正在往游戏聊天里发字"),
            "{busy}"
        );
    }

    #[test]
    fn a_waiter_that_gives_up_does_not_block_the_ones_behind_it() {
        let lock = InputLock::new();
        let held = lock.acquire(act(), soon(100), &|| false).unwrap();
        let impatient = {
            let lock = lock.clone();
            std::thread::spawn(move || lock.acquire(keys(), soon(50), &|| false))
        };
        std::thread::sleep(Duration::from_millis(20));
        let patient = {
            let lock = lock.clone();
            std::thread::spawn(move || lock.acquire(keys(), soon(2_000), &|| false).is_ok())
        };
        assert!(impatient.join().unwrap().is_err());
        drop(held);
        assert!(patient.join().unwrap(), "排在放弃者后面的照样轮得到");
    }

    #[test]
    fn cancelling_while_waiting_returns_cancelled() {
        let lock = InputLock::new();
        let _held = lock.acquire(act(), soon(100), &|| false).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let waiter = {
            let lock = lock.clone();
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                lock.acquire(keys(), soon(5_000), &|| cancel.load(Ordering::SeqCst))
            })
        };
        std::thread::sleep(Duration::from_millis(30));
        cancel.store(true, Ordering::SeqCst);
        let started = Instant::now();
        assert_eq!(waiter.join().unwrap().unwrap_err(), LockError::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_guard_dropped_on_another_thread_releases() {
        let lock = InputLock::new();
        let guard = lock
            .acquire(chat(Caller::tool_service()), soon(100), &|| false)
            .unwrap();
        std::thread::spawn(move || drop(guard)).join().unwrap();
        assert_eq!(lock.holder(), None);
        assert!(lock.acquire_for(keys()).is_ok());
    }

    #[test]
    fn taking_it_twice_on_the_same_thread_is_busy_not_a_deadlock() {
        let lock = InputLock::new();
        let _held = lock.acquire_for(act()).unwrap();
        let started = Instant::now();
        let LockError::Busy(busy) = lock.acquire_for(keys()).unwrap_err() else {
            panic!("同一线程再拿是 Busy")
        };
        assert_eq!(busy.holder, Some(act()));
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    /// 065 第 3a 期审查：守卫跨 `await` 留着、在阻塞线程池里拿锁的（插件宿主的入口回调）不按线程防重入——同一条池线程上
    /// 后来的那一次照常排队，前一次放了就轮到（不是马上 `Busy`）。按线程防重入的老路不变（上一条）。
    #[test]
    fn detached_holds_do_not_look_like_reentry_on_a_reused_thread() {
        let lock = InputLock::new();
        let plugin = || InputHolder::new(Caller::companion(), InputUse::PluginMethod);
        // 一条“池线程”：先拿一次（守卫交出去留着），再在同一条线程上排第二次
        let (jobs, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || {
            for job in rx {
                job();
            }
        });
        let (first_tx, first_rx) = std::sync::mpsc::channel();
        {
            let lock = lock.clone();
            jobs.send(Box::new(move || {
                let guard = lock
                    .acquire_detached(plugin(), soon(1_000), &|| false, Duration::from_secs(10))
                    .unwrap();
                first_tx.send(guard).unwrap();
            }))
            .unwrap();
        }
        let first = first_rx.recv().unwrap();
        let (second_tx, second_rx) = std::sync::mpsc::channel();
        let started = Instant::now();
        {
            let lock = lock.clone();
            jobs.send(Box::new(move || {
                let second = lock
                    .acquire_detached(plugin(), soon(2_000), &|| false, Duration::from_secs(10))
                    .map(drop);
                second_tx.send(second).unwrap();
            }))
            .unwrap();
        }
        std::thread::sleep(Duration::from_millis(300));
        drop(first);
        assert_eq!(second_rx.recv().unwrap(), Ok(()), "排队等到了");
        assert!(
            started.elapsed() >= Duration::from_millis(280),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(lock.holder(), None);
    }

    /// ADR 057：“谁”换成调用方以后，排不上时说的话和以前一样。
    #[test]
    fn the_holder_is_described_as_before() {
        let said = |caller: Caller, doing: InputUse| InputHolder::new(caller, doing).describe();
        let chat = InputUse::Chat { lines: 1 };
        assert_eq!(said(Caller::Player, chat), "正在发你用语音输入说的话");
        assert_eq!(said(Caller::companion(), chat), "她正在往游戏聊天里发字");
        assert_eq!(
            said(Caller::tool_service(), chat),
            "外部 Agent 正在往游戏聊天里发字"
        );
        assert_eq!(said(Caller::hotkey(), chat), "自动化正在往游戏聊天里发字");
        assert_eq!(
            said(Caller::tool_service(), InputUse::GameAct { actions: 3 }),
            "她正在操作游戏"
        );
        assert_eq!(keys().describe(), "自动化程序正在按键");
    }

    // ---------- ADR 060 第 2 期：收回、持有上限、程序和 game.act 互斥 ----------

    /// 假的“手”：按下的记账，收回时统一松开；每一下都经这一次（收回以后再按都失败）。
    #[derive(Default)]
    struct Hands {
        sent: Mutex<Vec<String>>,
        held: Mutex<Vec<String>>,
    }

    impl Hands {
        fn press(&self, lease: &Lease, key: &str) -> Result<(), RevokeReason> {
            lease.run(|| {
                self.sent.lock().unwrap().push(format!("down {key}"));
                self.held.lock().unwrap().push(key.to_string());
            })
        }
        fn release_all(&self) {
            for key in std::mem::take(&mut *self.held.lock().unwrap()).iter().rev() {
                self.sent.lock().unwrap().push(format!("up {key}"));
            }
        }
        fn sent(&self) -> Vec<String> {
            self.sent.lock().unwrap().clone()
        }
    }

    fn hold(lock: &Arc<InputLock>, who: InputHolder, hands: &Arc<Hands>) -> InputGuard {
        let guard = lock.acquire_for(who).unwrap();
        let h = hands.clone();
        guard.lease().on_revoke(Arc::new(move || h.release_all()));
        guard
    }

    /// 验收：一个调用方拿着锁时 `revoke()`——按着的键全部松开，正在等的调用都返回“被收回”，没送出的按键事后不会出现；
    /// 收回以后再来拿的照常拿得到。
    /// “停下”期间关着门（ADR 062）：先关门再收回——收回以后谁都拿不到锁（马上“被收回”，不排队等），门开了照常拿。
    #[test]
    fn a_closed_lock_refuses_everyone_until_it_is_opened() {
        let lock = InputLock::new();
        let held = lock.acquire(act(), soon(100), &|| false).unwrap();
        let closed = lock.close();
        assert!(lock.revoke());
        assert_eq!(held.revoked(), Some(RevokeReason::Revoked));
        drop(held);
        let started = Instant::now();
        for who in [keys(), act(), chat(Caller::companion())] {
            assert_eq!(
                lock.acquire(who, soon(2_000), &|| false).unwrap_err(),
                LockError::Revoked(RevokeReason::Revoked)
            );
        }
        assert!(started.elapsed() < Duration::from_millis(500), "不排队等");
        assert_eq!(lock.holder(), None);
        drop(closed);
        assert!(lock.acquire(keys(), soon(100), &|| false).is_ok());
    }

    /// 门在 panic 时也开（守卫随栈展开丢掉）。
    #[test]
    fn a_panic_while_stopping_opens_the_lock() {
        let lock = InputLock::new();
        let inside = lock.clone();
        let panicked = std::thread::spawn(move || {
            let _closed = inside.close();
            panic!("停下时出错");
        })
        .join();
        assert!(panicked.is_err());
        assert!(lock.acquire(keys(), soon(100), &|| false).is_ok());
    }

    #[test]
    fn revoke_releases_held_keys_cancels_waiters_and_drops_unsent_keys() {
        let lock = InputLock::new();
        let hands = Arc::new(Hands::default());
        let guard = hold(&lock, act(), &hands);
        hands.press(guard.lease(), "W").unwrap();
        hands.press(guard.lease(), "Shift").unwrap();
        let waiters: Vec<_> = (0..3)
            .map(|_| {
                let lock = lock.clone();
                std::thread::spawn(move || lock.acquire(keys(), soon(5_000), &|| false))
            })
            .collect();
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        assert!(lock.revoke(), "刚才有人拿着");
        for waiter in waiters {
            let error = waiter.join().unwrap().unwrap_err();
            assert_eq!(error, LockError::Revoked(RevokeReason::Revoked));
            assert_eq!(error.to_string(), "被收回");
        }
        assert!(started.elapsed() < Duration::from_secs(1), "不等到截止时间");
        assert_eq!(hands.sent(), ["down W", "down Shift", "up Shift", "up W"]);
        assert_eq!(guard.revoked(), Some(RevokeReason::Revoked));
        // 持有的那一方下一次就失败；没送出去的不补
        assert_eq!(hands.press(guard.lease(), "Q"), Err(RevokeReason::Revoked));
        drop(guard);
        assert_eq!(hands.sent(), ["down W", "down Shift", "up Shift", "up W"]);
        assert_eq!(lock.holder(), None);
        // 收回以后再来的照常
        let again = lock.acquire_for(keys()).unwrap();
        assert_eq!(again.revoked(), None);
        assert!(!InputLock::new().revoke(), "没人拿着");
    }

    /// 收回要等正在发的那一下发完，收回以后不会再有按键出去（不会在“全部松开”之后又按下一个）。
    #[test]
    fn revoke_waits_for_the_key_being_sent() {
        let lock = InputLock::new();
        let hands = Arc::new(Hands::default());
        let guard = hold(&lock, act(), &hands);
        let lease = guard.lease().clone();
        let sender = {
            let hands = hands.clone();
            std::thread::spawn(move || {
                lease.run(|| {
                    std::thread::sleep(Duration::from_millis(100));
                    hands.sent.lock().unwrap().push("down E".into());
                    hands.held.lock().unwrap().push("E".into());
                })
            })
        };
        std::thread::sleep(Duration::from_millis(20));
        lock.revoke();
        assert!(sender.join().unwrap().is_ok(), "已经在发的那一下发完");
        assert_eq!(hands.sent(), ["down E", "up E"], "发完再统一松开");
    }

    /// 持有上限到时自动收回：松开按着的，回执“超时被收回”，锁让给排着的；拿着的一方之后再按都失败。
    #[test]
    fn holding_past_the_limit_is_revoked_automatically() {
        let lock = InputLock::new();
        let hands = Arc::new(Hands::default());
        let guard = lock
            .acquire_limited(
                InputHolder::new(Caller::plugin("demo"), InputUse::PluginMethod),
                soon(100),
                &|| false,
                Duration::from_millis(150),
            )
            .unwrap();
        let h = hands.clone();
        guard.lease().on_revoke(Arc::new(move || h.release_all()));
        hands.press(guard.lease(), "Space").unwrap();
        let waiter = {
            let lock = lock.clone();
            std::thread::spawn(move || {
                let started = Instant::now();
                let got = lock.acquire(keys(), soon(3_000), &|| false).is_ok();
                (got, started.elapsed())
            })
        };
        let (got, waited) = waiter.join().unwrap();
        assert!(got, "到时收回，排着的拿到锁");
        assert!(
            waited >= Duration::from_millis(100) && waited < Duration::from_secs(2),
            "{waited:?}"
        );
        assert_eq!(guard.revoked(), Some(RevokeReason::TimedOut));
        assert_eq!(RevokeReason::TimedOut.to_string(), "超时被收回");
        assert_eq!(hands.sent(), ["down Space", "up Space"]);
        assert_eq!(
            hands.press(guard.lease(), "Space"),
            Err(RevokeReason::TimedOut)
        );
    }

    /// 只收回这一次（Esc）：松开它按着的，锁让给排着的（排着的不取消）。
    #[test]
    fn revoking_one_guard_lets_the_next_one_in() {
        let lock = InputLock::new();
        let hands = Arc::new(Hands::default());
        let guard = hold(&lock, act(), &hands);
        hands.press(guard.lease(), "W").unwrap();
        let waiter = {
            let lock = lock.clone();
            std::thread::spawn(move || lock.acquire(keys(), soon(3_000), &|| false).is_ok())
        };
        std::thread::sleep(Duration::from_millis(30));
        guard.revoke();
        assert!(waiter.join().unwrap(), "排着的照常拿到");
        assert_eq!(hands.sent(), ["down W", "up W"]);
        assert_eq!(guard.revoked(), Some(RevokeReason::Revoked));
    }

    /// 每次拿锁照“这一次是什么”声明上限：发言按行数、game.act 按动作数、程序的一下和插件方法 3 秒。
    #[test]
    fn hold_limits_follow_what_is_being_done() {
        assert_eq!(
            InputUse::Chat { lines: 1 }.hold_limit(),
            Duration::from_secs(7)
        );
        assert_eq!(
            InputUse::Chat { lines: 10 }.hold_limit(),
            Duration::from_secs(25)
        );
        assert_eq!(
            InputUse::GameAct { actions: 20 }.hold_limit(),
            Duration::from_secs(145)
        );
        assert_eq!(InputUse::Keys.hold_limit(), Duration::from_secs(3));
        assert_eq!(InputUse::PluginMethod.hold_limit(), Duration::from_secs(3));
    }

    /// 程序和 game.act 互斥由锁保证（以前两边各查各的）：绑了窗口的程序在跑（或者它的一下正拿着），game.act 马上失败，
    /// 说法和以前一样；她正在操作游戏，程序不启动；程序结束以后 game.act 照常。发言照旧排队。
    #[test]
    fn programs_and_game_act_exclude_each_other_through_the_lock() {
        let lock = InputLock::new();
        let program = lock.start_program(keys().caller).unwrap();
        let started = Instant::now();
        let error = lock.acquire(act(), soon(3_000), &|| false).unwrap_err();
        assert_eq!(error, LockError::ProgramRunning);
        assert_eq!(
            error.to_string(),
            "有自动化程序正在运行，不能同时操作：先等它结束或停止它"
        );
        assert!(started.elapsed() < Duration::from_millis(50), "马上失败");
        assert!(lock.acquire_for(chat(Caller::companion())).is_ok());
        drop(program);
        // 程序的一下正拿着（另一个线程）
        let presser = {
            let lock = lock.clone();
            std::thread::spawn(move || {
                let _g = lock.acquire_for(keys()).unwrap();
                std::thread::sleep(Duration::from_millis(150));
            })
        };
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            lock.acquire_for(act()).unwrap_err(),
            LockError::ProgramRunning
        );
        presser.join().unwrap();
        let acting = lock.acquire_for(act()).unwrap();
        let other = {
            let lock = lock.clone();
            std::thread::spawn(move || lock.start_program(keys().caller).err())
        };
        assert_eq!(
            other.join().unwrap(),
            Some(act()),
            "她在操作游戏，程序不启动"
        );
        drop(acting);
        assert!(lock.start_program(keys().caller).is_ok());
    }

    /// 审查后补：发言拿着锁、她的 `game.act` 正排着队时，绑了窗口的程序不启动（说法是“她正在操作游戏”）；不然等发言
    /// 放锁，`game.act` 和程序会同时动手。`game.act` 排完队（拿到锁、做完）以后程序照常启动。
    #[test]
    fn a_program_does_not_start_while_game_act_is_queued() {
        let lock = InputLock::new();
        let talking = lock.acquire_for(chat(Caller::companion())).unwrap();
        let acting = {
            let lock = lock.clone();
            std::thread::spawn(move || {
                let guard = lock.acquire(act(), soon(3_000), &|| false)?;
                std::thread::sleep(Duration::from_millis(30));
                drop(guard);
                Ok::<(), LockError>(())
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        let refused = lock
            .start_program(keys().caller)
            .err()
            .expect("game.act 排着队，程序不启动");
        assert_eq!(refused, act());
        assert_eq!(refused.describe(), "她正在操作游戏");
        drop(talking);
        acting.join().unwrap().expect("game.act 照常轮到");
        assert!(lock.start_program(keys().caller).is_ok());
    }

    /// ADR 060 第 3 期：程序自己 `tool("game.act")` 不被自己的“在跑”挡住——按**这一次执行**认：只有正在等 `tool()` 回来的
    /// 那一次（`lend`）放行；同一条自动化的另一次执行、别的程序、程序的一下正拿着，照旧马上失败。她、外部 Agent 的 game.act
    /// 不因为有人在等 `tool()` 就放行。程序等 `tool()` 时手里没有锁，不会自己等自己；就算同一线程拿着锁再拿，也是马上 `Busy`。
    #[test]
    fn a_program_calling_game_act_itself_is_not_blocked_by_its_own_presence() {
        let lock = InputLock::new();
        let me = Caller::automation("连招", crate::catalog::Author::Player);
        let other = Caller::automation("连发", crate::catalog::Author::Player);
        let mine = |doing| InputHolder::new(me.clone(), doing);
        let my_act = || mine(InputUse::GameAct { actions: 1 });
        let this_run = lock.start_program(me.clone()).unwrap();
        // 没在等 tool()：自己的也挡
        assert_eq!(
            lock.acquire_for(my_act()).unwrap_err(),
            LockError::ProgramRunning
        );
        {
            let _lent = this_run.lend();
            let acting = lock
                .acquire(my_act(), soon(500), &|| false)
                .expect("这一次执行自己的 game.act 照常");
            drop(acting);
            // 她的、外部 Agent 的、别的程序的照旧被挡
            for caller in [Caller::companion(), Caller::tool_service(), other.clone()] {
                assert_eq!(
                    lock.acquire_for(InputHolder::new(
                        caller.clone(),
                        InputUse::GameAct { actions: 1 }
                    ))
                    .unwrap_err(),
                    LockError::ProgramRunning,
                    "{caller:?}"
                );
            }
            // 同一条自动化的另一次执行在跑（没在等 tool()）：只放行自己那一次的登记，另一次照样挡
            let second_run = lock.start_program(me.clone()).unwrap();
            assert_eq!(
                lock.acquire_for(my_act()).unwrap_err(),
                LockError::ProgramRunning
            );
            drop(second_run);
            // 别的程序在跑：挡
            let theirs = lock.start_program(other.clone()).unwrap();
            assert_eq!(
                lock.acquire_for(my_act()).unwrap_err(),
                LockError::ProgramRunning
            );
            drop(theirs);
            // 别的程序的一下正拿着（另一个线程）：挡
            let presser = {
                let lock = lock.clone();
                let other = other.clone();
                std::thread::spawn(move || {
                    let _g = lock
                        .acquire_for(InputHolder::new(other, InputUse::Keys))
                        .unwrap();
                    std::thread::sleep(Duration::from_millis(150));
                })
            };
            std::thread::sleep(Duration::from_millis(30));
            assert_eq!(
                lock.acquire_for(my_act()).unwrap_err(),
                LockError::ProgramRunning
            );
            presser.join().unwrap();
            assert!(lock.acquire_for(my_act()).is_ok());
        }
        // 不等了：又挡
        assert_eq!(
            lock.acquire_for(my_act()).unwrap_err(),
            LockError::ProgramRunning
        );
        drop(this_run);
        // 同一线程拿着锁再拿：马上 Busy，不死锁
        let press = lock.acquire_for(mine(InputUse::Keys)).unwrap();
        let started = Instant::now();
        assert!(matches!(
            lock.acquire_for(my_act()),
            Err(LockError::Busy(_))
        ));
        assert!(started.elapsed() < Duration::from_millis(50));
        drop(press);
    }

    /// 排不上时的说法：自动化自己 `tool("game.act")` 拿着时如实说是自动化；她的、外部 Agent 的一字不变。
    #[test]
    fn a_program_holding_game_act_is_described_as_automation() {
        let act = InputUse::GameAct { actions: 1 };
        assert_eq!(
            InputHolder::new(
                Caller::automation("连招", crate::catalog::Author::Player),
                act
            )
            .describe(),
            "自动化正在操作游戏"
        );
        assert_eq!(
            InputHolder::new(Caller::companion(), act).describe(),
            "她正在操作游戏"
        );
        assert_eq!(
            InputHolder::new(Caller::tool_service(), act).describe(),
            "她正在操作游戏"
        );
    }

    /// 审查后补：收回一开始（还在等正在发的那一下）新的一下就不让发了；在别的线程收回不会和发着的那一下交错。
    #[test]
    fn once_a_revoke_has_begun_no_new_press_starts() {
        let lock = InputLock::new();
        let guard = lock.acquire_for(act()).unwrap();
        let lease = guard.lease().clone();
        let order = Arc::new(Mutex::new(Vec::new()));
        let first = lease.run(|| {
            let revoker = {
                let lock = lock.clone();
                std::thread::spawn(move || lock.revoke())
            };
            // 收回已经开始，在等这一下发完
            while lease.revoked().is_none() {
                std::thread::yield_now();
            }
            order.lock().unwrap().push("press 1 done");
            revoker
        });
        let revoker = first.unwrap();
        assert_eq!(
            lease.run(|| order.lock().unwrap().push("press 2")),
            Err(RevokeReason::Revoked)
        );
        assert!(revoker.join().unwrap());
        assert_eq!(*order.lock().unwrap(), ["press 1 done"]);
    }

    /// 审查后补：截止时间溢出时按封顶算，不 panic。
    #[test]
    fn an_absurd_hold_limit_is_capped_not_a_panic() {
        let lock = InputLock::new();
        let guard = lock
            .acquire_limited(act(), soon(100), &|| false, Duration::MAX)
            .unwrap();
        assert_eq!(guard.revoked(), None);
        assert!(
            InputUse::GameAct {
                actions: usize::MAX
            }
            .hold_limit()
                > ACT_HOLD_BASE
        );
        assert_eq!(
            InputUse::Chat { lines: usize::MAX }.hold_limit(),
            CHAT_HOLD_BASE.saturating_add(CHAT_HOLD_PER_LINE.saturating_mul(u32::MAX))
        );
    }
}
