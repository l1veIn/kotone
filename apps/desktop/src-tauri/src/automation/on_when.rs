//! 自动化的状态条件触发（`on.when`，ADR 075 第 3 期）：订阅共享世界状态表（`kotone_core::state::global()`）里开着的
//! `on.when` 用到的命名空间，帧来了交给 `kotone_script::triggers::WhenEdges` 判边沿（求值器 `LuauConditions`：条件编一次、
//! 快照懒注入、一批有总时限），刚成立的交给 [`super::run_on_when`]（和游戏事件触发同样的几道：权限、两档、出口、执行记录）。
//!
//! - **一轮**（[`WhenLoop`]，不依赖 AppHandle，测试直接跑）：对表（[`WhenLoop::refresh`]：照自动化列表换订阅、装上）、等多久
//!   （[`WhenLoop::wait`]）、处理这一轮的帧和 `for_secs` 到点（[`WhenLoop::turn`]）。线程（[`start`]）只是拿真的列表、真的
//!   时钟一轮一轮地转，把要运行的交给 [`super::run_on_when`]。
//! - **保存时**（[`saved`]，`automation::store` 调）：照保存那一刻的快照求一次，记成这一条的初始状态（`WhenEdges::prime`），
//!   结果顺便给保存结果里的提醒（求不出来、已经成立）；然后马上叫醒线程对表（[`wake`]：等帧的那一方被叫醒、没订阅时的
//!   条件变量），不等 [`REFRESH`]。装上那一刻再照现在的快照补走一步：保存以后、装上以前变真的照样触发。
//! - **定向评估**：没有开着的 `on.when` 就不订阅（状态表没人订阅时连帧都不记）；只订阅用到的命名空间。自动化列表每
//!   [`REFRESH`] 也对一遍（插件带的打开、关上，删了的）：新的、改了的照现在的快照装上，删了、关了的扔掉。换订阅时旧订阅里
//!   还没取的帧照常处理。
//! - **`for_secs`**：状态表写同样的值不发帧，等满 N 秒靠这里自己到点再求一次（`WhenEdges::next_due`）。
//! - **复位**：命名空间清空（`Cleared` 帧：插件停了、崩了、数据源不可用）由 `WhenEdges` 照帧复位，`ask()` 的次数一起清零；
//!   对局切换由游戏事件触发的线程转过来（[`match_switched`]：`game.match_started` / `game.stopped` 复位管这个游戏的插件的
//!   命名空间——照插件清单写的游戏，[`game_plugins`]——插件 id 和游戏 id 不同名也认）。游戏中心 ADR 069 第 4 期删了，这两件
//!   不再发生：游戏关了改认插件声明的“游戏关了”信号（游戏库的，[`game_stopped`]，和以前的 `game.stopped` 一样复位）；一局开始
//!   游戏库不再合成（ADR 069），各游戏插件自己的“开局”事件要不要复位**待玩家定**，这一期不复位。
//! - **超时太多次的先停掉**：`WhenEdges` 停掉的写日志；再存一次时保存结果里提一句。

use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kotone_core::bus::Event;
use kotone_core::state::{Change, ChangeKind, StateStore, StateWaker};
use kotone_script::library::Automation;
use kotone_script::triggers::{
    check_now, ArmedWhen, GamePlugins, SaveCheck, WhenAsks, WhenEdges, WhenFire, WhenWatch,
};
use kotone_script::when::LuauConditions;
use tauri::AppHandle;

/// 多久对一遍自动化列表（存了新的由 [`wake`] 马上对，这个只兜底：插件带的打开、关上、删了的）。
pub(crate) const REFRESH: Duration = Duration::from_secs(2);

/// 线程、保存、换局、`ask()` 共用的那一份。
pub(crate) struct Shared {
    pub(crate) edges: WhenEdges,
    pub(crate) evaluator: LuauConditions,
    pub(crate) asks: WhenAsks,
    /// 游戏 → 管它的插件（每次对表时照现在装着的插件给）。
    pub(crate) games: GamePlugins,
    /// 边沿用的时钟起点（毫秒从这里数）。
    started: Instant,
}

impl Shared {
    pub(crate) fn new() -> Self {
        Self {
            edges: WhenEdges::new(),
            evaluator: LuauConditions::default(),
            asks: WhenAsks::new(),
            games: GamePlugins::default(),
            started: Instant::now(),
        }
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// 存好一条（`now` 毫秒）：照 `store` 里那个命名空间现在的快照求一次 `when`，记成初始状态；返回保存结果里的提醒
    /// （`triggerNotes`）。关着的、不是状态条件触发的什么都不做。
    pub(crate) fn saved_at(
        &mut self,
        automation: &Automation,
        store: &StateStore,
        now: u64,
    ) -> Vec<String> {
        let Some(trigger) = automation
            .on
            .as_ref()
            .and_then(|t| t.as_state())
            .filter(|t| t.enabled)
        else {
            return Vec::new();
        };
        let snapshot = store.snapshot(&trigger.state).map(|s| s.value);
        let check = check_now(trigger, snapshot.as_deref(), &self.evaluator);
        let paused = self
            .edges
            .prime(&automation.id, trigger, check.was_true(), now);
        let mut notes = Vec::new();
        match &check {
            SaveCheck::NoSnapshot if store.schema(&trigger.state).is_none() => notes.push(format!(
                "状态表里现在没有“{}”（插件没开、还没上报，或者名字写错了；用 state.schema 看有哪些），这个触发现在不会发生；插件开了、上报了以后照常触发",
                trigger.state
            )),
            SaveCheck::NoSnapshot | SaveCheck::False => {}
            SaveCheck::True => notes.push(
                "条件现在就成立：保存时已经成立的不算“刚成立”，要先变得不成立、再成立才运行".into(),
            ),
            SaveCheck::Error(error) => notes.push(format!(
                "照“{}”现在的状态算了一次条件，算不出来（{error}）：字段名写错了、比较了没有的字段？用 state.schema 看有哪些字段；算不出来的时候当不成立，不会运行",
                trigger.state
            )),
        }
        if let Some(reason) = paused {
            notes.push(format!("上次{reason}；这次保存以后重新算"));
        }
        notes
    }

    /// 对局切换：这件事是一局开始或游戏退出，就复位管这个游戏的插件的命名空间下的 `on.when` 和 `ask()` 次数。
    pub(crate) fn match_switched(&mut self, event: &Event) {
        for namespace in kotone_script::triggers::match_switched(event, &self.games) {
            self.edges.reset(&namespace);
            self.asks.reset(&namespace);
        }
    }

    /// 这个游戏关了（插件声明成“游戏关了”的信号，例如游戏库的）：复位管这个游戏的插件的命名空间下的 `on.when` 和 `ask()`
    /// 次数，和以前游戏中心的 `game.stopped` 一样（ADR 069 第 4 期）。
    pub(crate) fn game_stopped(&mut self, game: &str) {
        if game.is_empty() {
            return;
        }
        for namespace in self.games.namespaces(game) {
            self.edges.reset(&namespace);
            self.asks.reset(&namespace);
        }
    }

    /// 状态条件触发的执行要叫她一次：分局的命名空间每局最多 3 次，不分局的每小时最多 3 次；到了返回为什么。
    pub(crate) fn take_ask_at(
        &mut self,
        automation: &str,
        namespace: &str,
        now: u64,
    ) -> Result<(), String> {
        let per_match = self.games.per_match(namespace);
        self.asks.take(automation, namespace, per_match, now)
    }

    /// 刚被停掉的写日志。
    fn log_paused(&mut self) {
        for (id, reason) in self.edges.take_paused() {
            kotone_core::log::log(&format!("automation {id}: {reason}"));
        }
    }
}

fn shared() -> &'static Mutex<Shared> {
    static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
    SHARED.get_or_init(|| Mutex::new(Shared::new()))
}

fn lock() -> std::sync::MutexGuard<'static, Shared> {
    shared().lock().unwrap_or_else(|p| p.into_inner())
}

/// 有开着的状态条件触发的自动化（插件带的实例：关着、插件关着、要等授权的 `on.enabled` 是 false）。
fn armed(automations: &[Automation]) -> Vec<ArmedWhen<'_>> {
    automations
        .iter()
        .filter_map(|a| {
            let trigger = a.on.as_ref()?.as_state()?;
            Some(ArmedWhen { id: &a.id, trigger })
        })
        .collect()
}

/// 一帧交给边沿；清空帧顺便把这个命名空间的 `ask()` 次数清零。
fn handle(shared: &mut Shared, armed: &[ArmedWhen], change: &Change, now: u64) -> Vec<WhenFire> {
    if change.kind == ChangeKind::Cleared {
        shared.asks.reset(&change.namespace);
    }
    let Shared {
        edges, evaluator, ..
    } = shared;
    edges.on_change(armed, change, &*evaluator, now)
}

/// 线程循环的一轮里线程自己的那一份：订阅、手上的自动化列表、上一次对表的时间。
pub(crate) struct WhenLoop {
    watch: WhenWatch,
    automations: Vec<Automation>,
    refreshed: Option<u64>,
}

impl WhenLoop {
    pub(crate) fn new(name: &str) -> Self {
        Self {
            watch: WhenWatch::new(name),
            automations: Vec::new(),
            refreshed: None,
        }
    }

    /// 该对表了没有（`now` 毫秒）。
    pub(crate) fn needs_refresh(&self, now: u64) -> bool {
        self.refreshed.map_or(true, |at| {
            now.saturating_sub(at) >= REFRESH.as_millis() as u64
        })
    }

    /// 对表：照这份自动化列表换订阅（旧订阅里没取的帧照常处理）、装上（保存时记下初始状态的补走一步）。返回要运行的。
    pub(crate) fn refresh(
        &mut self,
        shared: &mut Shared,
        store: &StateStore,
        automations: Vec<Automation>,
        games: GamePlugins,
        now: u64,
    ) -> Vec<WhenFire> {
        self.automations = automations;
        shared.games = games;
        let armed = armed(&self.automations);
        let mut fires = Vec::new();
        if let Some(left) = self.watch.follow(store, WhenEdges::namespaces(&armed)) {
            for change in left {
                fires.extend(handle(shared, &armed, &change, now));
            }
        }
        let Shared {
            edges, evaluator, ..
        } = &mut *shared;
        fires.extend(edges.arm(
            &armed,
            |ns| store.snapshot(ns).map(|s| s.value),
            &*evaluator,
            now,
        ));
        shared.log_paused();
        self.refreshed = Some(now);
        fires
    }

    /// 这一轮最多等多久：下一帧、`for_secs` 到点、该对表，哪个先到。
    pub(crate) fn wait(&self, shared: &Shared, now: u64) -> Duration {
        let refresh = REFRESH.as_millis() as u64;
        let until_refresh = self
            .refreshed
            .map_or(0, |at| (at + refresh).saturating_sub(now));
        let until_due = shared.edges.next_due().map(|due| due.saturating_sub(now));
        Duration::from_millis(until_due.map_or(until_refresh, |due| due.min(until_refresh)))
    }

    /// 处理这一轮：`first`（等到的那一帧）和现在攒着的帧，再看 `for_secs` 有没有到点。返回要运行的。
    pub(crate) fn turn(
        &mut self,
        shared: &mut Shared,
        store: &StateStore,
        first: Option<Change>,
        now: u64,
    ) -> Vec<WhenFire> {
        let armed = armed(&self.automations);
        let mut fires = Vec::new();
        let mut change = first.or_else(|| self.watch.try_recv());
        while let Some(frame) = change {
            fires.extend(handle(shared, &armed, &frame, now));
            change = self.watch.try_recv();
        }
        let Shared {
            edges, evaluator, ..
        } = &mut *shared;
        fires.extend(edges.tick(
            &armed,
            |ns| store.snapshot(ns).map(|s| s.value),
            &*evaluator,
            now,
        ));
        shared.log_paused();
        fires
    }

    pub(crate) fn watching(&self) -> bool {
        self.watch.watching()
    }

    /// 订阅着的命名空间（测试看换订阅）。
    #[cfg(test)]
    pub(crate) fn namespaces(&self) -> Vec<String> {
        self.watch.namespaces().iter().cloned().collect()
    }

    fn recv_timeout(&self, wait: Duration) -> Option<Change> {
        self.watch.recv_timeout(wait)
    }
}

/// 叫醒：存了一条（[`wake`]）。没订阅时线程等在这个条件变量上；订阅着时等在订阅上（[`StateWaker`]）。
struct Wake {
    pending: Mutex<bool>,
    signal: Condvar,
    waker: Mutex<Option<StateWaker>>,
}

fn wake_state() -> &'static Wake {
    static WAKE: OnceLock<Wake> = OnceLock::new();
    WAKE.get_or_init(|| Wake {
        pending: Mutex::new(false),
        signal: Condvar::new(),
        waker: Mutex::new(None),
    })
}

/// 存了一条（`automation::store`）：马上叫醒线程对表，不等 [`REFRESH`]。
pub(crate) fn wake() {
    let wake = wake_state();
    *wake.pending.lock().unwrap_or_else(|p| p.into_inner()) = true;
    wake.signal.notify_all();
    if let Some(waker) = wake
        .waker
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
    {
        waker.wake();
    }
}

fn take_wake() -> bool {
    std::mem::take(
        &mut *wake_state()
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner()),
    )
}

/// 没订阅时等：最多 `wait`，被叫醒就回来（不取走叫醒的标记，下一轮开头取）。
fn sleep_until_woken(wait: Duration) {
    let wake = wake_state();
    let pending = wake.pending.lock().unwrap_or_else(|p| p.into_inner());
    let _ = wake
        .signal
        .wait_timeout_while(pending, wait, |pending| !*pending);
}

/// 存好一条（`automation::store`）：照保存这一刻的快照记下初始状态，返回保存结果里的提醒。
pub(crate) fn saved(automation: &Automation, store: &StateStore) -> Vec<String> {
    let mut shared = lock();
    let now = shared.now_ms();
    shared.saved_at(automation, store, now)
}

/// 对局切换（游戏事件触发的线程转过来）。
pub fn match_switched(event: &Event) {
    lock().match_switched(event);
}

/// 游戏关了（插件声明的“游戏关了”信号，游戏事件触发的线程转过来）。
pub fn game_stopped(game: &str) {
    lock().game_stopped(game);
}

/// 状态条件触发的执行要叫她一次（`DesktopHost::ask_checked`）：到了上限返回为什么。
pub(crate) fn take_ask(automation: &str, namespace: &str) -> Result<(), String> {
    let mut shared = lock();
    let now = shared.now_ms();
    shared.take_ask_at(automation, namespace, now)
}

/// 内置插件（都走插件桥，ADR 068 收尾删了老表）清单里的 `games`：走插件桥的照内置表合成（[`crate::plugins::host::builtin::Builtin::games`]，
/// 加上 `[activation] on_game`）。
pub(crate) fn builtin_game_plugins() -> Vec<(String, Vec<String>)> {
    crate::plugins::plugins::builtins()
        .map(|plugin| {
            let manifest = plugin.manifest();
            (manifest.id.clone(), manifest.games.clone())
        })
        .collect()
}

/// 现在装着的插件各管哪些游戏：内置插件（[`builtin_game_plugins`]）、第三方插件清单的 `games`，插件桥的 `[activation] on_game`。
/// （5a 审查以前第一项只看老表：原神搬上桥以后不再“管原神”，原神退出不复位它的状态表、`ask()` 不按局算。）
fn game_plugins() -> GamePlugins {
    let mut plugins = builtin_game_plugins();
    for plugin in crate::plugins::host::third_party::plugins() {
        let manifest = kotone_plugin_api::Plugin::manifest(plugin.as_ref());
        plugins.push((manifest.id.clone(), manifest.games.clone()));
    }
    if let Some(host) = crate::plugins::host::host() {
        for id in host.ids() {
            if let Some(kotone_plugin::manifest::Start::OnGame(games)) =
                host.manifest(&id).and_then(|m| m.start())
            {
                plugins.push((id, games));
            }
        }
    }
    GamePlugins::new(plugins)
}

fn run(app: &AppHandle, fires: Vec<WhenFire>) {
    for fire in fires {
        super::run_on_when(app, &fire);
    }
}

/// 启动时：起一个线程一轮一轮地转（[`WhenLoop`]）。
pub fn start(app: &AppHandle) {
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-automation-when".into())
        .spawn(move || {
            let store = kotone_core::state::global();
            let mut each = WhenLoop::new("automation.on-when");
            loop {
                let now = lock().now_ms();
                if take_wake() || each.needs_refresh(now) {
                    let automations = super::saved_list(&app);
                    let games = game_plugins();
                    let fires = {
                        let mut shared = lock();
                        let now = shared.now_ms();
                        each.refresh(&mut shared, store, automations, games, now)
                    };
                    *wake_state().waker.lock().unwrap_or_else(|p| p.into_inner()) =
                        each.watch.waker();
                    run(&app, fires);
                }
                let wait = {
                    let shared = lock();
                    each.wait(&shared, shared.now_ms())
                };
                let first = if each.watching() {
                    each.recv_timeout(wait)
                } else {
                    sleep_until_woken(wait);
                    None
                };
                let fires = {
                    let mut shared = lock();
                    let now = shared.now_ms();
                    each.turn(&mut shared, store, first, now)
                };
                run(&app, fires);
            }
        });
}

#[cfg(test)]
#[path = "on_when_tests.rs"]
mod tests;
