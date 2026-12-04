//! 原神插件的本事（工具、后台循环），经插件桥做（第 4 步 5a，ADR 068）。以前在老宿主的 `Plugin` 里，宿主给的那几样换成了桥：
//!
//! - 启动 BetterGI：`kotone/desktop.open`（宿主以玩家的普通权限打开，ADR 044；以前是 `detached::spawn_detached`）。
//! - 原神允不允许自动化输入：`kotone/game_input.allowed`（宿主照权限表和游戏库判，插件报原神的进程名、不写游戏 id；以前插件自己
//!   读权限表和游戏库）。
//! - BetterGI 开着没有：插件自己看进程（[`crate::system`]；以前问老宿主的 `process_ids`）。
//! - 设置（`path`）：`kotone/settings.get`；数据目录：握手时宿主给的；日志：MCP 日志（以前是 `kotone_core::log`）。
//! - 卡片：以前插件自己推“BetterGI 的运行”；现在只报事件（[`crate::runs`]），卡片是自带的自动化“BetterGI 任务进度”放的。
//! - 状态表（`[state]`）：找没找到 BetterGI、开着没有、接收端开着没有、Webhook 指没指向 Kotone、正在跑什么、上次结果（变了才
//!   写）；找不到 BetterGI、接收端开不了时数据源 `bettergi` 报不可用（`kotone/source.status`）。
//!
//! 插件开着就一直开着（玩家玩别的游戏时也是），后台每 [`TICK`] 看一眼，所以那一眼要便宜（5a 审查）：找 BetterGI 要看各盘、
//! 开始菜单，找到的记住（连版本），改了设置、隔 [`RELOCATE`] 才重新找，没找到时越隔越久；设置也记住，改了才重读；BetterGI 的
//! 配置改了（修改时间变了）才重读；看进程（拍快照）只在有运行开着、或者刚有人调过工具（插件页开着时每 5 秒调一次 status）时。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kotone_plugin::bridge::EmitParams;
use kotone_plugin::sdk::{Bridge, LogLevel, ToolOutput};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

use crate::bgi::{self, ConfigBits, Install};
use crate::runs::{self, Kind, Planned, Tracker};
use crate::system::System;
use crate::{install, jsonedit, launch, webhook, SOURCE};

/// “一键填好”前的备份留几份。
pub const BACKUPS_KEPT: usize = 5;
/// 后台多久看一眼（太久的运行收起、计划的运行记录、状态表）。
pub const TICK: Duration = Duration::from_secs(5);
/// 找到了 BetterGI 以后隔多久重新找一次（装到别处、删了）。
pub const RELOCATE: Duration = Duration::from_secs(5 * 60);
/// 没找到时后台最长隔多久再找（5、10、20、40 分钟，再往后都是这么久）。
pub const RELOCATE_MAX: Duration = Duration::from_secs(60 * 60);
/// 没找到时，调工具（玩家刚装好、开着插件页）隔多久就再找。
pub const TOOL_RETRY: Duration = Duration::from_secs(30);
/// 调了工具以后多久算“有人在看”（这段时间里后台也看 BetterGI 开着没有）。
pub const WATCH: Duration = Duration::from_secs(30);
/// 数据目录里 Kotone 第一次改 BetterGI 的配置之前 Webhook 那两个键的值（不轮换；改回以后删掉）。
pub const ORIGINAL: &str = "original.json";
/// 设置里的字段：BetterGI 的目录。
pub const SETTING_PATH: &str = crate::upgrade::PATH;
/// 没找到 BetterGI 时数据源 `bettergi` 用不了的原因（插件页上面那一行，宿主照插件的翻译换；字一个没改，5b 抽成常量给英文测试认）。
pub const NOT_FOUND_REASON: &str = "没找到 BetterGI：在插件的设置里填它的目录（有 BetterGI.exe 的那个），或者装在常见位置（例如 D:\\BetterGI）";

/// 开不了接收 BetterGI 通知的本机端口时数据源 `bettergi` 用不了的原因：固定的一句（宿主照插件的翻译换）。
pub const PORT_REASON: &str = "开不了接收 BetterGI 通知的本机端口";

/// [`PORT_REASON`] 加上括号里的系统错误（全角括号：宿主只翻译括号前面那句，括号里的照原样，插件标准 5.2 `source.status`）。
pub fn port_reason(error: &str) -> String {
    if error.is_empty() {
        PORT_REASON.to_string()
    } else {
        format!("{PORT_REASON}（{error}）")
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 插件的数据目录（宿主给的）。
pub fn data_dir(bridge: &Bridge) -> Result<PathBuf, String> {
    bridge
        .dirs()
        .map(|d| PathBuf::from(d.data))
        .ok_or_else(|| "Kotone 没给原神插件数据目录".to_string())
}

/// 找 BetterGI 的结果：安装、从哪找到的、版本（读 exe 的版本信息，跟着记住）；没找到时看过哪些地方。
pub type Located = Result<(Install, install::Found, Option<String>), Vec<String>>;

/// 谁要找 BetterGI。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// 后台每一眼
    Background,
    /// 调工具（她、页面、自动化）
    Tool,
}

/// 记住的上一次找 BetterGI。
#[derive(Clone)]
struct Remembered {
    /// 照哪个设置找的
    setting: String,
    found: Located,
    at: Instant,
    /// 连着几次没找到（后台照它越隔越久）
    misses: u32,
}

impl Remembered {
    /// 隔多久再找。
    fn wait(&self, why: Why) -> Duration {
        match (&self.found, why) {
            (Ok(_), _) => RELOCATE,
            (Err(_), Why::Tool) => TOOL_RETRY,
            (Err(_), Why::Background) => RELOCATE
                .saturating_mul(1 << self.misses.min(4))
                .min(RELOCATE_MAX),
        }
    }
}

/// 原神插件。
pub struct Genshin {
    system: Arc<dyn System>,
    /// 后台多久看一眼（[`TICK`]；测试调短）。
    tick: Duration,
    /// 设置里的路径（第一次用时读；改了设置时忘掉，下次重读）。
    setting: Mutex<Option<String>>,
    /// 上一次找 BetterGI（[`Genshin::locate`]）。
    located: Mutex<Option<Remembered>>,
    /// 一次只找一个（[`Genshin::locate`]）：同时来的等前一个找完、用它记住的结果。
    locating: tokio::sync::Mutex<()>,
    /// 有人在看到这一刻（Unix 毫秒）：调工具往后推 [`WATCH`]。
    watched_until: AtomicU64,
    /// BetterGI 的配置里状态表要的那几项：config.json 的修改时间变了才重读。
    config: Mutex<Option<(PathBuf, SystemTime, ConfigBits)>>,
    tracker: Mutex<Option<Tracker>>,
    /// 接收端：地址、开着没有、开不了的原因。
    endpoint: Mutex<Option<webhook::Endpoint>>,
    listening: AtomicBool,
    server_error: Mutex<String>,
    /// 接收端的第几代（插件停了、重开时旧的那个停下）。
    generation: Arc<AtomicU64>,
    /// 接收端收到的通知交给后台循环（循环里报事件）。
    notices: Mutex<Option<mpsc::UnboundedSender<runs::Notice>>>,
    /// 上一次写进状态表的（变了才写）。
    published: Mutex<Option<Map<String, Value>>>,
    /// 上一次报的数据源状态（变了才报）。
    source: Mutex<Option<(bool, Option<String>)>>,
}

impl Genshin {
    pub fn new(system: Arc<dyn System>, tick: Duration) -> Arc<Self> {
        Arc::new(Self {
            system,
            tick,
            setting: Mutex::new(None),
            located: Mutex::new(None),
            locating: tokio::sync::Mutex::new(()),
            watched_until: AtomicU64::new(0),
            config: Mutex::new(None),
            tracker: Mutex::new(None),
            endpoint: Mutex::new(None),
            listening: AtomicBool::new(false),
            server_error: Mutex::new(String::new()),
            generation: Arc::new(AtomicU64::new(0)),
            notices: Mutex::new(None),
            published: Mutex::new(None),
            source: Mutex::new(None),
        })
    }

    /// 改运行记录：第一次用时从数据目录读，有要报的事就存回去。回（结果，要报的事）。
    fn with_tracker<T>(
        &self,
        data: Option<&Path>,
        f: impl FnOnce(&mut Tracker) -> (T, Vec<Planned>),
    ) -> (T, Vec<Planned>) {
        let mut guard = self.tracker.lock().unwrap();
        let tracker = guard.get_or_insert_with(|| {
            data.and_then(|d| std::fs::read_to_string(d.join("runs.json")).ok())
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default()
        });
        let (value, planned) = f(tracker);
        if let (false, Some(data)) = (planned.is_empty(), data) {
            if std::fs::create_dir_all(data).is_ok() {
                if let Ok(text) = serde_json::to_string_pretty(&*tracker) {
                    let _ = std::fs::write(data.join("runs.json"), text);
                }
            }
        }
        (value, planned)
    }

    fn tracker_snapshot(&self, data: Option<&Path>) -> Tracker {
        self.with_tracker(data, |t| (t.clone(), Vec::new())).0
    }

    /// 报事件（报在原神上）。数据开关关着（`source_off`）、别的原因没报出去的只记日志。
    async fn report(&self, bridge: &Bridge, planned: Vec<Planned>) {
        for p in planned {
            let event = p.event.clone();
            let params = EmitParams {
                event: p.event,
                data: Value::Object(p.data),
                game: Some(runs::GAME.to_string()),
                match_id: None,
                game_time: None,
            };
            if let Err(e) = bridge.emit_with(params).await {
                bridge
                    .log(LogLevel::Debug, format!("{event} 没报出去：{e}"))
                    .await;
            }
        }
    }

    /// 看进程：BetterGI 开着没有。
    fn running(&self) -> bool {
        self.system.bettergi_running()
    }

    /// 有人调了工具（插件页开着时每 5 秒调一次 status）：接下来 [`WATCH`] 里后台也看 BetterGI 开着没有。
    fn touch(&self) {
        self.watched_until
            .store(now_ms() + WATCH.as_millis() as u64, Ordering::SeqCst);
    }

    fn watched(&self) -> bool {
        now_ms() < self.watched_until.load(Ordering::SeqCst)
    }

    /// 改了设置：忘掉记住的设置和找到的 BetterGI，下次重读、重新找。正在找的（[`Genshin::locate`]）先等它找完再忘：不然
    /// 它找完会把照旧设置找到的写回去，下一眼当成刚找过、不再找。
    pub async fn forget(&self) {
        let _one_at_a_time = self.locating.lock().await;
        *self.setting.lock().unwrap() = None;
        *self.located.lock().unwrap() = None;
        *self.config.lock().unwrap() = None;
    }

    /// 设置里的路径（空 = 自己找）：记住，改了设置才重读。读不了时当空、下次再读。
    async fn setting(&self, bridge: &Bridge) -> String {
        if let Some(setting) = self.setting.lock().unwrap().clone() {
            return setting;
        }
        let Ok(settings) = bridge.settings().await else {
            return String::new();
        };
        let setting = settings
            .values
            .get(SETTING_PATH)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        *self.setting.lock().unwrap() = Some(setting.clone());
        setting
    }

    /// 找 BetterGI（照设置 `path`，空 = 自己找）：记住上一次的结果。改了设置马上重新找（[`Genshin::forget`]）；找到了隔
    /// [`RELOCATE`] 再找一次；没找到时后台越隔越久（[`Remembered::wait`]），调工具的隔 [`TOOL_RETRY`] 就再找。
    ///
    /// 一次只找一个：改了设置时，设置改了的那一眼和后台的一眼会同时到，都看见“没记住”，以前各找一遍（找要看各盘、开始菜单，
    /// 不便宜）；现在后到的等先到的找完，用它记住的。
    async fn locate(&self, bridge: &Bridge, why: Why) -> Located {
        let _one_at_a_time = self.locating.lock().await;
        let setting = self.setting(bridge).await;
        let remembered = self.located.lock().unwrap().clone();
        if let Some(r) = remembered.as_ref().filter(|r| r.setting == setting) {
            if r.at.elapsed() < r.wait(why) {
                return r.found.clone();
            }
        }
        let system = self.system.clone();
        let looking = setting.clone();
        let found = tokio::task::spawn_blocking(move || {
            system.locate(&looking).map(|(install, from)| {
                let version = install::version(&install.exe);
                (install, from, version)
            })
        })
        .await
        .unwrap_or_else(|_| Err(Vec::new()));
        let misses = match (&found, &remembered) {
            (Err(_), Some(r)) if r.found.is_err() && r.setting == setting => {
                r.misses.saturating_add(1)
            }
            _ => 0,
        };
        *self.located.lock().unwrap() = Some(Remembered {
            setting,
            found: found.clone(),
            at: Instant::now(),
            misses,
        });
        found
    }

    /// 状态表要的 BetterGI 配置那几项：config.json 改了（修改时间变了）才重读。
    fn config_bits(&self, install: &Install) -> ConfigBits {
        let path = install.config_path();
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let mut guard = self.config.lock().unwrap();
        if let (Some((was, at, bits)), Some(modified)) = (guard.as_ref(), modified) {
            if *was == path && *at == modified {
                return bits.clone();
            }
        }
        let bits = bgi::read_json(&path)
            .map(|c| bgi::config_bits(&c))
            .unwrap_or_default();
        *guard = modified.map(|m| (path, m, bits.clone()));
        bits
    }

    /// 接收端的地址（第一次用时从数据目录读，没有就新起一个）。
    fn endpoint(&self, data: Option<&Path>) -> Option<webhook::Endpoint> {
        let mut guard = self.endpoint.lock().unwrap();
        if guard.is_none() {
            *guard = data.and_then(|d| webhook::Endpoint::load_or_create(d).ok());
        }
        guard.clone()
    }

    fn webhook_url(&self, data: Option<&Path>) -> Option<String> {
        self.endpoint(data).as_ref().map(webhook::Endpoint::url)
    }

    /// BetterGI 配置里的地址就是现在的接收端（通知收得到）。
    fn points_here(&self, data: Option<&Path>, configured: &str) -> bool {
        self.endpoint(data).is_some_and(|e| e.is(configured))
    }

    /// `genshin.list`
    pub async fn list(&self, bridge: &Bridge) -> Value {
        self.touch();
        let (install, _, version) = match self.locate(bridge, Why::Tool).await {
            Ok(found) => found,
            Err(searched) => return not_found(searched),
        };
        let selected = bgi::read_json(&install.config_path())
            .map(|c| bgi::config_bits(&c).selected_dragon)
            .unwrap_or_default();
        let dragons: Vec<Value> = bgi::one_dragon(&install)
            .into_iter()
            .map(|name| json!({"name": name, "selected": name == selected}))
            .collect();
        json!({
            "status": "ok",
            "oneDragon": dragons,
            "groups": bgi::groups(&install),
            "plans": bgi::plans(&install),
            "plansSupported": install::at_least(version.as_deref(), 0, 67).unwrap_or_else(|| bgi::has_pulonia(&install)),
        })
    }

    /// `genshin.stop`
    pub async fn stop(&self, bridge: &Bridge) -> Value {
        self.touch();
        let hotkey = self
            .locate(bridge, Why::Tool)
            .await
            .ok()
            .and_then(|(i, _, _)| bgi::read_json(&i.config_path()))
            .map(|c| bgi::config_bits(&c).cancel_hotkey)
            .unwrap_or_default();
        json!({"status": "no_stop_api", "text": stop_text(&hotkey), "hotkey": hotkey})
    }

    /// `genshin.status`：给页面的全份（structured）和给她的短的（文字）。上次的结果（`last`）带完整的原因：卡片的一行字最多 40
    /// 个字，她要原因调这个（技能里写着）。
    pub async fn status(&self, bridge: &Bridge) -> ToolOutput {
        self.touch();
        let (install, found, version) = match self.locate(bridge, Why::Tool).await {
            Ok(found) => found,
            Err(searched) => return ToolOutput::json(not_found(searched)),
        };
        let data = data_dir(bridge).ok();
        let data = data.as_deref();
        let bits = bgi::read_json(&install.config_path())
            .map(|c| bgi::config_bits(&c))
            .unwrap_or_default();
        let running = self.running();
        let tracker = self.tracker_snapshot(data);
        let url = self.webhook_url(data);
        let to_kotone = bits.webhook_enabled && self.points_here(data, &bits.webhook_endpoint);
        let health = match &bits.external {
            Some(e) if running && e.http_api && !e.token.is_empty() => {
                webhook::get_json(e.port, "/api/v1/health", &e.token).await
            }
            _ => None,
        };
        let automation = match input_allowed(bridge).await {
            Ok(()) => json!({"allowed": true}),
            Err(text) => json!({"allowed": false, "text": text}),
        };
        let queue = bgi::plan_queue(&install);
        let history = bgi::plan_history(&install, 5);
        let current: Vec<&runs::Run> = tracker.current();
        let last = tracker.recent.front().map(last_result);
        let full = json!({
            "status": "ok",
            "install": {
                "dir": install.dir.display().to_string(),
                "exe": install.exe.display().to_string(),
                "version": version,
                "found": found,
            },
            "running": running,
            "webhook": {
                "url": url,
                "listening": self.listening.load(Ordering::SeqCst),
                "error": self.server_error.lock().unwrap().clone(),
                "enabled": bits.webhook_enabled,
                "configured": !bits.webhook_endpoint.is_empty(),
                "toKotone": to_kotone,
                "lastNoticeAtMs": tracker.last_notice_ms,
                "lastTestAtMs": tracker.last_test_ms,
            },
            "external": bits.external,
            "health": health,
            "plans": {"supported": install::at_least(version.as_deref(), 0, 67).unwrap_or_else(|| bgi::has_pulonia(&install)), "queue": queue, "recent": history},
            "current": current,
            "last": last,
            "recent": tracker.recent.iter().take(10).collect::<Vec<_>>(),
            "log": bgi::log_tail(&install, 12),
            "stop": stop_text(&bits.cancel_hotkey),
            "automation": automation,
        });
        let brief = |r: &runs::Run| json!({"kind": r.kind, "name": r.name, "status": r.status, "step": r.step, "message": r.message, "error": r.error});
        let content = json!({
            "status": "ok",
            "version": version,
            "running": running,
            "current": current.iter().map(|r| brief(r)).collect::<Vec<_>>(),
            "last": last,
            "recent": tracker.recent.iter().take(3).map(brief).collect::<Vec<_>>(),
            "planQueue": {"active": queue.active.iter().map(|r| json!({"plan": r.plan_name, "status": r.status})).collect::<Vec<_>>(), "pending": queue.pending},
            "webhookToKotone": to_kotone,
            "lastLog": bgi::log_tail(&install, 3).into_iter().map(|l| format!("{} {} {}", l.time, l.level, l.text)).collect::<Vec<_>>(),
        });
        ToolOutput {
            text: content.to_string(),
            structured: Some(full),
        }
    }

    /// `genshin.run`
    pub async fn run(&self, bridge: &Bridge, args: &Value) -> Result<Value, String> {
        let request = launch::Request::from_args(args)?;
        self.touch();
        if let Err(text) = input_allowed(bridge).await {
            return Ok(json!({"status": "not_allowed", "text": text}));
        }
        let (install, _, version) = match self.locate(bridge, Why::Tool).await {
            Ok(found) => found,
            Err(searched) => return Ok(not_found(searched)),
        };
        let request = match launch::resolve(&request, &install, version.as_deref()) {
            Ok(r) => r,
            Err(text) => return Ok(json!({"status": "not_found", "text": text})),
        };
        let running = self.running();
        if running && request.kind != Kind::Plan {
            return Ok(json!({
                "status": "busy",
                "text": "BetterGI 已经开着：它开着时 Kotone 只能交给它计划。一条龙和配置组请在 BetterGI 里点开始，或者先关掉 BetterGI 再让我启动（开着的 BetterGI 收到转过去的一条龙、配置组只会把窗口拿到前面，不会开始跑）。",
            }));
        }
        let command = launch::command(&install.exe, &launch::args(&request));
        bridge
            .desktop_open(&command)
            .await
            .map_err(|e| format!("启动 BetterGI 失败：{e}"))?;
        let name = request.display_name(&bgi::plans(&install));
        let plan_id = if request.kind == Kind::Plan {
            request.name.clone()
        } else {
            String::new()
        };
        let data = data_dir(bridge).ok();
        let data = data.as_deref();
        let ((), planned) = self.with_tracker(data, |t| {
            (
                (),
                t.launched(request.kind, &name, &request.groups, &plan_id, now_ms()),
            )
        });
        self.report(bridge, planned).await;
        let bits = bgi::read_json(&install.config_path())
            .map(|c| bgi::config_bits(&c))
            .unwrap_or_default();
        let to_kotone = bits.webhook_enabled && self.points_here(data, &bits.webhook_endpoint);
        let mut notes = vec!["BetterGI 起来时可能要一次管理员权限（Windows 会问）".to_string()];
        if running {
            notes.push("BetterGI 已经开着：计划交给了开着的那个（排进它的队列）".into());
        }
        if !to_kotone && request.kind != Kind::Plan {
            notes.push(
                "BetterGI 的通知 Webhook 没指向 Kotone：跑完不会自动告诉玩家（插件页可以一键填好）"
                    .into(),
            );
        }
        Ok(json!({
            "status": "started",
            "kind": request.kind,
            "name": name,
            "forwarded": running,
            "webhookToKotone": to_kotone,
            "notes": notes,
        }))
    }

    /// `genshin.webhook`（只给页面）：BetterGI 没开着时，把它的通知 Webhook 指向 Kotone。现在还不指向 Kotone（地址不是
    /// Kotone 的 `/genshin/<令牌>`）时先记下那两个键原来的值（[`ORIGINAL`]，卸载时照它改回）、备份整份配置；已经指向 Kotone 的
    /// （再点一次、端口换过以后再填）不再备份，原值不动（5a 审查：以前每点一次备份一份，留 5 份，点多了 Kotone 改之前的那份被
    /// 挤掉，卸载时改不回去）。
    pub async fn fill_webhook(&self, bridge: &Bridge) -> Result<Value, String> {
        self.touch();
        let (install, _, _) = match self.locate(bridge, Why::Tool).await {
            Ok(found) => found,
            Err(searched) => return Ok(not_found(searched)),
        };
        if self.running() {
            return Ok(json!({
                "status": "busy",
                "text": "BetterGI 开着时不能改它的配置（它会把改动盖回去）。先关掉 BetterGI 再点，或者照下面的地址在它的通知设置里自己填。",
            }));
        }
        let data = data_dir(bridge)?;
        let endpoint = self.endpoint(Some(&data)).ok_or("Webhook 地址还没准备好")?;
        let url = endpoint.url();
        let path = install.config_path();
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("读不了 BetterGI 的配置：{e}"))?;
        let edited = jsonedit::set_in_object(
            &text,
            "notificationConfig",
            &[
                ("webhookEnabled", json!(true)),
                ("webhookEndpoint", json!(url)),
            ],
        )?;
        let now = bgi::config_bits(&serde_json::from_str(&text).unwrap_or(Value::Null));
        let newest = backups(&data).pop();
        let backup = match newest {
            // 已经指向 Kotone、备份过：页面照旧说备份在哪（Kotone 改之前的那份）
            Some(newest) if endpoint.ours(&now.webhook_endpoint) => newest,
            _ => {
                if !endpoint.ours(&now.webhook_endpoint) {
                    remember_original(&data, &text)?;
                }
                backup(&data, &text)?
            }
        };
        if edited != text {
            write_config(&path, &edited)?;
        }
        *self.config.lock().unwrap() = None;
        Ok(json!({"status": "filled", "url": url, "backup": backup.display().to_string()}))
    }

    /// `genshin.cleanup`（卸载时，清单 `[declares] cleanup`）：把“一键填好”改的那两个键改回 Kotone 第一次改之前的样子——照另存的
    /// 原值（[`ORIGINAL`]；原来没有 Webhook 就改回关着、空地址）；从老宿主搬过来、还没有原值的，照最早一份还没指向 Kotone 的备份
    /// （都指向 Kotone 的改成关着、空地址）。地址是不是 Kotone 填的看路径 `/genshin/<令牌>`，端口换过也认。BetterGI 的配置现在已经
    /// 不指向 Kotone（玩家自己改过）就不动；BetterGI 开着时不写（它会盖回去）。只改那两个键，玩家后来在 BetterGI 里改的别的设置
    /// 不动。改回以后原值删掉（下次填好再记）。
    pub async fn cleanup(&self, bridge: &Bridge) -> Result<Value, String> {
        self.touch();
        let data = data_dir(bridge)?;
        let endpoint = self.endpoint(Some(&data));
        let ours = |configured: &str| endpoint.as_ref().is_some_and(|e| e.ours(configured));
        let original = read_original(&data);
        let backups = backups(&data);
        if original.is_none() && backups.is_empty() {
            return Ok(
                json!({"restored": false, "note": "Kotone 没改过 BetterGI 的配置，不用改回"}),
            );
        }
        let (install, _, _) = match self.locate(bridge, Why::Tool).await {
            Ok(found) => found,
            Err(_) => {
                return Ok(
                    json!({"restored": false, "note": "没找到 BetterGI，它的配置没改回（Webhook 地址还指向 Kotone 的话，在 BetterGI 的通知设置里自己清掉）"}),
                )
            }
        };
        if self.running() {
            return Ok(
                json!({"restored": false, "note": "BetterGI 开着时不能改它的配置（它会把改动盖回去）：先关掉 BetterGI 再试"}),
            );
        }
        let path = install.config_path();
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("读不了 BetterGI 的配置：{e}"))?;
        let now = bgi::config_bits(&serde_json::from_str(&text).unwrap_or(Value::Null));
        if !ours(&now.webhook_endpoint) {
            return Ok(
                json!({"restored": false, "note": "BetterGI 的通知 Webhook 现在没指向 Kotone，不用改回"}),
            );
        }
        let (enabled, endpoint) = original.unwrap_or_else(|| {
            backups
                .iter()
                .filter_map(|p| std::fs::read_to_string(p).ok())
                .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
                .map(|v| bgi::config_bits(&v))
                .find(|bits| !ours(&bits.webhook_endpoint))
                .map(|b| (b.webhook_enabled, b.webhook_endpoint))
                .unwrap_or((false, String::new()))
        });
        let edited = jsonedit::set_in_object(
            &text,
            "notificationConfig",
            &[
                ("webhookEnabled", json!(enabled)),
                ("webhookEndpoint", json!(endpoint)),
            ],
        )?;
        if edited != text {
            write_config(&path, &edited)?;
        }
        *self.config.lock().unwrap() = None;
        let _ = std::fs::remove_file(data.join(ORIGINAL));
        Ok(json!({"restored": true, "note": "BetterGI 的通知 Webhook 改回了 Kotone 改之前的样子"}))
    }

    /// 后台：插件开着就一直跑。每 [`TICK`] 看一眼（接收端、太久的运行、计划的运行记录、状态表）；接收端收到通知马上处理。
    pub async fn run_loop(self: Arc<Self>, bridge: Bridge) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        *self.notices.lock().unwrap() = Some(tx);
        let mut tick = tokio::time::interval(self.tick);
        while !bridge.is_closed() {
            tokio::select! {
                _ = tick.tick() => self.step(&bridge).await,
                Some(notice) = rx.recv() => self.on_notice(&bridge, notice).await,
            }
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.listening.store(false, Ordering::SeqCst);
    }

    /// 看一眼（后台循环；改了设置时也马上看一次）。便宜的：找 BetterGI 用记住的（[`Genshin::locate`]），计划的运行记录只在有
    /// 计划开着时读，进程只在有运行开着、有人在看时看（[`Genshin::publish`]）。
    pub async fn step(&self, bridge: &Bridge) {
        let data = data_dir(bridge).ok();
        let data = data.as_deref();
        self.ensure_server(bridge, data).await;
        let located = self.locate(bridge, Why::Background).await.ok();
        let plan = {
            let guard = self.tracker.lock().unwrap();
            guard
                .as_ref()
                .and_then(|t| t.plan.as_ref())
                .map(|r| (r.plan_id.clone(), r.name.clone()))
        };
        let progress = plan.and_then(|(id, name)| {
            let (install, _, _) = located.as_ref()?;
            let newest = bgi::plan_history(install, 30)
                .into_iter()
                .find(|r| r.plan_id == id);
            let running = bgi::plan_queue(install)
                .active
                .iter()
                .any(|r| r.plan_name == name);
            Some((newest, running))
        });
        let now = now_ms();
        let ((), planned) = self.with_tracker(data, |t| {
            let mut planned = t.tick(now);
            if let Some((newest, running)) = &progress {
                planned.extend(t.plan_progress(newest.as_ref(), *running, now));
            }
            ((), planned)
        });
        self.report(bridge, planned).await;
        self.publish(bridge, data, located.as_ref()).await;
    }

    async fn on_notice(&self, bridge: &Bridge, notice: runs::Notice) {
        let data = data_dir(bridge).ok();
        let data = data.as_deref();
        let ((), planned) = self.with_tracker(data, |t| ((), t.notice(&notice, now_ms())));
        self.report(bridge, planned).await;
        let located = self.locate(bridge, Why::Background).await.ok();
        self.publish(bridge, data, located.as_ref()).await;
    }

    /// 接收端：没开着就开（插件开着就一直开着；插件停了它跟着停）。
    async fn ensure_server(&self, bridge: &Bridge, data: Option<&Path>) {
        if self.listening.load(Ordering::SeqCst) {
            return;
        }
        let Some(data) = data else {
            *self.server_error.lock().unwrap() = "Kotone 没给原神插件数据目录".into();
            return;
        };
        let Some(tx) = self.notices.lock().unwrap().clone() else {
            return;
        };
        match webhook::bind(data).await {
            Ok((listener, endpoint)) => {
                *self.endpoint.lock().unwrap() = Some(endpoint.clone());
                self.server_error.lock().unwrap().clear();
                self.listening.store(true, Ordering::SeqCst);
                let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
                let alive_bridge = bridge.clone();
                let current = self.generation.clone();
                // 接收端只认自己这一代：插件停了（桥关了）或者另开了一个就停
                let alive = move || {
                    !alive_bridge.is_closed() && current.load(Ordering::SeqCst) == generation
                };
                let log_bridge = bridge.clone();
                let on_body = move |body: Vec<u8>| match runs::Notice::parse(&body) {
                    Ok(notice) => tx.send(notice).is_ok(),
                    Err(e) => {
                        let bridge = log_bridge.clone();
                        tokio::spawn(async move {
                            bridge
                                .log(LogLevel::Info, format!("看不懂的 BetterGI 通知（{e}）"))
                                .await;
                        });
                        false
                    }
                };
                tokio::spawn(webhook::serve(listener, endpoint, alive, on_body));
            }
            Err(e) => {
                *self.server_error.lock().unwrap() = e;
            }
        }
    }

    /// 状态表和数据源状态（变了才写）。BetterGI 开着没有（`running`）只在有运行开着、或者有人在看（[`Genshin::touch`]）时看，
    /// 别的时候表里没有这一项（不拍进程快照，也不留着可能早就不对的值）。
    async fn publish(
        &self,
        bridge: &Bridge,
        data: Option<&Path>,
        located: Option<&(Install, install::Found, Option<String>)>,
    ) {
        let install = located.map(|(i, _, _)| i);
        let listening = self.listening.load(Ordering::SeqCst);
        let error = self.server_error.lock().unwrap().clone();
        let source = match (install, listening) {
            (None, _) => (false, Some(NOT_FOUND_REASON.to_string())),
            (Some(_), false) => (false, Some(port_reason(&error))),
            (Some(_), true) => (true, None),
        };
        let changed = self.source.lock().unwrap().as_ref() != Some(&source);
        if changed {
            match bridge
                .source_status(SOURCE, source.0, source.1.as_deref())
                .await
            {
                Ok(()) => {
                    *self.source.lock().unwrap() = Some(source.clone());
                    if !source.0 {
                        // 不可用时宿主清掉了状态：好了以后整份重写
                        *self.published.lock().unwrap() = None;
                    }
                }
                Err(e) => {
                    bridge
                        .log(
                            LogLevel::Warning,
                            format!("原神插件的数据源状态没报上去：{e}"),
                        )
                        .await
                }
            }
        }
        let Some((install, _, version)) = located.filter(|_| source.0) else {
            return;
        };
        let bits = self.config_bits(install);
        let to_kotone = bits.webhook_enabled && self.points_here(data, &bits.webhook_endpoint);
        let tracker = self.tracker_snapshot(data);
        let current: Vec<Value> = tracker
            .current()
            .iter()
            .map(|r| json!({"kind": r.kind, "name": r.name, "status": r.status, "step": r.step}))
            .collect();
        let mut now = Map::new();
        now.insert("found".into(), json!(true));
        if !current.is_empty() || self.watched() {
            now.insert("running".into(), json!(self.running()));
        }
        now.insert("listening".into(), json!(listening));
        now.insert("webhookToKotone".into(), json!(to_kotone));
        now.insert("current".into(), json!(current));
        if let Some(last) = tracker.recent.front() {
            let mut brief = json!({"kind": last.kind, "name": last.name, "status": last.status});
            if let Some(at) = last.finished_at_ms {
                brief["finishedAtMs"] = json!(at);
            }
            now.insert("last".into(), brief);
        }
        if let Some(version) = version {
            now.insert("version".into(), json!(version));
        }
        let before = self.published.lock().unwrap().clone();
        let written = match &before {
            None => bridge.state_put(Value::Object(now.clone())).await,
            Some(before) if *before == now => return,
            Some(before) => {
                let mut patch: Map<String, Value> = now
                    .iter()
                    .filter(|(k, v)| before.get(*k) != Some(*v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                for gone in before.keys().filter(|k| !now.contains_key(*k)) {
                    patch.insert(gone.clone(), Value::Null);
                }
                bridge.state_patch(Value::Object(patch)).await
            }
        };
        match written {
            Ok(()) => *self.published.lock().unwrap() = Some(now),
            Err(e) => {
                bridge
                    .log(LogLevel::Warning, format!("原神插件的状态没写进去：{e}"))
                    .await
            }
        }
    }
}

/// 原神允不允许自动化输入：问宿主（权限表里原神那一行的“允许自动化输入”，宿主照游戏库认进程名；游戏库认不出原神时算允许，和
/// 本体一样）。问不了时当不允许（宁可不启动）。
async fn input_allowed(bridge: &Bridge) -> Result<(), String> {
    match bridge.game_input_allowed(&launch::GAME_PROCESSES).await {
        Ok(answer) if answer.allowed => Ok(()),
        Ok(answer) => Err(format!(
            "「{}」在「设置 → 权限」里设成了不允许自动化输入。BetterGI 会替你操作游戏的键盘鼠标，要先去「设置 → 权限」里打开“允许自动化输入”",
            answer.game.map(|g| g.name).unwrap_or_else(|| "原神".into())
        )),
        Err(e) => Err(format!(
            "现在查不了原神允不允许自动化输入（{e}）：先不启动 BetterGI"
        )),
    }
}

/// 上次的结果（`genshin.status` 的 `last`）：完整的原因（BetterGI 的原话 `message`、跑的中间报的错 `error`）、等太久收起的是
/// 哪一种（`timeout`）。
fn last_result(run: &runs::Run) -> Value {
    json!({
        "kind": run.kind,
        "name": run.name,
        "status": run.status,
        "message": run.message,
        "error": run.error,
        "timeout": run.timeout,
        "finishedAtMs": run.finished_at_ms,
    })
}

fn not_found(searched: Vec<String>) -> Value {
    json!({
        "status": "not_found",
        "text": "没找到 BetterGI：在插件页的设置里填它的目录（有 BetterGI.exe 的那个），或者装在常见位置（例如 D:\\BetterGI）",
        "searched": searched,
    })
}

/// 怎么停（没有接口：如实说）。
pub fn stop_text(cancel_hotkey: &str) -> String {
    let how = if cancel_hotkey.is_empty() {
        "在 BetterGI 的窗口里点停止（它的“停止任意独立任务”热键默认没设，可以在 BetterGI 的热键设置里设一个）".to_string()
    } else {
        format!("在 BetterGI 的窗口里点停止，或者按它设的“停止任意独立任务”热键 {cancel_hotkey}")
    };
    format!("BetterGI 没有给外部停止的接口，Kotone 不能替你停，也不会结束它的进程。要停请{how}。")
}

/// 原子地写 BetterGI 的配置（先写临时文件再换过去）。
fn write_config(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("json.kotone-tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("写不了 BetterGI 的配置：{e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("写不了 BetterGI 的配置：{e}")
    })
}

/// 数据目录里的备份（`backups/config-<毫秒>.json`），旧的在前。
fn backups(data: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(data.join("backups"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("config-") && n.ends_with(".json"))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// 记下 Webhook 那两个键现在的值（[`ORIGINAL`]：`{webhookEnabled, webhookEndpoint}`，原来没有的键记 null）。只在配置还不指向
/// Kotone 时记（第一次填，或者玩家自己改走以后又填）。
fn remember_original(data: &Path, text: &str) -> Result<(), String> {
    let config: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let key = |k: &str| {
        config
            .get("notificationConfig")
            .and_then(|n| n.get(k))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let original =
        json!({"webhookEnabled": key("webhookEnabled"), "webhookEndpoint": key("webhookEndpoint")});
    std::fs::create_dir_all(data).map_err(|e| format!("建不了数据目录：{e}"))?;
    std::fs::write(data.join(ORIGINAL), original.to_string())
        .map_err(|e| format!("记不下 BetterGI 原来的通知设置：{e}"))
}

/// 另存的原值（没有、坏了 None）：（开没开，地址）；原来没有的键当关着、空地址（BetterGI 的默认）。
fn read_original(data: &Path) -> Option<(bool, String)> {
    let text = std::fs::read_to_string(data.join(ORIGINAL)).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let enabled = v.get("webhookEnabled")?.as_bool().unwrap_or(false);
    let endpoint = v.get("webhookEndpoint")?.as_str().unwrap_or("").to_string();
    Some((enabled, endpoint))
}

/// 改 BetterGI 的配置前备份到插件自己的数据目录（`backups/config-<毫秒>.json`），只留最近 [`BACKUPS_KEPT`] 份。
fn backup(data: &Path, text: &str) -> Result<PathBuf, String> {
    let dir = data.join("backups");
    std::fs::create_dir_all(&dir).map_err(|e| format!("建不了备份目录：{e}"))?;
    let path = dir.join(format!("config-{}.json", now_ms()));
    std::fs::write(&path, text).map_err(|e| format!("备份 BetterGI 的配置失败：{e}"))?;
    let old = backups(data);
    let extra = old.len().saturating_sub(BACKUPS_KEPT);
    for p in old.into_iter().take(extra) {
        let _ = std::fs::remove_file(p);
    }
    Ok(path)
}
