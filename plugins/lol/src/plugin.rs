//! 英雄联盟插件在插件桥上跑的那一份（第 4 步 8d-2a，ADR 068 英雄联盟上桥第 2 份）：0.2 清单（`plugin.toml`）、[`PluginServer`]、
//! 插件桥那一份宿主（[`BridgeHost`]，实现插件自己的 [`Host`]）。第 4 步 8d-2b 外壳接上（内置插件表，`server_switched` 交进玩家
//! 现在的数据开关），旧插件表那一层删了；插件自己的测试用假宿主跑（`plugin/tests.rs`，`kotone_plugin::testing`）。
//!
//! - **工具**：清单里的每个工具交给现有的分发（[`LolPlugin::tool`]），结果换成插件桥的（给她的字：`content` 是字就是它，别的是
//!   JSON；`structuredContent` 原样）。`lol.control_get` / `lol.control_set`（操作客户端的偏好，插件数据目录的 `control.json`）也在这里。
//! - **页面、卡片**：同一个打包按地址插标记（[`crate::app::bridge_page`]），`_meta.ui` 带 CommunityDragon 的 CSP。
//! - **素材**：`ui://lol/assets/<路径>` → 素材层（缓存 → 本机客户端 → CommunityDragon，自己的 `sniff` / `safe_svg` 照旧查），
//!   宿主读素材时限 10 秒：取图放进自己的任务，[`ASSET_WAIT`] 内取不到先回没有，任务接着取完、写进缓存（下次再要时有）。
//! - **后台**：`on_start` 起两个循环（盯客户端、海克斯三选一），插件桥断了就停（[`Host::closed`]）。
//! - **设置**：清单里只有 `watch_augments`；插件代码照旧读写旧的 camelCase 一份（`watchAugments`、`sourceFor`、
//!   `augmentOcrDeclined`、操作客户端的几项），[`BridgeHost`] 拼起来 / 分回去：前者是插件桥的设置，后两样在数据目录的
//!   `prefs.json`，操作客户端的在 `control.json`（[`crate::upgrade`]）。
//!   `prefs.json` / `control.json` 读、改、写整段在同一把锁里，先写临时文件再改名；解析不了的改名成 `.bad` 留着。
//! - **事件、数据源状态、日志**：按先后排一个队发（一个任务）：事件带 `game = "lol"`、游戏时间，不带对局 id（和旧插件表报到
//!   总线的一样：`Event::in_game(game).at_game_time(t)`）；读不到客户端时报 `source.status("client", 不可用, 原因)`（ADR 068，
//!   照 CS2），读到了报回可用，变了才报。
//! - **自带的自动化开没开**（收尾小修 11f）：宿主经插件桥通知（`notifications/kotone/automations`），SDK 记着，
//!   [`BridgeHost`] 照它答 [`Host::automation_enabled`]（没收到过当开着）。后台只为某条自动化做的采集照它停：“海斗三选一”关着
//!   不截屏识别、不问要不要下载识别模型；“选英雄时强度和出装”关着不去网上拉统计（[`crate::pushes`]）。
//! - **数据开关**：插件桥没有“开关变了”的通知，开关由外壳在建插件时交进来（[`Switch`]，现读；照 CS2 7a 的先例）；[`server`] 照
//!   清单里每个开关的默认值（“操作客户端”默认关）。
//! - **日志**：`crate::log::set_sink` 接到桥的 `log`（info 级，和事件同一个队）；桥断了以后写回 stderr。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kotone_plugin::assets::Asset;
use kotone_plugin::bridge::{self, EmitParams, ErrorKind, GameChatSendParams, MigrateParams};
use kotone_plugin::sdk::{Bridge, Context, LogLevel, PluginServer, ToolError, ToolOutput};
use kotone_plugin::Manifest;
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, OnceCell};

use crate::control::ControlSettings;
use crate::host::{BoxFuture, Host, LocalOcr, ScreenText, ToolResult};
use crate::tools::{TOOL_AUGMENT_OCR, TOOL_CONTROL_GET, TOOL_CONTROL_SET};
use crate::upgrade::{self, CONTROL_FILE, CONTROL_KEYS, OCR_DECLINED, PREFS_FILE, SOURCE_FOR};
use crate::{log, LolPlugin, MANIFEST};

/// 数据开关现在开着没有（`[[sources]]` 的 id → 开着；外壳交进来的，现读：插件桥没有“数据开关变了”的通知）。
pub type Switch = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// 找英雄联盟客户端的进程、读它的命令行（真的是 [`System`]；测试给假的，免得连上玩家真的客户端）。
pub trait Processes: Send + Sync {
    fn ids(&self, exe: &str) -> Vec<u32>;
    fn command_line(&self, pid: u32) -> Option<String>;
}

/// 真的系统（[`crate::system`]）。
pub struct System;

impl Processes for System {
    fn ids(&self, exe: &str) -> Vec<u32> {
        crate::system::pids_by_name(exe)
    }
    fn command_line(&self, pid: u32) -> Option<String> {
        crate::system::command_line(pid)
    }
}

/// 宿主读素材的时限是 10 秒：这么久还没取到（第一次去 CommunityDragon）先回没有，页面下次再要。
pub const ASSET_WAIT: Duration = Duration::from_secs(8);

/// 0.2 清单（`plugin.toml`）。
pub fn manifest() -> &'static Manifest {
    static PARSED: OnceLock<Manifest> = OnceLock::new();
    PARSED.get_or_init(|| Manifest::from_toml(MANIFEST).expect("plugins/lol/plugin.toml"))
}

/// 英雄联盟插件（真的系统，数据开关照清单里每个开关的默认值：“操作客户端”默认关）。外壳 8d-2b 用 [`server_switched`]，交进玩家
/// 现在的开关。
pub fn server() -> PluginServer {
    server_switched(default_switch())
}

/// 清单里每个数据开关的默认值（`enabled_by_default`；清单里没有的开关算关）。
pub fn default_switch() -> Switch {
    Arc::new(|source: &str| {
        manifest()
            .sources
            .iter()
            .any(|s| s.id == source && s.enabled_by_default)
    })
}

/// 英雄联盟插件，数据开关照 `switch`（外壳交进来，现读）。
pub fn server_switched(switch: Switch) -> PluginServer {
    server_with(Arc::new(System), switch)
}

/// 英雄联盟插件，找客户端用 `processes`（外壳的测试给假的），数据开关照 `switch`。
pub fn server_with(processes: Arc<dyn Processes>, switch: Switch) -> PluginServer {
    wired(
        Arc::new(LolPlugin::new()),
        Wiring {
            switch,
            processes,
            log_to_bridge: true,
            asset_wait: ASSET_WAIT,
        },
    )
}

/// 插件接到桥上要的东西。
pub(crate) struct Wiring {
    pub(crate) switch: Switch,
    pub(crate) processes: Arc<dyn Processes>,
    /// 日志接到桥上（全局只有一份；插件自己的单元测试里不接，免得和别的测试抢）。
    pub(crate) log_to_bridge: bool,
    /// 取素材最多等多久（[`ASSET_WAIT`]；测试里短一点）。
    pub(crate) asset_wait: Duration,
}

/// 一个插件、一份插件桥那边的宿主（第一次用时按桥建）。
pub(crate) struct Bridged {
    pub(crate) plugin: Arc<LolPlugin>,
    wiring: Wiring,
    host: OnceCell<Arc<BridgeHost>>,
}

impl Bridged {
    /// 插件桥那边的宿主（第一次用时建好：读设置、两个文件、本地文字识别的状态）。
    pub(crate) async fn host(&self, bridge: &Bridge) -> Arc<BridgeHost> {
        self.host
            .get_or_init(|| async {
                let host = BridgeHost::new(
                    bridge.clone(),
                    self.wiring.switch.clone(),
                    self.wiring.processes.clone(),
                );
                host.refresh_settings().await;
                host.refresh_local_ocr().await;
                host
            })
            .await
            .clone()
    }

    /// 已经建好的那一份宿主（`on_start` 以后才有）。
    #[cfg(test)]
    pub(crate) fn ready_host(&self) -> Option<Arc<BridgeHost>> {
        self.host.get().cloned()
    }

    /// 把 `pick.champions` / `ban.champions` 里的英雄名（字符串）解析成英雄 id；数字 id 原样保留。
    async fn resolve_control_champions(
        &self,
        host: &dyn Host,
        args: &Value,
    ) -> Result<Value, String> {
        let Some(obj) = args.as_object() else {
            return Ok(args.clone());
        };
        let mut out = obj.clone();
        for section in ["pick", "ban"] {
            let Some(sec_obj) = out.get_mut(section).and_then(Value::as_object_mut) else {
                continue;
            };
            let Some(list) = sec_obj.get("champions").and_then(Value::as_array) else {
                continue;
            };
            let mut ids = Vec::with_capacity(list.len());
            for item in list {
                if let Some(id) = item.as_i64() {
                    if id > 0 {
                        ids.push(json!(id));
                    }
                } else if let Some(name) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Ok(id) = name.parse::<i64>() {
                        if id > 0 {
                            ids.push(json!(id));
                            continue;
                        }
                    }
                    let id = self
                        .plugin
                        .champion_id_for_client(host, name)
                        .await
                        .ok_or_else(|| format!("不知道“{name}”是哪个英雄"))?;
                    ids.push(json!(id));
                }
            }
            sec_obj.insert("champions".into(), Value::Array(ids));
        }
        Ok(Value::Object(out))
    }

    async fn call(&self, ctx: Context, name: &str, args: Value) -> Result<ToolOutput, ToolError> {
        let host = self.host(ctx.bridge()).await;
        match name {
            TOOL_CONTROL_GET => {
                // 页面照两个数据开关显示（“操作客户端”关着时只写关着、给“去设置”，照 8d-2b 的规矩）
                let mut prefs = host.control_prefs();
                prefs["controlOn"] = json!(host.source_enabled(crate::SOURCE_CONTROL));
                prefs["clientOn"] = json!(host.source_enabled(crate::SOURCE_CLIENT));
                Ok(ToolOutput::json(prefs))
            }
            TOOL_CONTROL_SET => {
                let resolved = self
                    .resolve_control_champions(host.as_ref(), &args)
                    .await
                    .map_err(ToolError::new)?;
                let mut prefs = host.set_control_prefs(&resolved).map_err(ToolError::new)?;
                prefs["controlOn"] = json!(host.source_enabled(crate::SOURCE_CONTROL));
                prefs["clientOn"] = json!(host.source_enabled(crate::SOURCE_CLIENT));
                Ok(ToolOutput::json(prefs))
            }
            _ => {
                if name == TOOL_AUGMENT_OCR || name == crate::tools::TOOL_AUGMENT_SCAN {
                    // 卡片按钮和手动海克斯识别都要看模型现在的样子
                    host.refresh_local_ocr().await;
                }
                let host: Arc<dyn Host> = host;
                to_output(name, self.plugin.tool(&host, name, &args).await)
            }
        }
    }
}

/// 现有分发的结果 → 插件桥的：给她的字（`content` 是字就是它，别的是它的 JSON，和以前宿主给她的一样），结构化结果原样（页面、
/// 自动化的程序拿它）；页面地址不要了（0.2 清单里是工具的 `result_card`，宿主照它带卡片）。插件说没成的给 `isError`。
/// 带了卡片数据的结果卡片（第 4 步 8e）：给她的字第一行先写一句摘要（[`crate::card_summary`]，悬浮窗和页面拿不到时显示它）。
pub(crate) fn to_output(
    tool: &str,
    result: Result<ToolResult, String>,
) -> Result<ToolOutput, ToolError> {
    let result = result.map_err(ToolError::new)?;
    let text = match &result.content {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let text = match result
        .structured_content
        .as_ref()
        .and_then(|page| crate::card_summary::summary(tool, &result.content, page))
    {
        Some(summary) => format!("{summary}\n{text}"),
        None => text,
    };
    Ok(ToolOutput {
        text,
        structured: result.structured_content,
    })
}

/// 按 `wiring` 接好的插件。
pub(crate) fn wired(plugin: Arc<LolPlugin>, wiring: Wiring) -> PluginServer {
    wired_parts(plugin, wiring).0
}

/// 按 `wiring` 接好的插件，和它的那一份 [`Bridged`]（测试拿它看插件桥那边的宿主）。
pub(crate) fn wired_parts(plugin: Arc<LolPlugin>, wiring: Wiring) -> (PluginServer, Arc<Bridged>) {
    let bridged = Arc::new(Bridged {
        plugin,
        wiring,
        host: OnceCell::new(),
    });
    let mut server = PluginServer::from_toml(MANIFEST).expect("plugins/lol/plugin.toml");
    let names: Vec<String> = server
        .manifest()
        .tools
        .iter()
        .map(|t| t.name.clone())
        .collect();
    for name in names {
        let b = bridged.clone();
        let tool = name.clone();
        server = server.tool(&name, move |ctx: Context, args: Value| {
            let b = b.clone();
            let tool = tool.clone();
            async move { b.call(ctx, &tool, args).await }
        });
    }
    let uris: Vec<String> = server
        .manifest()
        .ui_uris()
        .into_iter()
        .map(str::to_string)
        .collect();
    for uri in uris {
        let page = crate::app::bridge_page(&uri)
            .unwrap_or_else(|| panic!("清单里的 {uri} 在打包里没有对应的页面"));
        server = server.app_with_ui(&uri, page.html, crate::app::ui_meta());
    }
    let (assets, start, settings) = (bridged.clone(), bridged.clone(), bridged.clone());
    let server = server
        .assets(move |bridge, path| {
            let b = assets.clone();
            async move {
                let host = b.host(&bridge).await;
                // 取图放进自己的任务：等不及先回没有，任务接着取完、写进缓存（失败的照常记上、“正在取”的登记照常清掉），
                // 页面下次再要时就有了
                let plugin = b.plugin.clone();
                let wanted = path.clone();
                let task =
                    tokio::spawn(async move { plugin.fetch_asset(host.as_ref(), &wanted).await });
                match tokio::time::timeout(b.wiring.asset_wait, task).await {
                    Ok(Ok(Ok(asset))) => Asset::for_path(&path, asset.bytes),
                    _ => None,
                }
            }
        })
        .on_start(move |bridge| {
            let b = start.clone();
            async move {
                let host = b.host(&bridge).await;
                if b.wiring.log_to_bridge {
                    // 和事件同一个队、按先后发；桥断了以后写回 stderr（不再接在断了的桥上）
                    let (to, queue) = (bridge.clone(), host.outgoing.clone());
                    log::set_sink(move |message| {
                        if to.is_closed() || queue.send(Outgoing::Log(message.to_string())).is_err()
                        {
                            eprintln!("[kotone-plugin-lol] {message}");
                        }
                    });
                }
                let host: Arc<dyn Host> = host;
                b.plugin.clone().watch(host);
            }
        })
        // 玩家按了“停下”（ADR 062）：插件没有替玩家做着的长事——后台的盯客户端不是替玩家做的事，不停
        .on_stop(|_bridge, reason| async move {
            log::log(&format!("lol: 玩家按了停下（{reason}），没有要停的"));
        })
        .on_settings_changed(move |bridge, _changed| {
            let b = settings.clone();
            async move { b.host(&bridge).await.refresh_settings().await }
        })
        // 设置格式升了版本：宿主只从第 1 版起迁（第 0 版是“没存过”，和旧插件表存的分不开：`kotone_plugin::host::settings`），
        // 所以旧插件表存的 0 → 1 由外壳 8d-2b 启动时照 `upgrade::plan` 做（照 CS2 7a）；现在清单只有第 1 版，这里原样交回，以后
        // 升第 2 版时在这里写。万一宿主交来第 0 版，照同一个规矩迁
        // 万一宿主交来第 0 版，照同一个规矩迁：先写数据目录里的文件，写不成回错误（宿主照旧存着，下次再迁）
        .on_migrate(|bridge, params: MigrateParams| async move {
            let mut version = params.from;
            let mut values = params.values;
            if upgrade::plan(version, &values).changed {
                let dirs = bridge
                    .dirs()
                    .ok_or("宿主没给插件的数据目录，偏好没地方放，这次不迁")?;
                upgrade::upgrade(&PathBuf::from(dirs.data), &mut version, &mut values)
                    .map_err(|e| format!("偏好没写进插件的数据目录，这次不迁：{e}"))?;
            }
            Ok(values)
        });
    (server, bridged)
}

// ---------------------------------------------------------------- 插件桥那一份宿主

/// 设置、两个文件、本地文字识别的状态（插件代码同步地问，这里先读好；改的时候一起改）。
struct Cache {
    /// 插件桥的设置（清单 `[settings]` 的短名）。
    settings: Map<String, Value>,
    /// 数据目录的 `prefs.json`（`sourceFor`、`augment_ocr_declined`）。
    prefs: Map<String, Value>,
    /// 数据目录的 `control.json`（操作客户端的偏好）。
    control: Map<String, Value>,
    local_ocr: LocalOcr,
    local_ocr_at: Option<Instant>,
    /// 每个数据源上一次报的状态（变了才报）。
    sources: BTreeMap<String, (bool, Option<String>)>,
}

/// 本地文字识别的状态多久重新问一次（插件代码同步地问时，过了这么久就在后台再问一次）。
const LOCAL_OCR_FRESH: Duration = Duration::from_secs(2);

/// 插件桥那一份宿主（实现插件自己的 [`Host`]）。
pub(crate) struct BridgeHost {
    bridge: Bridge,
    switch: Switch,
    processes: Arc<dyn Processes>,
    cache: Arc<Mutex<Cache>>,
    /// 按先后发给宿主的（事件、数据源状态、日志、状态表）。
    outgoing: mpsc::UnboundedSender<Outgoing>,
}

/// 按先后发给宿主的一样东西。
enum Outgoing {
    Emit(EmitParams),
    Source {
        source: String,
        available: bool,
        reason: Option<String>,
    },
    Log(String),
    /// 状态表的一整份（ADR 075 `state.put`，第 4 步 8d-3）。
    State(Value),
}

/// 发队里的一样（桥断了：日志写回 stderr，别的不发）。
async fn send_out(bridge: &Bridge, item: Outgoing) {
    if bridge.is_closed() {
        if let Outgoing::Log(message) = item {
            eprintln!("[kotone-plugin-lol] {message}");
        }
        return;
    }
    match item {
        Outgoing::Emit(event) => {
            let name = event.event.clone();
            if let Err(e) = bridge.emit_with(event).await {
                // 数据开关关着、宿主不收：只记一行（排回这个队的末尾）
                log::log(&format!("lol: {name} 没报出去：{}", e.message));
            }
        }
        Outgoing::Source {
            source,
            available,
            reason,
        } => {
            if let Err(e) = bridge
                .source_status(&source, available, reason.as_deref())
                .await
            {
                log::log(&format!(
                    "lol: 数据源 {source} 的状态没报上去：{}",
                    e.message
                ));
            }
        }
        Outgoing::Log(message) => bridge.log(LogLevel::Info, message).await,
        Outgoing::State(value) => {
            if let Err(e) = bridge.state_put(value).await {
                log::log(&format!("lol: 状态表没写进去：{}", e.message));
            }
        }
    }
}

impl BridgeHost {
    /// 建好，起一个按先后发的任务（要在 tokio 里调）。
    fn new(bridge: Bridge, switch: Switch, processes: Arc<dyn Processes>) -> Arc<Self> {
        let (outgoing, mut queue) = mpsc::unbounded_channel::<Outgoing>();
        let sender = bridge.clone();
        tokio::spawn(async move {
            while let Some(item) = queue.recv().await {
                send_out(&sender, item).await;
            }
        });
        let data = bridge.dirs().map(|d| PathBuf::from(d.data));
        let read = |file: &str| {
            data.as_ref()
                .map(|d| upgrade::read_object(&d.join(file)))
                .unwrap_or_default()
        };
        let cache = Cache {
            settings: Map::new(),
            prefs: read(PREFS_FILE),
            control: read(CONTROL_FILE),
            local_ocr: LocalOcr::Failed {
                reason: "还不知道本地文字识别能不能用".to_string(),
            },
            local_ocr_at: None,
            sources: BTreeMap::new(),
        };
        Arc::new(Self {
            bridge,
            switch,
            processes,
            cache: Arc::new(Mutex::new(cache)),
            outgoing,
        })
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cache_handle(&self) -> Arc<Mutex<Cache>> {
        self.cache.clone()
    }

    /// 重新读插件桥的设置（启动时、玩家改了设置时）。
    pub(crate) async fn refresh_settings(&self) {
        match self.bridge.settings().await {
            Ok(settings) => self.cache().settings = settings.values,
            Err(e) => log::log(&format!("lol: 读不到插件设置：{}", e.message)),
        }
    }

    /// 重新问本地文字识别能不能用。
    pub(crate) async fn refresh_local_ocr(&self) {
        let state = match self.bridge.local_ocr().await {
            Ok(state) => ours(state),
            Err(e) => LocalOcr::Failed { reason: e.message },
        };
        let mut cache = self.cache();
        cache.local_ocr = state;
        cache.local_ocr_at = Some(Instant::now());
    }

    /// 宿主给的数据目录（没给时 None）。
    fn data_dir_if_given(&self) -> Option<PathBuf> {
        self.bridge.dirs().map(|d| PathBuf::from(d.data))
    }

    /// 改数据目录里的一个文件（`prefs.json` / `control.json`）：拿着 `cache` 这把锁（调用方拿着）读现在的文件（解析不了的改名
    /// 留着，[`upgrade::read_object`]）、改、先写临时文件再改名（[`upgrade::write_object`]），成了才换掉缓存里的那份。返回改好的。
    fn change_file(
        &self,
        file: &str,
        change: impl FnOnce(&mut Map<String, Value>),
    ) -> Result<Map<String, Value>, String> {
        let path = self.data_dir().join(file);
        let mut values = upgrade::read_object(&path);
        change(&mut values);
        upgrade::write_object(&path, &values).map_err(|e| format!("{file} 没写进去：{e}"))?;
        Ok(values)
    }

    /// 操作客户端的偏好（`lol.control_get`）：照插件读的时候的规矩（秒数有上限）整理过的整份。
    pub(crate) fn control_prefs(&self) -> Value {
        let control = Value::Object(self.cache().control.clone());
        control_value(&ControlSettings::from_plugin_settings(&control))
    }

    /// 改操作客户端的偏好（`lol.control_set`）：只改写了的几项（`pick` / `ban` 按子字段合并，不覆盖未传字段），整理过再存，回整份。
    pub(crate) fn set_control_prefs(&self, args: &Value) -> Result<Value, String> {
        let patch = args.as_object().ok_or("参数要是一个对象")?;
        if let Some(key) = patch.keys().find(|k| !CONTROL_KEYS.contains(&k.as_str())) {
            return Err(format!("不认得的偏好 {key}"));
        }
        // 读、改、写整段拿着同一把锁：同时改的几次一个一个来，谁的都不丢
        let mut cache = self.cache();
        let control = self.change_file(CONTROL_FILE, |control| {
            for (key, value) in patch {
                if matches!(key.as_str(), "pick" | "ban") {
                    if let Some(sub_patch) = value.as_object() {
                        let entry = control
                            .entry(key.clone())
                            .or_insert_with(|| Value::Object(Map::new()));
                        if let Some(existing) = entry.as_object_mut() {
                            for (sk, sv) in sub_patch {
                                existing.insert(sk.clone(), sv.clone());
                            }
                            continue;
                        }
                    }
                }
                control.insert(key.clone(), value.clone());
            }
            let tidy = control_value(&ControlSettings::from_plugin_settings(&Value::Object(
                control.clone(),
            )));
            *control = tidy.as_object().cloned().unwrap_or_default();
        })?;
        cache.control = control.clone();
        Ok(Value::Object(control))
    }
}

/// 操作客户端的偏好 → JSON（camelCase，和以前存在插件设置里的一样）。
fn control_value(s: &ControlSettings) -> Value {
    let select = |c: &crate::control::SelectConfig| {
        json!({
            "enabled": c.enabled,
            "champions": c.champions,
            "lockIn": c.lock_in,
            "delaySeconds": c.delay_seconds,
        })
    };
    json!({
        "autoAccept": s.auto_accept,
        "acceptDelaySeconds": s.accept_delay_seconds,
        "pick": select(&s.pick),
        "ban": select(&s.ban),
    })
}

/// 插件桥的本地文字识别状态 → 插件自己的（同样子）。
fn ours(state: bridge::LocalOcr) -> LocalOcr {
    match state {
        bridge::LocalOcr::Ready { model, name } => LocalOcr::Ready { model, name },
        bridge::LocalOcr::Missing { model, name, bytes } => {
            LocalOcr::Missing { model, name, bytes }
        }
        bridge::LocalOcr::Failed { reason } => LocalOcr::Failed { reason },
    }
}

/// 发话入口的回执（`{ok, sentLines, reason?, …}`）→ 一键喊话要的：一行都没发出去的算没成（原因照回执，和旧插件表时入口回
/// `Err` 一样），发出去了（哪怕停在半路）原样交回。
pub(crate) fn receipt_result(receipt: Value) -> Result<Value, String> {
    let sent = receipt["sentLines"].as_u64().unwrap_or(0);
    if receipt["ok"] == json!(false) && sent == 0 {
        return Err(receipt["reason"]
            .as_str()
            .filter(|r| !r.is_empty())
            .unwrap_or("没发出去")
            .to_string());
    }
    Ok(receipt)
}

/// 下载本地文字识别模型没成时给卡片的一句（第 4 步 8c 的交接：`busy` / `denied` / `unavailable`）。
pub(crate) fn download_failure(error: &bridge::BridgeError) -> String {
    match error.kind {
        Some(ErrorKind::Busy) => "别的模型正在下载：等它下完再点“下载”".to_string(),
        Some(ErrorKind::Denied) => format!("Kotone 不让下载（{}）", error.message),
        _ => error.message.clone(),
    }
}

impl Host for BridgeHost {
    fn enabled(&self) -> bool {
        !self.bridge.is_closed()
    }
    fn closed(&self) -> bool {
        self.bridge.is_closed()
    }
    fn source_enabled(&self, source: &str) -> bool {
        (self.switch)(source)
    }
    /// 照宿主最近一次说的（`notifications/kotone/automations`，SDK 记着；收尾小修 11f）：没说过当开着。
    fn automation_enabled(&self, name: &str) -> bool {
        self.bridge.automation_enabled(name)
    }
    fn app_version(&self) -> String {
        self.bridge.host().map(|h| h.kotone).unwrap_or_default()
    }
    /// 插件代码照旧读的那一份（旧插件表时的 camelCase）：插件桥的 `watch_augments` → `watchAugments`，`prefs.json` 的
    /// `sourceFor`、`augment_ocr_declined` → `augmentOcrDeclined`，`control.json` 原样。
    fn settings(&self) -> Value {
        let cache = self.cache();
        let mut out = cache.control.clone();
        if let Some(source) = cache.prefs.get(SOURCE_FOR) {
            out.insert(SOURCE_FOR.into(), source.clone());
        }
        if let Some(declined) = cache.prefs.get(OCR_DECLINED) {
            out.insert(upgrade::OLD_OCR_DECLINED.into(), declined.clone());
        }
        if let Some(watch) = cache.settings.get(upgrade::WATCH_AUGMENTS) {
            out.insert(upgrade::OLD_WATCH_AUGMENTS.into(), watch.clone());
        }
        Value::Object(out)
    }
    /// 插件代码照旧写 camelCase 的一份，这里分回去：`sourceFor`、`augmentOcrDeclined` 写 `prefs.json`，操作客户端的写
    /// `control.json`。`watchAugments` 是清单里的设置，只由玩家在 Kotone 里改（插件桥上插件改自己的设置只能在工具调用里，插件
    /// 代码也从不写它），这里不认；别的也不认。
    fn update_settings(&self, patch: Value) -> Result<(), String> {
        let Value::Object(patch) = patch else {
            return Err("设置要是一个对象".to_string());
        };
        let (mut prefs, mut control) = (Map::new(), Map::new());
        for (key, value) in patch {
            match key.as_str() {
                SOURCE_FOR => {
                    prefs.insert(SOURCE_FOR.into(), value);
                }
                upgrade::OLD_OCR_DECLINED => {
                    prefs.insert(OCR_DECLINED.into(), value);
                }
                k if CONTROL_KEYS.contains(&k) => {
                    control.insert(key, value);
                }
                other => return Err(format!("英雄联盟插件没有设置 {other}")),
            }
        }
        // 读、改、写整段拿着同一把锁（见 [`BridgeHost::change_file`]）
        let mut cache = self.cache();
        if !prefs.is_empty() {
            cache.prefs = self.change_file(PREFS_FILE, |now| now.extend(prefs))?;
        }
        if !control.is_empty() {
            cache.control = self.change_file(CONTROL_FILE, |now| now.extend(control))?;
        }
        Ok(())
    }
    fn data_dir(&self) -> PathBuf {
        self.data_dir_if_given().unwrap_or_else(|| {
            // 宿主没给目录（只在测试里）：放临时目录，不碰玩家的 ~/.kotone
            std::env::temp_dir().join(format!("kotone-plugin-lol-{}", std::process::id()))
        })
    }
    fn spawn(&self, task: BoxFuture<'static, ()>) {
        tokio::spawn(task);
    }
    fn process_ids(&self, exe: &str) -> Vec<u32> {
        self.processes.ids(exe)
    }
    fn process_command_line(&self, pid: u32) -> Option<String> {
        self.processes.command_line(pid)
    }
    /// 报一件事：按报的先后排队发（`ctx.emit`），报在这个游戏上、带游戏时间，不带对局 id（和旧插件表报到总线的一样）。`source`
    /// 以前也只记在日志里，插件桥没有这一项。
    fn game_event(
        &self,
        game: &str,
        kind: &str,
        _source: &str,
        data: Map<String, Value>,
        game_time: Option<f64>,
    ) {
        let _ = self.outgoing.send(Outgoing::Emit(EmitParams {
            event: kind.to_string(),
            data: Value::Object(data),
            game: Some(game.to_string()),
            match_id: None,
            game_time,
        }));
    }
    /// 数据源的状态（读不到客户端时不可用、带原因）：变了才报，和事件同一个队。
    fn source_status(&self, source: &str, available: bool, reason: Option<&str>) {
        let now = (available, reason.map(str::to_string));
        {
            let mut cache = self.cache();
            if cache.sources.get(source) == Some(&now) {
                return;
            }
            cache.sources.insert(source.to_string(), now.clone());
        }
        let _ = self.outgoing.send(Outgoing::Source {
            source: source.to_string(),
            available: now.0,
            reason: now.1,
        });
    }
    /// 状态表（ADR 075）：和事件、数据源状态同一个队，按先后发（读不到客户端时报的“不可用”让宿主清空，之后的整份照样排在它后面）。
    /// 写一份快照（不是空的）时忘掉记着的“不可用”（第 4 步 8d-3 审查）：表里有东西以后再报“不可用”一定发出去、宿主一定清空，
    /// 不会因为原因和上次一样被“变了才报”吞掉、留下旧的对局。
    fn state_put(&self, value: Value) {
        if value.as_object().is_some_and(|o| !o.is_empty()) {
            self.cache().sources.retain(|_, (available, _)| *available);
        }
        let _ = self.outgoing.send(Outgoing::State(value));
    }
    /// 一键喊话（`lol.shout`）：经 Kotone 唯一的发话入口（桥的 `game_chat.send`，只在副作用标了 `input` 的工具调用里放行）。
    fn send_to_game(
        &self,
        text: &str,
        channel: Option<&str>,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let bridge = self.bridge.clone();
        let params = GameChatSendParams {
            text: text.to_string(),
            channel: channel.map(str::to_string),
            window: None,
        };
        Box::pin(async move {
            receipt_result(bridge.game_chat_send(params).await.map_err(|e| e.message)?)
        })
    }
    /// 截图识别：宿主的原因原样交回（海克斯三选一照原因分“不在前台”“独占全屏”“没装模型”）。
    fn screen_text(
        &self,
        process: &str,
        region: [f64; 4],
        local_only: bool,
    ) -> BoxFuture<'static, Result<Vec<ScreenText>, String>> {
        let bridge = self.bridge.clone();
        let process = process.to_string();
        Box::pin(async move {
            bridge
                .screen_ocr(&process, region, local_only)
                .await
                .map(|texts| {
                    texts
                        .into_iter()
                        .map(|t| ScreenText {
                            text: t.text,
                            rect: t.rect,
                        })
                        .collect()
                })
                .map_err(|e| e.message)
        })
    }
    /// 本地文字识别能不能用：给先读好的（同步），过了 [`LOCAL_OCR_FRESH`] 就在后台再问一次。
    fn local_ocr(&self) -> LocalOcr {
        let (state, stale) = {
            let cache = self.cache();
            (
                cache.local_ocr.clone(),
                cache
                    .local_ocr_at
                    .is_none_or(|at| at.elapsed() >= LOCAL_OCR_FRESH),
            )
        };
        if stale {
            {
                // 先记上时间，免得同一秒里问好几次
                self.cache().local_ocr_at = Some(Instant::now());
            }
            let bridge = self.bridge.clone();
            let me = Arc::downgrade(&self.cache_handle());
            tokio::spawn(async move {
                let state = match bridge.local_ocr().await {
                    Ok(state) => ours(state),
                    Err(e) => LocalOcr::Failed { reason: e.message },
                };
                if let Some(cache) = me.upgrade() {
                    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
                    cache.local_ocr = state;
                    cache.local_ocr_at = Some(Instant::now());
                }
            });
        }
        state
    }
    /// 下载推荐的本地文字识别模型、等它下完（`kotone/ocr.download_local`）：下好了记下新的状态；`busy` / `denied` 说清楚。
    fn download_local_ocr(&self) -> BoxFuture<'static, Result<(), String>> {
        let bridge = self.bridge.clone();
        let cache = self.cache_handle();
        Box::pin(async move {
            let state = bridge
                .download_local_ocr()
                .await
                .map_err(|e| download_failure(&e))?;
            let state = ours(state);
            let ready = matches!(state, LocalOcr::Ready { .. });
            let reason = match &state {
                LocalOcr::Failed { reason } => reason.clone(),
                _ => "下完了还是用不了本地文字识别".to_string(),
            };
            {
                let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
                cache.local_ocr = state;
                cache.local_ocr_at = Some(Instant::now());
            }
            if ready {
                Ok(())
            } else {
                Err(reason)
            }
        })
    }
}

#[cfg(test)]
mod tests;
