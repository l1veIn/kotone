//! 插件的宿主（ADR 038）：插件表里的一项（[`PluginEntry`]）、开关、调插件工具时交给它的那一份（[`PluginScope`]），以及插件工具的
//! 三个出口——她的工具清单（[`offers`]）、工具服务 / MCP（[`service_specs`]）、插件自己的页面（`plugins_cmd.rs`）。
//!
//! - 内置插件都走插件桥（`host::builtin`，[`builtins`]），第三方插件在 `host::third_party`；两种都是一项 [`PluginEntry`]，调工具照
//!   [`PluginKind`] 分发（ADR 068 收尾第 9d 期以前两种都包成老插件契约的 `Plugin`）；
//! - 开关在设置 `plugins.<id>`（`enabled`、`sources.<开关>`），没写按插件清单的默认；
//! - 插件关着时：不出现在她的工具清单、工具服务里，调用被拒；
//! - 工具只在插件里定义一次（名字、说明、参数、`visibility`、页面、要的数据开关）。

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::foundation::{attention, computer, model_catalog, ocr_engines};
use crate::plugins::gate;

use kotone_core::catalog::tool::{Offer, ToolResult, ToolSpec};
use kotone_core::catalog::Caller;
use kotone_plugin::manifest::Audience;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter, Manager};

/// 外壳里交出去的异步任务（插件的工具调用、页面、素材、后台任务）。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 插件表里的一项：内置插件（走插件桥，`host::builtin`）和第三方插件（`host::third_party`）都是它。字段就是外壳实际用到的：插件页、
/// 开关、她的工具清单、工具服务、事件目录的“为什么不会发生”。ADR 068 收尾第 9d 期换掉老插件契约的 `Manifest` / `Plugin`。
pub struct PluginEntry {
    /// 插件 id（设置在 `plugins.<id>`）。
    pub id: String,
    /// 界面上的名字。
    pub name: String,
    /// 一句话：这个插件能做什么。
    pub description: String,
    /// 玩家没动过开关时开不开。
    pub enabled_by_default: bool,
    /// 关联的游戏（插件信息里“对应的游戏”、自动化页分组、开局 / 退出复位、`ask()` 按局计数）。
    pub games: Vec<String>,
    /// 数据开关（风险说明在上面，插件页“风险和许可”弹窗照它）。
    pub sources: Vec<kotone_plugin::Source>,
    /// 许可和出处。
    pub notices: Vec<kotone_plugin::Notice>,
    /// 参考（照着写的开源项目，ADR 049 D7）。
    pub references: Vec<Reference>,
    /// 内置的还是第三方的：工具从哪来、调用往哪去。
    pub kind: PluginKind,
}

/// 一条参考（ADR 049 D7）：照着写的开源项目的名字和地址。
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    pub name: String,
    pub url: String,
}

/// 插件是哪一种：调用照它分发（[`call_entry`]）。
pub enum PluginKind {
    /// 编进 Kotone、走插件桥的内置插件：工具照新清单合成一次（`host::builtin`），调用经插件桥的宿主（`builtin::call_on`）。
    Builtin {
        tools: Vec<ToolSpec>,
        /// 工具 → 要哪些数据开关开着（`Builtin::needs`）：调之前查。
        needs: &'static [(&'static str, &'static [&'static str])],
    },
    /// 玩家 `mcp.json` 里的第三方插件：工具照服务器现在给的（会变），调用经它的连接（`third_party::call`）。
    ThirdParty(Arc<kotone_plugin::host::third_party::Server>),
}

impl PluginEntry {
    /// 全部工具（给她的和只给页面的）。宿主按开关和 `needs` 决定哪些露出来。
    pub fn tools(&self) -> Vec<ToolSpec> {
        match &self.kind {
            PluginKind::Builtin { tools, .. } => tools.clone(),
            PluginKind::ThirdParty(server) => super::host::third_party::tools_of(&self.id, server),
        }
    }

    pub fn source(&self, id: &str) -> Option<&kotone_plugin::Source> {
        self.sources.iter().find(|s| s.id == id)
    }

    /// 插件开着没有（设置 `plugins.<id>.enabled`，没写按 [`Self::enabled_by_default`]）。
    pub fn enabled_in(&self, settings: &kotone_core::settings::Settings) -> bool {
        settings.plugin_enabled(&self.id, self.enabled_by_default)
    }

    /// 插件里的某个数据开关开着没有（插件关着也算关；没有这个开关算关）。
    pub fn source_enabled_in(
        &self,
        settings: &kotone_core::settings::Settings,
        source: &str,
    ) -> bool {
        self.enabled_in(settings)
            && self.source(source).is_some_and(|s| {
                settings.plugin_source_enabled(&self.id, source, s.enabled_by_default)
            })
    }

    /// 插件页拿到的清单（`plugins_list` 每一项的 `manifest`）：和老插件契约的清单发给界面的一样，字段、顺序、写法逐字节不变
    /// （camelCase；`adapter` / `toolPrefix` 一直是 null，`pages` / `events` 一直是空的——内置插件的事件 `list` 另外填上；
    /// 没有参考时不带 `references`）。
    pub fn manifest_view(&self) -> Value {
        let mut out = json!({
            "id": self.id,
            "name": self.name,
            "description": self.description,
            "games": self.games,
            "adapter": null,
            "toolPrefix": null,
            "enabledByDefault": self.enabled_by_default,
            "sources": self.sources.iter().map(|s| json!({
                "id": s.id,
                "name": s.name,
                "description": s.description,
                "enabledByDefault": s.enabled_by_default,
                "risk": s.risk,
            })).collect::<Vec<_>>(),
            "pages": [],
            "events": [],
            "notices": self.notices.iter().map(|n| json!({
                "id": n.id,
                "title": n.title,
                "body": n.body,
                "links": n.links,
            })).collect::<Vec<_>>(),
        });
        if !self.references.is_empty() {
            out["references"] = self
                .references
                .iter()
                .map(|r| json!({"name": r.name, "url": r.url}))
                .collect::<Vec<_>>()
                .into();
        }
        out
    }
}

/// 打开一个页面（`ui.open`）：`{uri, params, title, plugin?}`。插件的页面在右侧栏，设置页在设置窗口。
pub const UI_OPEN_EVENT: &str = "kotone://ui-open";
/// 本体的设置页（`ui://kotone/settings/<分页>`，和界面 `advanced/types.ts` 的分页一致）。
/// `call` / `reply` / `usage` 现在是角色页的 唤醒 / 交互 / 用量（交接第十一节第 8 条，2026-11-25）：地址不变，界面收到后打开
/// 角色页的那一页（`navigation.ts` 的 `normalizeTarget`）。`permissions` 是「设置 → 权限」（ADR 059 第 3 期从角色页挪回来）。
pub const SETTINGS_SECTIONS: &[&str] = &[
    "call",
    "reply",
    "permissions",
    "usage",
    "models",
    "connections",
    "sound",
    "tuning",
    "appearance",
    "system",
    "browser",
    // 旧地址：插件搬到了左侧栏的「插件」（ADR 038，2026-11-24），界面上打开那一页
    "plugins",
];

/// 内置插件：走插件桥的（`host::builtin`，ADR 069 起一个个迁过来）。她的工具清单、工具服务、插件页、开关这些路都看它。一期的静态表
/// （老插件表）第 4 步 8d-2b 空了，ADR 068 收尾（第 9c 期）连同按它办的那几条路一起删了。
pub fn builtins() -> impl Iterator<Item = &'static Arc<PluginEntry>> {
    super::host::builtin::entries().iter()
}

/// 这个工具是哪个内置插件的（不管开没开）。工具服务只认这些（第三方的不转给外部 Agent）。
pub fn owner(tool: &str) -> Option<&'static Arc<PluginEntry>> {
    builtins().find(|p| p.tools().iter().any(|t| t.name == tool))
}

/// 这个工具是哪个插件的：内置的和第三方的（MCP 方案第 2 期，`host/third_party.rs`）都看。
pub(crate) fn any_owner(tool: &str) -> Option<Arc<PluginEntry>> {
    owner(tool).cloned().or_else(|| {
        super::host::third_party::entries()
            .into_iter()
            .find(|p| p.tools().iter().any(|t| t.name == tool))
    })
}

/// 第三方插件的工具只在 Kotone 里用（她、它自己的页面），不转给外部 Agent（MCP 方案第七节第 2 条，隐私）。
const NOT_SHARED: &str =
    "这是第三方插件的工具，只在 Kotone 里用，不转给外部 Agent（工具服务、kotone.exe mcp）";

/// 谁在调、是不是第三方插件 → 不让调的原因。
fn third_party_refusal(remote: bool, caller: &Caller) -> Option<&'static str> {
    (remote && matches!(caller, Caller::ExternalAgent { .. })).then_some(NOT_SHARED)
}

/// 调这个插件的一个工具，照 [`PluginKind`] 分发：内置插件经插件桥的宿主（`builtin::call`，带着这一次调用的那份
/// [`PluginScope`]：要的数据开关、“玩家开的”照它）；第三方插件经它的连接（`third_party::call`）。**先看内置插件**：`mcp.json`
/// 里写了同名的一项也不进插件表（见 `host::third_party`）。`scope` 是这一次调用的范围（[`gate::CallScope`]）。
fn call_entry<'a>(
    app: &AppHandle,
    plugin: &'a PluginEntry,
    scope: gate::CallScope,
    tool: &'a str,
    arguments: &'a Value,
) -> BoxFuture<'a, Result<ToolResult, String>> {
    match &plugin.kind {
        PluginKind::Builtin { needs, .. } => {
            let call = PluginScope::for_call(plugin, scope);
            let settings = settings(app);
            let needs = *needs;
            Box::pin(async move {
                super::host::builtin::call(plugin, needs, &settings, tool, arguments, &call).await
            })
        }
        PluginKind::ThirdParty(server) => {
            Box::pin(super::host::third_party::call(server, tool, arguments))
        }
    }
}

fn settings(app: &AppHandle) -> kotone_core::settings::Settings {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone()
}

/// 插件开着没有（[`PluginEntry::enabled_in`]，事件目录也用它）。
pub fn enabled(settings: &kotone_core::settings::Settings, plugin: &PluginEntry) -> bool {
    plugin.enabled_in(settings)
}

/// 插件里的某个数据开关开着没有（插件关着也算关；[`PluginEntry::source_enabled_in`]）。
pub fn source_enabled(
    settings: &kotone_core::settings::Settings,
    plugin: &PluginEntry,
    source: &str,
) -> bool {
    plugin.source_enabled_in(settings, source)
}

/// 插件开着、工具要的数据开关都开着。
fn tool_available(
    settings: &kotone_core::settings::Settings,
    plugin: &PluginEntry,
    tool: &ToolSpec,
) -> bool {
    enabled(settings, plugin)
        && tool
            .needs
            .iter()
            .all(|s| source_enabled(settings, plugin, s))
}

/// 插件在**这一次**调用里标、去“玩家开的”（ADR 062 第 2 期）：外壳调内置插件的工具时交给 `builtin::call_on` 的那一份。默认标不上
/// （没有调用范围的、测试里的替身）。
pub trait PlayerMarks: Send + Sync {
    /// 给自己正在做的一件长时间的事（`key`，例如 `playing`）标“玩家开的”：玩家按“停下”时不停它（ADR 062）。只在两种时机里认：
    /// 玩家刚在这个插件的页面上点了的那一次页面调用，和她处理玩家亲口的话的那一轮里调插件工具的那一次；别的一律拒绝。
    fn mark_player_started(&self, key: &str) -> Result<(), String> {
        let _ = key;
        Err("这里不能标“玩家开的”".to_string())
    }
    /// 这件事停了：去掉“玩家开的”标记。什么时候都能调。
    fn clear_player_started(&self, key: &str) {
        let _ = key;
    }
}

/// 调内置插件（走插件桥的，[`builtins`]）的工具那一次交给它的那一份：标“玩家开的”（放不放行问 [`gate::HostGate`]，带着这一次调用
/// 的范围）。
///
/// ADR 068 收尾（第 9c 期）以前这里是一个什么都给的老宿主（说一句、合成、发到游戏、截图识别、凭据、网页窗口、下载、游戏事件……）；
/// 第 9d 期删老插件契约时开关、设置、后台任务也拿掉了（开关由 `builtin::call` 照设置查，设置变了外壳直接对开关），只剩标“玩家开的”。
pub struct PluginScope {
    gate: gate::HostGate,
}

impl PluginScope {
    /// 调插件工具那一次的那一份。
    fn for_call(plugin: &PluginEntry, scope: gate::CallScope) -> Self {
        Self {
            gate: gate::HostGate::for_call(&plugin.id, scope),
        }
    }
}

/// 老插件 api 报的一件游戏专用的事（`<插件>.<名字>`，清单里登记过的）成为总线上的事件：在这个游戏里、来源是报它的插件
/// （ADR 057），不带局（`match`）。ADR 068 收尾（第 9c 期）删了老宿主报事件的那一路（走插件桥的插件经桥的 `emit` 报），这里只剩
/// 测试拿它照同样的样子造事件。
#[cfg(test)]
pub(crate) fn game_event_of(
    plugin: &str,
    game: &str,
    kind: &str,
    data: Map<String, Value>,
    game_time: Option<f64>,
    now_ms: u64,
) -> kotone_core::bus::Event {
    kotone_core::bus::Event::new(kind, Caller::plugin(plugin))
        .in_game(game)
        .at(now_ms)
        .at_game_time(game_time)
        .with_data(data)
}

impl PlayerMarks for PluginScope {
    fn mark_player_started(&self, key: &str) -> Result<(), String> {
        self.gate.mark_player_started(
            gate::player_started(),
            key,
            gate::page_clicks(),
            std::time::Instant::now(),
        )
    }

    fn clear_player_started(&self, key: &str) {
        self.gate.clear_player_started(gate::player_started(), key);
    }
}

// ---------- 宿主服务的实现：插件桥的宿主（`plugins::host`）用 ----------

/// 下载推荐的本地文字识别模型：和「设置 → 模型 → 文字识别」的下载同一套（`model_catalog::download`：同一时间只下
/// 一个、逐文件校验、进度照常发 `kotone://download`），**不改**全局的文字识别选择。已经有能用的就什么都不做。老宿主的
/// `Host::download_local_ocr` 和插件桥的宿主服务 `kotone/ocr.download_local`（第 4 步 8c，`plugins::host`）共用这一份。
pub(crate) fn download_local_ocr_task(
    app: &AppHandle,
    plugin: &str,
) -> BoxFuture<'static, Result<(), String>> {
    let app = app.clone();
    let plugin = plugin.to_string();
    Box::pin(async move {
        let model = match ocr_engines::local_status(&app) {
            kotone_plugin::bridge::LocalOcr::Ready { .. } => return Ok(()),
            kotone_plugin::bridge::LocalOcr::Missing { model, .. } => model,
            kotone_plugin::bridge::LocalOcr::Failed { reason } => return Err(reason),
        };
        kotone_core::log::log(&format!(
            "插件 {plugin} 要下载本地文字识别模型 {model}（玩家点了下载）"
        ));
        let result =
            model_catalog::download(&app, kotone_core::model_catalog::ModelCategory::Ocr, &model)
                .await;
        kotone_core::log::log(&match &result {
            Ok(()) => format!("本地文字识别模型 {model} 下好了"),
            Err(e) => format!("本地文字识别模型 {model} 没下成：{e}"),
        });
        result
    })
}

/// 截前台窗口（要是 `process` 的）的一块区域、识别文字：在后台线程里跑。截屏、裁图照正常优先级（截屏拿着地基帧缓存的
/// 截屏锁，降了会挡住 Kotone 自己的截屏，第三批复审）；本地识别在地基的识别队里才降成低于正常（`OcrQueue::run`）。
/// 在线识别的费用记给插件 `plugin`（ADR 067）。这一次调用被丢下（插件那边超时、断开）时取消：
/// 还在地基的本地识别队里排着的当场出队，在跑的照引擎的取消（收尾小修 11g）。
pub(crate) fn screen_text_task(
    app: &AppHandle,
    plugin: &str,
    process: &str,
    region: [f64; 4],
    local_only: bool,
) -> BoxFuture<'static, Result<Vec<kotone_plugin::bridge::ScreenText>, String>> {
    let app = app.clone();
    let process = process.to_string();
    let by = Caller::plugin(plugin);
    Box::pin(async move {
        let cancel = kotone_core::ocr::OcrCancel::new();
        let _dropped = crate::foundation::ocr_queue::CancelOnDrop(cancel.clone());
        tauri::async_runtime::spawn_blocking(move || {
            kotone_core::usage::with_source(&by, || {
                computer::screen_text(&app, &process, region, local_only, &cancel)
            })
        })
        .await
        .map_err(|e| e.to_string())?
    })
}

/// 用她现在的声音合成 PCM（调用方先查过能不能用：老宿主是 [`gate::HostGate::synthesize`]，新宿主只在入口回调里）。
/// 合成费用记给 `by`（ADR 067：说到游戏语音里的那一方）；None：入口那边已经按调用方认领过（`game_voice::say`）。
pub(crate) fn synthesize_pcm(
    app: &AppHandle,
    text: &str,
    by: Option<Caller>,
) -> BoxFuture<'static, Result<(Vec<f32>, u32), String>> {
    let app = app.clone();
    let text = text.to_string();
    Box::pin(async move {
        tauri::async_runtime::spawn_blocking(move || {
            let (speaker, request) =
                crate::foundation::output::voice::speaker_and_request(&app, &text)?;
            if let Some(by) = by {
                kotone_core::usage::claim_speech_by(&request.text, by);
            }
            speaker.synthesize(request)
        })
        .await
        .map_err(|e| e.to_string())?
    })
}

/// 插件的网页登录窗口（放歌是 `music-login`，和搬进插件以前一样）。
fn web_window_label(id: &str) -> String {
    format!("{id}-login")
}

/// 打开插件 `id` 的网页登录小窗（无痕，每个插件一个）。已经开着就再让玩家看到它；玩家正看着 Kotone 时拿到前面，不然
/// 放在后面、闪任务栏，不抢前台（[`crate::foundation::attention::present`]）。
pub(crate) fn open_web_window(
    app: &AppHandle,
    id: &str,
    url: &str,
    title: &str,
) -> Result<(), String> {
    let label = web_window_label(id);
    if let Some(window) = app.get_webview_window(&label) {
        attention::present(&window);
        return Ok(());
    }
    let url = url.parse().map_err(|e| format!("网址不对：{e}"))?;
    // 建的时候不显示、不要焦点（WebView2 建好会把键盘焦点移进去，窗口就被激活了），建好再按能不能拿前台显示
    // 无痕（WebView2 InPrivate，和主窗口同一个浏览器进程）：网页数据关窗口就没了，登录凭据只在插件那边。
    // 用单独的数据目录会另起一个浏览器进程，真机测试的调试端口会被它占走。
    let window = tauri::WebviewWindowBuilder::new(app, &label, tauri::WebviewUrl::External(url))
        .title(title)
        .inner_size(1000.0, 720.0)
        .center()
        .incognito(true)
        .visible(false)
        .focused(false)
        .build()
        .map_err(|e| format!("打不开网页窗口：{e}"))?;
    let front = attention::present(&window);
    kotone_core::log::log(&format!(
        "插件 {id} 的网页窗口建好了（无痕，{}）",
        if front {
            "拿到了前面"
        } else {
            "玩家不在 Kotone 里：放在后面、闪任务栏"
        }
    ));
    Ok(())
}

/// 插件 `id` 的网页登录窗口还开着没有（玩家可能自己关了）。
pub(crate) fn web_window_is_open(app: &AppHandle, id: &str) -> bool {
    app.get_webview_window(&web_window_label(id)).is_some()
}

/// 插件 `id` 的网页登录窗口里某个网址的 Cookie（名字、值）。是登录凭据：不要记进日志。
pub(crate) fn web_window_cookies(
    app: &AppHandle,
    id: &str,
    url: &str,
) -> BoxFuture<'static, Result<Vec<(String, String)>, String>> {
    let window = app.get_webview_window(&web_window_label(id));
    let url = url.parse::<url::Url>();
    Box::pin(async move {
        let window = window.ok_or("网页窗口没了")?;
        let url = url.map_err(|e| format!("{e}"))?;
        // 读 Cookie 在 Windows 上不能在主线程 / 同步回调里做（会卡死）；要主线程配合，万一卡住 5 秒后不等了
        let read = tauri::async_runtime::spawn_blocking(move || window.cookies_for_url(url));
        let cookies = tokio::time::timeout(std::time::Duration::from_secs(5), read)
            .await
            .map_err(|_| "读 Cookie 超过 5 秒没回来".to_string())?
            .map_err(|e| format!("读 Cookie 的线程出错：{e}"))?
            .map_err(|e| format!("读 Cookie 失败：{e}"))?;
        Ok(cookies
            .iter()
            .map(|c| (c.name().to_string(), c.value().to_string()))
            .collect())
    })
}

/// 关掉插件 `id` 的网页登录窗口。
pub(crate) fn close_web_window(app: &AppHandle, id: &str) {
    if let Some(window) = app.get_webview_window(&web_window_label(id)) {
        let _ = window.destroy();
    }
}

/// 设置保存了（运行时状态推送点，设置保存的最后一步也经过这里）：告诉每个插件，跟着设置启停的东西自己对一下。
pub fn settings_changed(app: &AppHandle) {
    let current = settings(app);
    for plugin in builtins() {
        super::host::builtin::settings_changed(plugin, &current);
    }
    super::host::third_party::settings_changed(app);
}

/// “停下”的第 5 件（ADR 062 第 3 期）：插件方法跟着停——正在执行的入口回调全部取消（[`gate::entry_calls`]，和插件桥的宿主管的
/// 那些），给每个在跑、没标“玩家开的”插件发“停下”通知（插件桥的宿主，`PluginHost::stop_methods`）。返回取消了几个入口回调。
///
/// ADR 068 收尾（第 9c 期）以前还给老插件表里的插件调 `Plugin::stop` 钩子（标着“玩家开的”的不调）；表空了，那一半删了，“玩家开的”
/// 不发通知照旧（`DesktopServices::player_started` 读同一份标记）。
pub fn stop_plugin_methods() -> usize {
    stop_plugin_methods_in(gate::entry_calls(), super::host::host(), STOP_REASON)
}

/// 发给插件的“停下”的原因。
pub(crate) const STOP_REASON: &str = "玩家让她停下";

/// [`stop_plugin_methods`]：`entry_calls` 里正在执行的入口回调全部取消，`host`（插件桥的宿主，还没起来是 None）取消它的入口回调、
/// 给没标“玩家开的”的插件发“停下”。返回取消了几个入口回调。
pub(crate) fn stop_plugin_methods_in(
    entry_calls: &gate::EntryCalls,
    host: Option<&kotone_plugin::host::PluginHost>,
    reason: &str,
) -> usize {
    let bridged = host.map_or(0, |h| h.stop_methods(reason).callbacks);
    bridged + entry_calls.cancel_all()
}

/// 启动时：找游戏的代码先交给还在用它的旧路。（以前还在这里给老插件表里的插件开后台循环，表空了，ADR 068 收尾删了；走插件桥的
/// 插件由插件桥的宿主起，`plugins::host`。）
pub fn init() {
    // 找游戏的代码在游戏库插件里（ADR 069 第 1 期）：先交给还在用它的旧路（控制台通道、CS2 插件找游戏目录）
    super::game_library::link_game_finders();
    // 第三方插件（MCP 方案第 2 期）在插件桥的新宿主起来以后登记（ADR 065 第 5 期，`host::third_party::init`）
}

/// 开着的插件给她的东西（她的工具清单和系统提示）。一段对话开始时取一次，之后不变（ADR 024）。
pub fn offers(app: &AppHandle) -> Vec<Offer> {
    offers_for(&settings(app))
}

pub(crate) fn offers_for(settings: &kotone_core::settings::Settings) -> Vec<Offer> {
    offers_to(settings, Audience::Companion)
}

/// 开着的插件给自动化的（程序里的 `tool()`、玩家设下的热键：[`crate::foundation::hotkey_bind::catalog`]）。和
/// [`offers_for`] 只差在走插件桥的内置插件照清单的 `visible_to` 分开（只给自动化的在这里、不在她那里，反过来也一样）。
pub(crate) fn automation_offers_for(settings: &kotone_core::settings::Settings) -> Vec<Offer> {
    offers_to(settings, Audience::Automation)
}

fn offers_to(settings: &kotone_core::settings::Settings, audience: Audience) -> Vec<Offer> {
    let mut offers = offers_among(
        settings,
        builtins(),
        super::host::builtin::audiences(),
        audience,
    );
    // 第三方插件：工具多了只给后台（`host::third_party::offers`）
    offers.extend(super::host::third_party::offers(
        settings,
        &super::host::third_party::entries(),
        audience,
    ));
    offers
}

/// 开着的这些插件给 `audience` 的工具（她 / 自动化）：老表里“给模型”的，走插件桥的内置插件再照清单的 `visible_to`
/// （[`super::host::builtin::Audiences`]）。
fn offers_among<'a>(
    settings: &kotone_core::settings::Settings,
    plugins: impl Iterator<Item = &'a Arc<PluginEntry>>,
    audiences: &super::host::builtin::Audiences,
    audience: Audience,
) -> Vec<Offer> {
    plugins
        .filter(|p| enabled(settings, p))
        .map(|p| {
            let m: &PluginEntry = p;
            Offer {
                plugin: m.id.clone(),
                name: m.name.clone(),
                // 能力概览里的一句：“名字：说明”（ADR 068 收尾以前是合成的老清单里 `[agent] overview`，写的就是这个）
                overview: format!("{}：{}", m.name, m.description),
                // 她的工具清单里归哪一组：内置插件表给的（第 4 步 9e-1，以前本体按插件 id 认英雄联盟、网易云）
                group: super::host::builtin::find(&m.id).and_then(|b| b.tool_group),
                tools: p
                    .tools()
                    .into_iter()
                    .filter(|t| {
                        let seen = match audience {
                            // 热键和程序用的目录：以前绑的热键照旧能按的那几个也在（程序里照旧调不了）
                            Audience::Automation => audiences.in_program_catalog(&t.name),
                            other => audiences.sees(&t.name, other),
                        };
                        t.for_model() && seen && tool_available(settings, m, t)
                    })
                    .collect(),
            }
        })
        .collect()
}

/// 工具服务 `system.capabilities` 里开着的插件的工具（给外部 Agent、MCP；带 `visibility`）。
pub fn service_specs(settings: &kotone_core::settings::Settings) -> Vec<Value> {
    specs_among(settings, builtins(), super::host::builtin::audiences())
}

/// [`service_specs`]，照给定的插件：走插件桥的内置插件只列清单 `visible_to` 里有 `external` 的；不带内置插件的卡片
/// （[`super::host::builtin::without_cards_for_outside`]）。
fn specs_among<'a>(
    settings: &kotone_core::settings::Settings,
    plugins: impl Iterator<Item = &'a Arc<PluginEntry>>,
    audiences: &super::host::builtin::Audiences,
) -> Vec<Value> {
    plugins
        .flat_map(|p| {
            let m: &PluginEntry = p;
            p.tools()
                .into_iter()
                .filter(|t| {
                    audiences.sees(&t.name, Audience::External) && tool_available(settings, m, t)
                })
                .map(|t| super::host::builtin::without_cards_for_outside(t.service_spec(&m.id)))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// 走插件桥的内置插件的工具：调用方不在清单 `visible_to` 里时的拒绝（她 → `companion`；自动化、热键 → `automation`；外部
/// Agent → `external`；页面另由 [`page_caller`] 管）。别的插件的工具、别的调用方（玩家、地基）不归这里管。
fn audience_refusal(
    audiences: &super::host::builtin::Audiences,
    caller: &Caller,
    tool: &str,
) -> Option<String> {
    let (audience, who) = match caller {
        Caller::Companion { .. } => (Audience::Companion, "她"),
        // 0.2.0 以前绑的“调一个工具”热键：照旧能按（[`super::host::builtin::KEPT_FOR_OLD_HOTKEYS`]）
        Caller::Automation { .. }
            if *caller == Caller::hotkey()
                && super::host::builtin::KEPT_FOR_OLD_HOTKEYS.contains(&tool) =>
        {
            return None
        }
        Caller::Automation { .. } => (Audience::Automation, "自动化和热键"),
        Caller::ExternalAgent { .. } => (Audience::External, "外部 Agent"),
        _ => return None,
    };
    (!audiences.sees(tool, audience)).then(|| format!("{tool} 不给{who}用"))
}

/// 调一个插件的工具。
/// 插件关着时拒绝；数据开关关着时由插件自己回答（一段对话里她的工具清单不变，开关可能中途关了）。
/// 谁在调（ADR 057 的 [`Caller`]）：她（她的工具清单里只有给她的，`visibility` 含 `model`）；外部 Agent 经工具服务 /
/// MCP（清单里两种都列出来，都能调，第三方插件的不转给它）；插件自己的页面（[`Caller::Plugin`]，只能调自己插件的、给
/// 页面的工具）；玩家设下的热键（[`Caller::hotkey`]）、自动化程序里的 `tool()`：和她一样只调给她的工具，第三方插件的
/// 也能调（是玩家在 Kotone 里设下的）。
pub async fn call(
    app: &AppHandle,
    tool: &str,
    arguments: &Value,
    caller: Caller,
) -> Result<ToolResult, String> {
    call_in_turn(app, tool, arguments, caller, false).await
}

/// 同 [`call`]，`players_words`：她（前台的主会话）这一轮是不是在处理玩家亲口的话（宿主从这一轮记下的玩家原话认）。
/// 插件在这一次里能标“玩家开的”（ADR 062 第 2 期，[`gate::CallScope::players_turn`]）。
pub async fn call_in_turn(
    app: &AppHandle,
    tool: &str,
    arguments: &Value,
    caller: Caller,
    players_words: bool,
) -> Result<ToolResult, String> {
    let (plugin, spec) = tool_of(tool)?;
    let manifest: &PluginEntry = &plugin;
    if let Some(refusal) =
        third_party_refusal(super::host::third_party::is_remote(&manifest.id), &caller)
    {
        return Err(refusal.to_string());
    }
    if let Some(refusal) = audience_refusal(super::host::builtin::audiences(), &caller, tool) {
        return Err(refusal);
    }
    // 第三方 0.2 清单里只给自动化的工具（`visible_to = ["automation"]`）：她调不了；只给她的（`["companion"]`）：自动化、热键调不了
    if matches!(caller, Caller::Companion { .. })
        && super::host::third_party::is_remote(&manifest.id)
        && !super::host::third_party::for_companion(&manifest.id, tool)
    {
        return Err(format!("{tool} 只给自动化用"));
    }
    if matches!(caller, Caller::Automation { .. })
        && super::host::third_party::is_remote(&manifest.id)
        && !super::host::third_party::for_automation(&manifest.id, tool)
    {
        return Err(format!("{tool} 只给她用"));
    }
    match &caller {
        Caller::Plugin { id: page_plugin } if *page_plugin != manifest.id => {
            return Err(format!("{page_plugin} 的页面不能调 {tool}"));
        }
        Caller::Plugin { .. } if !spec.for_app() => return Err(format!("{tool} 不给页面用")),
        Caller::Plugin { .. } | Caller::ExternalAgent { .. } => {}
        _ if !spec.for_model() => return Err(format!("{tool} 只给插件的页面用")),
        _ => {}
    }
    run_call(app, &plugin, tool, arguments, caller, players_words, false).await
}

/// 工具名 → 哪个插件的、这个工具的说明。
fn tool_of(tool: &str) -> Result<(Arc<PluginEntry>, ToolSpec), String> {
    let plugin = any_owner(tool).ok_or_else(|| format!("没有叫 {tool} 的插件工具"))?;
    let spec = plugin
        .tools()
        .into_iter()
        .find(|t| t.name == tool)
        .ok_or_else(|| format!("没有叫 {tool} 的插件工具"))?;
    Ok((plugin, spec))
}

/// 插件的页面调工具（界面的 `plugin_call`：MCP App 的 `tools/call`、内置插件 Svelte 页面的 `bridge.call`）。`page_plugin` 是
/// 宿主按页面记的插件（iframe 是哪个插件的），不是页面自己说的。规矩见 [`page_caller`]。
pub async fn call_from_page(
    app: &AppHandle,
    page_plugin: &str,
    tool: &str,
    arguments: &Value,
) -> Result<ToolResult, String> {
    // 页面跑本插件自带的一条自动化（ADR 066：记为玩家在页面上点的；两档、每天的上限照插件那一行，ADR 067 第 3 期）。只给走插件桥的
    // 插件（内置老插件还没有自带的自动化）
    if tool == crate::automation::grants::PAGE_RUN {
        if !super::host::hosts(page_plugin) {
            return Err(format!("{page_plugin} 的页面不能调 {tool}"));
        }
        let scheduled = crate::automation::grants::page_run(app, page_plugin, arguments)?;
        return Ok(ToolResult::content(scheduled));
    }
    let (plugin, caller) = page_call(page_plugin, tool)?;
    run_call(app, &plugin, tool, arguments, caller, false, true).await
}

/// [`call_from_page`] 调之前的那一半（不用 `AppHandle`）：哪个插件的工具、页面调它算谁（[`page_caller`]），不让调的给错误。
fn page_call(page_plugin: &str, tool: &str) -> Result<(Arc<PluginEntry>, Caller), String> {
    let (plugin, spec) = tool_of(tool)?;
    let caller = page_caller(page_plugin, &plugin.id, &spec)?;
    Ok((plugin, caller))
}

/// 页面调这个工具算谁调的（ADR 066“页面拿到的宿主信息”）：
///
/// - 只能调**同一个插件**的、`visible_to` 里有“页面”（`Visibility::App`）的工具，别的一律拒绝；
/// - 记为玩家（`Caller::Player`：玩家在页面上点的），替掉 `Host::player_says`；“玩家开的”照样只认玩家刚点过的那一次
///   （`run_call` 给这一次的范围补上“是页面”，[`gate::CallScope::page_call`]）。以前还没迁到插件桥的内置插件（老插件表里的）
///   照旧记为插件自己（`Caller::Plugin`），老表 ADR 068 收尾删了，那一支跟着删。
fn page_caller(page_plugin: &str, owner: &str, spec: &ToolSpec) -> Result<Caller, String> {
    if page_plugin != owner {
        return Err(format!("{page_plugin} 的页面不能调 {}", spec.name));
    }
    if !spec.for_app() {
        return Err(format!("{} 不给页面用", spec.name));
    }
    Ok(Caller::Player)
}

/// 检查过调用方以后真的调：插件关着只回一句“关着”；入口回调能被“停下”取消。`page`：这个插件自己的页面调的（[`call_from_page`]）。
async fn run_call(
    app: &AppHandle,
    plugin: &PluginEntry,
    tool: &str,
    arguments: &Value,
    caller: Caller,
    players_words: bool,
    page: bool,
) -> Result<ToolResult, String> {
    let manifest = plugin;
    if !enabled(&settings(app), manifest) {
        return Ok(ToolResult::content(json!({
            "status": "disabled",
            "text": format!("「{}」插件关着（在左侧栏的「插件」里可以打开）", manifest.name),
        })));
    }
    // 说到游戏语音里（ADR 067）：合成费用记给发起这次调用的那一方
    if super::host::builtin::speaks_to_teammates(tool) {
        if let Some(text) = arguments.get("text").and_then(Value::as_str) {
            kotone_core::usage::claim_speech_by(text, caller.clone());
        }
    }
    // 这一次调用的范围：调用结束（返回或被取消）`_end` 放掉，交出去的那一份就拿不到这一次的放行了
    let (scope, _end) = gate::CallScope::open(&manifest.id, &caller);
    let scope = scope.players_turn(&caller, players_words).page_call(page);
    let entry = gate::entry_of(&manifest.id, tool).is_some();
    let call = call_entry(app, plugin, scope, tool, arguments);
    if entry {
        // 入口回调（方法登记里登记过的入口方法）：“停下”能取消它（ADR 062 第 5 件）
        gate::entry_calls().run(call).await
    } else {
        call.await
    }
}

/// `ui.open`（ADR 038 D5）：检查页面地址，再让界面打开它。不把 Kotone 窗口拉到前面（玩家可能在游戏里）。
pub fn open_page(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let uri = args
        .get("page")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or("要写 page（页面地址，如 ui://kotone/<插件 id>/<页面>）")?;
    let params = args.get("params").cloned().unwrap_or(Value::Null);
    if !params.is_null() && !params.is_object() {
        return Err("params 要是对象".into());
    }
    // 页面搬进插件以前的旧地址（ADR 068：例如 ui://kotone/game-voice/home）：改成现在的
    let uri = current_uri(uri);
    let (title, plugin) = resolve_page(&settings(app), uri)?;
    let _ = app.emit(
        UI_OPEN_EVENT,
        json!({"uri": uri, "params": params, "title": title, "plugin": plugin}),
    );
    Ok(json!({"opened": true, "uri": uri, "title": title,
        "note": "在 Kotone 窗口里打开了（插件的页面在右侧栏）；玩家在游戏里时窗口不会自己跳出来"}))
}

/// 自己加的“打开页面”热键要打开的地方（ADR 040 第 3 期）。
#[derive(Debug, Clone, PartialEq)]
pub enum HotkeyPage {
    /// 设置的一页、内置插件的页面：经 `kotone://ui-open` 交给界面（标着是玩家自己要看的）。
    Kotone {
        uri: String,
        title: String,
        plugin: Option<String>,
    },
    /// 第三方插件的页面：打开左侧栏「插件」里这个插件的页面（右侧栏还显示不了第三方的 App）。
    ThirdParty { plugin: String },
}

/// 热键的页面打不打得开：`Err(None)` = 插件关着（热键不登记、也不占键，打开插件就回来）；`Err(Some(原因))` 打不开。
pub fn hotkey_page(
    settings: &kotone_core::settings::Settings,
    uri: &str,
) -> Result<HotkeyPage, Option<String>> {
    let uri = current_uri(uri.trim());
    // 走插件桥的内置插件的卡片（旧地址改过来可能是卡片：CS2 以前的“这一局”）：说清楚是卡片、页面在哪
    if let Some(refused) = card_refusal(uri) {
        return Err(Some(refused));
    }
    // 走插件桥的内置插件的页面（热键里记着的旧地址已经改过来了）、它的设置：插件关着热键不登记
    if let Some(plugin) = super::host::builtin::page_of(uri)
        .map(|(plugin, _)| plugin)
        .or_else(|| super::host::builtin::settings_page_of(uri))
    {
        if bridged_adapter(&plugin).is_some_and(|p| !enabled(settings, p)) {
            return Err(None);
        }
    }
    if !uri.starts_with("ui://kotone/") && super::host::builtin::page_of(uri).is_none() {
        let owner = super::host::third_party::plugins()
            .into_iter()
            .find(|p| p.server().owns_uri(uri));
        return match owner {
            Some(p) if settings.plugin_enabled(&p.id, true) => Ok(HotkeyPage::ThirdParty {
                plugin: p.id.clone(),
            }),
            Some(_) => Err(None),
            None => Err(Some(format!("没有这个页面：{uri}（第三方插件删掉了？）"))),
        };
    }
    // 内置插件（还在外壳里的页面：老插件表的）
    if builtins()
        .find(|p| owns_kotone_uri(&p.id, uri))
        .is_some_and(|p| !enabled(settings, p))
    {
        return Err(None);
    }
    resolve_page(settings, uri)
        .map(|(title, plugin)| HotkeyPage::Kotone {
            uri: uri.to_string(),
            title,
            plugin,
        })
        .map_err(Some)
}

/// 页面搬进插件以前的旧地址（[`super::host::builtin::moved_page`]）改成现在的；别的原样。
fn current_uri(uri: &str) -> &str {
    super::host::builtin::moved_page(uri).unwrap_or(uri)
}

/// 走插件桥的内置插件的卡片（清单 `[[cards]]`）不是页面，`ui.open`、热键打不开：说清楚它只在聊天里显示、插件的页面是哪个
/// （第 4 步 7b 审查：以前旧地址改到卡片以后说“没有这个页面……第三方插件删掉了？”）。不是卡片时 None。
fn card_refusal(uri: &str) -> Option<String> {
    let (name, page) = super::host::builtin::card_of(uri)?;
    Some(match page {
        Some(page) => format!("{uri} 是卡片，只在聊天里显示；「{name}」的页面是 {page}"),
        None => format!("{uri} 是卡片，只在聊天里显示；「{name}」没有页面"),
    })
}

/// 走插件桥的内置插件在插件表里的那一项（开关照它算）。
fn bridged_adapter(plugin: &str) -> Option<&'static Arc<PluginEntry>> {
    builtins().find(|p| p.id == plugin)
}

/// `ui://kotone/<插件 id>/<页面>`（页面是小写字母、数字、`-`）是不是这个插件的（老插件契约的 `Manifest::owns_uri`，第 9d 期
/// 搬来）。
fn owns_kotone_uri(id: &str, uri: &str) -> bool {
    uri.strip_prefix("ui://kotone/")
        .and_then(|rest| rest.strip_prefix(id))
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|page| {
            !page.is_empty()
                && page
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

/// 页面地址 → (标题, 插件 id)。设置页的插件 id 是 None。
fn resolve_page(
    settings: &kotone_core::settings::Settings,
    uri: &str,
) -> Result<(String, Option<String>), String> {
    if let Some(section) = uri.strip_prefix("ui://kotone/settings/") {
        return if SETTINGS_SECTIONS.contains(&section) {
            Ok((section.to_string(), None))
        } else {
            Err(format!(
                "没有设置页 {section}（有：{}）",
                SETTINGS_SECTIONS.join("、")
            ))
        };
    }
    if let Some(refused) = card_refusal(uri) {
        return Err(refused);
    }
    // 走插件桥的内置插件清单里的页面（ADR 066 / 068：`ui://<插件 id>/<页面>`，第 4 步 3c 起游戏语音的首页）：右侧栏放它的 MCP App；
    // 它的设置（`ui://kotone/<插件 id>/settings`，App 里“去设置”的那个地址）：界面打开插件页的设置（8d-2b 审查）
    let bridged = super::host::builtin::page_of(uri).or_else(|| {
        super::host::builtin::settings_page_of(uri).map(|plugin| (plugin, "设置".to_string()))
    });
    if let Some((plugin, title)) = bridged {
        if let Some(adapter) = bridged_adapter(&plugin).filter(|p| !enabled(settings, p)) {
            return Err(format!(
                "「{}」插件关着（在左侧栏的「插件」里可以打开）",
                adapter.name
            ));
        }
        return Ok((title, Some(plugin)));
    }
    // 第三方插件的 MCP App（`ui://` 不限于 `ui://kotone/`）：界面的右侧栏只认 `ui://kotone/<插件>/<页面>`，
    // 这里说“打开了”界面却什么都不开。现在明说打不开、去哪打开（审查后改的，2026-11-25）
    if !uri.starts_with("ui://kotone/") {
        let owner = super::host::third_party::plugins()
            .into_iter()
            .find(|p| p.server().owns_uri(uri));
        return Err(match owner {
            Some(p) => format!(
                "第三方插件的页面现在只能在插件页里打开：请玩家在左侧栏的「插件」里点「{}」",
                p.id
            ),
            None => format!("没有这个页面：{uri}"),
        });
    }
    // `ui://kotone/<内置插件>/<页面>`：页面都在插件桥的清单里（上面认过了）；外壳里的页面（老插件表的）ADR 068 收尾跟着老表
    // 没了（第 9d 期删老清单时一直是空的，这里照旧说没有这个页面）
    let plugin = builtins()
        .find(|p| owns_kotone_uri(&p.id, uri))
        .ok_or_else(|| format!("没有这个页面：{uri}"))?;
    Err(format!("「{}」插件没有页面 {uri}", plugin.name))
}

/// 界面用的插件清单：清单、开关、工具（名字、给谁、页面）。内置的在前，第三方的在后（多一个 `remote`：
/// 怎么连、要哪些 Key、信任没有、连接状态、服务器说的自己，`host::third_party::describe`）。
/// Kotone 的代码仓库（内置插件的「插件信息」里“代码仓库”指向这里的 `plugins/<id>`）。
const REPOSITORY: &str = "https://github.com/l1veIn/kotone";

/// 内置插件的「插件信息」里宿主统一填的（ADR 049 D7 第 3 条）：作者“Kotone”、代码仓库（`plugins/<id>`）、许可证 MIT、
/// 版本（就是 Kotone 的版本），还有“参考”旁边链接的 `THIRD_PARTY_NOTICES.md`。不往每个 `plugin.toml` 里抄。
pub(crate) fn builtin_about(id: &str, version: &str) -> Value {
    json!({
        "author": "Kotone",
        "repository": format!("{REPOSITORY}/tree/main/plugins/{id}"),
        "license": "MIT",
        "version": version,
        "notices": format!("{REPOSITORY}/blob/main/THIRD_PARTY_NOTICES.md"),
    })
}

pub fn list(app: &AppHandle) -> Value {
    let settings = settings(app);
    let version = app.package_info().version.to_string();
    let remote = super::host::third_party::plugins();
    let all: Vec<Arc<PluginEntry>> = builtins()
        .cloned()
        .chain(remote.iter().map(|p| p.entry()))
        .collect();
    Value::Array(
        all.iter()
            .map(|p| {
                let m: &PluginEntry = p;
                let sources: Map<String, Value> = m
                    .sources
                    .iter()
                    .map(|s| (s.id.clone(), json!(source_enabled(&settings, m, &s.id))))
                    .collect();
                let mut item = json!({
                    "manifest": m.manifest_view(),
                    "enabled": enabled(&settings, m),
                    "sources": sources,
                    "tools": p.tools().iter().map(|t| json!({
                        "name": t.name,
                        "visibility": t.visibility,
                        "page": t.page,
                        "available": tool_available(&settings, m, t),
                    })).collect::<Vec<_>>(),
                });
                if let Some(r) = remote.iter().find(|r| r.id == m.id) {
                    item["remote"] = super::host::third_party::describe(r);
                } else {
                    item["about"] = builtin_about(&m.id, &version);
                    // 走插件桥的内置插件：翻译、页面（MCP App）、是不是游戏库（ADR 069 第 4 期）；它登记的事件也放进清单的
                    // `events`（和老插件同一个样子：`type`、`label`、`data`、`needs`），界面的事件目录照它显示“游戏关了”，不显示
                    // 原始的事件名（ADR 069 第 4 期，1e 留下的）。老插件表里的清单不带（事件目录从新宿主合，不重复）
                    if let Some(builtin) = super::host::builtin::find(&m.id) {
                        item["bridge"] = super::host::builtin::describe(builtin);
                        item["manifest"]["events"] =
                            json!(super::host::builtin::event_specs(builtin));
                    }
                }
                item
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR 057“怎么验收”：一局里英雄联盟插件报的“买了装备”（照宿主收事件的样子，[`game_event_of`]）发到总线上，
    /// 外部 Agent 的 `event.read {"types": ["lol.*"]}` 读得到（工具服务挂在同一条总线上，对外事件流是它上面的筛子）。事件名从
    /// 合并后的事件目录里找（本体的代码里不写插件登记的事件名，kotone-core 的 tests/event_boundaries.rs）。以前经游戏中心
    /// （`games::push`，ADR 069 第 4 期删了）：事件不再带“这一局”（`match`），游戏中心合成的 `game.*` 也没有了。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_agents_read_the_lol_item_event() {
        use kotone_core::bus::Bus;
        use kotone_platform_windows::window_tools::{GdiForegroundCapturer, WindowsWindowObserver};
        use kotone_tools::{EventReadArgs, ServiceDeps, ServiceLimits, ToolService};

        // 第 4 步 8d-2b：英雄联盟的事件由插件桥登记（以前在老插件表的清单里），照启动以后那样经插件桥的宿主并进目录
        let catalog = Arc::new(crate::foundation::bus::event_catalog_in(
            &kotone_core::settings::Settings::default(),
            Some(crate::automation::bundled::tests::builtin_host()),
        ));
        let item = catalog
            .entries()
            .iter()
            .find(|e| {
                e.plugin.as_ref().is_some_and(|(id, _)| id == "lol")
                    && e.spec.kind.ends_with(".item")
            })
            .expect("英雄联盟插件登记了买装备的事")
            .clone();
        assert!(item.external);
        let lookup = catalog.clone();
        let bus = Arc::new(Bus::default().checking_schema(true));
        bus.set_lookup(Arc::new(move |kind: &str| lookup.info(kind)));
        let service = ToolService::new_on(
            ServiceDeps {
                instance_id: "inst-bus-test".into(),
                app_version: "0.0.0-test".into(),
                observer: Arc::new(WindowsWindowObserver),
                capturer: Arc::new(GdiForegroundCapturer),
                local_model_phase: Arc::new(|| "unloaded".into()),
                limits: ServiceLimits::default(),
                clock: Arc::new(kotone_tools::artifacts::SystemClock),
                ocr_backends: vec![],
                host: Arc::new(kotone_tools::host::NoAppHost),
            },
            bus.clone(),
        );

        let data: Map<String, Value> = item
            .spec
            .data
            .keys()
            .map(|field| (field.clone(), Value::from("示例")))
            .collect();
        let event = game_event_of("lol", "lol", &item.spec.kind, data, Some(612.0), 2_000);
        assert_eq!(event.source, Caller::plugin("lol"), "来源按报它的插件记");
        bus.publish(event).unwrap();

        let read = service
            .read_events(
                EventReadArgs {
                    types: Some(vec!["lol.*".into()]),
                    ..EventReadArgs::default()
                },
                0,
            )
            .await
            .unwrap();
        let got = read["events"].as_array().unwrap();
        assert_eq!(got.len(), 1, "{read}");
        assert_eq!(got[0]["type"], item.spec.kind.as_str());
        assert_eq!(got[0]["game"], "lol");
        service.close();
    }

    /// ADR 057“怎么验收”：CS2 录下来的几帧 GSI（`plugins/cs2/tests/fixtures`：主菜单、热身、第 7 回合下了包、我死了在看
    /// 队友、比赛结束）喂给 CS2 插件的引擎，它报的事经宿主（[`game_event_of`]）发到总线上，自动化的触发从总线上收，和不经总线
    /// 直接交给 `Triggers` 的一样；一件都没丢、没被限流。事件名用插件自己的常量（本体的代码里不写插件登记的事件名）。以前经游戏
    /// 中心合成阶段（`Hub`，ADR 069 第 4 期删了）：引擎报的阶段（`Action::Observe`）没人收了，`game.started` / “每局一次”的
    /// `game.match_started` 不再发生，那条触发删了。第 4 步 7a CS2 搬上插件桥：引擎只报事件（推送拆成了自带的自动化，`Action`
    /// 没有了），这里直接拿它报的事件（以前从 `Action::Event` 里挑），别的照旧。
    #[test]
    fn recorded_cs2_frames_fire_the_same_automations_through_the_bus() {
        use kotone_core::bus::{Bus, Event, Filter};
        use kotone_plugin_cs2::engine::{
            Engine, EV_BOMB_PLANTED, EV_MATCH_ENDED, EV_MY_DEATH, GAME,
        };
        use kotone_script::triggers::{validate_trigger, Armed, EventTrigger, Fire, Triggers};

        // 第 4 步 7a：CS2 的事件由插件桥登记（以前在老插件表的清单里）。照启动时那样装上内置插件（不启动），它们登记的事件
        // 并进目录（和启动以后 `event_catalog` 看的同一份）
        let home = tempfile::tempdir().unwrap();
        let host = kotone_plugin::host::PluginHost::with_runtime(
            kotone_plugin::host::HostConfig::new(home.path(), "0.2.0-test"),
            Arc::new(kotone_plugin::host::NoServices),
            Arc::new(Bus::default()),
            tauri::async_runtime::handle().inner().clone(),
        );
        for (manifest, launch) in crate::plugins::host::builtin::launches() {
            host.add(manifest, launch).unwrap();
        }
        let settings = kotone_core::settings::Settings::default();
        let mut catalog = crate::foundation::bus::event_catalog(&settings);
        for entry in crate::plugins::host::catalog_entries_in(&host, &settings) {
            let _ = catalog.add(entry);
        }
        let catalog = Arc::new(catalog);
        let trigger = |value: Value| -> EventTrigger {
            validate_trigger(&serde_json::from_value(value).unwrap(), &catalog).unwrap()
        };
        let triggers = [
            ("any", trigger(json!({"event": [format!("{GAME}.*")]}))),
            (
                "planted",
                trigger(json!({"event": [EV_BOMB_PLANTED], "game": GAME})),
            ),
            (
                "died",
                trigger(json!({"event": [EV_MY_DEATH], "game": GAME})),
            ),
            ("over", trigger(json!({"event": [EV_MATCH_ENDED]}))),
        ];
        let armed: Vec<Armed> = triggers
            .iter()
            .map(|(id, trigger)| Armed { id, trigger })
            .collect();

        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../plugins")
            .join(GAME)
            .join("tests/fixtures");
        let mut engine = Engine::default();
        let mut frames: Vec<Vec<Event>> = Vec::new();
        for (n, name) in [
            "menu",
            "warmup",
            "live_bomb_planted",
            "dead_spectating_teammate",
            "gameover",
        ]
        .into_iter()
        .enumerate()
        {
            let text = std::fs::read_to_string(fixtures.join(format!("{name}.json"))).unwrap();
            let post: Value = serde_json::from_str(&text).unwrap();
            let at = 1_000 + 60_000 * n as u64;
            let mut frame = Vec::new();
            for event in engine.feed(kotone_plugin_cs2::gsi::parse(&post), at) {
                frame.push(game_event_of(GAME, GAME, event.kind, event.data, None, at));
            }
            frames.push(frame);
        }
        let all: Vec<String> = frames.iter().flatten().map(|e| e.kind.clone()).collect();
        assert!(all.iter().any(|k| k == EV_BOMB_PLANTED), "{all:?}");
        let biggest = frames.iter().map(Vec::len).max().unwrap();
        assert!(biggest <= kotone_core::bus::RATE_LIMIT, "一帧 {biggest} 件");

        type Fired = (String, String, Value);
        let fired = |fires: Vec<Fire>| -> Vec<Fired> {
            fires
                .into_iter()
                .map(|f| (f.automation, f.event.kind, f.event.data))
                .collect()
        };
        let mut direct = Triggers::default();
        let mut through_bus = Triggers::default();
        let mut total = 0;
        for (n, frame) in frames.into_iter().enumerate() {
            let now = 10_000 * (n as u64 + 1);
            let want: Vec<Fired> = frame
                .iter()
                .flat_map(|e| fired(direct.on_event(&armed, e, now)))
                .collect();
            // 一帧是 CS2 推来的一次 GSI：每帧一条新总线，等于隔开了限流的那一秒
            let lookup = catalog.clone();
            let bus = Bus::default().checking_schema(true);
            bus.set_lookup(Arc::new(move |kind: &str| lookup.info(kind)));
            let on = bus.subscribe("automation.on", Filter::triggerable(), 1024);
            let sent = frame.len();
            let failed: Vec<String> = frame
                .into_iter()
                .filter_map(|e| bus.publish(e).err().map(|err| err.to_string()))
                .collect();
            assert!(failed.is_empty(), "第 {n} 帧没发出去：{failed:?}");
            let received: Vec<Event> = std::iter::from_fn(|| on.try_recv()).collect();
            assert_eq!(received.len(), sent, "第 {n} 帧丢了");
            let got: Vec<Fired> = received
                .iter()
                .flat_map(|e| fired(through_bus.on_event(&armed, e, now)))
                .collect();
            assert_eq!(got, want, "第 {n} 帧");
            total += want.len();
        }
        assert!(total >= 3, "这几帧确实触发了好几条自动化：{total}");
        tauri::async_runtime::block_on(host.shutdown());
    }

    /// 内置插件的「插件信息」（ADR 049 D7）：作者 Kotone、仓库指向 l1veIn/kotone 里这个插件的目录、MIT、版本是 Kotone 的；
    /// 每个内置插件都有 plugins/<id>（仓库链接点得开）。
    #[test]
    fn builtin_plugin_info_is_filled_by_the_host() {
        let about = builtin_about("lol", "0.2.0");
        assert_eq!(about["author"], "Kotone");
        assert_eq!(
            about["repository"],
            "https://github.com/l1veIn/kotone/tree/main/plugins/lol"
        );
        assert_eq!(about["license"], "MIT");
        assert_eq!(about["version"], "0.2.0");
        assert_eq!(
            about["notices"],
            "https://github.com/l1veIn/kotone/blob/main/THIRD_PARTY_NOTICES.md"
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        assert!(root.join("LICENSE").is_file() && root.join("THIRD_PARTY_NOTICES.md").is_file());
        assert!(std::fs::read_to_string(root.join("LICENSE"))
            .unwrap()
            .starts_with("MIT License"));
        // “参考”只写 THIRD_PARTY_NOTICES.md 里确实列着的项目（8d-2b 起老表空了：走插件桥的内置插件也查，英雄联盟的参考照
        // `Builtin::references` 合成进老清单）
        let notices = std::fs::read_to_string(root.join("THIRD_PARTY_NOTICES.md")).unwrap();
        let lol = builtins().find(|p| p.id == "lol").unwrap();
        assert!(
            !lol.references.is_empty(),
            "英雄联盟的参考搬上插件桥以后还在"
        );
        for plugin in builtins() {
            let id = &plugin.id;
            assert!(
                root.join("plugins").join(id).join("plugin.toml").is_file(),
                "plugins/{id} 不在仓库里"
            );
            for reference in &plugin.references {
                assert!(
                    notices.contains(&reference.url),
                    "{id} 的参考 {} 不在 THIRD_PARTY_NOTICES.md 里",
                    reference.url
                );
                // 第 9d 期审查补的（以前老清单的 `references_are_optional_and_checked` 查过）：名字不空，链接是完整的 https://
                assert!(!reference.name.trim().is_empty(), "{id} 的参考没有名字");
                assert!(
                    reference.url.strip_prefix("https://").is_some_and(|rest| {
                        !rest.is_empty() && !rest.chars().any(char::is_whitespace)
                    }),
                    "{id} 的参考链接要是完整的 https:// 地址：{}",
                    reference.url
                );
            }
        }
    }

    /// 插件页拿到的清单（`plugins_list` 每项的 `manifest`，[`PluginEntry::manifest_view`]）和老插件契约的清单发给界面的逐字节
    /// 一样（第 9d 期审查补的：以前的断言随老清单一起删了）。期望值照老清单的 serde 写（这里的 `Old*`：camelCase，字段顺序照老的
    /// 结构体，`references` 空的不带，`sources` 的说明 / 风险空的也写空串，`notices` 的链接空的也写 `[]`）。
    #[test]
    fn the_manifest_the_plugin_page_gets_is_unchanged() {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct OldSource<'a> {
            id: &'a str,
            name: &'a str,
            description: &'a str,
            enabled_by_default: bool,
            risk: &'a str,
        }
        #[derive(serde::Serialize)]
        struct OldNotice<'a> {
            id: &'a str,
            title: &'a str,
            body: &'a str,
            links: &'a [String],
        }
        #[derive(serde::Serialize)]
        struct OldReference<'a> {
            name: &'a str,
            url: &'a str,
        }
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct OldManifest<'a> {
            id: &'a str,
            name: &'a str,
            description: &'a str,
            games: &'a [&'a str],
            adapter: Option<&'a str>,
            tool_prefix: Option<&'a str>,
            enabled_by_default: bool,
            sources: Vec<OldSource<'a>>,
            pages: Vec<Value>,
            events: Vec<Value>,
            notices: Vec<OldNotice<'a>>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            references: Vec<OldReference<'a>>,
        }

        // 英雄联盟：有参考、有许可说明、有带风险说明的数据开关
        let bridge = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
        assert!(bridge.sources.iter().any(|s| !s.risk.is_empty()) && !bridge.notices.is_empty());
        let old = OldManifest {
            id: "lol",
            name: "英雄联盟",
            description: &bridge.description,
            games: &["lol"],
            adapter: None,
            tool_prefix: None,
            enabled_by_default: false,
            sources: bridge
                .sources
                .iter()
                .map(|s| OldSource {
                    id: &s.id,
                    name: &s.name,
                    description: &s.description,
                    enabled_by_default: s.enabled_by_default,
                    risk: &s.risk,
                })
                .collect(),
            pages: Vec::new(),
            events: Vec::new(),
            notices: bridge
                .notices
                .iter()
                .map(|n| OldNotice {
                    id: &n.id,
                    title: &n.title,
                    body: &n.body,
                    links: &n.links,
                })
                .collect(),
            references: vec![
                OldReference {
                    name: "LeagueAkari",
                    url: "https://github.com/LeagueAkari/LeagueAkari",
                },
                OldReference {
                    name: "aramhex",
                    url: "https://github.com/czgreat/aramhex",
                },
            ],
        };
        let lol = builtins().find(|p| p.id == "lol").unwrap();
        assert_eq!(
            serde_json::to_string(&lol.manifest_view()).unwrap(),
            serde_json::to_string(&old).unwrap()
        );

        // 一个第三方坏配置：没有参考（不带 `references`）；数据开关的说明和风险是空串、许可说明没有链接时照样写出来
        // （`kotone_plugin::Source` / `Notice` 自己序列化时会省掉空的，插件页要的是老样子）
        let server = kotone_plugin::host::third_party::Server::attach(
            super::super::host::third_party::test_host(),
            "zz-view-9d",
            Err("要写 command".into()),
            Arc::new(|_: &str| None),
        );
        let mut broken = super::super::host::third_party::entry("zz-view-9d", &server);
        broken.sources.push(kotone_plugin::Source {
            id: "save".into(),
            name: "读存档".into(),
            description: String::new(),
            enabled_by_default: false,
            risk: String::new(),
        });
        broken.notices.push(kotone_plugin::Notice {
            id: "data".into(),
            title: "数据来源".into(),
            body: "照公开的资料".into(),
            links: Vec::new(),
        });
        assert_eq!(
            serde_json::to_string(&broken.manifest_view()).unwrap(),
            r#"{"id":"zz-view-9d","name":"zz-view-9d","description":"第三方插件（配置不对：要写 command）","games":[],"adapter":null,"toolPrefix":null,"enabledByDefault":true,"sources":[{"id":"save","name":"读存档","description":"","enabledByDefault":false,"risk":""}],"pages":[],"events":[],"notices":[{"id":"data","title":"数据来源","body":"照公开的资料","links":[]}]}"#
        );
        // 插件的说明是空串时也照样写 `"description":""`（老清单的 `description` 没有省略空的）
        broken.description = String::new();
        assert_eq!(
            serde_json::to_string(&broken.manifest_view()).unwrap(),
            r#"{"id":"zz-view-9d","name":"zz-view-9d","description":"","games":[],"adapter":null,"toolPrefix":null,"enabledByDefault":true,"sources":[{"id":"save","name":"读存档","description":"","enabledByDefault":false,"risk":""}],"pages":[],"events":[],"notices":[{"id":"data","title":"数据来源","body":"照公开的资料","links":[]}]}"#
        );
    }

    /// 英雄联盟的一键喊话只给她（和热键、外部 Agent），页面调不到（8d-2b 起走插件桥：照 0.2 清单的 `visible_to` 合成）。第 9c 期
    /// 以前这里还查老宿主“插件经入口发话照调它的人的规矩”（`speaker_of`：她、外部 Agent、热键算自己发，页面调的不能发）：老宿主的
    /// 发到游戏（`Host::send_to_game`）ADR 068 收尾删了，英雄联盟经插件桥的 `game_chat.send` 发（桥只在副作用标了 `input` 的工具
    /// 调用里放行），那一半跟着删。
    #[test]
    fn the_lol_shout_is_for_her_not_the_page() {
        let shout = builtins()
            .find(|p| p.id == "lol")
            .and_then(|p| p.tools().into_iter().find(|t| t.name == "lol.shout"))
            .expect("lol.shout");
        assert!(shout.for_model() && !shout.for_app());
    }

    /// 第 4 步 3b（ADR 068）：游戏语音搬上插件桥（走插件桥的内置插件，默认关），老插件表里没有了；工具改叫 `game-voice.*`，以前的
    /// `voice_chat.*` 不再归谁（以前这个测试断言工具名照旧是 `voice_chat.*`，工具改名是这一期要做的）。
    #[test]
    fn game_voice_is_a_bridge_plugin_with_its_own_tool_names() {
        assert_eq!(
            crate::plugins::host::builtin::enabled_by_default("game-voice"),
            Some(false)
        );
        let gv = builtins()
            .find(|p| p.id == "game-voice")
            .expect("游戏语音插件（走插件桥的内置插件）");
        assert!(!gv.enabled_by_default);
        let names: Vec<String> = gv.tools().into_iter().map(|t| t.name).collect();
        assert!(
            names.iter().all(|n| n.starts_with("game-voice.")),
            "{names:?}"
        );
        assert_eq!(owner("game-voice.status").unwrap().id, "game-voice");
        assert!(owner("voice_chat.say").is_none());
    }

    /// ADR 039 D2：往游戏聊天里打字归本体。语音输入插件删掉以后（ADR 056 第 2 期），`game_chat.send` 照样在她的
    /// 工具清单里（主会话也拿），也照样在工具服务里给外部 Agent（不属于哪个插件，只有一份）。
    #[test]
    fn game_chat_send_stays_without_voice_input() {
        assert!(owner("game_chat.send").is_none());
        let s = kotone_core::settings::Settings::default();
        // 工具服务列的：能力目录里给外部 Agent 的（ADR 058），再加开着的插件的
        let ready = kotone_tools::catalog::Readiness {
            windows_ready: true,
            capture_ready: true,
            reason: None,
            ocr_ready: true,
            ocr_reason: None,
            host_tools_ready: true,
        };
        let capabilities = crate::foundation::catalog::catalog();
        let mut specs = kotone_tools::catalog::tool_specs(capabilities, &ready);
        specs.extend(crate::exits::tool_service::hosted_tool_specs(&s));
        let sends: Vec<&Value> = specs
            .iter()
            .filter(|spec| spec["name"] == "game_chat.send")
            .collect();
        assert_eq!(sends.len(), 1, "工具服务里有，只有一份");
        assert!(sends[0].get("plugin").is_none(), "{}", sends[0]);
        let offers = offers_for(&s);
        // ADR 070 第 1 期又有了语音输入插件（走插件桥的内置插件，文字处理和识别记录）：往游戏聊天里打字照旧不归它
        assert!(offers
            .iter()
            .filter(|o| o.plugin == "voice-input")
            .all(|o| o.tools.iter().all(|t| t.name != "game_chat.send")));
        let catalog = kotone_agent::catalog::Catalog::build(capabilities, &[], &offers);
        let send = catalog.get("game_chat.send").expect("她的清单里还有");
        assert!(kotone_agent::catalog::main_offers(send), "主会话也拿");
        assert_eq!(
            catalog
                .entries()
                .iter()
                .filter(|e| e.name == "game_chat.send")
                .count(),
            1
        );
    }

    /// 每个插件她的设置说明（`plugins.*`）里都写着（她照说明替玩家改，改了清单忘了改说明她就不知道）。插件只依赖插件契约，
    /// 所以在宿主这里对所有插件一起查。第 9b 期（ADR 068 收尾删推送）：推送开关（`pushes.<id> <名字>`）那一半跟着推送删了。
    ///
    /// 第 9c 期：以前只查老插件表里的插件（第 4 步 8d-2b 起表空了，这条什么都没查）；老表删了，改查所有内置插件（走插件桥的）。
    /// 第 9e-2 期：说明里“现有插件”那一段照内置插件的清单生成（`builtin::her_settings_guide`，启动时交给地基），9c 查出来的两个
    /// 缺口（游戏库、语音输入）补上了，例外表删掉。每个内置插件都写成 `<id>（<名字>`（她照它写 `plugins.<id>.enabled`），
    /// 数据开关也都在。
    #[test]
    fn every_plugin_is_in_her_settings_guide() {
        crate::plugins::host::builtin::guide_her_settings();
        let described = kotone_core::config::foundation::describe(None);
        let guide = described
            .iter()
            .find(|f| f.path == "plugins.*")
            .expect("设置说明里要有 plugins.*")
            .description;
        for p in builtins() {
            let m: &PluginEntry = p;
            assert!(
                guide.contains(&format!("{}（{}", m.id, m.name)),
                "设置说明里没有插件 {}",
                m.id
            );
            for source in &m.sources {
                assert!(
                    guide.contains(&format!("sources.{}“{}”", source.id, source.name)),
                    "设置说明里没有 {} 的数据开关 {}",
                    m.id,
                    source.id
                );
            }
        }
        // 配置目录（`config.search` 看到的 `kotone.plugins.*`）是同一段
        let registry = kotone_core::config::registry::with_foundation(Vec::new());
        assert_eq!(
            registry.by_path("plugins.*").unwrap().spec.description,
            guide
        );
    }

    /// 第 4 步 8d-2b：老表空了（英雄联盟搬上插件桥），查的是所有内置插件（走插件桥的，[`builtins`]）。第 9c 期删了老表：以前对
    /// 老表里的插件还跑老清单的工具检查（`Manifest::check_tools`；走插件桥的合成的老清单不列页面，不跑），那一支跟着删。
    #[test]
    fn builtin_manifests_and_tools_are_valid() {
        let mut ids = std::collections::HashSet::new();
        let mut tools = std::collections::HashSet::new();
        for p in builtins() {
            let m: &PluginEntry = p;
            assert!(ids.insert(m.id.clone()), "插件 {} 重名", m.id);
            for t in p.tools() {
                assert!(tools.insert(t.name.clone()), "工具 {} 重名", t.name);
                // 插件的工具不能和本体的工具重名（工具服务、她的清单都按名字找）：能力目录里的全部（ADR 058：
                // 工具服务的、地基的、她的内置工具、本体的）
                assert!(
                    crate::foundation::catalog::catalog().get(&t.name).is_none(),
                    "{} 和能力目录里的工具重名",
                    t.name
                );
            }
        }
        assert_eq!(owner("lol.scout").map(|p| p.id.as_str()), Some("lol"));
        // 放歌搬进了插件（ADR 038 第 4 步）；第 4 步 4a 搬上插件桥，她的工具改叫 music.player（旧名 music 不再有主）
        assert_eq!(owner("music.player").map(|p| p.id.as_str()), Some("music"));
        assert!(owner("music").is_none());
        assert!(owner("browser.open").is_none());
    }

    /// MCP 方案第七节第 2 条：第三方插件的工具不进工具服务（外部 Agent、`kotone.exe mcp` 看不到、调不了），
    /// 她和它自己的页面能调。
    #[test]
    fn third_party_tools_stay_inside_kotone() {
        // 往全局第三方插件表里临时放插件：和提示词夹具那条测试不同时跑（[`third_party_table`]）
        let _table = third_party_table();
        let id = "zz-remote-test";
        crate::plugins::host::third_party::insert_for_test(
            crate::plugins::host::third_party::test_plugin(id, 2),
        );
        let s = kotone_core::settings::Settings::default();
        let tool = format!("{id}.t0");
        let specs = crate::exits::tool_service::hosted_tool_specs(&s);
        assert!(
            specs
                .iter()
                .all(|spec| !spec["name"].as_str().unwrap_or("").starts_with(id)),
            "工具服务里没有第三方的工具"
        );
        assert!(owner(&tool).is_none(), "工具服务只认内置插件的工具");
        assert_eq!(any_owner(&tool).map(|p| p.id.clone()).as_deref(), Some(id));
        let offer = offers_for(&s)
            .into_iter()
            .find(|o| o.plugin == id)
            .expect("她拿得到");
        assert_eq!(offer.tools.len(), 2, "只给页面的不进她的清单");
        assert!(offer.tools.iter().all(|t| t.untrusted));
        let catalog = kotone_agent::catalog::Catalog::build(
            crate::foundation::catalog::catalog(),
            &[],
            &[offer],
        );
        assert!(catalog.get(&tool).unwrap().untrusted);
        assert_eq!(
            third_party_refusal(true, &Caller::tool_service()),
            Some(NOT_SHARED)
        );
        assert!(third_party_refusal(true, &Caller::companion()).is_none());
        assert!(
            third_party_refusal(true, &Caller::hotkey()).is_none(),
            "玩家设下的热键、自动化能调第三方的工具（在 Kotone 里设下的）"
        );
        assert!(third_party_refusal(true, &Caller::plugin(id)).is_none());
        assert!(third_party_refusal(false, &Caller::tool_service()).is_none());
        // （以前还查它的 App 不进旧的 `resources/list`；那份列表只列老插件表里插件的 App，ADR 068 收尾跟着老表删了：工具服务的
        // `resources/list` 一直是空的，`exits::tool_service`）
        crate::plugins::host::third_party::remove_for_test(id);
    }

    /// 走插件桥的内置插件照清单的 `visible_to` 分开给谁（069 第 1 期审查）：只给自动化的不在她的清单、不在外部 Agent 的
    /// 列表里，她、外部 Agent 调也被拒；只给她的、只给外部 Agent 的反过来；只给页面的谁的清单里都没有。拿一个假的内置插件。
    #[test]
    fn bridge_builtins_split_tools_by_visible_to() {
        use super::super::host::builtin::{entry_of, Audiences, Builtin};
        const FAKE: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "fake-builtin"
name = "假内置"
version = "0.2.0"
activation = "always"

[[tools]]
name = "fake-builtin.auto"
description = "只给自动化"
effect = "read"
visible_to = ["automation"]

[[tools]]
name = "fake-builtin.her"
description = "只给她"
effect = "read"
visible_to = ["companion"]

[[tools]]
name = "fake-builtin.ext"
description = "只给外部 Agent"
effect = "read"
visible_to = ["external"]

[[tools]]
name = "fake-builtin.page"
description = "只给页面"
effect = "read"
visible_to = ["page"]
"#;
        fn fake_server() -> kotone_plugin::sdk::PluginServer {
            kotone_plugin::sdk::PluginServer::from_toml(FAKE).unwrap()
        }
        let builtins = [Builtin {
            manifest: FAKE,
            server: fake_server,
            side_effects: &[],
            data_egress: &[],
            background_only: &[],
            untrusted: &[],
            enabled_by_default: true,
            automations: &[],
            messages: &[],
            skills: &[],
            old_pages: &[],
            needs: &[],
            references: &[],
            ready_source: None,
            tool_group: None,
        }];
        let audiences = Audiences::of(&builtins);
        let plugin = Arc::new(entry_of(&builtins[0]));
        let plugins = [plugin];
        let settings = kotone_core::settings::Settings::default();
        let offered = |audience: Audience| -> Vec<String> {
            offers_among(&settings, plugins.iter(), &audiences, audience)
                .into_iter()
                .flat_map(|o| o.tools)
                .map(|t| t.name)
                .collect()
        };
        assert_eq!(offered(Audience::Companion), ["fake-builtin.her"]);
        assert_eq!(offered(Audience::Automation), ["fake-builtin.auto"]);
        let external: Vec<Value> = specs_among(&settings, plugins.iter(), &audiences)
            .into_iter()
            .map(|s| s["name"].clone())
            .collect();
        assert_eq!(external, [json!("fake-builtin.ext")]);
        // 调的时候也照它拒
        let her = Caller::companion();
        let program = Caller::automation("a", kotone_core::catalog::Author::Player);
        let agent = Caller::ExternalAgent {
            name: "x".into(),
            connection: None,
        };
        let refused = |caller: &Caller, tool: &str| audience_refusal(&audiences, caller, tool);
        assert_eq!(refused(&program, "fake-builtin.auto"), None);
        assert_eq!(refused(&Caller::hotkey(), "fake-builtin.auto"), None);
        assert!(refused(&her, "fake-builtin.auto").is_some());
        assert!(refused(&agent, "fake-builtin.auto").is_some());
        assert_eq!(refused(&her, "fake-builtin.her"), None);
        assert!(refused(&program, "fake-builtin.her").is_some());
        assert!(refused(&agent, "fake-builtin.her").is_some());
        assert_eq!(refused(&agent, "fake-builtin.ext"), None);
        // 第 4 步 8d-2b 审查：0.2.0 以前绑在 lol.shout 上的热键照旧能按（只给热键放行；别的自动化照旧拒，她、外部 Agent 照清单）
        let real = super::super::host::builtin::audiences();
        for tool in super::super::host::builtin::KEPT_FOR_OLD_HOTKEYS {
            assert!(
                !real.sees(tool, Audience::Automation),
                "{tool} 清单不给自动化"
            );
            assert!(real.in_program_catalog(tool), "{tool}");
            assert_eq!(
                audience_refusal(real, &Caller::hotkey(), tool),
                None,
                "{tool}"
            );
            assert_eq!(
                audience_refusal(real, &program, tool).as_deref(),
                Some(format!("{tool} 不给自动化和热键用").as_str())
            );
        }
        assert_eq!(audience_refusal(real, &her, "lol.shout"), None);
        assert_eq!(audience_refusal(real, &agent, "lol.shout"), None);
        assert!(refused(&her, "fake-builtin.ext").is_some());
        assert!(refused(&program, "fake-builtin.ext").is_some());
        for caller in [&her, &program, &agent] {
            assert!(refused(caller, "fake-builtin.page").is_some());
        }
        // 页面：只有给页面的那个
        let tools = plugins[0].tools();
        let page = |name: &str| tools.iter().find(|t| t.name == name).unwrap().clone();
        assert!(page_caller("fake-builtin", "fake-builtin", &page("fake-builtin.page")).is_ok());
        assert!(page_caller("fake-builtin", "fake-builtin", &page("fake-builtin.auto")).is_err());
        // 不是走插件桥的内置插件的工具不归这里管
        assert_eq!(refused(&her, "music.play"), None);
    }

    /// ADR 066 第 1 期：页面（MCP App 的 `tools/call`）只能调同一个插件、`visible_to` 里有“页面”的工具，调了记为玩家。
    /// 拿 `hello`（0.2 清单，照第三方从 mcp.json 进来的样子接桥）：`hello.greet` 给页面；`hello.quit` 只给自动化、
    /// `hello.send_chat` 谁都不给（只给入口方法），页面调都被拒；别的插件的页面不能调它的工具。（以前还没迁到插件桥的内置插件
    /// 照旧记为插件自己，老插件表 ADR 068 收尾删了。）
    #[test]
    fn a_page_calls_only_its_own_page_tools_and_counts_as_the_player() {
        let id = "hello";
        // 服务器给的清单（`kotone://manifest`）是 JSON
        let manifest = kotone_plugin::Manifest::from_toml(hello::MANIFEST).unwrap();
        crate::plugins::host::third_party::insert_for_test(
            crate::plugins::host::third_party::test_plugin_with(
                id,
                json!({ "manifest": serde_json::to_string(&manifest).unwrap() }),
            ),
        );
        // 和 call_from_page 同一段（它调之前的那一半）；也核对交出去的是工具真正所属的插件
        let check = |page: &str, tool: &str| -> Result<Caller, String> {
            page_call(page, tool).map(|(plugin, caller)| {
                assert!(tool.starts_with(&format!("{}.", plugin.id)));
                caller
            })
        };
        assert_eq!(check(id, "hello.greet"), Ok(Caller::Player));
        let quit = check(id, "hello.quit").unwrap_err();
        assert!(quit.contains("不给页面用"), "{quit}");
        let method = check(id, "hello.send_chat").unwrap_err();
        assert!(method.contains("不给页面用"), "{method}");
        let other = check("lol", "hello.greet").unwrap_err();
        assert!(other.contains("lol 的页面不能调"), "{other}");
        // 她能调 hello.greet（给伙伴），调不了只给自动化的 hello.quit（第三方 0.2 的规矩，没变）
        assert!(crate::plugins::host::third_party::for_companion(
            id,
            "hello.greet"
        ));
        assert!(!crate::plugins::host::third_party::for_companion(
            id,
            "hello.quit"
        ));
        crate::plugins::host::third_party::remove_for_test(id);

        // 内置插件的页面：第 4 步 8d-2b 英雄联盟搬上插件桥（老表空了，ADR 068 收尾删了），它的页面调工具和别的走插件桥的
        // 一样记为玩家（ADR 066，“迁的时候一起换”，[`page_caller`]）；别的插件的页面、不给页面的照样拒
        let lol_page_tool = builtins()
            .find(|p| p.id == "lol")
            .unwrap()
            .tools()
            .into_iter()
            .find(|t| t.for_app())
            .expect("英雄联盟有给页面的工具");
        assert_eq!(check("lol", &lol_page_tool.name), Ok(Caller::Player));
        assert!(check("music", &lol_page_tool.name).is_err());
        let model_only = builtins()
            .find_map(|p| {
                p.tools()
                    .into_iter()
                    .find(|t| !t.for_app())
                    .map(|t| (p.id.clone(), t.name))
            })
            .expect("内置插件里有不给页面的工具");
        let refused = check(&model_only.0, &model_only.1).unwrap_err();
        assert!(refused.contains("不给页面用"), "{refused}");
        assert!(check("lol", "nope.tool")
            .unwrap_err()
            .contains("没有叫 nope.tool"));
    }

    /// ADR 069 第 4 期：走插件桥的内置插件（游戏库）的页面调它给页面的工具，记为玩家（ADR 066），和第三方的一样；只给自动化的
    /// （关游戏、切频道）页面调不了；别的插件的页面不能调游戏库的工具，游戏库的页面也不能调别人的。
    #[test]
    fn the_game_library_page_counts_as_the_player() {
        let check = |page: &str, tool: &str| -> Result<Caller, String> {
            page_call(page, tool).map(|(plugin, caller)| {
                assert_eq!(plugin.id, "game-library");
                caller
            })
        };
        for tool in [
            "game-library.games",
            "game-library.save",
            "game-library.remove",
            "game-library.icon",
            "game-library.find",
            "game-library.launch",
            "game-library.focus",
            "game-library.update",
            "game-library.state",
            "game-library.export",
            "game-library.import",
        ] {
            assert_eq!(check("game-library", tool), Ok(Caller::Player), "{tool}");
        }
        let refused = check("game-library", "game-library.close").unwrap_err();
        assert!(
            refused.contains("不给页面用"),
            "game-library.close：{refused}"
        );
        let other = check("lol", "game-library.save").unwrap_err();
        assert!(other.contains("lol 的页面不能调"), "{other}");
        let lol_page_tool = builtins()
            .find(|p| p.id == "lol")
            .unwrap()
            .tools()
            .into_iter()
            .find(|t| t.for_app())
            .expect("英雄联盟有给页面的工具");
        let cross = page_call("game-library", &lol_page_tool.name)
            .map(|(_, caller)| caller)
            .unwrap_err();
        assert!(cross.contains("game-library 的页面不能调"), "{cross}");
    }

    #[test]
    fn ui_open_checks_the_page() {
        let mut s = kotone_core::settings::Settings::default();
        s.plugins.entry("lol".into()).or_default().enabled = Some(true);
        assert_eq!(
            resolve_page(&s, "ui://kotone/settings/plugins").unwrap(),
            ("plugins".to_string(), None)
        );
        // 设置里的“浏览器”一节（ADR 038：浏览器留在本体，开关在设置里）
        assert_eq!(
            resolve_page(&s, "ui://kotone/settings/browser").unwrap(),
            ("browser".to_string(), None)
        );
        assert!(resolve_page(&s, "ui://kotone/settings/nope").is_err());
        // 英雄联盟的设置页（第 4 步 8d-2b 搬上插件桥：设置是宿主画的表单；审查后旧地址不改，界面打开插件页的设置，和 App 里
        // “去设置”的链接一样）
        assert_eq!(
            current_uri("ui://kotone/lol/settings"),
            "ui://kotone/lol/settings"
        );
        assert_eq!(
            resolve_page(&s, current_uri("ui://kotone/lol/settings")).unwrap(),
            ("设置".to_string(), Some("lol".to_string()))
        );
        assert_eq!(
            hotkey_page(&s, "ui://kotone/lol/settings"),
            Ok(HotkeyPage::Kotone {
                uri: "ui://kotone/lol/settings".into(),
                title: "设置".into(),
                plugin: Some("lol".into()),
            })
        );
        assert!(resolve_page(&s, "ui://kotone/lol/nope").is_err());
        assert!(resolve_page(&s, "ui://kotone/nope/x").is_err());
        assert!(resolve_page(&s, "https://example.com").is_err());
        // 第三方插件的页面：界面的右侧栏打不开，明说去插件页（不回“打开了”）
        let id = "zz-ui-open-test";
        crate::plugins::host::third_party::insert_for_test(
            crate::plugins::host::third_party::test_plugin(id, 1),
        );
        let refused = resolve_page(&s, "ui://zz-ui-open-test/app").unwrap_err();
        assert!(
            refused.contains("只能在插件页里打开") && refused.contains(id),
            "{refused}"
        );
        crate::plugins::host::third_party::remove_for_test(id);
        let mut off = kotone_core::settings::Settings::default();
        off.plugins.entry("lol".into()).or_default().enabled = Some(false);
        assert!(resolve_page(&off, current_uri("ui://kotone/lol/settings"))
            .unwrap_err()
            .contains("关着"));
        assert_eq!(hotkey_page(&off, "ui://kotone/lol/settings"), Err(None));
    }

    /// 第 4 步 4a：网易云音乐搬上插件桥；4b：音乐页搬进插件（`ui://music/home`）。她的 `ui.open`、热键里记着的旧地址
    /// `ui://kotone/music/home` 改到新页面（照旧打得开，4a 这条测试看的是同一件事：旧地址打得开、插件关着时 `ui.open` 说关着、
    /// 热键不登记）；以前推送的“登录过期”页（`ui://kotone/music/login`）换成插件的卡片，`ui.open` 打不开（卡片不是页面，和以前
    /// 推送的页面不给她开一样不要紧：她以前也不开它）；小播放条不是页面，`ui.open` 也打不开。
    #[test]
    fn the_old_music_page_opens_the_new_one() {
        const OLD: &str = "ui://kotone/music/home";
        assert_eq!(current_uri(OLD), kotone_plugin_music::HOME_PAGE);
        let mut s = kotone_core::settings::Settings::default();
        s.plugins.entry("music".into()).or_default().enabled = Some(true);
        assert_eq!(
            resolve_page(&s, current_uri(OLD)).unwrap(),
            ("网易云音乐".to_string(), Some("music".to_string()))
        );
        assert_eq!(
            hotkey_page(&s, OLD),
            Ok(HotkeyPage::Kotone {
                uri: kotone_plugin_music::HOME_PAGE.into(),
                title: "网易云音乐".into(),
                plugin: Some("music".into()),
            })
        );
        let mut off = kotone_core::settings::Settings::default();
        off.plugins.entry("music".into()).or_default().enabled = Some(false);
        assert!(resolve_page(&off, current_uri(OLD))
            .unwrap_err()
            .contains("关着"));
        assert_eq!(hotkey_page(&off, OLD), Err(None));
        assert_eq!(
            current_uri("ui://kotone/music/login"),
            kotone_plugin_music::LOGIN_CARD
        );
        assert!(resolve_page(&s, kotone_plugin_music::LOGIN_CARD).is_err());
        assert!(resolve_page(&s, kotone_plugin_music::MINI_PAGE).is_err());
    }

    /// 第 4 步 7b 审查：走插件桥的内置插件的卡片（`[[cards]]`）`ui.open`、热键都打不开，说清楚是卡片、插件的页面是哪个——
    /// 以前的地址改到卡片的（CS2 以前的“这一局”“下包倒数”）也一样（以前说“没有这个页面……第三方插件删掉了？”）。照清单认，
    /// 不写死哪个插件：网易云的“登录过期”卡片同样这么说。
    #[test]
    fn cards_say_they_are_cards() {
        let mut s = kotone_core::settings::Settings::default();
        for id in ["cs2", "music"] {
            s.plugins.entry(id.into()).or_default().enabled = Some(true);
        }
        for old in ["ui://kotone/cs2/match", "ui://kotone/cs2/bomb"] {
            let card = current_uri(old);
            let want = format!("{card} 是卡片，只在聊天里显示；「CS2」的页面是 ui://cs2/home");
            assert_eq!(resolve_page(&s, card), Err(want.clone()), "{old}");
            assert_eq!(hotkey_page(&s, old), Err(Some(want)), "{old}");
        }
        let login = kotone_plugin_music::LOGIN_CARD;
        assert_eq!(
            resolve_page(&s, login),
            Err(format!(
                "{login} 是卡片，只在聊天里显示；「网易云音乐」的页面是 {}",
                kotone_plugin_music::HOME_PAGE
            ))
        );
        // 首页照旧打得开；不是谁的卡片的照旧“没有这个页面”
        assert_eq!(
            resolve_page(&s, current_uri("ui://kotone/cs2/home"))
                .unwrap()
                .1
                .as_deref(),
            Some("cs2")
        );
        assert!(resolve_page(&s, "ui://cs2/cards/nope")
            .unwrap_err()
            .starts_with("没有这个页面"));
    }

    /// 第 4 步 3c：游戏语音的首页搬进插件（`ui://game-voice/home`）。她的 `ui.open`、热键里记着的旧地址 `ui://kotone/game-voice/home`
    /// 改到新页面；插件关着时 `ui.open` 说关着、热键不登记（插件默认关）；卡片不是页面，`ui.open` 打不开。
    #[test]
    fn the_old_game_voice_page_opens_the_new_one() {
        assert_eq!(
            current_uri("ui://kotone/game-voice/home"),
            "ui://game-voice/home"
        );
        assert_eq!(
            current_uri("ui://kotone/game-voice/said"),
            "ui://game-voice/cards/said"
        );
        // 别的旧地址照旧（以前这里拿英雄联盟的 `ui://kotone/lol/match` 当例子；第 4 步 8d-2b 英雄联盟也搬上了插件桥，它的旧地址
        // 也改到新页面；旧的设置页地址不改，打开插件页的设置——审查后改的，见 [`ui_open_checks_the_page`]）
        assert_eq!(
            current_uri("ui://kotone/nope/match"),
            "ui://kotone/nope/match"
        );
        assert_eq!(current_uri("ui://kotone/lol/match"), "ui://lol/match");
        assert_eq!(
            current_uri("ui://kotone/lol/settings"),
            "ui://kotone/lol/settings"
        );
        let off = kotone_core::settings::Settings::default();
        let refused = resolve_page(&off, current_uri("ui://kotone/game-voice/home")).unwrap_err();
        assert!(refused.contains("「开黑语音」插件关着"), "{refused}");
        assert_eq!(hotkey_page(&off, "ui://kotone/game-voice/home"), Err(None));
        let mut on = kotone_core::settings::Settings::default();
        on.plugins.entry("game-voice".into()).or_default().enabled = Some(true);
        assert_eq!(
            resolve_page(&on, current_uri("ui://kotone/game-voice/home")).unwrap(),
            ("开黑语音".to_string(), Some("game-voice".to_string()))
        );
        assert_eq!(
            hotkey_page(&on, " ui://kotone/game-voice/home "),
            Ok(HotkeyPage::Kotone {
                uri: "ui://game-voice/home".into(),
                title: "开黑语音".into(),
                plugin: Some("game-voice".into()),
            })
        );
        assert_eq!(
            hotkey_page(&on, "ui://game-voice/home"),
            hotkey_page(&on, "ui://kotone/game-voice/home")
        );
        // 别的走插件桥的内置插件的页面（游戏库默认开）也打得开
        assert_eq!(
            resolve_page(&off, "ui://game-library/main")
                .unwrap()
                .1
                .as_deref(),
            Some("game-library")
        );
        // 卡片不是页面
        assert!(resolve_page(&on, current_uri("ui://kotone/game-voice/said")).is_err());
        assert!(resolve_page(&on, "ui://game-voice/nope").is_err());
    }

    /// 第 4 步 3c 审查：游戏语音首页只调它自己给页面的工具（记为玩家）；入口 `game_voice.say` 和插件的方法 `game-voice.say` 页面都
    /// 调不了——“说一句”跑插件带的自动化“试说一句”（`kotone.automation.run`，见 `automation/game_voice_tests.rs`）。
    #[test]
    fn the_game_voice_page_only_calls_its_page_tools() {
        assert!(page_call("game-voice", "game_voice.say").is_err());
        // 插件的方法本身谁都不能直接调；给页面的工具记为玩家
        assert!(page_call("game-voice", "game-voice.say").is_err());
        for tool in [
            "game-voice.status",
            "game-voice.install",
            "game-voice.default_mic",
            "game-voice.test",
            "game-voice.mics",
        ] {
            assert_eq!(
                page_call("game-voice", tool).map(|(_, c)| c),
                Ok(Caller::Player),
                "{tool}"
            );
        }
    }

    /// 她的系统提示里和插件有关的部分（能力概览里每个插件那一行“名字：说明”、主会话规矩后面插件的“工作方式”），照默认设置和
    /// 内置插件全开、再加一个第三方插件各生成一遍。
    ///
    /// 第 4 步 9e-1：内置插件那一半直接照 [`offers_among`] 拿（就是 [`offers_for`] 去掉全局第三方插件表那一半），第三方的只拿这里
    /// 自己的一个——以前用 [`offers_for`]，并行跑的别的测试（`third_party_tools_stay_inside_kotone` 往全局表里临时放了
    /// zz-remote-test）赶上了就多出一行，夹具对不上（和这一期的改动无关的测试之间串数据）。
    fn prompt_with_plugins() -> String {
        let mut out = String::new();
        for settings in prompt_settings() {
            let mut offers = offers_among(
                &settings,
                builtins(),
                super::super::host::builtin::audiences(),
                Audience::Companion,
            );
            offers.extend(super::super::host::third_party::offers(
                &settings,
                &[super::super::host::third_party::test_plugin("zz-prompt-9c", 2).entry()],
                Audience::Companion,
            ));
            let catalog = kotone_agent::catalog::Catalog::build(
                crate::foundation::catalog::catalog(),
                &[],
                &offers,
            );
            let capabilities = kotone_agent::prompt::capability_overview(&catalog);
            out.push_str(&kotone_agent::prompt::system_prompt(
                &kotone_agent::prompt::PromptContext {
                    automations: &[],
                    workspace: None,
                    capabilities: &capabilities,
                },
            ));
            out.push_str("\n=====\n");
        }
        out
    }

    /// 生成提示词夹具用的两份设置：068-9c 当时的默认集合（v0.2 以后改为默认仅开游戏库，由引导按需开启），和内置插件全开的。
    fn prompt_settings() -> [kotone_core::settings::Settings; 2] {
        let mut legacy_default = kotone_core::settings::Settings::default();
        for id in ["lol", "cs2", "voice-input", "music", "interpreter"] {
            legacy_default.plugins.entry(id.into()).or_default().enabled = Some(true);
        }
        let mut all_on = kotone_core::settings::Settings::default();
        for p in builtins() {
            all_on.plugins.entry(p.id.clone()).or_default().enabled = Some(true);
        }
        [legacy_default, all_on]
    }

    /// 动全局第三方插件表（`third_party::insert_for_test`）的测试和提示词夹具那条共用的锁（第 4 步 9e-1 审查）：拿着它时别的
    /// 拿锁的测试不会往表里临时放插件。
    static THIRD_PARTY_TABLE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn third_party_table() -> std::sync::MutexGuard<'static, ()> {
        THIRD_PARTY_TABLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 第 11b 期改了的提示词（现在的，以前的）：`kotone-agent` 的做事的规矩里讲 `line` / `card` 那一句补了 `tone`。
    const PROMPT_REWORDED_IN_11B: &[(&str, &str)] = &[(
        "还会让你下一轮看到这句；好坏分明的加 tone = \"good\" / \"ok\" / \"bad\" 上色，例如 line(话, { tone = \"bad\" })）、",
        "还会让你下一轮看到这句）、",
    )];

    /// 第 11c 期改了的提示词（现在的，以前的）：`config.set` 能开关插件带的自动化（玩家 2026-12-05 定的 #4），讲 `config.set`
    /// 能改什么那一句补了“开关”，“整条不要了”那一句换成先认准、再 `config.set` 关掉。
    const PROMPT_REWORDED_IN_11C: &[(&str, &str)] = &[
        (
            "插件带的自动化的参数、开关（automation.<插件>.<自动化>.*，例如某条提醒报哪些、报给谁、开不开）也能改",
            "插件带的自动化的参数（automation.<插件>.<自动化>.*，例如某条提醒报哪些、报给谁）也能改",
        ),
        (
            "玩家明确说整条都不要了：先用 output.recent 认准是哪条，再用 config.set 把 automation.<插件>.<自动化>.enabled 设成 false 关掉（只是关掉、参数留着，回执带「撤销」）。",
            "整条都不要了：请玩家在「自动化」页关掉那条，或者交给后台用 automation.delete 关（插件带的只会关掉、不会删；主会话没有能关自动化的工具，config.set 也关不了）。",
        ),
    ];

    /// 第 11d 期加的提示词（主会话开放共享世界状态表，v0.2 扩展到 kotone.state）：主会话“工作方式”末尾一句，比之前去掉。
    const PROMPT_ADDED_IN_11D: &str = "- 实时局势（我多少钱、谁还活着、对面谁有大、听觉与插件就绪状态）直接用 state.get / kotone.state 查（namespace 是在玩的那个游戏插件的 id，`kotone.state` 里看；字段不清楚先 state.schema），不读技能、不交给后台；查到 null 就照实说没有数据，一句话答完。\n";

    /// v0.2 主会话工具瘦身（44 → 28）+ 首次见面引导与插件管理直出 + 覆盖层贴图与弹幕直出：主会话提示词改写，比对夹具时换回去。
    const PROMPT_REWORDED_IN_V02: &[(&str, &str)] = &[
        (
            "你通过工具替玩家做事：看屏幕和游戏聊天、替玩家在游戏聊天里发言、语音或弹幕播报、在游戏上方的原生透明覆盖层画标注/实色遮罩/贴梗图（含动图与常驻开关）、设提醒、运行和编写自动化（沙盒里的 Luau 程序：替玩家按键、点鼠标、看屏幕、开关覆盖层遮罩贴图，或者到点说一句、放一行字），以及管理 Kotone 的设置。",
            "你通过工具替玩家做事：看屏幕和游戏聊天、替玩家在游戏聊天里发言、语音或弹幕播报、设提醒、运行和编写自动化（沙盒里的 Luau 程序：替玩家按键、点鼠标、看屏幕，或者到点说一句、放一行字），以及管理 Kotone 的设置。",
        ),
        (
            "- 你手上的工具是精简的高频即时集合：查电脑配置用 system.rig，管理与安装插件用 plugins.*，查游戏和局内数据用开着的插件工具，发弹幕用 danmaku（秒回不阻塞、支持多轨并发），在屏幕上画框/遮罩/贴梗图护体/查清覆盖层直接用 overlay.draw / overlay.clear / overlay.list，调提醒手感与插件参数用 config.search / config.set / config.revert，运行已保存的自动化用 saved.* 工具。手上没有的（如改系统设置 settings.*、管理或编写自动化 automation.*、换角色 roles.*、配快捷轮盘 radial.*、查用量、下载模型、操作游戏），直接用 agent.start 交给后台；不要说“我没有这个工具”“我做不到”。\n- 屏幕遮挡、贴梗图护体、准星、标注、弹幕等视觉需求**一律使用内置覆盖层**（overlay.draw / overlay.clear / danmaku，以及自动化里的 draw{} / clear() / has_drawing()）：overlay.draw 原生支持 image 贴图（src 可直接填 http/https 图片链接或本地图片，支持 PNG/JPG/WebP/GIF 动图）、rect 实色遮罩（fill + opacity）、persistent = true 常驻显示、toggle = true 一键开关（配合 key）；**严禁用 shell.run 写 PowerShell / WinForms 弹窗来代替覆盖层**。",
            "- 你手上的工具是马上出结果的一小套：玩家装了哪些游戏、打开游戏、切到游戏用插件给的游戏工具（看工具清单里的说明），改一两项设置用 settings.*，运行已保存的自动化用 saved.* 工具。手上没有的，交给后台（见下面“交给后台”）；不要说“我没有这个工具”“我做不到”。",
        ),
        (
            "- 下面的规矩里用到你手上没有的工具（例如 game.look、game.act、automation.run、automation.save、settings.update、models.download）的事，交给后台去做。",
            "- 下面的规矩里用到你手上没有的工具（例如 game.look、game.act、automation.save、models.download）的事，交给后台去做。",
        ),
        (
            "玩家说“打开 / 给我看看”某个页面（某人的战绩、音乐扫码登录页、插件页、设置里的某一页）时用 ui.open 在 Kotone 窗口里打开。",
            "玩家说“打开 / 给我看看”某个页面（某人的战绩、英雄联盟插件、设置里的某一页）时用 ui.open 在 Kotone 窗口里打开。",
        ),
        (
            "reply.ask 在这里不用，要问就直接在回复里问或用 ask_user；普通打字聊天默认直接写文字即可，不用调 say。只有当技能或引导流程明确要求开麦念一句（例如初次见面引导）时才调 say——聊天窗里的 say 只负责后台发声，不会结束本轮，说完照常继续输出文字和卡片。",
            "reply.ask 和 say 在这里不用（玩家在看文字），要问就直接在回复里问。",
        ),
    ];

    /// Phase 1 统一内置插件显示名（语音输入 → 语音输入法；游戏语音 → 开黑语音），另含 music 新增工具 `music.mode`、`music.seek`（26a3a303），比对夹具时换回去。
    const PROMPT_REWORDED_IN_PHASE1: &[(&str, &str)] = &[
        (
            "- 语音输入法：把你说的话处理一下：屏蔽脏话、润色、翻译；记下识别过的每一句（语音输入法插件：voice-input.filter、voice-input.polish、voice-input.translate）",
            "- 语音输入：把你说的话处理一下：屏蔽脏话、润色、翻译；记下识别过的每一句（语音输入插件：voice-input.filter、voice-input.polish、voice-input.translate）",
        ),
        (
            "- 开黑语音：她用虚拟麦克风（VB-CABLE）替你在开黑语音里对队友说话；你的麦克风也一起转进去，游戏里把麦克风选成 CABLE Output 就行（开黑语音插件：game-voice.status、game-voice.install、game-voice.default_mic）",
            "- 游戏语音：她用虚拟麦克风（VB-CABLE）替你在游戏语音里对队友说话；你的麦克风也一起转进去，游戏里把麦克风选成 CABLE Output 就行（游戏语音插件：game-voice.status、game-voice.install、game-voice.default_mic）",
        ),
        (
            "（网易云音乐插件：music.player、music.mode、music.seek）",
            "（网易云音乐插件：music.player）",
        ),
        (
            "（同传插件：interpreter.speaker.start、interpreter.mic.start、interpreter.stop）",
            "（同传插件：interpreter.speaker.start、interpreter.speaker.read、interpreter.mic.start）",
        ),
    ];

    /// 第 9c 期（ADR 068 收尾删清单的 `[agent]`、`PluginText`）：她的提示词逐字节不变。夹具是改之前的代码生成的
    /// （`tests/fixtures/prompt-before-068-9c.txt`），不重新生成。
    #[test]
    fn her_prompt_is_unchanged_by_068_9c() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/prompt-before-068-9c.txt");
        let _table = third_party_table();
        // 9e-1 审查：夹具照 [`offers_among`] 拿内置插件那一半（不读全局第三方插件表）。它要和真的 [`offers_for`] 一样——去掉别的
        // 测试临时放进全局表里的插件（不是内置的）以后
        for settings in prompt_settings() {
            let real: Vec<Offer> = offers_for(&settings)
                .into_iter()
                .filter(|o| builtins().any(|b| b.id == o.plugin))
                .collect();
            let among = offers_among(
                &settings,
                builtins(),
                super::super::host::builtin::audiences(),
                Audience::Companion,
            );
            assert_eq!(real, among);
        }
        // 第 11b 期（玩家 2026-12-05 定，ADR 061 施工后修订）：做事的规矩里讲 line / card 那一句补了半句 tone，比之前换回去，
        // 夹具不重新生成
        let mut now = prompt_with_plugins();
        // 第 11c 期（玩家 2026-12-05 定的 #4，ADR 073 施工后修订）：config.set 能开关插件带的自动化，两句换回去
        for (after, before) in PROMPT_REWORDED_IN_11B
            .iter()
            .chain(PROMPT_REWORDED_IN_11C)
            .chain(PROMPT_REWORDED_IN_PHASE1)
            .chain(PROMPT_REWORDED_IN_V02)
        {
            // 夹具里几份提示词（主会话、后台）都有这一句
            assert!(now.contains(after), "{after}");
            now = now.replace(after, before);
        }
        // 新装默认设置下内置插件仅开游戏库与网易云音乐，其余不进入提示词能力概览
        let default_builtin_offers = offers_among(
            &kotone_core::settings::Settings::default(),
            builtins(),
            super::super::host::builtin::audiences(),
            Audience::Companion,
        );
        assert_eq!(
            default_builtin_offers
                .iter()
                .map(|o| o.plugin.as_str())
                .collect::<Vec<_>>(),
            ["game-library", "music"]
        );
        // 第 11d 期：主会话多了一句“实时局势直接 state.get”，去掉（后台的提示词里没有这一句）
        assert!(now.contains(PROMPT_ADDED_IN_11D));
        now = now.replace(PROMPT_ADDED_IN_11D, "");
        // 检出时可能是 CRLF（core.autocrlf）
        let before = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(now, before);
    }

    /// 第 4 步 8d-2b 起英雄联盟走插件桥：拿它在老表里的样子（[`builtins`]，照 0.2 清单合成），开关的规矩不变。
    #[test]
    fn switches_follow_settings_and_manifest_defaults() {
        let lol_plugin = builtins().find(|p| p.id == "lol").unwrap();
        let lol: &crate::plugins::plugins::PluginEntry = lol_plugin;
        let mut s = kotone_core::settings::Settings::default();
        assert!(!enabled(&s, lol) && !source_enabled(&s, lol, "client"));
        s.plugins.entry("lol".into()).or_default().enabled = Some(true);
        assert!(enabled(&s, lol) && source_enabled(&s, lol, "client"));
        let scout = lol_plugin
            .tools()
            .into_iter()
            .find(|t| t.name == "lol.scout")
            .unwrap();
        assert!(tool_available(&s, lol, &scout));
        // 关掉数据开关：工具不出现
        s.plugins
            .entry("lol".into())
            .or_default()
            .sources
            .insert("client".into(), false);
        assert!(enabled(&s, lol) && !source_enabled(&s, lol, "client"));
        assert!(!tool_available(&s, lol, &scout));
        // 数据开关开着、插件关着：都算关
        let mut s = kotone_core::settings::Settings::default();
        s.plugins.entry("lol".into()).or_default().enabled = Some(false);
        assert!(!enabled(&s, lol) && !source_enabled(&s, lol, "client"));
        assert!(!source_enabled(
            &kotone_core::settings::Settings::default(),
            lol,
            "nope"
        ));
    }
}
