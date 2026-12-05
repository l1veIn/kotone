//! 宿主交给包成旧 `Plugin` 的插件（走插件桥的内置插件、第三方插件）的那一份里，“玩家开的”什么时候放行（ADR 061 第 3 期、
//! ADR 062 第 2 期），和“停下”要取消的入口回调。
//!
//! - `Host::mark_player_started`（“玩家开的”停下不停）：玩家刚在这个插件的页面上点了的那一次页面调用（看一眼、不用掉），或者她
//!   处理玩家亲口的话的那一轮里调插件工具的那一次（[`CallScope::players_turn`]）；规则在 `kotone_core::stop`，[`started_by`]
//!   认来历。
//! - 以前这里还管 `Host::say`（插件开着才放行）、`Host::synthesize`（只在入口回调里）、`Host::player_says`：ADR 068 收尾（第 9c 期）
//!   删了外壳的老宿主和这几个方法（走插件桥的插件说话、合成走桥自己的门：`kotone-plugin` 的宿主服务），门跟着删。
//!
//! “那一次调用”是 [`CallScope`]：宿主每调一次插件的工具单独做一份 Host（`plugins::PluginScope`），带着这次调用的范围；调用一结束
//! （返回或被取消）范围就失效，插件把这份 Host 留给后台任务也用不上。插件自己的后台（设置变了时那份 Host）没有范围，一律拒绝。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kotone_core::catalog::Caller;

/// 玩家在插件页面上点的那一下，多久以内算“刚点了”。
pub const CLICK_VALID_FOR: Duration = Duration::from_secs(3);

/// 这个插件的这个工具是哪个入口的方法（不是就 None）：从方法登记里取（ADR 061 第 4 期，
/// `foundation/output/methods.rs`；第 3 期是这里一张临时的表）。第 4 步 3b 以前登记着的是游戏语音插件的 `voice_chat.say`；游戏语音
/// 搬上插件桥以后老插件表里没有登记入口方法的插件了（插件桥的入口回调由新宿主管，`plugins::host::call_method`）；登记着的话，调它的
/// 那一次“停下”能取消（[`EntryCalls`]，`plugins::run_call`）。
pub fn entry_of(plugin: &str, tool: &str) -> Option<&'static str> {
    crate::foundation::output::methods::table().entry_of_tool(plugin, tool)
}

/// 玩家在插件页面上的点击（界面在插件页面上点一下就经 `plugin_page_clicked` 记一笔）。每个插件只记最近一次；只看不用掉
/// （标“玩家开的”，[`PageClicks::fresh`]；6b 以前 `Host::player_says` 放行时用掉它）。
#[derive(Debug, Default)]
pub struct PageClicks(Mutex<HashMap<String, Instant>>);

impl PageClicks {
    pub fn record(&self, plugin: &str, at: Instant) {
        self.0.lock().unwrap().insert(plugin.to_string(), at);
    }

    /// 这个插件 3 秒以内有没有点过（只看，不用掉：标“玩家开的”用）。
    pub fn fresh(&self, plugin: &str, now: Instant) -> bool {
        self.0
            .lock()
            .unwrap()
            .get(plugin)
            .is_some_and(|at| now.saturating_duration_since(*at) <= CLICK_VALID_FOR)
    }
}

/// 全 Kotone 一份。
pub fn page_clicks() -> &'static PageClicks {
    static CLICKS: OnceLock<PageClicks> = OnceLock::new();
    CLICKS.get_or_init(PageClicks::default)
}

/// 一次插件工具调用的范围（交给这次调用的那份 Host 带着）。
#[derive(Debug, Clone)]
pub struct CallScope {
    /// 是这个插件自己的页面调的（`Caller::Plugin{id}` 是它自己；走插件桥的插件的页面调用记为玩家，[`CallScope::page_call`]）。
    page: bool,
    /// 她（前台的主会话）处理玩家亲口的话的那一轮里调的（[`CallScope::players_turn`]）。
    players_turn: bool,
    live: Arc<AtomicBool>,
}

/// 调用结束：放掉它（返回、出错、被取消都会放掉）范围就失效。
#[derive(Debug)]
pub struct CallEnd(Arc<AtomicBool>);

impl Drop for CallEnd {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl CallScope {
    /// `caller` 调 `plugin` 的工具这一次。（以前还带工具名、照方法登记认是不是入口方法，给 `Host::synthesize` 的门用；
    /// 那道门 ADR 068 收尾删了。）
    pub fn open(plugin: &str, caller: &Caller) -> (Self, CallEnd) {
        let live = Arc::new(AtomicBool::new(true));
        let scope = Self {
            page: matches!(caller, Caller::Plugin { id } if id == plugin),
            players_turn: false,
            live: live.clone(),
        };
        (scope, CallEnd(live))
    }

    /// 这一次是她（前台的主会话，`Caller::Companion { background: false }`）在处理玩家亲口的话的那一轮里调的（宿主从这一轮
    /// 记下的玩家原话认，不听插件的）。别的调用方一律不算。
    pub fn players_turn(mut self, caller: &Caller, players_words: bool) -> Self {
        self.players_turn =
            players_words && matches!(caller, Caller::Companion { background: false });
        self
    }

    /// 这一次是这个插件自己的页面调的（`call_from_page` 查过：同一个插件、给页面用的工具）。走插件桥的内置插件的页面调用记为
    /// 玩家（`Caller::Player`），这里补上“是页面”，“玩家开的”照样只认玩家刚点过的那一次（[`started_by`]，第 4 步 4a 音乐）。
    pub fn page_call(mut self, page: bool) -> Self {
        self.page |= page;
        self
    }

    fn live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }
}

/// `Host::mark_player_started`：这一次调用的来历（ADR 062 第 2 期）。玩家刚（3 秒内）在这个插件的页面上点了、页面调的
/// 那一次是 [`StartedBy::PageClick`]（只看点击、不用掉）；她处理玩家亲口的话的那一轮里调的是
/// [`StartedBy::PlayersOwnWords`]；别的（插件后台、调用结束以后、外部 Agent、自动化、热键、没点过的页面）都是 `Other`。
pub fn started_by(
    scope: Option<&CallScope>,
    plugin: &str,
    clicks: &PageClicks,
    now: Instant,
) -> kotone_core::stop::StartedBy {
    use kotone_core::stop::StartedBy;
    match scope {
        Some(scope) if scope.live() && scope.page && clicks.fresh(plugin, now) => {
            StartedBy::PageClick
        }
        Some(scope) if scope.live() && scope.players_turn => StartedBy::PlayersOwnWords,
        _ => StartedBy::Other,
    }
}

/// 能标“玩家开的”的插件（宿主这边的白名单）：停下现在是按插件整个跳过“停下”通知，不是按件取消，所以 ADR 065 的桥按件
/// 取消以前只放音乐一个（同传走后台的事那一路，`agent.start` 的 `playerStarted`）；别的插件标不上。
pub const PLAYER_STARTED_PLUGINS: &[&str] = &["music"];

/// 正在执行的入口回调（ADR 062 第 5 件）：“停下”时全部取消（[`EntryCalls::cancel_all`]）。插件桥（ADR 065）做好以后，
/// 桥照这份名单给插件进程发 MCP 的取消通知。
#[derive(Default)]
pub struct EntryCalls {
    running: Mutex<HashMap<u64, kotone_core::cancel::CancellationToken>>,
    next: std::sync::atomic::AtomicU64,
}

/// 入口回调被“停下”取消时的结果。
pub const ENTRY_STOPPED: &str = "玩家让 Kotone 停下了，这次没做完";

impl EntryCalls {
    /// 跑一次入口回调；“停下”时马上返回 [`ENTRY_STOPPED`]（回调的 future 被丢掉，这一次调用的范围随之失效）。
    pub async fn run<T>(
        &self,
        call: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let cancel = kotone_core::cancel::CancellationToken::default();
        self.running.lock().unwrap().insert(id, cancel.clone());
        struct Done<'a>(&'a EntryCalls, u64);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.running.lock().unwrap().remove(&self.1);
            }
        }
        let _done = Done(self, id);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ENTRY_STOPPED.to_string()),
            result = call => result,
        }
    }

    /// 取消正在执行的全部入口回调。返回几个。
    pub fn cancel_all(&self) -> usize {
        let running = self.running.lock().unwrap();
        for cancel in running.values() {
            cancel.cancel();
        }
        running.len()
    }
}

/// 全 Kotone 一份。
pub fn entry_calls() -> &'static EntryCalls {
    static CALLS: OnceLock<EntryCalls> = OnceLock::new();
    CALLS.get_or_init(EntryCalls::default)
}

/// 全 Kotone 一份：插件标着的“玩家开的”（停下时不给这些插件发“停下”，`plugins::host` 的 `DesktopServices::player_started`）。
pub fn player_started() -> &'static kotone_core::stop::PlayerStarted {
    static MARKS: OnceLock<kotone_core::stop::PlayerStarted> = OnceLock::new();
    MARKS.get_or_init(Default::default)
}

/// 宿主交给一个插件的那一份（`plugins::PluginScope`）里管放行的部分：标“玩家开的”先问它（拒绝时它记日志）。两种来历：插件自己的
/// 后台（[`HostGate::background`]）、调插件工具的那一次（[`HostGate::for_call`]）。只拿插件 id（ADR 068 收尾以前拿整份旧清单，
/// 名字给 `Host::say` 的拒绝用，那道门删了）。
#[derive(Clone)]
pub struct HostGate {
    plugin: String,
    call: Option<CallScope>,
}

impl HostGate {
    /// 插件自己的后台（设置变了）那一份：没有调用范围。
    pub fn background(plugin: &str) -> Self {
        Self {
            plugin: plugin.to_string(),
            call: None,
        }
    }

    /// 调插件工具那一次的那一份。
    pub fn for_call(plugin: &str, scope: CallScope) -> Self {
        Self {
            plugin: plugin.to_string(),
            call: Some(scope),
        }
    }

    fn refused(&self, what: &str, refusal: String) -> Result<(), String> {
        kotone_core::log::log(&format!("插件 {} 要{what}，没给（{refusal}）", self.plugin));
        Err(refusal)
    }

    /// `Host::mark_player_started`：照这一次调用的来历（[`started_by`]）在 `marks` 里标上；不是那两种时机就拒绝（记日志）。
    pub fn mark_player_started(
        &self,
        marks: &kotone_core::stop::PlayerStarted,
        key: &str,
        clicks: &PageClicks,
        now: Instant,
    ) -> Result<(), String> {
        if !PLAYER_STARTED_PLUGINS.contains(&self.plugin.as_str()) {
            return self.refused(
                "标“玩家开的”",
                "这个插件还不能标“玩家开的”（插件桥按件取消以前只有音乐能标）".to_string(),
            );
        }
        let by = started_by(self.call.as_ref(), &self.plugin, clicks, now);
        match marks.mark(&self.plugin, key, by) {
            Ok(()) => {
                kotone_core::log::log(&format!(
                    "插件 {} 的 {key} 标成了“玩家开的”（{by:?}）",
                    self.plugin
                ));
                Ok(())
            }
            Err(refusal) => self.refused("标“玩家开的”", refusal.to_string()),
        }
    }

    /// `Host::clear_player_started`。
    pub fn clear_player_started(&self, marks: &kotone_core::stop::PlayerStarted, key: &str) {
        marks.clear(&self.plugin, key);
    }
}

#[cfg(test)]
mod tests;
