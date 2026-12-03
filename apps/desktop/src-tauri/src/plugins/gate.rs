//! 堵上插件绕过开关的口子（ADR 061 第 3 期）：宿主交给插件的三样“让她出声 / 替玩家开口”的本事什么时候放行。
//!
//! - `Host::say`：插件开着才放行（[`say_refusal`]）；放行的进地基唯一的说话队列，来源记 `Caller::Plugin{id}`。
//! - `Host::synthesize`：只在入口回调里（方法登记里登记过的入口方法正被调用的那一次，[`entry_of`]、[`synthesize_refusal`]）。
//! - `Host::player_says`：只在“玩家刚在这个插件的页面上点了”的那一次页面调用里（[`PageClicks`]：宿主记下点击，3 秒内
//!   有效、用一次就没了，[`player_says_refusal`]）。
//! - `Host::mark_player_started`（ADR 062 第 2 期，“玩家开的”停下不停）：同样的页面点击（看一眼、不用掉），或者她处理玩家
//!   亲口的话的那一轮里调插件工具的那一次（[`CallScope::players_turn`]）；规则在 `kotone_core::stop`，[`started_by`] 认来历。
//!
//! “那一次调用”是 [`CallScope`]：宿主每调一次插件的工具单独做一份 Host，带着这次调用的范围；调用一结束（返回或被取消）
//! 范围就失效，插件把这份 Host 留给后台任务也用不上。插件自己的后台（启动时那份 Host）没有范围，一律拒绝。
//! 这三个方法在 ADR 068 所有插件重做完以后从桥上消失。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kotone_core::catalog::Caller;

/// 玩家在插件页面上点的那一下，多久以内算“刚点了”。
pub const CLICK_VALID_FOR: Duration = Duration::from_secs(3);

/// 这个老插件表里的插件的这个工具是哪个入口的方法（不是就 None）：从方法登记里取（ADR 061 第 4 期，
/// `foundation/output/methods.rs`；第 3 期是这里一张临时的表）。第 4 步 3b 以前登记着的是游戏语音插件的 `voice_chat.say`；游戏语音
/// 搬上插件桥以后老插件表里没有登记入口方法的插件了（插件桥的入口回调由新宿主管，`plugins::host::call_method`），这道门照旧留着
/// （老宿主的 `Host::synthesize` 还在，`kotone-plugin-api` 这一步不删）。
pub fn entry_of(plugin: &str, tool: &str) -> Option<&'static str> {
    crate::foundation::output::methods::table().entry_of_tool(plugin, tool)
}

/// 玩家在插件页面上的点击（界面在插件页面上点一下就经 `plugin_page_clicked` 记一笔）。每个插件只记最近一次；
/// [`PageClicks::take`] 用掉它。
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

    /// 用掉这个插件最近一次点击：3 秒以内的算数（用过、过期的都清掉）。
    pub fn take(&self, plugin: &str, now: Instant) -> bool {
        self.0
            .lock()
            .unwrap()
            .remove(plugin)
            .is_some_and(|at| now.saturating_duration_since(at) <= CLICK_VALID_FOR)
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
    /// 是这个插件自己的页面调的（还没迁的内置插件：`Caller::Plugin{id}` 是它自己；走插件桥的内置插件：[`CallScope::page_call`]）。
    page: bool,
    /// 调的是不是入口的方法。
    entry: bool,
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
    /// `caller` 调 `plugin` 的 `tool` 这一次。
    pub fn open(plugin: &str, tool: &str, caller: &Caller) -> (Self, CallEnd) {
        Self::open_in(
            crate::foundation::output::methods::table(),
            plugin,
            tool,
            caller,
        )
    }

    /// [`CallScope::open`]，入口方法照 `table` 认（测试给一张自己登记的表）。
    pub fn open_in(
        table: &kotone_core::output::method::MethodTable,
        plugin: &str,
        tool: &str,
        caller: &Caller,
    ) -> (Self, CallEnd) {
        let live = Arc::new(AtomicBool::new(true));
        let scope = Self {
            page: matches!(caller, Caller::Plugin { id } if id == plugin),
            entry: table.entry_of_tool(plugin, tool).is_some(),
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

/// `Host::say`：插件关着就拒绝。
pub fn say_refusal(enabled: bool, name: &str) -> Option<String> {
    (!enabled).then(|| format!("「{name}」插件关着，不能让她说话"))
}

/// `Host::synthesize`：只在入口回调（登记过的入口方法正被调用）里放行。
pub fn synthesize_refusal(scope: Option<&CallScope>) -> Option<&'static str> {
    match scope {
        Some(scope) if scope.live() && scope.entry => None,
        _ => Some("只有在入口回调里（例如 game_voice.say 的方法）才能用她的声音合成"),
    }
}

/// `Host::player_says`：只在玩家刚（3 秒内）在这个插件的页面上点了、页面调的那一次里放行；放行就用掉这次点击。
pub fn player_says_refusal(
    scope: Option<&CallScope>,
    plugin: &str,
    clicks: &PageClicks,
    now: Instant,
) -> Option<&'static str> {
    match scope {
        Some(scope) if scope.live() && scope.page => (!clicks.take(plugin, now))
            .then_some("玩家没有刚在这个插件的页面上点过，不能替玩家说话"),
        _ => Some("只有玩家在这个插件的页面上点了，那一次才能替玩家说话"),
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

/// 能标“玩家开的”的插件（宿主这边的白名单）：停下现在是按插件整个跳过 `stop` 钩子，不是按件取消，所以 ADR 065 的桥按件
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

/// 全 Kotone 一份：插件标着的“玩家开的”（停下时不调这些插件的 `stop` 钩子）。
pub fn player_started() -> &'static kotone_core::stop::PlayerStarted {
    static MARKS: OnceLock<kotone_core::stop::PlayerStarted> = OnceLock::new();
    MARKS.get_or_init(Default::default)
}

/// 只在玩家在插件页面上点了时才能调的工具（宿主标记，ADR 061 第 3 期）：它们替玩家对她说一句（`Host::player_says`），
/// 别人（外部 Agent、她、热键、自动化）调了一定被拒。工具服务在问玩家之前就拒（[`click_only_refusal`]），免得弹一张
/// 权限卡片、玩家点了允许再失败。（第 4 步 6a 同传搬上插件桥：以前叫 `interpreter.start / stop`，名字让给了“开始听”那几个新工具。）
pub const PLAYER_CLICK_ONLY: &[(&str, &str)] = &[
    ("interpreter", "interpreter.page.start"),
    ("interpreter", "interpreter.page.stop"),
];

/// `caller` 调 `tool` 一定会被拒的原因：`tool` 是 [`PLAYER_CLICK_ONLY`] 里的、`caller` 又不是那个插件自己的页面（老表里的插件
/// 的页面调用记为插件自己；走插件桥的记为玩家，`plugins::page_caller`——放不放行最后照样是 [`player_says_refusal`]：只认
/// 这个插件的页面刚被点过的那一次页面调用）。
pub fn click_only_refusal(caller: &Caller, tool: &str) -> Option<String> {
    let (plugin, _) = PLAYER_CLICK_ONLY.iter().find(|(_, t)| *t == tool)?;
    if matches!(caller, Caller::Plugin { id } if id == plugin) || *caller == Caller::Player {
        return None;
    }
    let name = super::plugins::builtins()
        .find(|p| p.manifest().id == *plugin)
        .map_or(plugin.to_string(), |p| p.manifest().name.clone());
    Some(format!(
        "{tool} 是「{name}」页面上的按钮，替玩家对她说一句，只在玩家自己在那个页面上点了时能用；别人调不了，请让玩家在 Kotone 里点"
    ))
}

/// 宿主交给一个插件的那一份里管放行的部分：`DesktopHost` 带着它，`say` / `synthesize` / `player_says` 先问它（拒绝时它记日志）。
/// 两种来历和 `DesktopHost` 的两个构造一一对应：插件自己的后台（[`HostGate::background`]）、调插件工具的那一次
/// （[`HostGate::for_call`]）。
#[derive(Clone)]
pub struct HostGate {
    manifest: kotone_plugin_api::Manifest,
    call: Option<CallScope>,
}

impl HostGate {
    /// 插件自己的后台（启动时、设置变了、素材）那一份：没有调用范围。
    pub fn background(manifest: &kotone_plugin_api::Manifest) -> Self {
        Self {
            manifest: manifest.clone(),
            call: None,
        }
    }

    /// 调插件工具那一次的那一份。
    pub fn for_call(manifest: &kotone_plugin_api::Manifest, scope: CallScope) -> Self {
        Self {
            manifest: manifest.clone(),
            call: Some(scope),
        }
    }

    fn refused(&self, what: &str, refusal: String) -> Result<(), String> {
        kotone_core::log::log(&format!(
            "插件 {} 要{what}，没给（{refusal}）",
            self.manifest.id
        ));
        Err(refusal)
    }

    /// `Host::say`：照现在的设置，插件开着才放行（发起时、轮到开口前各问一次）。
    pub fn say(&self, settings: &kotone_core::settings::Settings) -> Result<(), String> {
        match say_refusal(self.manifest.enabled_in(settings), &self.manifest.name) {
            Some(refusal) => self.refused("说一句", refusal),
            None => Ok(()),
        }
    }

    /// `Host::synthesize`。
    pub fn synthesize(&self) -> Result<(), String> {
        match synthesize_refusal(self.call.as_ref()) {
            Some(refusal) => self.refused("合成她的声音", refusal.to_string()),
            None => Ok(()),
        }
    }

    /// `Host::mark_player_started`：照这一次调用的来历（[`started_by`]）在 `marks` 里标上；不是那两种时机就拒绝（记日志）。
    pub fn mark_player_started(
        &self,
        marks: &kotone_core::stop::PlayerStarted,
        key: &str,
        clicks: &PageClicks,
        now: Instant,
    ) -> Result<(), String> {
        if !PLAYER_STARTED_PLUGINS.contains(&self.manifest.id.as_str()) {
            return self.refused(
                "标“玩家开的”",
                "这个插件还不能标“玩家开的”（插件桥按件取消以前只有音乐能标）".to_string(),
            );
        }
        let by = started_by(self.call.as_ref(), &self.manifest.id, clicks, now);
        match marks.mark(&self.manifest.id, key, by) {
            Ok(()) => {
                kotone_core::log::log(&format!(
                    "插件 {} 的 {key} 标成了“玩家开的”（{by:?}）",
                    self.manifest.id
                ));
                Ok(())
            }
            Err(refusal) => self.refused("标“玩家开的”", refusal.to_string()),
        }
    }

    /// `Host::clear_player_started`。
    pub fn clear_player_started(&self, marks: &kotone_core::stop::PlayerStarted, key: &str) {
        marks.clear(&self.manifest.id, key);
    }

    /// `Host::player_says`：放行就用掉 `clicks` 里这个插件的那次点击。
    pub fn player_says(&self, clicks: &PageClicks, now: Instant) -> Result<(), String> {
        match player_says_refusal(self.call.as_ref(), &self.manifest.id, clicks, now) {
            Some(refusal) => self.refused("替玩家说话", refusal.to_string()),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
