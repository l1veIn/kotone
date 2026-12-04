//! 插件的宿主（ADR 038）：插件注册、开关、交给插件的本体能力（[`DesktopHost`]），以及插件工具的三个出口——
//! 她的工具清单（[`offers`]）、工具服务 / MCP（[`service_specs`]）、插件自己的页面（`plugins_cmd.rs`）。
//!
//! - 一期都是内置插件：[`registry`] 是一张静态表，编译在一起；
//! - 开关在设置 `plugins.<id>`（`enabled`、`sources.<开关>`），没写按插件清单的默认；
//! - 插件关着时：不出现在她的工具清单、工具服务里，调用被拒；后台循环由插件自己看 [`Host::enabled`] 停下；
//! - 工具只在插件里定义一次（名字、说明、参数、`visibility`、页面、要的数据开关）。

use std::path::PathBuf;
use std::sync::Arc;

use crate::companion::{agent, assistant};
use crate::foundation::{attention, computer, game_chat, model_catalog, ocr_engines, settings_cmd};
use crate::plugins::gate;

use kotone_core::catalog::Caller;
use kotone_plugin::manifest::Audience;
use kotone_plugin_api::{BoxFuture, Host, Manifest, Offer, Plugin, ToolResult, ToolSpec};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter, Manager};

/// 界面上插件的事件（`{plugin, event, payload}`）。
pub const EVENT: &str = "kotone://plugin";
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

/// 还在老插件表里的内置插件（按侧栏里的顺序）。第 4 步 8d-2b 最后一个（英雄联盟）也搬上了插件桥（`host::builtin`），表空了；
/// 表本身和按老表办的那几条路 ADR 068 收尾时删。
pub fn registry() -> &'static [Arc<dyn Plugin>] {
    &[]
}

/// 内置插件：还在老表里的（[`registry`]）和走插件桥的（`host::builtin`，ADR 069 起一个个迁过来，包成老 `Plugin`）。她的工具
/// 清单、工具服务、插件页、开关这些路两种一起看；按老插件的规矩办的那些（自带的自动化、热键、入口方法、页面调工具算谁）只看
/// [`registry`]。
pub fn builtins() -> impl Iterator<Item = &'static Arc<dyn Plugin>> {
    registry()
        .iter()
        .chain(super::host::builtin::adapters().iter())
}

#[cfg(test)]
fn find(id: &str) -> Option<&'static Arc<dyn Plugin>> {
    registry().iter().find(|p| p.manifest().id == id)
}

/// 这个工具是哪个内置插件的（不管开没开）。工具服务只认这些（第三方的不转给外部 Agent）。
pub fn owner(tool: &str) -> Option<&'static Arc<dyn Plugin>> {
    builtins().find(|p| p.tools().iter().any(|t| t.name == tool))
}

/// 这个工具是哪个插件的：内置的和第三方的（MCP 方案第 2 期，`host/third_party.rs`）都看。
fn any_owner(tool: &str) -> Option<Arc<dyn Plugin>> {
    owner(tool).cloned().or_else(|| {
        super::host::third_party::as_plugins()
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

/// 交给这个插件的宿主：第三方插件拿更窄的那一份（`host::third_party::RemoteHost`）。**先看内置表**：内置插件
/// 永远拿 `DesktopHost`（`mcp.json` 里写了同名的一项也一样，那一项不进插件表，见 `host::third_party`）。
/// `scope` 是这一次调用的范围（[`gate::CallScope`]）。
fn host_for(
    app: &AppHandle,
    plugin: &Arc<dyn Plugin>,
    caller: &Caller,
    scope: gate::CallScope,
) -> Arc<dyn Host> {
    let id = &plugin.manifest().id;
    if builtins().any(|p| Arc::ptr_eq(p, plugin)) || !super::host::third_party::is_remote(id) {
        DesktopHost::for_call(app, plugin, caller, scope)
    } else {
        super::host::third_party::host(app, id)
    }
}

fn settings(app: &AppHandle) -> kotone_core::settings::Settings {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone()
}

/// 插件开着没有（规则在契约里，事件目录也用它：`Manifest::enabled_in`）。
pub fn enabled(settings: &kotone_core::settings::Settings, manifest: &Manifest) -> bool {
    manifest.enabled_in(settings)
}

/// 插件里的某个数据开关开着没有（插件关着也算关；`Manifest::source_enabled_in`）。
pub fn source_enabled(
    settings: &kotone_core::settings::Settings,
    manifest: &Manifest,
    source: &str,
) -> bool {
    manifest.source_enabled_in(settings, source)
}

/// 插件开着、工具要的数据开关都开着。
fn tool_available(
    settings: &kotone_core::settings::Settings,
    manifest: &Manifest,
    tool: &ToolSpec,
) -> bool {
    enabled(settings, manifest)
        && tool
            .needs
            .iter()
            .all(|s| source_enabled(settings, manifest, s))
}

/// 在这个线程上临时用“低于正常”的优先级，离开作用域时改回来。
struct BelowNormalThread(#[cfg(windows)] i32);

impl BelowNormalThread {
    fn enter() -> Self {
        #[cfg(windows)]
        {
            use windows::Win32::System::Threading::{
                GetCurrentThread, GetThreadPriority, SetThreadPriority,
                THREAD_PRIORITY_BELOW_NORMAL,
            };
            // SAFETY: 只改当前线程的优先级。
            unsafe {
                let old = GetThreadPriority(GetCurrentThread());
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                Self(old)
            }
        }
        #[cfg(not(windows))]
        Self()
    }
}

impl Drop for BelowNormalThread {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: 改回进来时的优先级。
        unsafe {
            use windows::Win32::System::Threading::{
                GetCurrentThread, SetThreadPriority, THREAD_PRIORITY,
            };
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.0));
        }
    }
}

/// 宿主交给插件的本体能力。每个插件一份。
pub struct DesktopHost {
    app: AppHandle,
    id: String,
    manifest: Manifest,
    /// 这次是谁调了插件的工具（她、外部 Agent、玩家设下的热键和自动化）：插件经入口发到游戏时照谁的规矩、记成谁发的
    /// （[`Host::send_to_game`]）。插件自己的后台、页面调的、入口回头调插件的发法时是 None：不能发。
    speaker: Option<Caller>,
    /// `say`、`synthesize` 放不放行（ADR 061 第 3 期，[`gate::HostGate`]）：插件自己的后台（启动时、
    /// 设置变了、素材）那一份没有调用范围；调工具那一次的带着这一次的范围。
    gate: gate::HostGate,
}

impl DesktopHost {
    /// 凭据库里的名字：`<插件 id>:<name>`（放歌是 `music:netease`，和搬进插件以前一样）。
    fn secret_id(&self, name: &str) -> String {
        format!("{}:{name}", self.id)
    }

    pub fn for_plugin(app: &AppHandle, plugin: &Arc<dyn Plugin>) -> Arc<dyn Host> {
        Arc::new(Self {
            app: app.clone(),
            id: plugin.manifest().id.clone(),
            manifest: plugin.manifest().clone(),
            speaker: None,
            gate: gate::HostGate::background(plugin.manifest()),
        })
    }

    /// 调插件工具时的宿主：记下是谁调的（[`speaker_of`]）和这一次调用的范围。
    fn for_call(
        app: &AppHandle,
        plugin: &Arc<dyn Plugin>,
        caller: &Caller,
        scope: gate::CallScope,
    ) -> Arc<dyn Host> {
        Arc::new(Self {
            app: app.clone(),
            id: plugin.manifest().id.clone(),
            manifest: plugin.manifest().clone(),
            speaker: speaker_of(caller),
            gate: gate::HostGate::for_call(plugin.manifest(), scope),
        })
    }
}

/// 老插件 api 报的一件游戏专用的事（`<插件>.<名字>`，清单里登记过的）成为总线上的事件：在这个游戏里、来源是报它的插件
/// （ADR 057）。以前经游戏中心（`game_library::games`，ADR 069 第 4 期删了）补上“这一局”的编号；游戏库不再合成阶段和局，
/// 事件不带局（`match`），一局里的事由报它的插件自己说清楚。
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

/// 谁调了插件的工具 → 插件经入口发话时算谁在发（入口按它判前台规矩、记占用者）。页面调的不算：玩家点页面时
/// Kotone 在前台，插件不该借页面往游戏里发话。
fn speaker_of(caller: &Caller) -> Option<Caller> {
    match caller {
        // 插件的页面调的（玩家在点页面）、插件自己：不能发
        Caller::Plugin { .. } => None,
        // 她、外部 Agent、玩家设下的（自己加的、插件预设的热键，自动化程序里的 tool()）：照“替玩家发言”的规矩
        // （前台要是游戏），和热键调 game_chat.send 一样
        other => Some(other.clone()),
    }
}

impl Host for DesktopHost {
    fn plugin(&self) -> &str {
        &self.id
    }

    fn enabled(&self) -> bool {
        enabled(&settings(&self.app), &self.manifest)
    }

    fn source_enabled(&self, source: &str) -> bool {
        source_enabled(&settings(&self.app), &self.manifest, source)
    }

    fn settings(&self) -> Value {
        settings(&self.app)
            .plugins
            .get(&self.id)
            .map(|p| Value::Object(p.settings.clone()))
            .unwrap_or_else(|| json!({}))
    }

    fn data_dir(&self) -> PathBuf {
        kotone_core::settings::kotone_dir()
            .join("plugins")
            .join(&self.id)
    }

    fn spawn(&self, task: BoxFuture<'static, ()>) {
        tauri::async_runtime::spawn(task);
    }

    // 找进程、读命令行（以前只有英雄联盟用）：第 4 步 8d-2b 英雄联盟走插件桥、自己找（`kotone_plugin_lol::system`），这里不再实现
    // （老契约里是默认没有）

    fn game_event(
        &self,
        game: &str,
        kind: &str,
        source: &str,
        data: Map<String, Value>,
        game_time: Option<f64>,
    ) {
        // 只收清单 `[[events]]` 里登记过的（事件目录只有一种登记方式；插件的测试查它报的都登记了）
        if !self.manifest.declares_event(kind) {
            kotone_core::log::log(&format!(
                "插件 {} 报了没登记的游戏事件 {kind}，没收",
                self.id
            ));
            return;
        }
        let _ = source; // 来源按报它的插件记（ADR 057）
        let event = game_event_of(
            &self.id,
            game,
            kind,
            data,
            game_time,
            kotone_ai::agent::now_ms(),
        );
        if let Err(e) = kotone_core::bus::publish(event) {
            kotone_core::log::log(&format!("插件 {} 的游戏事件 {kind} 没发出去：{e}", self.id));
        }
    }

    /// 现在在玩的游戏：游戏库的状态（`kotone_core::known_games::current`：在前台的认得的游戏，没有就是最早开的那个，1c 定的）。
    /// 游戏库不再合成局，`match_id` 总是空的（ADR 069 第 4 期）。
    fn playing_game(&self) -> Option<kotone_plugin_api::Playing> {
        kotone_core::known_games::current().map(|game| kotone_plugin_api::Playing {
            game,
            match_id: String::new(),
        })
    }

    fn app_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    fn screen_text(
        &self,
        process: &str,
        region: [f64; 4],
        local_only: bool,
    ) -> BoxFuture<'static, Result<Vec<kotone_plugin_api::ScreenText>, String>> {
        screen_text_task(&self.app, &self.id, process, region, local_only)
    }

    /// 本地文字识别能不能用（ADR 043 D7：海斗三选一固定用本地识别，`ocr_engines::local_status`）。
    fn local_ocr(&self) -> kotone_plugin_api::LocalOcr {
        ocr_engines::local_status(&self.app)
    }

    /// 下载推荐的本地文字识别模型（[`download_local_ocr_task`]）。
    fn download_local_ocr(&self) -> BoxFuture<'static, Result<(), String>> {
        download_local_ocr_task(&self.app, &self.id)
    }

    fn emit(&self, event: &str, payload: Value) {
        let _ = self.app.emit(
            EVENT,
            json!({"plugin": self.id, "event": event, "payload": payload}),
        );
    }

    /// 发到游戏（ADR 041 第 3 期）：只给内置插件、插件开着、有人在调它的工具（[`DesktopHost::speaker`]）时；
    /// 交给和 `game_chat.send` 同一个入口（[`crate::foundation::game_chat::send_to_game_chat`]：前台、频道、锁、修饰键
    /// 都在那里），“停下”能停掉还没发完的几行。
    fn send_to_game(
        &self,
        text: &str,
        channel: Option<&str>,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let refusal = if !registry().iter().any(|p| p.manifest().id == self.id) {
            Some("发到游戏只给内置插件".to_string())
        } else if !enabled(&settings(&self.app), &self.manifest) {
            Some(format!(
                "「{}」插件关着（在左侧栏的「插件」里可以打开）",
                self.manifest.name
            ))
        } else if self.speaker.is_none() {
            Some("插件只能在她、外部 Agent 或热键调它的工具时发到游戏".to_string())
        } else {
            None
        };
        let app = self.app.clone();
        let session = format!("plugin:{}", self.id);
        let arguments = json!({"text": text, "channel": channel, "send": true});
        let speaker = self.speaker.clone();
        Box::pin(async move {
            if let Some(refusal) = refusal {
                return Err(refusal);
            }
            let speaker = speaker.ok_or("没有发话的人")?;
            let request = kotone_agent::body::chat_request(&arguments, true, speaker)?;
            game_chat::send_to_game_chat(&app, &session, request).await
        })
    }

    /// 推送（ADR 043 D3–D5）：只给内置插件（和 Kotone 一起编译的老表里的；走插件桥的内置插件没有推送，第 4 步 6c 删了同传搬上桥
    /// 那一期外壳替它推的过渡那一层）。开关由宿主执行：清单 `[[pushes]]` 里没有这条、玩家在插件页关了、
    /// 插件或它要的数据开关关着，都直接丢掉（`Off`）；只留这条声明过的样子、截字，再交给 `agent::post_push`（新的、更新、一样）。
    fn push(
        &self,
        push: kotone_plugin_api::Push,
    ) -> Result<kotone_plugin_api::PushOutcome, String> {
        if !builtins().any(|p| p.manifest().id == self.id) {
            return Err("推送只给内置插件".into());
        }
        let Some(spec) = self.manifest.push_spec(&push.trigger) else {
            kotone_core::log::log(&format!(
                "插件 {} 推了清单里没有的推送 {}，没收",
                self.id, push.trigger
            ));
            return Ok(kotone_plugin_api::PushOutcome::Off);
        };
        if let Some(off) = self.manifest.push_off_in(&settings(&self.app), &spec.id) {
            kotone_core::log::log(&format!("push: {} {} 没推（{off}）", self.id, push.key));
            return Ok(kotone_plugin_api::PushOutcome::Off);
        }
        let push = push.shaped(spec);
        let key = push.key.clone();
        let posted = push
            .check(&self.manifest)
            .and_then(|()| agent::post_push(&self.app, &self.id, &self.manifest.name, spec, push));
        // 没推出去的宿主记一笔（插件不用自己记日志：它们只依赖插件契约）
        if let Err(e) = &posted {
            kotone_core::log::log(&format!("push: {} {key} 没推出去：{e}", self.id));
        }
        posted
    }

    /// 推送结束了（例如三选一的卡片从屏幕上消失）：悬浮窗收起那一行，聊天里的记录留着。只认清单里有的推送。
    fn push_done(&self, trigger: &str, key: &str) {
        if self.manifest.push_spec(trigger).is_some() {
            agent::push_done(&self.app, &self.id, trigger, key);
        }
    }

    /// 这条推送现在推不推得出去：和 [`DesktopHost::push`] 收推送时同一条规则（内置插件、`push_off_in` 没有原因）。
    fn push_enabled(&self, trigger: &str) -> bool {
        builtins().any(|p| p.manifest().id == self.id)
            && self
                .manifest
                .push_off_in(&settings(&self.app), trigger)
                .is_none()
    }

    fn update_settings(&self, patch: Value) -> Result<(), String> {
        // 和玩家在界面上保存一样走一遍（通知各窗口、插件的 settings_changed）
        let id = self.id.as_str();
        settings_cmd::update_settings_from_backend(
            &self.app,
            json!({"plugins": {id: {"settings": patch}}}),
        )
        .map(|_| ())
    }

    fn can_synthesize(&self) -> bool {
        let assistant = settings(&self.app).assistant;
        crate::foundation::output::voice::effective_engine(&self.app, &assistant)
            != kotone_core::assistant::TtsEngine::System
    }

    /// 用她的声音合成 PCM：只在入口回调里（ADR 061 第 3 期，[`gate::HostGate::synthesize`]）。
    fn synthesize(&self, text: &str) -> BoxFuture<'static, Result<(Vec<f32>, u32), String>> {
        if let Err(refusal) = self.gate.synthesize() {
            return Box::pin(async move { Err(refusal) });
        }
        // 谁调了这个工具就是谁要说的（她、外部 Agent、自动化）；插件自己（页面、后台）调的算插件
        let by = self
            .speaker
            .clone()
            .unwrap_or_else(|| Caller::plugin(&self.id));
        synthesize_pcm(&self.app, text, Some(by))
    }

    /// 说一句（地基的 `say`，调用方 `Caller::Plugin{id}`；ADR 058 第 2 期以前叫 `Host::speak`）：插件关着就拒绝
    /// （ADR 061 第 3 期，[`gate::HostGate::say`]：发起时查一次，排着时插件被关掉的轮到开口前再查一次、不念）；放行的排
    /// 地基唯一的说话队列（ADR 061 第 1 期），来源记这个插件。
    fn say(&self, text: &str) -> BoxFuture<'static, Result<(), String>> {
        if let Err(refusal) = self.gate.say(&settings(&self.app)) {
            return Box::pin(async move { Err(refusal) });
        }
        let app = self.app.clone();
        let caller = Caller::plugin(&self.id);
        let text = text.to_string();
        let gate = self.gate.clone();
        Box::pin(async move {
            let still = app.clone();
            crate::foundation::output::deliver::plugin_says(&app, &caller, &text, move || {
                gate.say(&settings(&still)).err()
            })
            .await
        })
    }

    /// 标“玩家开的”（ADR 062 第 2 期，[`gate::HostGate::mark_player_started`]）。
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

    fn she_is_audible(&self) -> bool {
        assistant::she_is_audible(&self.app)
    }

    fn secret(&self, name: &str) -> Option<String> {
        use kotone_core::connection::SecretStore;
        kotone_ai::secrets::KeyringSecretStore
            .get(&self.secret_id(name))
            .ok()
            .flatten()
    }

    fn set_secret(&self, name: &str, value: &str) -> Result<(), String> {
        use kotone_core::connection::SecretStore;
        kotone_ai::secrets::KeyringSecretStore
            .set(&self.secret_id(name), value)
            .map_err(|e| e.to_string())
    }

    fn delete_secret(&self, name: &str) {
        use kotone_core::connection::SecretStore;
        let _ = kotone_ai::secrets::KeyringSecretStore.delete(&self.secret_id(name));
    }

    /// 谁都能让插件开它（玩家在插件页上点的，也可能是外部 Agent 经工具服务调了页面的工具）：玩家正看着 Kotone 时
    /// 拿到前面；不然（玩家在游戏或别的程序里）放在后面、闪任务栏，不抢前台（[`open_web_window`]）。
    fn open_web_window(&self, url: &str, title: &str) -> Result<(), String> {
        open_web_window(&self.app, &self.id, url, title)
    }

    fn web_window_open(&self) -> bool {
        web_window_is_open(&self.app, &self.id)
    }

    fn web_window_cookies(
        &self,
        url: &str,
    ) -> BoxFuture<'static, Result<Vec<(String, String)>, String>> {
        web_window_cookies(&self.app, &self.id, url)
    }

    fn close_web_window(&self) {
        close_web_window(&self.app, &self.id)
    }

    fn download(
        &self,
        url: &str,
        dest: PathBuf,
        sha256: Option<&str>,
    ) -> BoxFuture<'static, Result<(), String>> {
        download_file(url, dest, sha256)
    }
}

// ---------- 宿主服务的实现：老宿主（DesktopHost）和插件桥的新宿主（`plugins::host`）共用 ----------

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
            kotone_plugin_api::LocalOcr::Ready { .. } => return Ok(()),
            kotone_plugin_api::LocalOcr::Missing { model, .. } => model,
            kotone_plugin_api::LocalOcr::Failed { reason } => return Err(reason),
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

/// 截前台窗口（要是 `process` 的）的一块区域、识别文字：在后台线程里用低于正常的优先级跑（照 aramhex：不用最低，
/// 低配机器上会饿死）。在线识别的费用记给插件 `plugin`（ADR 067）。
pub(crate) fn screen_text_task(
    app: &AppHandle,
    plugin: &str,
    process: &str,
    region: [f64; 4],
    local_only: bool,
) -> BoxFuture<'static, Result<Vec<kotone_plugin_api::ScreenText>, String>> {
    let app = app.clone();
    let process = process.to_string();
    let by = Caller::plugin(plugin);
    Box::pin(async move {
        tauri::async_runtime::spawn_blocking(move || {
            let _priority = BelowNormalThread::enter();
            kotone_core::usage::with_source(&by, || {
                computer::screen_text(&app, &process, region, local_only)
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

/// 下载一个文件到 `dest`（给了 SHA-256 就校验），和模型下载共用“同一时间只下一个”的限制。
pub(crate) fn download_file(
    url: &str,
    dest: PathBuf,
    sha256: Option<&str>,
) -> BoxFuture<'static, Result<(), String>> {
    let url = url.to_string();
    let sha256 = sha256.map(str::to_string);
    Box::pin(async move {
        tauri::async_runtime::spawn_blocking(move || {
            let _guard = kotone_stt::download::begin_download()?;
            kotone_stt::download::download_file(&url, &dest, sha256.as_deref(), &|_, _| {})
        })
        .await
        .map_err(|e| e.to_string())?
    })
}

/// 设置保存了（运行时状态推送点，设置保存的最后一步也经过这里）：告诉每个插件，跟着设置启停的东西自己对一下。
pub fn settings_changed(app: &AppHandle) {
    for plugin in builtins() {
        plugin.settings_changed(DesktopHost::for_plugin(app, plugin));
    }
    super::host::third_party::settings_changed(app);
}

/// 玩家让她停下：每个插件停掉正在替她做的事（例如游戏语音里还没说完的话）。标着“玩家开的”的插件（音乐在放）不调它的
/// `stop` 钩子（ADR 062 第 2 期；插件桥做好以后按件取消）。
pub fn stop_all() {
    stop_all_in(registry(), gate::player_started());
}

/// “停下”的第 5 件（ADR 062 第 3 期）：插件方法跟着停——正在执行的入口回调全部取消（[`gate::entry_calls`]），插件的 `stop`
/// 钩子都调一遍（标着“玩家开的”的不调，[`stop_all`]）。返回取消了几个入口回调。
///
/// 这是插件桥（ADR 065）要接的地方，现在只有内置插件：
/// - 取消入口回调：内置插件的入口回调是进程里的 future，取消就是丢掉它（这一次调用的范围随之失效，`synthesize` 再调被拒）；
///   桥做好以后，桥给插件进程发 MCP 的取消通知（`notifications/cancelled`，带那次请求的 id），由 [`gate::EntryCalls`]
///   登记的同一份名单驱动。
/// - `stop` 钩子：内置插件是 `Plugin::stop`（现在只有游戏语音实现了：掐掉还没念完的话）；桥做好以后对每个接了桥的插件调
///   它在桥上声明的 stop 钩子，第三方插件（`host::third_party`）的在新宿主里（`host::stop_methods` 通知它们）。
pub fn stop_plugin_methods() -> usize {
    // 插件桥的新宿主管的插件（ADR 065）：取消正在进行的入口回调（算进返回的个数），给每个在跑、没标“玩家开的”插件发“停下”通知
    let bridged = super::host::stop_methods("玩家让她停下");
    bridged + stop_plugin_methods_in(gate::entry_calls(), registry(), gate::player_started())
}

/// [`stop_plugin_methods`]：`entry_calls` 里正在执行的入口回调全部取消，`plugins` 里没标着“玩家开的”的调一遍 `stop` 钩子。
/// 返回取消了几个入口回调。
pub(crate) fn stop_plugin_methods_in(
    entry_calls: &gate::EntryCalls,
    plugins: &[Arc<dyn Plugin>],
    marks: &kotone_core::stop::PlayerStarted,
) -> usize {
    let cancelled = entry_calls.cancel_all();
    stop_all_in(plugins, marks);
    cancelled
}

/// [`stop_all`]：`plugins` 里没标着“玩家开的”的，调一遍 `stop` 钩子。返回调了几个。
pub(crate) fn stop_all_in(
    plugins: &[Arc<dyn Plugin>],
    marks: &kotone_core::stop::PlayerStarted,
) -> usize {
    let mut stopped = 0;
    for plugin in plugins {
        if marks.any(&plugin.manifest().id) {
            continue;
        }
        plugin.stop();
        stopped += 1;
    }
    stopped
}

/// 启动时：每个插件开它的后台循环（循环里自己看开关）。
pub fn init(app: &AppHandle) {
    // 找游戏的代码在游戏库插件里（ADR 069 第 1 期）：先交给还在用它的旧路（控制台通道、CS2 插件找游戏目录）
    super::game_library::link_game_finders();
    for plugin in registry() {
        if let Err(error) = plugin.manifest().check_tools(&plugin.tools()) {
            kotone_core::log::log(&format!(
                "插件 {} 的工具不对：{error}",
                plugin.manifest().id
            ));
        }
        plugin.clone().start(DesktopHost::for_plugin(app, plugin));
    }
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
        &super::host::third_party::as_plugins(),
        audience,
    ));
    offers
}

/// 开着的这些插件给 `audience` 的工具（她 / 自动化）：老表里“给模型”的，走插件桥的内置插件再照清单的 `visible_to`
/// （[`super::host::builtin::Audiences`]）。
fn offers_among<'a>(
    settings: &kotone_core::settings::Settings,
    plugins: impl Iterator<Item = &'a Arc<dyn Plugin>>,
    audiences: &super::host::builtin::Audiences,
    audience: Audience,
) -> Vec<Offer> {
    plugins
        .filter(|p| enabled(settings, p.manifest()))
        .map(|p| {
            let m = p.manifest();
            Offer {
                plugin: m.id.clone(),
                name: m.name.clone(),
                text: m.agent.clone(),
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
    plugins: impl Iterator<Item = &'a Arc<dyn Plugin>>,
    audiences: &super::host::builtin::Audiences,
) -> Vec<Value> {
    plugins
        .flat_map(|p| {
            let m = p.manifest();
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
    let manifest = plugin.manifest();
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
fn tool_of(tool: &str) -> Result<(Arc<dyn Plugin>, ToolSpec), String> {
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
fn page_call(page_plugin: &str, tool: &str) -> Result<(Arc<dyn Plugin>, Caller), String> {
    let (plugin, spec) = tool_of(tool)?;
    let builtin = registry().iter().any(|p| Arc::ptr_eq(p, &plugin));
    let caller = page_caller(page_plugin, &plugin.manifest().id, builtin, &spec)?;
    Ok((plugin, caller))
}

/// 页面调这个工具算谁调的（ADR 066“页面拿到的宿主信息”）：
///
/// - 只能调**同一个插件**的、`visible_to` 里有“页面”（`Visibility::App`）的工具，别的一律拒绝；
/// - 走插件桥的插件（第三方，以后迁过来的内置插件）：记为玩家（`Caller::Player`：玩家在页面上点的），替掉 `Host::player_says`；
/// - 还没迁到插件桥的内置插件（`registry()` 里的，ADR 068 一个个迁）：照旧记为插件自己（`Caller::Plugin`）——它们的
///   `player_says`、“玩家开的”、不许借页面往游戏里发话都按这个认（[`gate`]、[`speaker_of`]），迁的时候一起换。
fn page_caller(
    page_plugin: &str,
    owner: &str,
    builtin: bool,
    spec: &ToolSpec,
) -> Result<Caller, String> {
    if page_plugin != owner {
        return Err(format!("{page_plugin} 的页面不能调 {}", spec.name));
    }
    if !spec.for_app() {
        return Err(format!("{} 不给页面用", spec.name));
    }
    Ok(if builtin {
        Caller::plugin(page_plugin)
    } else {
        Caller::Player
    })
}

/// 检查过调用方以后真的调：插件关着只回一句“关着”；入口回调能被“停下”取消。`page`：这个插件自己的页面调的（[`call_from_page`]）。
async fn run_call(
    app: &AppHandle,
    plugin: &Arc<dyn Plugin>,
    tool: &str,
    arguments: &Value,
    caller: Caller,
    players_words: bool,
    page: bool,
) -> Result<ToolResult, String> {
    let manifest = plugin.manifest();
    if !enabled(&settings(app), manifest) {
        return Ok(ToolResult::content(json!({
            "status": "disabled",
            "text": format!("「{}」插件关着（在左侧栏的「插件」里可以打开）", manifest.name),
        })));
    }
    // 这一次调用的范围：调用结束（返回或被取消）`_end` 放掉，交出去的 Host 就拿不到这一次的放行了
    let (scope, _end) = gate::CallScope::open(&manifest.id, tool, &caller);
    let scope = scope.players_turn(&caller, players_words).page_call(page);
    let entry = gate::entry_of(&manifest.id, tool).is_some();
    let call = plugin.call(host_for(app, plugin, &caller, scope), tool, arguments);
    if entry {
        // 入口回调（例如老插件表里登记的 game_voice.say 的方法）：“停下”能取消它（ADR 062 第 5 件）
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
        if bridged_adapter(&plugin).is_some_and(|p| !enabled(settings, p.manifest())) {
            return Err(None);
        }
    }
    if !uri.starts_with("ui://kotone/") && super::host::builtin::page_of(uri).is_none() {
        let owner = super::host::third_party::plugins()
            .into_iter()
            .find(|p| p.server().owns_uri(uri));
        return match owner {
            Some(p) if settings.plugin_enabled(&p.manifest().id, true) => {
                Ok(HotkeyPage::ThirdParty {
                    plugin: p.manifest().id.clone(),
                })
            }
            Some(_) => Err(None),
            None => Err(Some(format!("没有这个页面：{uri}（第三方插件删掉了？）"))),
        };
    }
    // 内置插件（还在外壳里的页面：老插件表的）
    if builtins()
        .find(|p| p.manifest().owns_uri(uri))
        .is_some_and(|p| !enabled(settings, p.manifest()))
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

/// 走插件桥的内置插件在老插件表里的样子（开关照它算）。
fn bridged_adapter(plugin: &str) -> Option<&'static Arc<dyn Plugin>> {
    super::host::builtin::adapters()
        .iter()
        .find(|p| p.manifest().id == plugin)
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
        if let Some(adapter) = bridged_adapter(&plugin).filter(|p| !enabled(settings, p.manifest()))
        {
            return Err(format!(
                "「{}」插件关着（在左侧栏的「插件」里可以打开）",
                adapter.manifest().name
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
                p.manifest().id
            ),
            None => format!("没有这个页面：{uri}"),
        });
    }
    // 内置插件还在外壳里的页面（老插件表的）
    let plugin = builtins()
        .find(|p| p.manifest().owns_uri(uri))
        .ok_or_else(|| format!("没有这个页面：{uri}"))?;
    let m = plugin.manifest();
    let page = m
        .pages
        .iter()
        .find(|p| p.uri == uri)
        .ok_or_else(|| format!("「{}」插件没有页面 {uri}", m.name))?;
    if !enabled(settings, m) {
        return Err(format!(
            "「{}」插件关着（在左侧栏的「插件」里可以打开）",
            m.name
        ));
    }
    if let Some(off) = page.needs.iter().find(|s| !source_enabled(settings, m, s)) {
        let name = m.source(off).map(|s| s.name.as_str()).unwrap_or(off);
        return Err(format!("「{}」插件的“{name}”关着，这个页面用不了", m.name));
    }
    Ok((page.title.clone(), Some(m.id.clone())))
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
    let all: Vec<Arc<dyn Plugin>> = builtins()
        .cloned()
        .chain(remote.iter().map(|p| p.clone() as Arc<dyn Plugin>))
        .collect();
    Value::Array(
        all.iter()
            .map(|p| {
                let m = p.manifest();
                let sources: Map<String, Value> = m
                    .sources
                    .iter()
                    .map(|s| (s.id.clone(), json!(source_enabled(&settings, m, &s.id))))
                    .collect();
                let mut item = json!({
                    "manifest": m,
                    "enabled": enabled(&settings, m),
                    "sources": sources,
                    "tools": p.tools().iter().map(|t| json!({
                        "name": t.name,
                        "visibility": t.visibility,
                        "page": t.page,
                        "available": tool_available(&settings, m, t),
                    })).collect::<Vec<_>>(),
                });
                if let Some(r) = remote.iter().find(|r| r.manifest().id == m.id) {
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

    /// ADR 057“怎么验收”：一局里英雄联盟插件报的“买了装备”（宿主 `DesktopHost::game_event` → [`game_event_of`]）发到总线上，
    /// 外部 Agent 的 `event.read {"types": ["lol.*"]}` 读得到（工具服务挂在同一条总线上，对外事件流是它上面的筛子）。事件名从
    /// 合并后的事件目录里找（本体的代码里不写插件登记的事件名，kotone-plugin-api 的 tests/event_boundaries.rs）。以前经游戏中心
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
        let lol = builtins().find(|p| p.manifest().id == "lol").unwrap();
        assert!(
            !lol.manifest().references.is_empty(),
            "英雄联盟的参考搬上插件桥以后还在"
        );
        for plugin in builtins() {
            let id = &plugin.manifest().id;
            assert!(
                root.join("plugins").join(id).join("plugin.toml").is_file(),
                "plugins/{id} 不在仓库里"
            );
            for reference in &plugin.manifest().references {
                assert!(
                    notices.contains(&reference.url),
                    "{id} 的参考 {} 不在 THIRD_PARTY_NOTICES.md 里",
                    reference.url
                );
            }
        }
    }

    /// 插件经入口发话（ADR 041 第 3 期）照调它的人的规矩：她、外部 Agent、玩家设下的（热键、自动化）；页面调的不能发。
    #[test]
    fn plugins_speak_for_whoever_called_their_tool() {
        assert_eq!(speaker_of(&Caller::companion()), Some(Caller::companion()));
        assert_eq!(
            speaker_of(&Caller::tool_service()),
            Some(Caller::tool_service())
        );
        assert_eq!(speaker_of(&Caller::hotkey()), Some(Caller::hotkey()));
        assert_eq!(speaker_of(&Caller::plugin("lol")), None);
        // 英雄联盟的一键喊话只给她（和热键、外部 Agent），页面调不到（8d-2b 起走插件桥：照 0.2 清单的 `visible_to` 合成）
        let shout = builtins()
            .find(|p| p.manifest().id == "lol")
            .and_then(|p| p.tools().into_iter().find(|t| t.name == "lol.shout"))
            .expect("lol.shout");
        assert!(shout.for_model() && !shout.for_app());
    }

    /// 第 4 步 3b（ADR 068）：游戏语音搬上插件桥（走插件桥的内置插件，默认关），老插件表里没有了；工具改叫 `game-voice.*`，以前的
    /// `voice_chat.*` 不再归谁（以前这个测试断言工具名照旧是 `voice_chat.*`，工具改名是这一期要做的）。
    #[test]
    fn game_voice_is_a_bridge_plugin_with_its_own_tool_names() {
        assert!(find("game-voice").is_none(), "老插件表里没有了");
        assert_eq!(
            crate::plugins::host::builtin::enabled_by_default("game-voice"),
            Some(false)
        );
        let gv = builtins()
            .find(|p| p.manifest().id == "game-voice")
            .expect("游戏语音插件（走插件桥的内置插件）");
        assert!(!gv.manifest().enabled_by_default);
        let names: Vec<String> = gv.tools().into_iter().map(|t| t.name).collect();
        assert!(
            names.iter().all(|n| n.starts_with("game-voice.")),
            "{names:?}"
        );
        assert_eq!(
            owner("game-voice.status").unwrap().manifest().id,
            "game-voice"
        );
        assert!(owner("voice_chat.say").is_none());
    }

    /// ADR 039 D2：往游戏聊天里打字归本体。语音输入插件删掉以后（ADR 056 第 2 期），`game_chat.send` 照样在她的
    /// 工具清单里（主会话也拿），也照样在工具服务里给外部 Agent（不属于哪个插件，只有一份）。
    #[test]
    fn game_chat_send_stays_without_voice_input() {
        assert!(find("voice-input").is_none(), "语音输入插件删了");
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

    /// 每个插件的每条内置推送，她的设置说明（`plugins.*`）里都写着开关：`pushes.<id> <名字>`（她照说明替玩家开关，
    /// 改了清单忘了改说明她就不知道）。插件只依赖插件契约，所以在宿主这里对所有插件一起查。
    #[test]
    fn every_push_switch_is_in_her_settings_guide() {
        let guide = kotone_core::config::foundation::FIELDS
            .iter()
            .find(|f| f.path == "plugins.*")
            .expect("设置说明里要有 plugins.*")
            .description;
        for p in registry() {
            let m = p.manifest();
            assert!(
                guide.contains(&format!("{}（{}", m.id, m.name)),
                "设置说明里没有插件 {}",
                m.id
            );
            for push in &m.pushes {
                let path = format!("pushes.{} {}", push.id, push.title);
                assert!(guide.contains(&path), "设置说明里没有 {} 的 {path}", m.id);
            }
        }
    }

    /// 第 4 步 8d-2b：老表空了（英雄联盟搬上插件桥），查的是所有内置插件（老表的和走插件桥的，[`builtins`]）。
    #[test]
    fn registry_manifests_and_tools_are_valid() {
        let mut ids = std::collections::HashSet::new();
        let mut tools = std::collections::HashSet::new();
        for p in builtins() {
            let m = p.manifest();
            assert!(ids.insert(m.id.clone()), "插件 {} 重名", m.id);
            // 老清单的工具检查只对老表里的（走插件桥的：合成的老清单不列页面，工具的结果卡片照 0.2 清单，由插件桥那一套查）
            if registry().iter().any(|old| Arc::ptr_eq(old, p)) {
                m.check_tools(&p.tools()).unwrap();
            }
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
        assert!(find("lol").is_none(), "8d-2b 起英雄联盟不在老表里");
        assert_eq!(
            owner("lol.scout").map(|p| p.manifest().id.as_str()),
            Some("lol")
        );
        // 放歌搬进了插件（ADR 038 第 4 步）；第 4 步 4a 搬上插件桥，她的工具改叫 music.player（旧名 music 不再有主）
        assert_eq!(
            owner("music.player").map(|p| p.manifest().id.as_str()),
            Some("music")
        );
        assert!(owner("music").is_none());
        assert!(owner("browser.open").is_none());
    }

    /// MCP 方案第七节第 2 条：第三方插件的工具不进工具服务（外部 Agent、`kotone.exe mcp` 看不到、调不了），
    /// 她和它自己的页面能调；它的 App 资源也不进 `resources/list`。
    #[test]
    fn third_party_tools_stay_inside_kotone() {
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
        assert_eq!(
            any_owner(&tool).map(|p| p.manifest().id.clone()).as_deref(),
            Some(id)
        );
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
        assert!(crate::plugins::host::apps::list(&s)
            .iter()
            .all(|r| !r["uri"].as_str().unwrap_or("").contains(id)));
        crate::plugins::host::third_party::remove_for_test(id);
    }

    /// 走插件桥的内置插件照清单的 `visible_to` 分开给谁（069 第 1 期审查）：只给自动化的不在她的清单、不在外部 Agent 的
    /// 列表里，她、外部 Agent 调也被拒；只给她的、只给外部 Agent 的反过来；只给页面的谁的清单里都没有。拿一个假的内置插件。
    #[test]
    fn bridge_builtins_split_tools_by_visible_to() {
        use super::super::host::builtin::{Audiences, BridgePlugin, Builtin};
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
            games: &[],
            events_in_games: false,
            references: &[],
        }];
        let audiences = Audiences::of(&builtins);
        let plugin: Arc<dyn Plugin> = Arc::new(BridgePlugin::new(&builtins[0]));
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
        assert!(page_caller(
            "fake-builtin",
            "fake-builtin",
            false,
            &page("fake-builtin.page")
        )
        .is_ok());
        assert!(page_caller(
            "fake-builtin",
            "fake-builtin",
            false,
            &page("fake-builtin.auto")
        )
        .is_err());
        // 不是走插件桥的内置插件的工具不归这里管
        assert_eq!(refused(&her, "music.play"), None);
    }

    /// ADR 066 第 1 期：页面（MCP App 的 `tools/call`）只能调同一个插件、`visible_to` 里有“页面”的工具，调了记为玩家。
    /// 拿 `hello`（0.2 清单，照第三方从 mcp.json 进来的样子接桥）：`hello.greet` 给页面；`hello.quit` 只给自动化、
    /// `hello.send_chat` 谁都不给（只给入口方法），页面调都被拒；别的插件的页面不能调它的工具。还没迁到插件桥的内置插件
    /// 照旧记为插件自己（ADR 068 迁的时候换）。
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
                assert!(tool.starts_with(&format!("{}.", plugin.manifest().id)));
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

        // 内置插件的页面：老宿主里的照旧是插件自己；第 4 步 8d-2b 英雄联盟搬上插件桥（老表空了），它的页面调工具和别的走插件桥的
        // 一样记为玩家（ADR 066，“迁的时候一起换”，[`page_caller`]）；别的插件的页面、不给页面的照样拒
        let lol_page_tool = builtins()
            .find(|p| p.manifest().id == "lol")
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
                    .map(|t| (p.manifest().id.clone(), t.name))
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
                assert_eq!(plugin.manifest().id, "game-library");
                caller
            })
        };
        for tool in [
            "game-library.games",
            "game-library.save",
            "game-library.remove",
            "game-library.icon",
            "game-library.console",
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
        for tool in ["game-library.close", "game-library.channel.next"] {
            let refused = check("game-library", tool).unwrap_err();
            assert!(refused.contains("不给页面用"), "{tool}：{refused}");
        }
        let other = check("lol", "game-library.save").unwrap_err();
        assert!(other.contains("lol 的页面不能调"), "{other}");
        let lol_page_tool = builtins()
            .find(|p| p.manifest().id == "lol")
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
        let s = kotone_core::settings::Settings::default();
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
        let s = kotone_core::settings::Settings::default();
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
        let s = kotone_core::settings::Settings::default();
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
        assert!(refused.contains("「游戏语音」插件关着"), "{refused}");
        assert_eq!(hotkey_page(&off, "ui://kotone/game-voice/home"), Err(None));
        let mut on = kotone_core::settings::Settings::default();
        on.plugins.entry("game-voice".into()).or_default().enabled = Some(true);
        assert_eq!(
            resolve_page(&on, current_uri("ui://kotone/game-voice/home")).unwrap(),
            ("游戏语音".to_string(), Some("game-voice".to_string()))
        );
        assert_eq!(
            hotkey_page(&on, " ui://kotone/game-voice/home "),
            Ok(HotkeyPage::Kotone {
                uri: "ui://game-voice/home".into(),
                title: "游戏语音".into(),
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

    /// 第 4 步 8d-2b 起英雄联盟走插件桥：拿它在老表里的样子（[`builtins`]，照 0.2 清单合成），开关的规矩不变。
    #[test]
    fn switches_follow_settings_and_manifest_defaults() {
        let lol_plugin = builtins().find(|p| p.manifest().id == "lol").unwrap();
        let lol = lol_plugin.manifest();
        let mut s = kotone_core::settings::Settings::default();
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
