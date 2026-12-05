//! CS2 插件在插件桥上跑的那一份（第 4 步 7a）：收数据的端口、cfg、引擎、状态表、数据源状态、工具。
//!
//! - **一直开着**（清单 `activation = "always"`，见清单里的说明）：插件起来就在 127.0.0.1 上听端口（[`crate::server`]；端口和
//!   令牌记在插件的数据目录 [`crate::upgrade::GSI_FILE`]，被占了往后找、找到的记下来），对一下 cfg（[`crate::cfg`]）。
//! - **常驻开销**：CS2 关着时只有一个听着的端口和一个 5 秒醒一次的循环（只看“30 秒收不到算断了”、要不要重试开端口，不拍进程
//!   快照、不找 Steam）。CS2 装在哪找到一次就记住（改了设置、调工具时没找到才再找；后台没找到隔 10 分钟再找）。进程快照只在
//!   要写 / 删 cfg 又碰上 CS2 开着时隔 [`PENDING_CHECK`] 拍一次（等它关了再写），和有人在看插件页（`cs2.status`，隔
//!   [`PENDING_CHECK`] 以上）时拍。
//! - **收到一份 POST**：引擎（[`crate::engine`]）算出这一份里的事和这一局现在的样子，交给一个按顺序发的任务：先写状态表
//!   （`state.put` / `state.patch`，变了才写），再报事件——自带的自动化（例如“下包倒数”读 `state("cs2.bomb")`）拿到事件时状态
//!   已经是新的。
//! - **数据源 `gsi`**：端口开不了、要写 cfg 但没找到 CS2 / 写不进去时报不可用（宿主清掉状态表，插件页上面一行写原因），好了报
//!   可用、整份重写状态表。
//! - **数据开关“收 CS2 的数据”关着**（第 4 步 7a 审查：照开关做到底）：不收（端口关掉，收到的也丢掉）、不发事件、状态表清空、
//!   `cs2.state` / `cs2.rounds` 回“数据开关关着”；cfg 照旧只听“写入游戏的配置文件”。插件桥没有“数据开关变了”的通知，开关由外壳
//!   在建插件时交进来（[`Switch`]）：收到 POST、被问时现读，后台每一轮（最多 [`TICK_IDLE`]）对一次。
//! - **插件被关掉**：外壳停插件前调 `cs2.cleanup`（删掉 Kotone 写的 cfg、放回玩家原来的那个，以前的老插件关掉时也删）；清过以后
//!   这一次运行不再写 cfg。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kotone_plugin::bridge::EmitParams;
use kotone_plugin::sdk::{Bridge, LogLevel, ToolOutput};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

use crate::cfg::{self, CfgState, Where};
use crate::engine::{Engine, Event, GAME};
use crate::system::System;
use crate::upgrade::{GSI_FILE, WRITE_CFG};
use crate::{gsi, new_token, server, valid_token, SOURCE};

/// 后台多久醒一次（看“30 秒收不到算断了”）：收着数据时 1 秒，没收着时 5 秒。
pub const TICK_LIVE: Duration = Duration::from_secs(1);
pub const TICK_IDLE: Duration = Duration::from_secs(5);
/// 要写 / 删 cfg 又碰上 CS2 开着时，多久看一次它关了没有；有人在看插件页时最多这么久重新对一下 cfg。
pub const PENDING_CHECK: Duration = Duration::from_secs(5);
/// 端口开不了时多久再试。
pub const BIND_RETRY: Duration = Duration::from_secs(30);
/// 没找到 CS2 时后台多久再找；调工具（插件页开着）时隔多久就再找。
pub const RELOCATE_BACKGROUND: Duration = Duration::from_secs(600);
pub const RELOCATE_TOOL: Duration = Duration::from_secs(30);

/// 端口开不了时数据源 `gsi` 用不了的原因：固定的一句（宿主照插件的翻译换），括号里是系统错误。
pub const PORT_REASON: &str = "开不了收 CS2 数据的本机端口";
/// 要写 cfg 但这台电脑上没找到 Steam 里的 CS2。
pub const NOT_INSTALLED_REASON: &str = "这台电脑上没找到 Steam 里的 CS2，写不了它的配置文件";
/// 要写 cfg 但写不进去：固定的一句，括号里是原因。
pub const CFG_REASON: &str = "CS2 的配置文件没写上";
/// 数据开关“收 CS2 的数据”关着时 `cs2.state` / `cs2.rounds` / 插件页给的一句。
pub const SWITCH_OFF_REASON: &str = "CS2 插件的数据开关“收 CS2 的数据”关着，Kotone 不收 CS2 的数据";

/// 数据开关“收 CS2 的数据”开着没有（外壳交进来的，现读；插件桥没有“数据开关变了”的通知）。
pub type Switch = Arc<dyn Fn() -> bool + Send + Sync>;

/// 固定的一句加上括号里的细节（全角括号：宿主只翻译括号前面那句，插件标准 5.2 `source.status`）。
fn with_detail(fixed: &str, detail: &str) -> String {
    if detail.is_empty() {
        fixed.to_string()
    } else {
        format!("{fixed}（{detail}）")
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// cfg 的情况（页面显示）。
#[derive(Debug, Clone, Default)]
struct CfgView {
    /// `dir` / `not_installed` / `isolated`；还没对过为空
    found: &'static str,
    path: String,
    state: Option<CfgState>,
    error: String,
}

/// 记住的 CS2 在哪。
#[derive(Debug, Clone)]
struct Located {
    found: Where,
    at: Instant,
}

/// 按顺序发的一批：这一刻的状态表，和这一份里看到的事。
struct Batch {
    state: Map<String, Value>,
    events: Vec<Event>,
}

#[derive(Default)]
struct Inner {
    engine: Engine,
    /// 现在在听的端口。
    listening: Option<u16>,
    bind_error: String,
    last_bind_try: Option<Instant>,
    /// 收数据用的端口（想听的）和令牌（和 cfg 里的一样；插件起来时读数据目录，没有就生成）。
    port: u16,
    token: String,
    /// 设置里的“写入游戏的配置文件”（第一次用时读，改了设置时忘掉）。
    write_cfg: Option<bool>,
    cfg: CfgView,
    last_apply: Option<Instant>,
    located: Option<Located>,
    game_running: bool,
    /// 令牌不对、被丢掉的几份。
    rejected: u64,
    /// 上一次写进状态表的（None = 下次整份写）。
    published: Option<Map<String, Value>>,
    /// 上一次报的数据源状态。
    source: Option<(bool, Option<String>)>,
    /// 按顺序发的任务。
    queue: Option<mpsc::UnboundedSender<Batch>>,
    /// 后台上一轮看到的数据开关（关着时不写状态表）。
    data_on: bool,
    /// 调过 `cs2.cleanup`（插件被关掉、卸载）：这一次运行不再写 cfg。
    cleaned: bool,
}

/// CS2 插件。
pub struct Cs2 {
    system: Arc<dyn System>,
    switch: Switch,
    inner: Mutex<Inner>,
}

impl Cs2 {
    /// 数据开关一直开着的（测试、没交开关进来的）。
    pub fn new(system: Arc<dyn System>) -> Arc<Self> {
        Self::switched(system, Arc::new(|| true))
    }

    /// 数据开关照 `switch`。
    pub fn switched(system: Arc<dyn System>, switch: Switch) -> Arc<Self> {
        Arc::new(Self {
            system,
            switch,
            inner: Mutex::new(Inner {
                port: server::DEFAULT_PORT,
                data_on: true,
                ..Inner::default()
            }),
        })
    }

    /// 数据开关现在开着没有（现读）。
    fn data_on(&self) -> bool {
        (self.switch)()
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ------------------------------------------------------------ 收数据

    /// 收到一份 POST（连接的任务里调）：令牌对、是 CS2 的才喂给引擎，看到的事和这一刻的状态交给按顺序发的任务。
    fn receive(&self, payload: Value) -> server::Verdict {
        // 数据开关关了、后台还没来得及关端口：丢掉（不喂引擎、不发事件）
        if !self.data_on() {
            return server::Verdict::Off;
        }
        let mut inner = self.inner();
        if !gsi::token_ok(&payload, &inner.token) {
            inner.rejected += 1;
            return server::Verdict::BadToken;
        }
        if !gsi::from_cs2(&payload) {
            return server::Verdict::NotCs2;
        }
        let events = inner.engine.feed(gsi::parse(&payload), now_ms());
        let state = inner.engine.state();
        if let Some(queue) = &inner.queue {
            let _ = queue.send(Batch { state, events });
        }
        server::Verdict::Accepted
    }

    /// 按顺序发：先写状态表，再报事件（报在 CS2 上）。数据开关关着、别的原因没报出去的只记日志。
    async fn send(&self, bridge: &Bridge, batch: Batch) {
        self.publish(bridge, batch.state).await;
        // 数据开关关了（这一批是关之前收到的）：不发
        if !self.data_on() {
            return;
        }
        for event in batch.events {
            let name = event.kind;
            let params = EmitParams {
                event: name.to_string(),
                data: Value::Object(event.data),
                game: Some(GAME.to_string()),
                match_id: None,
                game_time: None,
            };
            if let Err(e) = bridge.emit_with(params).await {
                bridge
                    .log(LogLevel::Debug, format!("{name} 没报出去：{e}"))
                    .await;
            }
        }
    }

    // ------------------------------------------------------------ 状态表和数据源

    /// 数据源 `gsi` 现在能不能用（不能用时的原因）。
    fn source_now(&self) -> (bool, Option<String>) {
        let inner = self.inner();
        if inner.listening.is_none() {
            return (false, Some(with_detail(PORT_REASON, &inner.bind_error)));
        }
        if inner.write_cfg != Some(false) {
            if inner.cfg.found == "not_installed" {
                return (false, Some(NOT_INSTALLED_REASON.to_string()));
            }
            if !inner.cfg.error.is_empty() {
                return (false, Some(with_detail(CFG_REASON, &inner.cfg.error)));
            }
        }
        (true, None)
    }

    /// 数据源状态（变了才报）和状态表（变了才写：第一次、数据源好了以后整份 `state.put`，之后 `state.patch` 只写变了的，嵌套的
    /// 对象也只写变了的那几项、去掉的写 null，RFC 7396）。
    async fn publish(&self, bridge: &Bridge, now: Map<String, Value>) {
        // 数据开关关着：不写（后台关开关时清空过）
        if !self.inner().data_on {
            return;
        }
        let source = self.source_now();
        let changed = self.inner().source.as_ref() != Some(&source);
        if changed {
            match bridge
                .source_status(SOURCE, source.0, source.1.as_deref())
                .await
            {
                Ok(()) => {
                    let mut inner = self.inner();
                    inner.source = Some(source.clone());
                    if !source.0 {
                        // 不可用时宿主清掉了状态：好了以后整份重写
                        inner.published = None;
                    }
                }
                Err(e) => {
                    bridge
                        .log(
                            LogLevel::Warning,
                            format!("CS2 插件的数据源状态没报上去：{e}"),
                        )
                        .await
                }
            }
        }
        if !source.0 {
            return;
        }
        let before = self.inner().published.clone();
        let written = match &before {
            None => bridge.state_put(Value::Object(now.clone())).await,
            Some(before) => {
                match merge_patch(&Value::Object(before.clone()), &Value::Object(now.clone())) {
                    None => return,
                    Some(patch) => bridge.state_patch(patch).await,
                }
            }
        };
        match written {
            Ok(()) => self.inner().published = Some(now),
            Err(e) => {
                bridge
                    .log(LogLevel::Warning, format!("CS2 插件的状态没写进去：{e}"))
                    .await
            }
        }
    }

    /// 照现在的引擎写一次状态表（断了、端口和 cfg 的情况变了时）。
    async fn republish(&self, bridge: &Bridge) {
        let state = self.inner().engine.state();
        self.publish(bridge, state).await;
    }

    // ------------------------------------------------------------ 端口、令牌、cfg

    /// 读数据目录里的端口和令牌（[`GSI_FILE`]）；令牌没有或写法不对就生成一个记下来。
    fn load_address(&self, data: Option<&Path>) {
        let saved: Value = data
            .and_then(|d| std::fs::read_to_string(d.join(GSI_FILE)).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let port = saved
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p >= 1024)
            .unwrap_or(server::DEFAULT_PORT);
        let token = saved
            .get("token")
            .and_then(Value::as_str)
            .filter(|t| valid_token(t))
            .map(str::to_string);
        let fresh = token.is_none();
        let token = token.unwrap_or_else(new_token);
        {
            let mut inner = self.inner();
            inner.port = port;
            inner.token = token;
        }
        if fresh {
            self.save_address(data);
        }
    }

    fn save_address(&self, data: Option<&Path>) {
        let Some(data) = data else {
            return;
        };
        let (port, token) = {
            let inner = self.inner();
            (inner.port, inner.token.clone())
        };
        let _ = std::fs::create_dir_all(data);
        let _ = write_replacing(
            &data.join(GSI_FILE),
            &json!({"port": port, "token": token}).to_string(),
        );
    }

    /// 开端口（没开着、到了重试的时候才试）：从记下的端口往后找，找到的和记下的不一样就记下来（cfg 跟着重写）。
    async fn bind(&self, data: Option<&Path>) -> Option<tokio::net::TcpListener> {
        let port = {
            let mut inner = self.inner();
            if inner.listening.is_some()
                || inner
                    .last_bind_try
                    .is_some_and(|at| at.elapsed() < BIND_RETRY)
            {
                return None;
            }
            inner.last_bind_try = Some(Instant::now());
            inner.port
        };
        match server::bind_from(port).await {
            Ok((listener, bound)) => {
                {
                    let mut inner = self.inner();
                    inner.listening = Some(bound);
                    inner.bind_error.clear();
                    inner.port = bound;
                }
                if bound != port {
                    self.save_address(data);
                }
                Some(listener)
            }
            Err(e) => {
                self.inner().bind_error = format!(
                    "{}–{} 都用不了：{e}",
                    port,
                    port.saturating_add(server::TRIES - 1)
                );
                None
            }
        }
    }

    /// 设置里的“写入游戏的配置文件”（缺省开）。
    async fn write_cfg(&self, bridge: &Bridge) -> bool {
        if let Some(on) = self.inner().write_cfg {
            return on;
        }
        let Ok(settings) = bridge.settings().await else {
            return true;
        };
        let on = settings
            .values
            .get(WRITE_CFG)
            .and_then(Value::as_bool)
            .unwrap_or(true);
        self.inner().write_cfg = Some(on);
        on
    }

    /// CS2 装在哪：找到了记住；没找到时后台隔 [`RELOCATE_BACKGROUND`]、调工具隔 [`RELOCATE_TOOL`] 再找；`fresh` 时马上重新找。
    fn locate(&self, fresh: bool, tool: bool) -> Where {
        if let Some(located) = self.inner().located.clone() {
            let wait = match (&located.found, tool) {
                (Where::NotInstalled, true) => RELOCATE_TOOL,
                (Where::NotInstalled, false) => RELOCATE_BACKGROUND,
                _ => Duration::MAX,
            };
            if !fresh && located.at.elapsed() < wait {
                return located.found;
            }
        }
        let found = self.system.cfg_where();
        self.inner().located = Some(Located {
            found: found.clone(),
            at: Instant::now(),
        });
        found
    }

    /// 让 cfg 变成该有的样子（“写入游戏的配置文件”开着 = 要；关着 = 不要），记下情况给页面。CS2 开着没有拍一次进程快照。
    async fn apply_cfg(&self, bridge: &Bridge, data: Option<&Path>, fresh: bool, tool: bool) {
        // 调过 cleanup（插件被关掉、卸载）以后不再写
        let write = self.write_cfg(bridge).await && !self.inner().cleaned;
        let mut found = self.locate(fresh, tool);
        // 记住的 cfg 目录没了（CS2 卸了、挪了地方）：忘掉，马上重新找（第 4 步 7a 审查：以前找到一次就一直用它）
        if matches!(&found, Where::Dir(dir) if !dir.is_dir()) && !fresh {
            found = self.locate(true, tool);
        }
        let view = match &found {
            Where::Dir(dir) => {
                let running = self.system.cs2_running();
                let (port, token) = {
                    let inner = self.inner();
                    (inner.port, inner.token.clone())
                };
                let want = write.then(|| cfg::text(port, &token));
                let backups = backups_dir(data);
                let result = cfg::apply(dir, want.as_deref(), running, &backups, now_ms());
                self.inner().game_running = running;
                CfgView {
                    found: "dir",
                    path: dir.join(cfg::FILE).display().to_string(),
                    state: result.as_ref().ok().copied(),
                    error: result.err().unwrap_or_default(),
                }
            }
            Where::NotInstalled => CfgView {
                found: "not_installed",
                ..CfgView::default()
            },
            Where::Isolated => CfgView {
                found: "isolated",
                ..CfgView::default()
            },
        };
        let mut inner = self.inner();
        inner.cfg = view;
        inner.last_apply = Some(Instant::now());
    }

    fn not_installed(&self) -> bool {
        self.inner().cfg.found == "not_installed"
    }

    /// 要写 / 删 cfg 又碰上 CS2 开着：等它关了（后台隔 [`PENDING_CHECK`] 看一次）。
    fn pending(&self) -> bool {
        let inner = self.inner();
        matches!(
            inner.cfg.state,
            Some(CfgState::WaitWrite) | Some(CfgState::WaitRemove)
        ) && inner
            .last_apply
            .is_none_or(|at| at.elapsed() >= PENDING_CHECK)
    }

    // ------------------------------------------------------------ 后台

    /// 插件起来以后一直跑：开端口、对 cfg、按顺序发、看断了没有、对一下数据开关。插件停了（桥断了）就结束。
    pub async fn run_loop(self: Arc<Self>, bridge: Bridge) {
        let data = data_dir(&bridge);
        self.load_address(data.as_deref());
        let (tx, mut rx) = mpsc::unbounded_channel::<Batch>();
        self.inner().queue = Some(tx);
        // 按顺序发的任务
        let sender = {
            let me = self.clone();
            let bridge = bridge.clone();
            tokio::spawn(async move {
                while let Some(batch) = rx.recv().await {
                    me.send(&bridge, batch).await;
                }
            })
        };
        let on = self.data_on();
        self.inner().data_on = on;
        let mut listener = if on {
            self.bind(data.as_deref()).await
        } else {
            None
        };
        self.apply_cfg(&bridge, data.as_deref(), false, false).await;
        if on {
            self.republish(&bridge).await;
        } else {
            self.switched_off(&bridge).await;
        }
        loop {
            if bridge.is_closed() {
                break;
            }
            let tick = if self.inner().engine.live() {
                TICK_LIVE
            } else {
                TICK_IDLE
            };
            match &listener {
                Some(l) => {
                    tokio::select! {
                        accepted = l.accept() => {
                            if let Ok((stream, _)) = accepted {
                                let me = self.clone();
                                tokio::spawn(server::serve(stream, move |payload| me.receive(payload)));
                            }
                            // 数据开关关了：不等这一轮睡完，马上往下关端口（一直有连接进来时也关得掉）
                            if self.data_on() {
                                continue;
                            }
                        }
                        _ = tokio::time::sleep(tick) => {}
                    }
                }
                None => tokio::time::sleep(tick).await,
            }
            // 数据开关：关了就关端口、忘掉这一局、清空状态表；开了从头开端口、整份写状态表、重报数据源
            let on = self.data_on();
            let was = self.inner().data_on;
            let mut changed = false;
            if was && !on {
                listener = None;
                self.inner().data_on = false;
                self.switched_off(&bridge).await;
            } else if !was && on {
                {
                    let mut inner = self.inner();
                    inner.data_on = true;
                    inner.last_bind_try = None;
                    inner.source = None;
                    inner.published = None;
                }
                listener = self.bind(data.as_deref()).await;
                if listener.is_some() {
                    // 端口可能换了：cfg 跟着对一下
                    self.apply_cfg(&bridge, data.as_deref(), false, false).await;
                }
                changed = true;
            }
            // 30 秒收不到：断了（没打完的那张图不算结束、不报），状态表只剩“没连上”
            changed |= self.inner().engine.tick(now_ms());
            if on && listener.is_none() {
                if let Some(l) = self.bind(data.as_deref()).await {
                    listener = Some(l);
                    // 端口换了：cfg 跟着重写
                    self.apply_cfg(&bridge, data.as_deref(), false, false).await;
                    changed = true;
                }
            }
            if self.pending() {
                self.apply_cfg(&bridge, data.as_deref(), false, false).await;
                changed = true;
            } else if self.not_installed() && self.write_cfg(&bridge).await {
                // 后台隔一阵再找一次（找到了才写）
                let before = self.inner().located.as_ref().map(|l| l.at);
                self.apply_cfg(&bridge, data.as_deref(), false, false).await;
                changed |= before != self.inner().located.as_ref().map(|l| l.at);
            }
            if changed {
                self.republish(&bridge).await;
            }
        }
        sender.abort();
        self.inner().queue = None;
    }

    /// 数据开关关了（或者起来时就关着）：不听端口、忘掉这一局（上一张打完的也忘掉），状态表清空。
    async fn switched_off(&self, bridge: &Bridge) {
        {
            let mut inner = self.inner();
            inner.listening = None;
            inner.bind_error.clear();
            inner.engine = Engine::default();
            inner.published = None;
        }
        if let Err(e) = bridge.state_put(json!({})).await {
            bridge
                .log(LogLevel::Warning, format!("CS2 插件的状态没清空：{e}"))
                .await;
        }
    }

    /// 改了设置（“写入游戏的配置文件”）：忘掉记住的设置，马上重新找 CS2、对一下 cfg、报数据源。
    pub async fn settings_changed(&self, bridge: &Bridge) {
        self.inner().write_cfg = None;
        let data = data_dir(bridge);
        self.apply_cfg(bridge, data.as_deref(), true, true).await;
        self.republish(bridge).await;
    }

    // ------------------------------------------------------------ 工具

    /// 收不到数据时为什么（给她的一句，照着告诉玩家；以前的说法一字没改）。
    fn off_reason(&self) -> String {
        if !self.data_on() {
            return SWITCH_OFF_REASON.into();
        }
        let inner = self.inner();
        if inner.listening.is_none() {
            return format!(
                "Kotone 收 CS2 数据的端口没开起来{}",
                if inner.bind_error.is_empty() {
                    String::new()
                } else {
                    format!("：{}", inner.bind_error)
                }
            );
        }
        match inner.cfg.found {
            "isolated" => return "这是隔离的测试实例，没去找这台电脑上的 CS2".into(),
            "not_installed" => return "这台电脑上没找到 Steam 里的 CS2，收不到它的数据".into(),
            _ => {}
        }
        if inner.write_cfg == Some(false) {
            return "CS2 插件页上关了“写入游戏的配置文件”，收不到 CS2 的数据".into();
        }
        if !inner.cfg.error.is_empty() {
            return format!("CS2 的配置文件没写上：{}", inner.cfg.error);
        }
        match (inner.cfg.state, inner.game_running) {
            (Some(CfgState::WaitWrite), _) => {
                "CS2 开着，配置文件要等它关了才写上；下次打开 CS2 才有数据".into()
            }
            (Some(CfgState::Foreign), _) => {
                "CS2 的 cfg 目录里有一个同名的文件不是 Kotone 写的".into()
            }
            (_, false) => "CS2 没开".into(),
            (_, true) => {
                "CS2 开着，但还没收到它的数据：配置文件是这次 CS2 启动以后才写上的，要重启 CS2"
                    .into()
            }
        }
    }

    /// `cs2.state`：给她的短的（文字）。在打的时候结果带“这一局”卡片（清单 `result_card`，第 4 步 7b 审查）：结构化结果是页面要的
    /// 这一局，字的第一行是卡片的一句摘要（[`Engine::card_summary`]，悬浮窗只显示它），下一行是给她的那份；没在打、数据开关关着
    /// 时只回字（给她的那份 JSON，没有结构化结果 = 没有卡片；自动化照旧读得出来）。
    ///
    /// [`Engine::card_summary`]: crate::engine::Engine::card_summary
    pub fn state_tool(&self) -> ToolOutput {
        if !self.data_on() {
            return ToolOutput::text(switch_off_json().to_string());
        }
        self.look_if_cs2_is_open();
        let reason = self.off_reason();
        let now = now_ms();
        let inner = self.inner();
        let content = inner.engine.state_for_her(now, &reason);
        match inner.engine.card_summary() {
            Some(summary) => ToolOutput {
                text: format!("{summary}\n{content}"),
                structured: Some(inner.engine.match_view(now)),
            },
            None => ToolOutput::text(content.to_string()),
        }
    }

    /// `cs2.rounds`。
    pub fn rounds_tool(&self) -> ToolOutput {
        if !self.data_on() {
            return switch_off();
        }
        self.look_if_cs2_is_open();
        let reason = self.off_reason();
        ToolOutput::json(self.inner().engine.rounds_for_her(&reason))
    }

    /// 被问 `cs2.state` / `cs2.rounds` 又没连上时现拍一次进程快照（第 4 步 7a 审查：以前用最后一次对 cfg 时记的，CS2 后来开了
    /// 还说“CS2 没开”）。只在被问时拍，后台不拍。
    fn look_if_cs2_is_open(&self) {
        if self.inner().engine.live() {
            return;
        }
        let running = self.system.cs2_running();
        self.inner().game_running = running;
    }

    /// `cs2.status`（插件页隔几秒调一次）：有人在看，隔 [`PENDING_CHECK`] 以上就重新对一下 cfg（看 CS2 开着没有、文件还在不在）。
    pub async fn status_tool(&self, bridge: &Bridge) -> ToolOutput {
        let stale = self
            .inner()
            .last_apply
            .is_none_or(|at| at.elapsed() >= PENDING_CHECK);
        if stale {
            let data = data_dir(bridge);
            self.apply_cfg(bridge, data.as_deref(), false, true).await;
            self.republish(bridge).await;
        }
        ToolOutput::json(self.status())
    }

    /// 页面的情况（`cs2.status`；字段和以前一样，`enabled` 是插件开着——插件在跑就是开着）。
    fn status(&self) -> Value {
        let reason = self.off_reason();
        let on = self.data_on();
        let now = now_ms();
        let inner = self.inner();
        json!({
            "enabled": true,
            "dataOn": on,
            "listening": inner.listening,
            "bindError": inner.bind_error,
            "connected": inner.engine.live(),
            "lastPostMs": inner.engine.last_ms(),
            "rejected": inner.rejected,
            "gameRunning": inner.game_running,
            "offReason": if inner.engine.live() { String::new() } else { reason },
            "cfg": {
                "writeCfg": inner.write_cfg.unwrap_or(true),
                "found": inner.cfg.found,
                "path": inner.cfg.path,
                "state": inner.cfg.state.map(CfgState::as_str),
                "error": inner.cfg.error,
                "port": inner.port,
            },
            "match": inner.engine.match_view(now),
        })
    }

    /// `cs2.cfg`（插件页的开关）：改设置 `write_cfg`，马上对一下 cfg。
    pub async fn cfg_tool(&self, bridge: &Bridge, args: &Value) -> Result<ToolOutput, String> {
        let Some(write) = args.get("write").and_then(Value::as_bool) else {
            return Ok(ToolOutput::json(
                json!({"status": "error", "text": "write 要是 true / false"}),
            ));
        };
        let mut values = Map::new();
        values.insert(WRITE_CFG.into(), json!(write));
        bridge
            .settings_update(values)
            .await
            .map_err(|e| format!("设置没存上：{e}"))?;
        self.inner().write_cfg = Some(write);
        let data = data_dir(bridge);
        self.apply_cfg(bridge, data.as_deref(), true, true).await;
        self.republish(bridge).await;
        let mut status = self.status();
        status["status"] = json!("ok");
        Ok(ToolOutput::json(status))
    }

    /// `cs2.cleanup`（卸载时宿主调）：删掉 Kotone 写的 cfg、放回最近的备份（[`cfg::cleanup`]）。
    pub fn cleanup_tool(&self, bridge: &Bridge) -> Result<ToolOutput, String> {
        // 这一次运行不再写（插件马上要停了；插件页这时候来对 cfg 也不写回去）
        self.inner().cleaned = true;
        let data = data_dir(bridge);
        let Where::Dir(dir) = self.locate(true, true) else {
            return Ok(ToolOutput::json(json!({
                "removed": false,
                "restored": "",
                "note": "没找到 CS2 的 cfg 目录，没有要删的",
            })));
        };
        let backups = backups_dir(data.as_deref());
        let cleaned = cfg::cleanup(&dir, &backups)?;
        let note = match (&cleaned.removed, &cleaned.restored) {
            (true, Some(_)) => "删掉了 Kotone 写的配置文件，放回了原来的那个",
            (true, None) => "删掉了 Kotone 写的配置文件",
            (false, Some(_)) => "放回了原来的那个配置文件",
            (false, None) => "没有 Kotone 写的配置文件",
        };
        Ok(ToolOutput::json(json!({
            "removed": cleaned.removed,
            "restored": cleaned.restored.unwrap_or_default(),
            "note": note,
            "path": dir.join(cfg::FILE).display().to_string(),
        })))
    }
}

/// 数据开关关着时 `cs2.state` / `cs2.rounds` 的回答。
fn switch_off() -> ToolOutput {
    ToolOutput::json(switch_off_json())
}

fn switch_off_json() -> Value {
    json!({"status": "disabled", "text": SWITCH_OFF_REASON})
}

/// 插件的数据目录（宿主给的；内置插件宿主总给。没给时 None：令牌不落盘）。
fn data_dir(bridge: &Bridge) -> Option<PathBuf> {
    bridge.dirs().map(|d| PathBuf::from(d.data))
}

/// 写 cfg 之前备份同名文件的地方：插件的数据目录 `backups/`（没给数据目录时放系统的临时目录，不往游戏目录里放别的东西）。
fn backups_dir(data: Option<&Path>) -> PathBuf {
    data.map_or_else(
        || std::env::temp_dir().join("kotone-cs2-backups"),
        |d| d.join("backups"),
    )
}

/// `before` → `now` 的 JSON 合并补丁（RFC 7396）：只写变了的，嵌套的对象往里比，去掉的写 null；一样时 None。
pub fn merge_patch(before: &Value, now: &Value) -> Option<Value> {
    match (before, now) {
        (Value::Object(b), Value::Object(n)) => {
            let mut patch = Map::new();
            for (key, value) in n {
                match b.get(key) {
                    Some(old) if old == value => {}
                    Some(old) if old.is_object() && value.is_object() => {
                        if let Some(inner) = merge_patch(old, value) {
                            patch.insert(key.clone(), inner);
                        }
                    }
                    _ => {
                        patch.insert(key.clone(), value.clone());
                    }
                }
            }
            for key in b.keys().filter(|k| !n.contains_key(*k)) {
                patch.insert(key.clone(), Value::Null);
            }
            (!patch.is_empty()).then_some(Value::Object(patch))
        }
        _ if before == now => None,
        _ => Some(now.clone()),
    }
}

/// 写一个文件：先写同目录的临时文件再改名（照英雄联盟插件的 `prefs.json`），别人（玩家的工具、测试）读的时候不会读到写了一半的。
/// 第 4 步 9e-2 审查：`gsi.json` 开端口换了端口时改写，以前直接 `fs::write`。
fn write_replacing(path: &Path, text: &str) -> std::io::Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(
        "{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let written = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `gsi.json` 改写是整份换掉：旧内容被新内容盖掉，目录里不留临时文件。
    #[test]
    fn the_address_file_is_replaced_whole() {
        let dir = std::env::temp_dir().join(format!("kotone-cs2-gsi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(GSI_FILE);
        std::fs::write(&file, r#"{"port": 1, "token": "old-old-old-old-old"}"#).unwrap();
        write_replacing(&file, r#"{"port":3001}"#).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"port":3001}"#);
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec![GSI_FILE.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 合并补丁：只写变了的；嵌套对象里去掉的写 null（下一颗包没有 endedAtMs，不能留着上一颗的）；整个去掉的写 null。
    #[test]
    fn merge_patches_only_carry_what_changed() {
        let before = json!({"connected": true, "ctScore": 3, "bomb": {"state": "exploded", "endedAtMs": 5, "round": 4}, "me": {"health": 100}});
        let now = json!({"connected": true, "ctScore": 4, "bomb": {"state": "planted", "round": 5}, "stats": {"kills": 1}});
        assert_eq!(
            merge_patch(&before, &now),
            Some(
                json!({"ctScore": 4, "bomb": {"state": "planted", "round": 5, "endedAtMs": null}, "stats": {"kills": 1}, "me": null})
            )
        );
        assert_eq!(merge_patch(&now, &now), None);
        // 补丁照 RFC 7396 用上去就是现在的样子
        fn apply(target: &mut Value, patch: &Value) {
            if let (Some(t), Some(p)) = (target.as_object_mut(), patch.as_object()) {
                for (k, v) in p {
                    if v.is_null() {
                        t.remove(k);
                    } else if v.is_object() && t.get(k).is_some_and(Value::is_object) {
                        apply(t.get_mut(k).unwrap(), v);
                    } else {
                        t.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        let mut patched = before.clone();
        apply(&mut patched, &merge_patch(&before, &now).unwrap());
        assert_eq!(patched, now);
    }

    #[test]
    fn reasons_keep_the_system_error_in_brackets() {
        assert_eq!(with_detail(PORT_REASON, ""), PORT_REASON);
        assert_eq!(
            with_detail(PORT_REASON, "23730–23749 都用不了：拒绝访问"),
            "开不了收 CS2 数据的本机端口（23730–23749 都用不了：拒绝访问）"
        );
    }
}
