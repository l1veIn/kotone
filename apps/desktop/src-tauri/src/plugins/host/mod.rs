//! 插件桥的新宿主在外壳的落脚处（ADR 065 第 2 期，“文件挪到哪”：`plugins/host/`，一个宿主，内置和第三方共用）。
//!
//! 这一期只把 `kotone_plugin::host::PluginHost` 接进外壳：启动、关闭、状态能查到（命令 [`plugin_host_list`]、
//! [`plugin_host_restart`]，状态一变发界面事件 [`STATUS_EVENT`]）、事件进事件目录、`kotone.state` 里有每个插件的状态和
//! 数据源、“停下”通知插件、诊断包里有一份。宿主服务的真实实现（[`DesktopServices`]）复用老宿主的那几样
//! （凭据库、下载、网页登录小窗、合成、她在不在出声、问玩家）。
//!
//! 第 3 期（入口回调和共享资源）：插件清单的 `[[methods]]` 经 [`methods`] 接进地基的方法挑选（`game_chat.send` 的入口
//! 在 `lib.rs` 里接 [`methods`] 和 [`EntryCallback`]，`game_voice.say`、`game_chat.read` 经 `foundation::output::methods::current`）；
//! 工具类方法经 [`call_method`] 回调（电脑操作是地基那一份：同一把输入锁、`WindowsInject`、前台；`game_chat.send` 在输入锁下
//! 回调，`game_voice.say`、`game_chat.read` 借按键那一刻才拿锁）；声明的屏幕区域经
//! [`avoid_zones`] 成为覆盖层的默认避让区。
//!
//! **内置插件**第 4 步（ADR 068 / 069）一个个迁过来：登记在 [`builtin`]（清单、怎么建服务、工具的副作用标记），编进 Kotone、
//! 在进程里跑；老插件表的那些路（她的工具清单、自动化、工具服务、插件页的卡片和开关）经 [`builtin::adapters`] 接上。第一个是
//! 游戏库（ADR 069 第 1 期），打开程序、切前台这两样宿主服务（`kotone/desktop.open`、`kotone/window.focus`）只给它们。
//!
//! 第 5 期（并掉 `kotone-remote-plugin`）：玩家在 `mcp.json` 里加的第三方插件**全部由新宿主起**（[`third_party`]，原来的
//! `remote_plugins.rs`；命令在 [`mcp_servers_cmd`]）：0.2 清单的完整走桥（事件、状态、方法、观察项），0.1 清单的只给工具、
//! 插件页提示升级，没有清单的只给工具。它们的事件（[`catalog_entries_in`]）、状态、六种状态都从这里来。
//!
//! 第 4 期（跑通）：**调试版**认环境变量 `KOTONE_DEV_PLUGINS`（[`dev`]），按里面的开发配置往新宿主里装插件（`hello`、照
//! 0.2 标准升级的 Steam 插件），开发和测试时在 Kotone 里跑通；装上以后插件页显示它们的状态（六种之一）、出错原因、“重启”。
//! 正式版不认这个变量。
//!
//! 插件的界面（ADR 066 第 1 期，“文件挪到哪”）：读插件的 MCP App 页面在 [`apps`]（原来的 `plugins/plugin_apps.rs`），
//! 在 Kotone 里显示它们的回环代理在 [`apps_proxy`]（原来的 `plugins/app_proxy.rs`；沙盒代理页 `app_sandbox.html` 不动）。
//! 页面调工具的规矩（同一个插件、`visible_to` 有“页面”、记为玩家）在 `plugins.rs` 的 `call_from_page`。
//!
//! 插件的设置（ADR 066 第 2 期）：表单、保存、`secret`、保存前测试、迁格式都在 `kotone_plugin::host::settings`；外壳只管存在哪
//! （[`DesktopServices`] 的 `plugin_settings` / `save_plugin_settings`：`config.json` 的 `plugins.<id>.settings` 和
//! `settingsVersion`；`secret` 走凭据库）和两个命令 [`plugin_settings_form`]、[`plugin_settings_save`]。表单要重新读时发
//! [`SETTINGS_EVENT`]。

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use kotone_core::bus::Tap;
use kotone_core::catalog::{Caller, CatalogEntry};
use kotone_core::output::args::AskPlayer;
use kotone_core::output::method::{Method, MethodCall, MethodCallback, MethodFailure, MethodReply};
use kotone_core::overlay::AvoidZone;
use kotone_plugin::bridge::{LocalOcr, ScreenText};
use kotone_plugin::host::settings::{SaveError, SettingsChange, SettingsForm, StoredSettings};
use kotone_plugin::host::{
    CancellationToken, HostConfig, InputPorts, Launch, PluginHost, PluginStatus, Services,
};
use kotone_plugin::sdk::BoxFuture;
use kotone_plugin::Manifest;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

/// 插件桥管的插件状态变了（载荷是 [`PluginStatus`]：`{id, name, status, reason, transport, activation, crashes, sources}`）。
pub const STATUS_EVENT: &str = "kotone://plugin-host";

/// 某个插件的设置表单要重新读（插件报了凭据失效、迁了格式；载荷是插件 id）。
pub const SETTINGS_EVENT: &str = "kotone://plugin-settings";

/// 关 Kotone 时最多等插件们关多久（每个插件先关输入、等 3 秒再强杀，一起关）。
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(5);

pub mod apps;
pub mod apps_proxy;
pub mod builtin;
pub mod dev;
pub mod mcp_servers_cmd;
pub mod third_party;

static HOST: OnceLock<PluginHost> = OnceLock::new();
static GAMES: OnceLock<Tap> = OnceLock::new();

/// 进程里那一个宿主（[`init`] 以前是 None）。
pub fn host() -> Option<&'static PluginHost> {
    HOST.get()
}

/// Kotone 自己带的、走插件桥的插件（清单 + 怎么跑）。第 4 步（ADR 068）内置插件一个个迁过来时登记在 [`builtin::BUILTINS`]。
fn builtin_plugins() -> Vec<(Manifest, Launch)> {
    builtin::launches()
}

/// 凭据库里真正的条目名：搬上桥以前就有的凭据（[`builtin::legacy_secret`]，例如网易云的 `music:netease`）照旧用那个条目
/// （ADR 072：条目名不变，升级后不用重新登录），别的就是宿主拼好的 `plugin:<插件 id>:<名字>`。
fn secret_entry_name(key: &str) -> &str {
    builtin::legacy_secret(key).unwrap_or(key)
}

fn secret_get_in(
    store: &dyn kotone_core::connection::SecretStore,
    key: &str,
) -> Result<Option<String>, String> {
    store.get(secret_entry_name(key))
}

fn secret_set_in(
    store: &dyn kotone_core::connection::SecretStore,
    key: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let entry = secret_entry_name(key);
    match value {
        Some(value) => store.set(entry, value),
        None => store.delete(entry),
    }
}

/// 外壳给宿主的服务（截图识别、合成、网页窗口这些的实现在 `plugins.rs` 的“宿主服务的实现”那一段）。
struct DesktopServices {
    app: AppHandle,
}

impl DesktopServices {
    fn settings(&self) -> kotone_core::settings::Settings {
        self.app
            .try_state::<crate::SharedState>()
            .map(|state| state.settings.read().unwrap().clone())
            .unwrap_or_default()
    }
}

/// 插件经桥读“听和看”时拿去权限表判的那一次（ADR 058“每个能力只定义一次”）：能力目录里有这一条的（地基的“听”：
/// `hearing.listen_app` / `hearing.listen_mic`，影响分级对外、副作用 `listens-to-game-audio` / `listens-to-microphone`）照目录那一条
/// 的名字、副作用、影响分级组请求，和伙伴直接调它同一份；目录里没有的（`screen.ocr`、`ocr.local`：插件桥自己的读，不在目录里）
/// 照只读。第 4 步 6c 以前一律按“只读、没有副作用”判（和目录对不上）。
pub(crate) fn read_request(capability: &str) -> kotone_core::permissions::Request<'_> {
    use kotone_core::permissions::Request;
    match crate::foundation::catalog::catalog().get(capability) {
        Some(cap) => Request::new(&cap.name, &cap.side_effects).with_effect(cap.effect),
        None => Request::named(capability, &[]).with_effect(kotone_core::catalog::Effect::Read),
    }
}

/// 新宿主问“这个插件开着没有”：玩家没动过开关时，走插件桥的内置插件照它那一行的 `enabled_by_default`
/// （[`builtin::Builtin`]，和插件页的开关同一个），别的（第三方）算开。
fn plugin_enabled_in(settings: &kotone_core::settings::Settings, plugin: &str) -> bool {
    let by_default = builtin::enabled_by_default(plugin).unwrap_or(true);
    settings.plugin_enabled(plugin, by_default)
}

/// 这几个进程的游戏里有没有设成“不允许自动化输入”的（插件替玩家输入：权限表 `game:<id>` 那一行管 `program.input`，ADR 059 第 3 期
/// 以表为准；和老原神插件自己查的一字不差，ADR 068 第 4 步 5a 挪到宿主）：进程名照游戏库认成游戏（认不出的不算，和本体一样当
/// 允许），回第一个不让的（id，名字）。
pub(crate) fn input_blocked_in(
    table: &kotone_core::permissions::ScopedTable,
    games: &[kotone_core::known_games::KnownGame],
    plugin: &str,
    processes: &[String],
) -> Option<(String, String)> {
    use kotone_core::permissions::{Decision, Request, Scope};
    let caller = Caller::plugin(plugin);
    processes.iter().find_map(|exe| {
        kotone_core::known_games::by_process(games, exe)
            .filter(|game| {
                matches!(
                    table.decide(
                        &caller,
                        &Request::program_builtin(),
                        Some(&Scope::game(&game.id))
                    ),
                    Decision::Deny { .. }
                )
            })
            .map(|game| (game.id.clone(), game.name.clone()))
    })
}

/// 将前台窗口信息组装为 `kotone/window.foreground` 的结果（不依赖 Win32 API，便于单测）。
pub(crate) fn foreground_window_result(
    info: Option<kotone_core::inject::ForegroundInfo>,
    title: impl FnOnce(u64) -> Option<String>,
) -> kotone_plugin::bridge::ForegroundWindowResult {
    let Some(fg) = info else {
        return kotone_plugin::bridge::ForegroundWindowResult::default();
    };
    let handle = fg.window.0 as u64;
    let is_kotone = fg.own_process;
    let is_desktop = !is_kotone
        && fg.process.as_deref().map_or(true, |p| {
            p.is_empty() || p.eq_ignore_ascii_case("explorer.exe")
        });
    let title = title(handle).filter(|t| !t.is_empty());
    kotone_plugin::bridge::ForegroundWindowResult {
        handle: Some(handle),
        process: fg.process,
        title,
        is_kotone,
        is_desktop,
    }
}

impl Services for DesktopServices {
    fn source_enabled(&self, plugin: &str, source: &str) -> bool {
        let by_default = host()
            .and_then(|h| h.manifest(plugin))
            .and_then(|m| {
                m.sources
                    .iter()
                    .find(|s| s.id == source)
                    .map(|s| s.enabled_by_default)
            })
            .unwrap_or(true);
        self.settings()
            .plugin_source_enabled(plugin, source, by_default)
    }

    fn plugin_enabled(&self, plugin: &str) -> bool {
        plugin_enabled_in(&self.settings(), plugin)
    }

    /// 读“听和看”照权限表判（ADR 059：插件进程这一期没有自己的一行，照表里的规矩判；[`read_request`] 照能力目录那一条组请求）。
    fn permit_read(&self, plugin: &str, capability: &str) -> Result<(), String> {
        use kotone_core::permissions::{decide, Decision};
        match decide(&Caller::plugin(plugin), &read_request(capability), None) {
            Decision::Allow => Ok(()),
            Decision::Ask { reason } | Decision::Deny { reason } => Err(reason),
        }
    }

    fn screen_text(
        &self,
        plugin: &str,
        process: &str,
        region: [f64; 4],
        local_only: bool,
    ) -> BoxFuture<Result<Vec<ScreenText>, String>> {
        let task = super::plugins::screen_text_task(&self.app, plugin, process, region, local_only);
        Box::pin(async move {
            Ok(task
                .await?
                .into_iter()
                .map(|t| ScreenText {
                    text: t.text,
                    rect: t.rect,
                })
                .collect())
        })
    }

    fn local_ocr(&self, _plugin: &str) -> LocalOcr {
        // 和老宿主同一个判断（ADR 043 D7）；两边的类型字段一样，经 JSON 换过来
        let status = crate::foundation::ocr_engines::local_status(&self.app);
        serde_json::to_value(status)
            .ok()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or(LocalOcr::Failed {
                reason: "本地文字识别的状态读不出来".into(),
            })
    }

    /// 模型、语音包共用的那一个下载名额正被占着（`kotone/ocr.download_local` 回“忙”，第 4 步 8c 评审）。
    fn model_download_busy(&self) -> bool {
        kotone_stt::download::is_active()
    }

    /// `kotone/ocr.download_local`（第 4 步 8c，只给内置插件，桥那边先拦了）：和老宿主的 `download_local_ocr` 同一份
    /// （[`super::plugins::download_local_ocr_task`]）。模型的下载不能中途取消：插件停了宿主就不等了，这一个模型照常在后台下完
    /// （和在「设置 → 模型」里点了下载一样）。
    fn download_local_ocr(
        &self,
        plugin: &str,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<(), String>> {
        let task =
            tauri::async_runtime::spawn(super::plugins::download_local_ocr_task(&self.app, plugin));
        Box::pin(async move {
            tokio::select! {
                done = task => done.map_err(|e| format!("下载任务异常：{e}"))?,
                () = cancel.cancelled() => Err("插件停了，不等了（模型照常在后台下完）".into()),
            }
        })
    }

    fn secret_get(&self, key: &str) -> Result<Option<String>, String> {
        secret_get_in(&kotone_ai::secrets::KeyringSecretStore, key)
    }

    fn secret_set(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        secret_set_in(&kotone_ai::secrets::KeyringSecretStore, key, value)
    }

    /// 插件的下载排插件自己的队（一次一个），不占模型下载的名额、不看模型下载的取消：玩家的模型下载照旧。
    fn download(
        &self,
        url: &str,
        dest: std::path::PathBuf,
        sha256: Option<&str>,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<(), String>> {
        let url = url.to_string();
        let sha256 = sha256.map(str::to_string);
        Box::pin(async move {
            tauri::async_runtime::spawn_blocking(move || {
                static QUEUE: Mutex<()> = Mutex::new(());
                let _turn = QUEUE.lock().unwrap_or_else(|p| p.into_inner());
                if cancel.is_cancelled() {
                    return Err(kotone_stt::download::cancelled_err());
                }
                kotone_stt::download::download_file_cancellable(
                    &url,
                    &dest,
                    sha256.as_deref(),
                    &|_, _| {},
                    &|| cancel.is_cancelled(),
                )
            })
            .await
            .map_err(|e| e.to_string())?
        })
    }

    /// 内置插件打开程序（游戏库打开游戏、启动器，原神插件启动 BetterGI）：和旧的 `game.launch` 同一处（Kotone 以管理员运行时
    /// 交给桌面、以玩家的普通权限打开，ADR 044 D2）。打不开时的话不提是哪儿填的路径（几个插件共用）。
    fn desktop_open(&self, _plugin: &str, command: &str) -> Result<(), String> {
        kotone_platform_windows::game_window::launch(command)
    }

    /// 内置插件（游戏语音）以管理员身份运行自己目录里的安装程序（VB-CABLE，ADR 065“内置插件要做的提权操作由宿主弹 UAC”）：
    /// 桥那边已经拦过只给内置插件、只在工具调用里、只能是插件目录里的 `.exe`。
    fn run_elevated(
        &self,
        plugin: &str,
        program: &std::path::Path,
        args: &str,
        timeout: std::time::Duration,
    ) -> Result<u32, String> {
        kotone_core::log::log(&format!(
            "插件桥：{plugin} 以管理员身份运行 {}（Windows 会弹 UAC）",
            program.display()
        ));
        kotone_platform_windows::elevation::run_program_elevated_and_wait(program, args, timeout)
    }

    /// 现在的声音合成得出 PCM 没有（系统语音合成不出：念得给玩家听，送不进游戏语音）。和老宿主的 `Host::can_synthesize` 一样。
    fn can_synthesize(&self, _plugin: &str) -> bool {
        let assistant = self.settings().assistant;
        crate::foundation::output::voice::effective_engine(&self.app, &assistant)
            != kotone_core::assistant::TtsEngine::System
    }

    /// 内置插件（游戏库）把游戏窗口切到前台：和旧的 `game.focus` 同一处（前台锁时那一下 Alt 带 Kotone 的标记，ADR 019）。
    /// 不切 Kotone 自己的窗口。
    fn window_focus(&self, _plugin: &str, window: u64) -> Result<(), String> {
        use kotone_core::tools::WindowObserver;
        let own = kotone_platform_windows::window_tools::WindowsWindowObserver
            .list_windows()
            .unwrap_or_default()
            .into_iter()
            .any(|w| w.identity.handle == window && w.identity.pid == std::process::id());
        if own {
            return Err("不切 Kotone 自己的窗口".into());
        }
        kotone_platform_windows::game_window::focus_window(window)
    }

    /// 内置插件读当前前台窗口（`kotone/window.foreground`，随时可调）：复用 `WinFocusBackend` 与现有窗口标题查询。
    fn window_foreground(&self, _plugin: &str) -> kotone_plugin::bridge::ForegroundWindowResult {
        use kotone_core::inject::FocusBackend;
        let info = kotone_platform_windows::inject::WinFocusBackend.foreground_info();
        foreground_window_result(info, kotone_platform_windows::window_tools::window_title)
    }

    /// 内置插件推送当前生效的 ASR 热词列表（`kotone/hearing.set_hotwords`，随时可调）：写入地基内存槽并返回当前引擎是否支持热词。
    fn hearing_set_hotwords(
        &self,
        _plugin: &str,
        words: Vec<String>,
    ) -> kotone_plugin::bridge::SetHotwordsResult {
        let count = kotone_core::hotwords::set(words);
        let supported = self
            .app
            .try_state::<crate::foundation::hearing::HearingManager>()
            .is_some_and(|manager| manager.hearing.supports_hotwords());
        kotone_plugin::bridge::SetHotwordsResult { supported, count }
    }

    /// 内置插件在带 `input` 副作用的工具调用里发纯净 OS 按键/粘贴聊天序列（`kotone/input.send_chat`）：不含游戏名、方法表、频道表。
    fn input_send_chat(
        &self,
        plugin: &str,
        params: kotone_plugin::bridge::SendChatSequenceParams,
        cancel: CancellationToken,
    ) -> BoxFuture<Result<kotone_plugin::bridge::SendChatSequenceResult, String>> {
        let app = self.app.clone();
        let plugin = plugin.to_string();
        Box::pin(async move {
            Ok(
                crate::foundation::game_chat::plugin_send_sequence(&app, &plugin, params, cancel)
                    .await,
            )
        })
    }

    /// 内置插件（语音输入的润色、翻译，ADR 070 第 1 期）问一次大模型：用玩家给伙伴选的那条连接（和她同一个模型、同一个 Key，
    /// [`crate::companion::companion::connection_ready`]）；没选、没 Key 回给玩家看的原因。请求体和服务商专有参数在
    /// `kotone_ai::once`。
    fn model_chat(
        &self,
        _plugin: &str,
        params: kotone_plugin::bridge::ModelChatParams,
        cancel: kotone_plugin::host::CancellationToken,
    ) -> BoxFuture<Result<String, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let settings = app
                .state::<crate::SharedState>()
                .settings
                .read()
                .unwrap()
                .clone();
            let connection = crate::companion::companion::connection_ready(&app, &settings)?;
            let messages: Vec<kotone_ai::once::Message> = params
                .messages
                .into_iter()
                .map(|m| kotone_ai::once::Message {
                    role: m.role,
                    content: m.content,
                })
                .collect();
            let body = kotone_ai::once::request_body(
                &connection,
                &messages,
                params.temperature,
                params.max_tokens,
            );
            // 插件停了、崩了：桥的取消令牌转给请求
            let stop = kotone_core::cancel::CancellationToken::default();
            let relay = stop.clone();
            let watcher = tokio::spawn(async move {
                cancel.cancelled().await;
                relay.cancel();
            });
            let result =
                kotone_ai::once::chat_once(&kotone_ai::once::client(), &connection, body, &stop)
                    .await;
            watcher.abort();
            result.map_err(|e| e.to_string())
        })
    }

    /// 副作用标了 `input` 的内置插件工具（[`builtin::types_into_games`]）：只有调它们时插件能经桥发到游戏聊天。
    fn tool_types_into_games(&self, tool: &str) -> bool {
        builtin::types_into_games(tool)
    }

    /// 副作用标了开这一路要的标记的内置插件工具（[`builtin::listens`]）：只有调它们时插件能经桥开始听。
    fn tool_listens(&self, tool: &str, source: kotone_plugin::bridge::ListenSource) -> bool {
        builtin::listens(tool, source)
    }

    /// 内置插件（语音输入的“重发”，ADR 070 第 2 期）经地基的游戏聊天入口发一句：和程序里的 `chat()` 同一个入口（发送音效也是
    /// 入口放的）。
    fn game_chat_send(
        &self,
        plugin: &str,
        params: kotone_plugin::bridge::GameChatSendParams,
        cancel: kotone_plugin::host::CancellationToken,
    ) -> BoxFuture<Result<serde_json::Value, String>> {
        let app = self.app.clone();
        let plugin = plugin.to_string();
        Box::pin(async move {
            Ok(crate::foundation::game_chat::plugin_send(&app, &plugin, params, cancel).await)
        })
    }

    /// 插件在工具调用里报的进度：有自动化在等这个插件时画到悬浮窗（[`crate::bubble::plugin_progress`]，ADR 070 第 2 期）。
    fn tool_progress(
        &self,
        plugin: &str,
        _progress: f64,
        _total: Option<f64>,
        message: Option<&str>,
    ) {
        crate::bubble::plugin_progress(&self.app, plugin, message);
    }

    fn model_status(&self, _plugin: &str) -> Result<(), String> {
        let settings = self
            .app
            .state::<crate::SharedState>()
            .settings
            .read()
            .unwrap()
            .clone();
        crate::companion::companion::connection_ready(&self.app, &settings).map(drop)
    }

    fn web_window_open(&self, plugin: &str, url: &str, title: &str) -> Result<(), String> {
        super::plugins::open_web_window(&self.app, plugin, url, title)
    }

    fn web_window_is_open(&self, plugin: &str) -> bool {
        super::plugins::web_window_is_open(&self.app, plugin)
    }

    fn web_window_cookies(
        &self,
        plugin: &str,
        url: &str,
    ) -> BoxFuture<Result<Vec<(String, String)>, String>> {
        super::plugins::web_window_cookies(&self.app, plugin, url)
    }

    fn web_window_close(&self, plugin: &str) {
        super::plugins::close_web_window(&self.app, plugin)
    }

    /// 只有入口回调里会调到（桥那边先拦了：第 3 期接入口时放开）。
    fn synthesize(&self, _plugin: &str, text: &str) -> BoxFuture<Result<(Vec<f32>, u32), String>> {
        super::plugins::synthesize_pcm(&self.app, text, None)
    }

    fn companion_audible(&self) -> bool {
        crate::companion::assistant::she_is_audible(&self.app)
    }

    /// 入口回调里借的按键、打字：权限表的同一个判断（ADR 060：插件 × `input.*` × 这个游戏；插件这一期没有自己的一行，
    /// 只看游戏范围，例如玩家禁止了这个游戏里的自动化输入）。
    fn permit_input(
        &self,
        plugin: &str,
        capability: &str,
        game: Option<&str>,
    ) -> Result<(), String> {
        use kotone_core::permissions::{decide, Decision, Request, Scope};
        let request =
            Request::named(capability, &[]).with_effect(kotone_core::catalog::Effect::Game);
        let scope = game.map(Scope::game);
        match decide(&Caller::plugin(plugin), &request, scope.as_ref()) {
            Decision::Allow => Ok(()),
            Decision::Ask { reason } | Decision::Deny { reason } => Err(reason),
        }
    }

    /// 这几个进程的游戏让不让这个插件替玩家输入（`kotone/game_input.allowed`，第 4 步 5a：原神插件启动 BetterGI 之前查）：
    /// 照这一刻的权限表和游戏库（[`input_blocked_in`]）。
    fn game_input_blocked(
        &self,
        plugin: &str,
        processes: &[String],
    ) -> Result<Option<(String, String)>, String> {
        let games = kotone_core::known_games::games_or_library();
        Ok(input_blocked_in(
            &kotone_core::permissions::store::table(),
            &games,
            plugin,
            processes,
        ))
    }

    /// 麦克风在不在用：说话队列记着的“正在收音”（玩家按着呼叫键、说话键，通话里，自动化在听）。
    fn microphone_in_use(&self) -> bool {
        crate::foundation::output::speech_runtime(&self.app).is_some_and(|s| s.player_talking())
    }

    /// 听（第 4 步 6a，`kotone/listen.start`；宿主放行以后）：地基的“听”录这几个程序 / 麦克风、切句、识别，一句一句交回来。
    fn listen_start(
        &self,
        plugin: &str,
        request: kotone_plugin::host::ListenRequest,
        sink: kotone_plugin::host::HeardSink,
    ) -> Result<kotone_plugin::host::ListenInfo, String> {
        crate::foundation::hearing::plugin_listen::start(&self.app, plugin, request, sink)
    }

    /// 开始前识别用不用得了（第 4 步 6c，`kotone/listen.status`）：和开始听同一条规则挑。
    fn listen_status(&self, _plugin: &str) -> Result<(String, bool), String> {
        crate::foundation::hearing::plugin_listen::status(&self.app)
    }

    /// 不听这一路了（插件停的；插件停了、崩了、被关了宿主替它停）：录音停掉，不留。
    fn listen_stop(&self, plugin: &str, session: &str) {
        crate::foundation::hearing::plugin_listen::stop(&self.app, plugin, session);
    }

    /// 第三方插件能不能问玩家（`elicitation/create` → 问玩家，第一档，ADR 067）：玩家在这个插件的弹窗里点过“好”（权限表
    /// “插件带的自动化”那一行）。
    fn third_party_may_ask_player(&self, plugin: &str) -> bool {
        crate::automation::grants::first_tier_on(plugin)
    }
    /// 问玩家（ADR 061 的 `ask_player`，来源“插件 · id”）：和自动化问的同一张卡片；玩家在通话里时也念出来。
    /// `cancel`：插件停了、崩了、玩家按了“停下”，卡片收掉。
    fn ask_player(
        &self,
        plugin: &str,
        ask: AskPlayer,
        cancel: CancellationToken,
    ) -> BoxFuture<Option<String>> {
        let app = self.app.clone();
        let caller = Caller::plugin(plugin);
        let source = crate::foundation::output::deliver::source_of(&caller);
        Box::pin(async move {
            let speak = crate::companion::call::active();
            crate::foundation::output::ask_player::ask(
                &app,
                &ask,
                &caller,
                &source,
                speak,
                move || cancel.is_cancelled(),
            )
            .await
        })
    }

    fn player_started(&self, plugin: &str) -> bool {
        super::gate::player_started().any(plugin)
    }

    /// 去掉“玩家开的”（插件经 `kotone/player_started.clear` 去掉的；`key` 是 None：插件停了、崩了，它的都去掉）。标上不走这里：
    /// 插件在工具结果里声明，`builtin::call_on` 照那一次调用的来历认。
    fn player_started_clear(&self, plugin: &str, key: Option<&str>) {
        let marks = super::gate::player_started();
        match key {
            Some(key) => {
                marks.clear(plugin, key);
            }
            None => {
                marks.clear_owner(plugin);
            }
        }
    }

    fn status_changed(&self, status: &PluginStatus) {
        let _ = self.app.emit(STATUS_EVENT, status);
        // 插件的状态 / 数据源变了：写进状态表的 kotone 命名空间（ADR 075 第 3 期）
        crate::foundation::catalog::live_changed();
        // 插件装上、连上、重启（升级以后）：它带的自动化重新读一遍（ADR 067 第 2 期）
        crate::automation::bundled::refresh_soon(&self.app);
    }

    /// `config.json` 的 `plugins.<id>.settings` 和 `settingsVersion`（ADR 066 第 2 期）。
    fn plugin_settings(&self, plugin: &str) -> StoredSettings {
        stored_settings(&self.settings(), plugin)
    }

    /// 整份换掉 `plugins.<id>.settings`（`secret` 永远不在里面，宿主已经剔掉），写进 `config.json`，通知各窗口。
    fn save_plugin_settings(&self, plugin: &str, stored: &StoredSettings) -> Result<(), String> {
        let state = self
            .app
            .try_state::<crate::SharedState>()
            .ok_or("设置还没读进来")?;
        let updated = state.settings_repository.update(|next| {
            store_settings(next, plugin, stored);
            Ok(())
        })?;
        let _ = self.app.emit("kotone://settings-changed", &updated);
        Ok(())
    }

    fn settings_changed(&self, plugin: &str) {
        let _ = self.app.emit(SETTINGS_EVENT, plugin);
    }
}

/// 设置里存着的一个插件的设置（[`Services::plugin_settings`]）。
fn stored_settings(settings: &kotone_core::settings::Settings, plugin: &str) -> StoredSettings {
    settings
        .plugins
        .get(plugin)
        .map(|p| StoredSettings {
            version: p.settings_version,
            values: p.settings.clone(),
        })
        .unwrap_or_default()
}

/// 把一个插件的设置写回设置（[`Services::save_plugin_settings`]）。
fn store_settings(
    settings: &mut kotone_core::settings::Settings,
    plugin: &str,
    stored: &StoredSettings,
) {
    let entry = settings.plugins.entry(plugin.to_string()).or_default();
    entry.settings = stored.values.clone();
    entry.settings_version = stored.version;
}

/// 启动时：建宿主、装上内置的（[`builtin`]，现在是游戏库），起一直开着的，开始看游戏事件。要在事件总线装好以后调（`foundation::bus::start`）。
pub fn init(app: &AppHandle) {
    let mut config = HostConfig::new(
        kotone_core::settings::kotone_dir(),
        app.package_info().version.to_string(),
    );
    // 插件写的状态进进程里那一张地基共享状态表（ADR 075 第 2 期）：`state.get` / `state.schema` 读的就是它
    config.state = kotone_core::state::global().clone();
    let services = Arc::new(DesktopServices { app: app.clone() });
    let plugin_host = PluginHost::with_runtime(
        config,
        services,
        kotone_core::bus::shared(),
        tauri::async_runtime::handle().inner().clone(),
    );
    let mut added = false;
    // 内置的；调试版再加开发配置里的（正式版 `dev::from_env` 永远是空的）
    for (manifest, launch) in builtin_plugins().into_iter().chain(dev::from_env()) {
        let id = manifest.id.clone();
        let kind = if launch.builtin() {
            "内置插件"
        } else {
            "开发配置里的插件"
        };
        match plugin_host.add(manifest, launch) {
            Ok(()) => added = true,
            Err(why) => kotone_core::log::log(&format!("插件桥：{kind} {id} 没装上：{why}")),
        }
    }
    // 内置插件自带的自动化（编进 Kotone 的，ADR 069 第 3 期）：交给宿主，读法和插件文件夹里的一样（`automation/bundled.rs`）
    for (id, files) in builtin::automations() {
        if let Err(why) = plugin_host.embed_automations(&id, files) {
            kotone_core::log::log(&format!("插件桥：内置插件 {id} 自带的自动化没交上：{why}"));
        }
    }
    // 内置插件带来的技能（锚点原则 5）：开着的插件的 `skills/` 进她的上下文（名字和一句说明，要用时读全文）
    let skills_app = app.clone();
    kotone_agent::plugin_skills::set_provider(move || {
        let settings = skills_app
            .state::<crate::SharedState>()
            .settings
            .read()
            .unwrap()
            .clone();
        builtin::skills(&settings)
    });
    // 入口回调借的电脑操作：地基那一份（同一把输入锁、唯一一处发键、前台）
    plugin_host.set_input(InputPorts {
        lock: crate::foundation::game_chat::input_lock(app),
        inject: Arc::new(crate::foundation::computer::session::WindowsInject),
        foreground: Arc::new(|| {
            use kotone_core::inject::FocusBackend;
            kotone_platform_windows::inject::WinFocusBackend.foreground_info()
        }),
        // ADR 032 的发送窗口：发游戏聊天的回调按键、打字时挡住玩家的按下（和按键发法同一个）
        send_window: Arc::new(|| Box::new(kotone_platform_windows::input_gate::SendWindow::open())),
    });
    if HOST.set(plugin_host).is_err() {
        return;
    }
    if added {
        // 新插件的事件进事件目录（总线发之前）
        crate::foundation::bus::refresh_catalog(app);
    }
    // 第三方插件（ADR 065 第 5 期）：读 KOTONE_HOME/mcp.json，在新宿主里登记；开着、还不知道有哪些工具的去连
    third_party::init(app);
    // 插件带的自动化（ADR 067 第 2 期）：装着的插件的 automations/*.luau 记成实例——启动时由 setup 在这之后同步交一次（`lib.rs`，
    // 第 4 步 10b：要在热键升级以前做完），插件起来、状态变了再交（[`Bridge`] 的状态回调）
    tauri::async_runtime::spawn(async {
        if let Some(host) = host() {
            // 先接上游戏事件，再按地基记着的“现在在玩什么”补一遍等游戏的插件
            let tap = host
                .start(|| {
                    kotone_core::catalog::state::board()
                        .playing()
                        .into_iter()
                        .map(|p| p.game)
                        .collect()
                })
                .await;
            let _ = GAMES.set(tap);
        }
    });
}

/// Kotone 要关了：插件们先关输入，等一会儿再强杀。
pub fn shutdown() {
    let Some(host) = host() else {
        return;
    };
    if host.ids().is_empty() {
        return;
    }
    tauri::async_runtime::block_on(async {
        let _ = tokio::time::timeout(SHUTDOWN_LIMIT, host.shutdown()).await;
    });
}

/// 插件登记的一件事现在为什么不会发生（照旧插件表的 `needs_off`）：插件关着，或者这件事要的数据开关（`needs`，照清单的默认）
/// 有一个关着——“「英雄联盟」插件关着”“「英雄联盟」插件的“读客户端数据”关着”。都开着是 None。第 4 步 8d-2b 审查：以前
/// 只标插件关着，数据开关关着的（英雄联盟的 `client`、CS2 的 `gsi`）当成会发生。
pub(crate) fn event_off(
    manifest: &kotone_plugin::Manifest,
    plugin_on: bool,
    settings: &kotone_core::settings::Settings,
    needs: &[String],
) -> Option<String> {
    let name = &manifest.name;
    if !plugin_on {
        return Some(format!("「{name}」插件关着"));
    }
    needs.iter().find_map(|need| {
        let source = manifest.sources.iter().find(|s| &s.id == need);
        let by_default = source.map_or(true, |s| s.enabled_by_default);
        (!settings.plugin_source_enabled(&manifest.id, need, by_default)).then(|| {
            let label = source.map_or(need.as_str(), |s| s.name.as_str());
            format!("「{name}」插件的“{label}”关着")
        })
    })
}

/// 插件桥的宿主里的插件登记的事件（事件目录合它们，`foundation::bus::event_catalog_in`）：插件关着、要的数据开关关着的还在
/// （保存校验认得、旧的自动化不报废），标着现在为什么不会发生（[`event_off`]）。
pub(crate) fn catalog_entries_in(
    host: &PluginHost,
    settings: &kotone_core::settings::Settings,
) -> Vec<CatalogEntry> {
    let mut manifests: std::collections::HashMap<String, Option<kotone_plugin::Manifest>> =
        std::collections::HashMap::new();
    let mut entries: Vec<CatalogEntry> = host
        .catalog_entries()
        .into_iter()
        .map(|mut entry| {
            let plugin_on = settings.plugin_enabled(&entry.adapter, true);
            let manifest = manifests
                .entry(entry.adapter.clone())
                .or_insert_with(|| host.manifest(&entry.adapter));
            entry.off = match manifest {
                Some(manifest) => event_off(manifest, plugin_on, settings, &entry.spec.needs),
                // 没有清单（不会发生）：只看插件开关
                None => (!plugin_on).then(|| format!("「{}」插件关着", entry.adapter)),
            };
            // 不按游戏启动的插件也挂在清单写的 `games` 上（第 4 步 9e-1 起清单的可选字段，宿主的 `catalog_entries` 已经照它挂；
            // 以前是外壳内置表里只给英雄联盟开的 `events_in_games`）
            entry
        })
        .collect();
    // 0.1 清单的第三方插件登记的事件：照样在目录里（已存的自动化不报“没有这种事件”），标着要升级、不会发生
    entries.extend(third_party::legacy_catalog_entries());
    entries
}

/// `kotone.state` 的 `plugins`。
pub fn kotone_state() -> Value {
    host().map_or_else(|| json!([]), PluginHost::kotone_state)
}

/// 新宿主里的插件现在登记着的方法（地基的方法登记合它们；插件停了、出错了、被关了就没有）。只放对局中和没写场景的：选人阶段
/// 在 ADR 068 迁英雄联盟以前只认老的客户端发法，不让新宿主的方法挤掉它（065 第 3 期审查）。
///
/// **第三方插件（新宿主里不是 Kotone 自己带的）登记的方法**照玩家给它开的第二档放（ADR 067 第 3 期，[`third_party_method_open`]）：
/// 入口方法会在输入锁下按键、打字、用她的声音说话。
pub fn methods() -> Vec<Method> {
    host().map(methods_in).unwrap_or_default()
}

/// 第三方插件登记的这个入口方法进不进方法表（ADR 067 第 3 期，最保守的接法，**待玩家定**）：单独一个开关“接管这个游戏怎么发
/// 聊天 / 说到游戏语音”（权限表那一行的 `methods`，默认关），不跟第二档绑——打开以后这个游戏里谁（她、你写的自动化）发聊天、
/// 读聊天（`game_chat.read`）、说到游戏语音都经过它。没在弹窗里点过“好”的、别的入口一律不进。
pub fn third_party_method_open(
    table: &kotone_core::permissions::Table,
    plugin: &str,
    entry: &str,
) -> bool {
    let Some(row) = table.plugin_automations.get(plugin) else {
        return false;
    };
    (entry.starts_with("game_chat.") || entry.starts_with("game_voice."))
        && row.accepted
        && row.methods
}

/// [`methods`] 看的是哪个宿主（测试给自己建的）。第三方插件的方法照这一刻的权限表筛（[`third_party_method_open`]）。
pub(crate) fn methods_in(host: &PluginHost) -> Vec<Method> {
    methods_with(host, &kotone_core::permissions::store::table())
}

/// [`methods_in`]，照给的这张权限表筛（测试）。
pub(crate) fn methods_with(
    host: &PluginHost,
    table: &kotone_core::permissions::Table,
) -> Vec<Method> {
    live_only(host.methods())
        .into_iter()
        .filter(|m| {
            let plugin = match &m.source {
                kotone_core::output::method::Source::Plugin(id) => id.as_str(),
                _ => return true,
            };
            host.transport(plugin) == Some("in_process")
                || third_party_method_open(table, plugin, m.entry.as_str())
        })
        .collect()
}

/// [`methods`] 的筛法：不放选人阶段方法（游戏插件不再声明选人客户端发聊天方法）。
fn live_only(methods: Vec<Method>) -> Vec<Method> {
    methods
        .into_iter()
        .filter(|m| m.scene != Some(kotone_core::output::method::Scene::ChampSelect))
        .collect()
}

/// 识别时的热词从插件来（ADR 069 第 2 期下半，插件标准 `[hotwords]`）：“听”要会话配置时按现在在玩的游戏问开着的插件。
/// 只问 Kotone 自己带的插件（第三方插件给热词要不要、怎么给玩家开，**待玩家定**，先不问）。识别可能在任何线程上要，这里另起
/// 一个线程等插件桥，最多等 [`HOTWORDS_WAIT`]（各插件一起问，每个最多 1 秒），等不到就当没有热词。
///
/// 游戏库没在跑（关了、崩了、还没起来）时照旧有热词：游戏库关着时的数据退路，读游戏库的数据，游戏是前台认得的那个
/// （**锚点第 68 行与原则 6 的取舍待玩家定，进度日志 1c**；定之前取“玩家看到的不变”）。
pub fn install_hotwords() {
    kotone_core::hotwords::install(move |game| {
        if !kotone_core::known_games::library_running() {
            return crate::plugins::game_library::library::fallback_hotwords(&fallback_game());
        }
        let Some(host) = host() else {
            return Vec::new();
        };
        let game = game.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let words = tauri::async_runtime::block_on(
                host.hotwords(&game, |id| host.builtin(id) == Some(true)),
            );
            let _ = tx.send(words);
        });
        rx.recv_timeout(HOTWORDS_WAIT).unwrap_or_default()
    });
}

/// 识别要热词时最多等插件桥多久：各插件一起问，每个最多 [`kotone_plugin::host::HOTWORDS_TIMEOUT`]，加一点起线程的余量。
const HOTWORDS_WAIT: std::time::Duration =
    kotone_plugin::host::HOTWORDS_TIMEOUT.saturating_add(std::time::Duration::from_millis(200));

/// 游戏库没在跑时热词按哪个游戏：前台认得的游戏（游戏库关着时的数据退路，待玩家定），没有是“没对上游戏时”那一份。ADR 069
/// 第 4 期以前前台不是游戏时退到设置里选中的游戏（删了）。
fn fallback_game() -> String {
    use kotone_core::inject::FocusBackend;
    let games = kotone_core::known_games::games_or_library();
    let front = kotone_platform_windows::inject::WinFocusBackend
        .foreground_process_name()
        .and_then(|process| {
            kotone_core::known_games::by_process(&games, &process).map(|g| g.id.clone())
        });
    front.unwrap_or_else(|| kotone_core::hotwords::ANY_GAME.to_string())
}

/// 新宿主里的插件声明的默认避让区（覆盖层合它们，ADR 074）。
pub fn avoid_zones() -> Vec<(Option<String>, AvoidZone)> {
    host().map(PluginHost::avoid_zones).unwrap_or_default()
}

/// 这个插件在不在新宿主里（入口挑中它的方法时走 [`call_method`]，不走老宿主）。
pub fn hosts(plugin: &str) -> bool {
    host().is_some_and(|h| h.manifest(plugin).is_some())
}

/// 入口回调（ADR 065）：回调插件的工具方法（`game_chat.send` 先拿输入锁、3 秒硬上限；`game_voice.say`、`game_chat.read` 借按键
/// 那一刻才拿锁、按工具时限）。
pub async fn call_method(call: MethodCall) -> Result<MethodReply, MethodFailure> {
    match host() {
        Some(host) => host.call_method(call).await,
        None => Err(MethodFailure::NotRunning("插件桥还没起来".into())),
    }
}

/// `game_chat.send` 的入口（`GameChat`，在阻塞线程里跑）挑中插件的工具方法时回调它。
pub struct EntryCallback {
    /// 回调哪个宿主（None = 进程里那一个，[`host`]；测试给自己建的）。
    host: Option<PluginHost>,
}

impl EntryCallback {
    /// 回调进程里那一个宿主（`lib.rs` 接 `game_chat.send` 的入口用这个）。
    pub fn global() -> Self {
        Self { host: None }
    }

    /// 回调指定的宿主（测试）。
    #[cfg(test)]
    fn for_host(host: PluginHost) -> Self {
        Self { host: Some(host) }
    }
}

impl MethodCallback for EntryCallback {
    /// 调用方可能是任何线程（入口的阻塞线程、自动化程序的线程）：交给运行时去跑，这边阻塞着等回执。
    fn call(&self, call: MethodCall) -> Result<MethodReply, MethodFailure> {
        let (tx, rx) = std::sync::mpsc::channel();
        let host = self.host.clone();
        tauri::async_runtime::spawn(async move {
            let reply = match host {
                Some(host) => host.call_method(call).await,
                None => call_method(call).await,
            };
            let _ = tx.send(reply);
        });
        rx.recv()
            .unwrap_or_else(|_| Err(MethodFailure::Failed("插件桥的回调中途没了".into())))
    }
}

/// 诊断包里的一份（没有插件时是 None，诊断包里就不加这个文件）：照诊断包的时间窗（`since_unix_secs` 以后的日志），
/// 每个字符串里的用户目录换成 `%USERPROFILE%`（和 `kotone.log` 一样，`diagnostics::redact_home`）。
pub fn diagnostics(since_unix_secs: Option<u64>) -> Option<Value> {
    let host = host()?;
    if host.ids().is_empty() {
        return None;
    }
    let mut value = host.diagnostics(since_unix_secs.map(|s| s.saturating_mul(1000)));
    redact_strings(&mut value);
    Some(value)
}

/// 每个字符串过一遍 `redact_home`。
fn redact_strings(value: &mut Value) {
    match value {
        Value::String(text) => *text = crate::foundation::diagnostics::redact_home(text),
        Value::Array(items) => items.iter_mut().for_each(redact_strings),
        Value::Object(map) => map.values_mut().for_each(redact_strings),
        _ => {}
    }
}

/// 插件桥管的插件和它们的状态（插件页用；正式版里现在是空的，调试版装了开发配置里的插件时有）。
#[tauri::command]
pub fn plugin_host_list() -> Vec<PluginStatus> {
    host().map(PluginHost::statuses).unwrap_or_default()
}

/// 玩家在插件页上点了“重启”（出错了的插件不会自己重启）。
#[tauri::command]
pub async fn plugin_host_restart(id: String) -> Result<PluginStatus, String> {
    let host = host().ok_or("插件桥还没起来")?;
    let restarted = host.restart(&id).await;
    let status = host.status(&id).ok_or_else(|| format!("没有插件 {id}"))?;
    restarted.map(|()| status)
}

/// 插件页的设置表单（ADR 066 第 2 期）：新宿主里的插件、清单里有 `[[settings.fields]]` 的才有；别的（还在老宿主里的内置插件、
/// 只给工具的第三方插件）是 null，插件页照旧。
#[tauri::command]
pub fn plugin_settings_form(id: String) -> Option<SettingsForm> {
    host()?.settings_form(&id)
}

/// 玩家在插件页存设置：只写改了的（`values` 里 null = 恢复默认，`secrets` 里 null = 清掉）。保存前测试不过、值不对、必填没填
/// 都什么也不存，回 `{kind, message}`。
#[tauri::command]
pub async fn plugin_settings_save(
    id: String,
    change: SettingsChange,
) -> Result<SettingsForm, SaveError> {
    let host = host().ok_or_else(|| SaveError::NoSettings {
        message: "插件桥还没起来".into(),
    })?;
    host.save_settings(&id, change).await
}

/// 调试版：调新宿主里一个插件的工具（真机脚本 `scripts/manual-e2e/plugin_host_real.py` 用，ADR 065 第 4 期）。新宿主的工具
/// 还没进能力目录：内置的（[`builtin`]）经老插件表那条路给伙伴、自动化、外部 Agent，开发配置里的（[`dev`]）谁都调不到，这个命令
/// 只给开发时验收。正式版一律回错误。
#[tauri::command]
pub async fn plugin_host_call_dev(tool: String, arguments: Option<Value>) -> Result<Value, String> {
    #[cfg(debug_assertions)]
    {
        let host = host().ok_or("插件桥还没起来")?;
        let outcome = host
            .call_tool(&tool, arguments.unwrap_or_else(|| json!({})))
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "isError": outcome.is_error,
            "text": outcome.text,
            "structured": outcome.structured,
        }))
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (tool, arguments);
        Err("正式版没有这个命令".into())
    }
}

#[cfg(test)]
mod music_marks_tests;
#[cfg(test)]
pub(crate) mod stop_fakes;

#[cfg(test)]
mod tests {
    /// 事件目录跟着开关标“不会发生”（第 4 步 8d-2b 审查，从删掉的旧插件表那条 `the_host_catalog_follows_the_plugin_switches`
    /// 搬回外壳）：宿主里的（[`catalog_entries_in`]）和不经宿主的（`automation::bundled::bridge_events`）一样——全开着时不标；
    /// 插件关着标“「英雄联盟」插件关着”；插件开着、它要的数据开关关着标那个开关（英雄联盟的 `client`、CS2 的 `gsi`），不要那个
    /// 开关的事不标；只有本体的目录一种 `lol.*` 都不认得。事件名都从两个插件的清单里取，本体源码里不写插件的事件名
    /// （`kotone-core` 的 `event_boundaries`）。
    #[test]
    fn the_host_catalog_follows_the_plugin_switches() {
        use kotone_core::catalog::EventCatalog;
        use kotone_core::settings::Settings;
        let host = crate::automation::bundled::tests::builtin_host();
        let both = |s: &Settings| {
            [
                crate::automation::bundled::tests::events(host, s),
                crate::automation::bundled::bridge_events(s),
            ]
        };
        let off = |catalog: &EventCatalog, kind: &str| {
            catalog
                .get(kind)
                .unwrap_or_else(|| panic!("{kind} 不在目录里"))
                .off
                .clone()
        };
        let lol = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
        let cs2 = kotone_plugin::Manifest::from_toml(kotone_plugin_cs2::MANIFEST).unwrap();
        // 清单里要某个数据开关的事；每种至少一个，免得下面的断言空转
        let needing = |m: &kotone_plugin::Manifest, source: &str| -> Vec<String> {
            let names: Vec<String> = m
                .events
                .iter()
                .filter(|e| e.needs.iter().any(|n| n == source))
                .map(|e| e.name.clone())
                .collect();
            assert!(!names.is_empty(), "{} 的清单里没有要 {source} 的事", m.id);
            names
        };
        let lol_client = needing(&lol, "client");
        let cs2_gsi = needing(&cs2, "gsi");

        for catalog in both(&Settings::default()) {
            for event in &lol.events {
                let entry = catalog.get(&event.name).unwrap();
                assert_eq!(entry.adapter, "lol");
                // 和旧插件表一样挂在 lol 上（0.2 清单 `activation = "always"`；8d-2b 审查发现丢了，8d-3 由外壳内置表的
                // `events_in_games` 补回，9e-1 起照清单可选的 `games`）
                assert_eq!(entry.games, ["lol"], "{}", event.name);
                assert_eq!(entry.off, None, "{}", event.name);
            }
            for event in &cs2.events {
                assert_eq!(off(&catalog, &event.name), None, "{}", event.name);
            }
        }

        let mut closed = Settings::default();
        closed.plugins.entry("lol".into()).or_default().enabled = Some(false);
        for catalog in both(&closed) {
            assert!(catalog.knows("lol.*"));
            for event in &lol.events {
                assert_eq!(
                    off(&catalog, &event.name).as_deref(),
                    Some("「英雄联盟」插件关着"),
                    "{}",
                    event.name
                );
            }
        }

        let mut no_source = Settings::default();
        for (plugin, source) in [("lol", "client"), ("cs2", "gsi")] {
            no_source
                .plugins
                .entry(plugin.into())
                .or_default()
                .sources
                .insert(source.into(), false);
        }
        for catalog in both(&no_source) {
            for name in &lol_client {
                assert_eq!(
                    off(&catalog, name).as_deref(),
                    Some("「英雄联盟」插件的“读客户端数据”关着"),
                    "{name}"
                );
            }
            for name in &cs2_gsi {
                assert_eq!(
                    off(&catalog, name).as_deref(),
                    Some("「CS2」插件的“收 CS2 的数据”关着"),
                    "{name}"
                );
            }
            // 不要 client 的事（清单里 needs 空的）照常
            for event in lol.events.iter().filter(|e| e.needs.is_empty()) {
                assert_eq!(off(&catalog, &event.name), None, "{}", event.name);
            }
        }

        // 挂游戏照清单（第 4 步 9e-1：0.2 清单可选的 `games` 加上 `on_game`；以前是外壳内置表里只给英雄联盟开的
        // `events_in_games`）：英雄联盟挂 lol（和 8d-3 一样）；原神挂 genshin、CS2 挂 cs2（以前两个都不挂：都是一直开着、不按游戏
        // 启动的，8d-3 的说明以为 CS2 按游戏启动）。两份目录一样，别的插件的游戏不混进来
        let genshin = kotone_plugin::Manifest::from_toml(kotone_plugin_genshin::MANIFEST).unwrap();
        let [mine, bridged] = both(&Settings::default());
        for manifest in [&lol, &genshin, &cs2] {
            assert_eq!(manifest.all_games(), std::slice::from_ref(&manifest.id));
            assert!(!manifest.events.is_empty());
            for event in &manifest.events {
                assert_eq!(
                    mine.get(&event.name).unwrap().games,
                    manifest.all_games(),
                    "{}",
                    event.name
                );
                assert_eq!(
                    bridged.get(&event.name).unwrap().games,
                    manifest.all_games(),
                    "{}",
                    event.name
                );
            }
        }

        // 只有本体的目录（没有英雄联盟插件）：一种 lol.* 都不认得
        let generic = EventCatalog::generic();
        assert!(!generic.knows("lol.*"));
        for event in &lol.events {
            assert!(!generic.knows(&event.name), "{}", event.name);
        }
    }

    /// 第 4 步 6c（ADR 058“四个出口权限判断结果一致”）：地基的“听”同一个能力，伙伴直接调和插件经桥调（[`read_request`] 照目录
    /// 组的请求），在正常、全部允许、只读三种模式下结论一样——正常、全部允许直接做，只读拒（“当前是只读模式”）。请求的副作用、
    /// 影响分级就是目录那一条的；目录里没有的（插件桥自己的读）照只读，只读模式下照样能读。
    #[test]
    fn listening_decides_the_same_for_her_and_for_a_plugin() {
        use kotone_core::catalog::Effect;
        use kotone_core::listen_app::{LISTEN_APP, LISTEN_MIC};
        use kotone_core::permissions::{Decision, Mode, Policy, Table};
        let deny = Decision::Deny {
            reason: "当前是只读模式".into(),
        };
        let cases = [
            (LISTEN_APP, Mode::Default, Decision::Allow),
            (LISTEN_APP, Mode::AllowAll, Decision::Allow),
            (LISTEN_APP, Mode::ReadOnly, deny.clone()),
            (LISTEN_MIC, Mode::Default, Decision::Allow),
            (LISTEN_MIC, Mode::AllowAll, Decision::Allow),
            (LISTEN_MIC, Mode::ReadOnly, deny.clone()),
            ("screen.ocr", Mode::ReadOnly, Decision::Allow),
            ("ocr.local", Mode::Default, Decision::Allow),
        ];
        for (capability, mode, expected) in cases {
            let table = Table::with_companion(Policy {
                mode,
                ..Default::default()
            });
            let request = read_request(capability);
            for caller in [Caller::companion(), Caller::plugin("interpreter")] {
                assert_eq!(
                    table.decide(&caller, &request),
                    expected,
                    "{capability} {mode:?} {caller:?}"
                );
            }
        }
        let app = read_request(LISTEN_APP);
        assert_eq!(app.side_effects, ["listens-to-game-audio"]);
        assert_eq!(app.effect(), Effect::External);
        let mic = read_request(LISTEN_MIC);
        assert_eq!(mic.side_effects, ["listens-to-microphone"]);
        assert_eq!(mic.effect(), Effect::External);
        assert_eq!(read_request("screen.ocr").effect(), Effect::Read);
    }

    use super::*;

    /// `kotone/game_input.allowed`（第 4 步 5a）：“允许自动化输入”关着时不让、带上这个游戏；开着、游戏库认不出这几个进程时照常。
    /// 原样从原神插件的 `launch.rs` 挪来（`automation_input_follows_the_permission_table_row_of_genshin`，断言一条不少：插件搬上
    /// 插件桥以后不能读权限表，改由宿主照同一张表判）。
    #[test]
    fn game_input_follows_the_permission_table_row_of_the_game() {
        use kotone_core::known_games::KnownGame;
        // 照权限表（ADR 059 第 3 期以表为准）；游戏是游戏库认得的（ADR 069 第 4 期删了游戏配置）
        let game = |id: &str, name: &str, exe: &str| KnownGame {
            id: id.into(),
            name: name.into(),
            process_names: vec![exe.into()],
            launch_path: String::new(),
            icon: None,
            needs_elevated_input: false,
            exclusive_fullscreen: false,
            chat_region: None,
        };
        let processes = ["YuanShen.exe".to_string(), "GenshinImpact.exe".to_string()];
        let genshin = game("genshin", "原神", "YuanShen.exe");
        let lol = game("lol", "League of Legends", "League of Legends.exe");
        let blocked = |games: &[KnownGame], input: bool| {
            let mut table = kotone_core::permissions::Table::default();
            table.set_game(
                "genshin",
                "原神",
                input,
                kotone_core::permissions::Rule::Ask,
            );
            input_blocked_in(&table.with_games(games), games, "genshin", &processes)
        };
        assert_eq!(blocked(std::slice::from_ref(&genshin), true), None);
        assert_eq!(
            blocked(std::slice::from_ref(&lol), false),
            None,
            "游戏库认不出原神"
        );
        assert_eq!(
            blocked(&[lol, genshin], false),
            Some(("genshin".to_string(), "原神".to_string()))
        );
    }

    /// ADR 072（第 4 步 4a）：网易云的登录凭据搬上桥以后照旧读写以前那个条目 `music:netease`（升级后不用重新登录），不另起一份
    /// `plugin:music:netease`；别的插件的凭据照宿主拼的名字存。用假凭据库，不碰玩家的。
    #[test]
    fn the_netease_login_keeps_its_old_credential_entry() {
        use kotone_core::connection::SecretStore;
        let store = kotone_ai::secrets::MemorySecretStore::default();
        store.set("music:netease", "以前的登录").unwrap();
        let key =
            kotone_plugin::host::secret_entry(kotone_plugin_music::ID, kotone_plugin_music::SECRET);
        assert_eq!(key, "plugin:music:netease");
        assert_eq!(
            secret_get_in(&store, &key).unwrap().as_deref(),
            Some("以前的登录"),
            "升级上来照样能用"
        );
        secret_set_in(&store, &key, Some("新的登录")).unwrap();
        assert_eq!(
            store.get("music:netease").unwrap().as_deref(),
            Some("新的登录")
        );
        assert_eq!(store.get(&key).unwrap(), None, "不另起一份");
        secret_set_in(&store, &key, None).unwrap();
        assert_eq!(
            store.get("music:netease").unwrap(),
            None,
            "退出登录删的是它"
        );

        let other = kotone_plugin::host::secret_entry("hello", "token");
        secret_set_in(&store, &other, Some("t")).unwrap();
        assert_eq!(
            store.get("plugin:hello:token").unwrap().as_deref(),
            Some("t")
        );
        assert_eq!(builtin::legacy_secret(&other), None);
    }

    /// 新宿主里的内置插件（ADR 069 第 1 期起）：游戏库，和 ADR 070 第 1 期的语音输入，进程内跑、一直开着；清单按内置插件查
    /// 没有错误。（原来的 `no_plugin_is_on_the_new_host_yet` 断言这里是空的——第 4 步开始迁内置插件，这条随之改成锁住迁过来的
    /// 是哪些。）
    #[test]
    fn builtin_plugins_on_the_new_host() {
        let plugins = builtin_plugins();
        let ids: Vec<&str> = plugins.iter().map(|(m, _)| m.id.as_str()).collect();
        // 第 4 步 3b：游戏语音（ADR 068）也迁过来了；4a：网易云音乐；5a：原神；6a：同传；7a：CS2（排在最前面：插件页的顺序照旧）；
        // 8d-2b：英雄联盟（排在 CS2 前面，插件页里照旧第一个）
        assert_eq!(
            ids,
            [
                "lol",
                "cs2",
                "game-library",
                "voice-input",
                "game-voice",
                "music",
                "genshin",
                "interpreter"
            ]
        );
        assert!(plugin_enabled_in(
            &kotone_core::settings::Settings::default(),
            "music"
        ));
        // 玩家没动过开关：新宿主和插件页一样照那一行的 enabled_by_default（游戏库开）；第三方算开；玩家关了就关
        let mut settings = kotone_core::settings::Settings::default();
        assert!(plugin_enabled_in(&settings, "game-library"));
        assert!(plugin_enabled_in(&settings, "someone-elses"));
        settings
            .plugins
            .entry("game-library".into())
            .or_default()
            .enabled = Some(false);
        assert!(!plugin_enabled_in(&settings, "game-library"));
        assert!(
            plugin_enabled_in(&settings, "voice-input"),
            "语音输入默认开"
        );
        assert!(
            !plugin_enabled_in(&settings, "game-voice"),
            "游戏语音默认关"
        );
        settings
            .plugins
            .entry("voice-input".into())
            .or_default()
            .enabled = Some(false);
        assert!(!plugin_enabled_in(&settings, "voice-input"));
        for (manifest, launch) in &plugins {
            assert!(launch.builtin(), "{} 在进程里跑", manifest.id);
            assert_eq!(
                manifest.start(),
                Some(kotone_plugin::manifest::Start::Always)
            );
        }
    }

    /// 065 第 3 期审查：新宿主的方法只放对局中和没写场景的（选人阶段 068 以前只认老的客户端发法）。
    #[test]
    fn champ_select_methods_stay_off_until_lol_moves_over() {
        use kotone_core::output::method::{Scene, GAME_CHAT_SEND};
        let tool = |scene: Option<Scene>| {
            let m = Method::plugin_tool(GAME_CHAT_SEND, "farm", "farm.send").for_games(&["lol"]);
            match scene {
                Some(scene) => m.in_scene(scene),
                None => m,
            }
        };
        let kept = live_only(vec![
            tool(Some(Scene::ChampSelect)),
            tool(Some(Scene::InGame)),
            tool(None),
        ]);
        assert_eq!(
            kept.iter().map(|m| m.scene).collect::<Vec<_>>(),
            [Some(Scene::InGame), None]
        );
        assert!(
            methods().is_empty(),
            "测试里没有起全局宿主；内置的游戏库（ADR 069 第 1 期）也没有方法"
        );
    }

    /// `kotone/window.foreground` 分类逻辑：正常窗口、Kotone 自身窗口、桌面 / 资源管理器、无前台窗口。
    #[test]
    fn foreground_window_result_classifies_windows() {
        use kotone_core::inject::{ForegroundInfo, TargetWindow};

        let none = foreground_window_result(None, |_| Some("should not call".into()));
        assert_eq!(
            none,
            kotone_plugin::bridge::ForegroundWindowResult::default()
        );

        let normal = foreground_window_result(
            Some(ForegroundInfo {
                window: TargetWindow(100),
                process: Some("notepad.exe".into()),
                own_process: false,
            }),
            |h| {
                assert_eq!(h, 100);
                Some("无标题 - 记事本".into())
            },
        );
        assert_eq!(normal.handle, Some(100));
        assert_eq!(normal.process.as_deref(), Some("notepad.exe"));
        assert_eq!(normal.title.as_deref(), Some("无标题 - 记事本"));
        assert!(!normal.is_kotone);
        assert!(!normal.is_desktop);

        let own = foreground_window_result(
            Some(ForegroundInfo {
                window: TargetWindow(200),
                process: Some("kotone.exe".into()),
                own_process: true,
            }),
            |_| Some(String::new()),
        );
        assert!(own.is_kotone);
        assert!(!own.is_desktop);
        assert_eq!(own.title, None, "空标题规整为 None");

        let desktop = foreground_window_result(
            Some(ForegroundInfo {
                window: TargetWindow(300),
                process: Some("Explorer.EXE".into()),
                own_process: false,
            }),
            |_| None,
        );
        assert!(!desktop.is_kotone);
        assert!(desktop.is_desktop);

        let unknown_proc = foreground_window_result(
            Some(ForegroundInfo {
                window: TargetWindow(301),
                process: None,
                own_process: false,
            }),
            |_| None,
        );
        assert!(unknown_proc.is_desktop);
    }

    /// 3 个纯净 OS 原语的宿主门控与调用验证：
    /// - `window.foreground` / `hearing.set_hotwords`：内置插件随时可调（含非工具调用期），返回预期结果；
    /// - `input.send_chat`：仅内置插件且在带 `input` 副作用的工具调用里放行（支持空 `open_key` / `send_key` 纯光标输入）；
    ///   无 `input` 副作用的工具调用被拒绝。
    #[test]
    fn plugin_host_gates_and_dispatches_os_primitives() {
        use kotone_plugin::bridge::{
            ForegroundWindowResult, SendChatSequenceParams, SendChatSequenceResult,
            SetHotwordsResult,
        };
        use kotone_plugin::sdk::{PluginServer, ToolOutput};

        const OS_TEST_MANIFEST: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "os-probe"
name = "OS 原语测试"
version = "0.1.0"
activation = "on_demand"

[[tools]]
name = "os-probe.read_and_push"
description = "非 input 工具：测读前台、推热词，以及调 input.send_chat 被拒"
effect = "read"
visible_to = []

[[tools]]
name = "os-probe.type_cursor"
description = "带 input 副作用的工具：测纯光标 input.send_chat"
effect = "game"
visible_to = []
"#;

        #[derive(Default)]
        struct ProbeServices {
            sent: Mutex<Vec<SendChatSequenceParams>>,
        }
        impl Services for ProbeServices {
            fn window_foreground(&self, _plugin: &str) -> ForegroundWindowResult {
                ForegroundWindowResult {
                    handle: Some(555),
                    process: Some("notepad.exe".into()),
                    title: Some("笔记".into()),
                    is_kotone: false,
                    is_desktop: false,
                }
            }
            fn hearing_set_hotwords(&self, _plugin: &str, words: Vec<String>) -> SetHotwordsResult {
                let count = kotone_plugin::bridge::clean_hotwords(words).len();
                SetHotwordsResult {
                    supported: true,
                    count,
                }
            }
            fn tool_types_into_games(&self, tool: &str) -> bool {
                tool == "os-probe.type_cursor"
            }
            fn input_send_chat(
                &self,
                _plugin: &str,
                params: SendChatSequenceParams,
                _cancel: CancellationToken,
            ) -> BoxFuture<Result<SendChatSequenceResult, String>> {
                let lines = params.lines.len();
                let window = params.restore_window.or(Some(555));
                self.sent.lock().unwrap().push(params);
                Box::pin(async move {
                    Ok(SendChatSequenceResult {
                        ok: true,
                        sent_lines: lines,
                        window,
                        reason: None,
                    })
                })
            }
        }

        let server = || {
            PluginServer::from_toml(OS_TEST_MANIFEST)
                .unwrap()
                .tool("os-probe.read_and_push", |ctx, _args: Value| async move {
                    let fg = ctx.bridge().window_foreground().await.unwrap();
                    let hw = ctx
                        .bridge()
                        .hearing_set_hotwords(vec!["大龙".into(), "大龙".into(), " ".into()])
                        .await
                        .unwrap();
                    let denied = ctx
                        .bridge()
                        .input_send_chat(SendChatSequenceParams {
                            lines: vec!["不许发".into()],
                            ..SendChatSequenceParams::default()
                        })
                        .await
                        .is_err();
                    Ok(ToolOutput::json(json!({
                        "fg": fg,
                        "hw": hw,
                        "inputDenied": denied,
                    })))
                })
                .tool("os-probe.type_cursor", |ctx, _args: Value| async move {
                    let sent = ctx
                        .bridge()
                        .input_send_chat(SendChatSequenceParams {
                            lines: vec!["直接打到光标".into()],
                            open_key: String::new(),
                            send_key: String::new(),
                            ..SendChatSequenceParams::default()
                        })
                        .await
                        .unwrap();
                    Ok(ToolOutput::json(serde_json::to_value(sent).unwrap()))
                })
        };

        let home = tempfile::tempdir().unwrap();
        let services = Arc::new(ProbeServices::default());
        let host = PluginHost::with_runtime(
            HostConfig::new(home.path(), "0.2.0-test"),
            services.clone(),
            Arc::new(kotone_core::bus::Bus::default()),
            tauri::async_runtime::handle().inner().clone(),
        );
        host.add(
            Manifest::from_toml(OS_TEST_MANIFEST).unwrap(),
            Launch::in_process(server),
        )
        .unwrap();

        let out =
            tauri::async_runtime::block_on(host.call_tool("os-probe.read_and_push", json!({})))
                .unwrap();
        let s = out.structured.unwrap();
        assert_eq!(s["fg"]["handle"], 555);
        assert_eq!(s["fg"]["process"], "notepad.exe");
        assert_eq!(s["fg"]["title"], "笔记");
        assert_eq!(s["hw"]["supported"], true);
        assert_eq!(s["hw"]["count"], 1);
        assert_eq!(
            s["inputDenied"], true,
            "非 input 工具不能调 input.send_chat"
        );

        let out = tauri::async_runtime::block_on(host.call_tool("os-probe.type_cursor", json!({})))
            .unwrap();
        let s = out.structured.unwrap();
        assert_eq!(s["ok"], true);
        assert_eq!(s["sentLines"], 1);
        assert_eq!(s["window"], 555);
        let calls = services.sent.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].open_key, "");
        assert_eq!(calls[0].send_key, "");
        assert_eq!(calls[0].lines, vec!["直接打到光标"]);

        tauri::async_runtime::block_on(host.shutdown());
    }

    /// 065 第 5 期审查：第三方插件（新宿主里不是进程内的）就算 0.2 清单里声明了 `game_chat.send` 的方法，也不排进方法表；
    /// ADR 067 第 3 期起玩家打开了这个插件的“接管入口方法”才进（游戏聊天、游戏语音一个开关）。同一份清单进程内（Kotone 自己带的）照常登记。
    #[test]
    fn third_party_entry_methods_stay_out_of_the_table() {
        use kotone_core::output::method::GAME_CHAT_SEND;
        use kotone_plugin::host::NoServices;
        let home = tempfile::tempdir().unwrap();
        let host = PluginHost::with_runtime(
            HostConfig::new(home.path(), "0.2.0-test"),
            Arc::new(NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
            tauri::async_runtime::handle().inner().clone(),
        );
        let manifest = Manifest::from_toml(hello::MANIFEST).unwrap();
        assert!(manifest
            .methods
            .iter()
            .any(|m| m.entry.as_str() == GAME_CHAT_SEND));
        host.add(manifest.clone(), Launch::stdio("hello.exe", Vec::new()))
            .unwrap();
        assert!(!host.methods().is_empty(), "宿主照清单登记了");
        assert!(
            methods_in(&host).is_empty(),
            "第三方插件的入口方法不进方法表"
        );
        // ADR 067 第 3 期（审查后）：单独一个开关“接管入口方法”（methods），不跟第二档绑。点过“好”、打开了这个开关才进；
        // 只打开第二档“发到游戏聊天”不进；读聊天、游戏语音也归它管
        use kotone_core::permissions::{PluginAutomations, Table};
        let mut table = Table::default();
        let row = |accepted: bool, methods: bool, output: &str| PluginAutomations {
            accepted,
            methods,
            outputs: [(output.to_string(), true)].into(),
            ..PluginAutomations::default()
        };
        table.plugin_automations.insert(
            "hello".into(),
            row(true, false, kotone_core::catalog::output::GAME_CHAT),
        );
        assert!(methods_with(&host, &table).is_empty(), "只开了第二档");
        table.plugin_automations.insert(
            "hello".into(),
            row(false, true, kotone_core::catalog::output::GAME_CHAT),
        );
        assert!(methods_with(&host, &table).is_empty(), "没点过“好”");
        table.plugin_automations.insert(
            "hello".into(),
            row(true, true, kotone_core::catalog::output::ASK),
        );
        assert!(
            methods_with(&host, &table)
                .iter()
                .any(|m| m.entry == GAME_CHAT_SEND),
            "打开了“接管入口方法”"
        );
        assert!(third_party_method_open(&table, "hello", "game_chat.read"));
        assert!(third_party_method_open(&table, "hello", "game_voice.say"));
        assert!(!third_party_method_open(&table, "hello", "other.entry"));
        assert!(!third_party_method_open(&table, "other", "game_chat.send"));
        let builtin = PluginHost::with_runtime(
            HostConfig::new(home.path().join("b"), "0.2.0-test"),
            Arc::new(NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
            tauri::async_runtime::handle().inner().clone(),
        );
        builtin
            .add(manifest, Launch::in_process(hello::server))
            .unwrap();
        assert!(
            methods_in(&builtin)
                .iter()
                .any(|m| m.entry == GAME_CHAT_SEND),
            "Kotone 自己带的照常"
        );
    }

    /// 065 第 3 期审查留下的：从 `GameChat::send` 到插件方法的端到端——入口挑中新宿主里 `hello` 登记的工具方法（只给
    /// 假游戏 hello-game），经外壳的 [`EntryCallback`] 交给宿主，宿主拿同一把输入锁、回调插件，插件用借来的打字、按键
    /// 把每一行打出去（假的发键，不发系统输入）；回执说走的是插件方法。
    #[test]
    fn game_chat_send_reaches_a_plugin_method_through_the_entry_callback() {
        use kotone_core::computer::input::{Inject, Input};
        use kotone_core::inject::SendRoute;
        use kotone_core::inject::{FocusBackend, ForegroundInfo, InjectError, TargetWindow};
        use kotone_core::input_lock::InputLock;
        use kotone_core::output::game_chat::{ChatRequest, GameChat, SendToGame};
        use kotone_plugin::host::{NoServices, Status};

        #[derive(Default)]
        struct RecordInject(Mutex<Vec<Input>>);
        impl Inject for RecordInject {
            fn send(&self, input: &Input) -> Result<(), InjectError> {
                self.0.lock().unwrap().push(input.clone());
                Ok(())
            }
            fn key_known(&self, _keys: &str) -> bool {
                true
            }
        }
        struct HelloGame;
        impl FocusBackend for HelloGame {
            fn foreground_window(&self) -> Option<TargetWindow> {
                Some(TargetWindow(1))
            }
            fn restore(&self, _target: TargetWindow) -> bool {
                true
            }
            fn foreground_process_name(&self) -> Option<String> {
                Some("hello-game.exe".into())
            }
        }
        let front = || {
            Some(ForegroundInfo {
                window: TargetWindow(1),
                process: Some("hello-game.exe".into()),
                own_process: false,
            })
        };

        let home = tempfile::tempdir().unwrap();
        let host = PluginHost::with_runtime(
            HostConfig::new(home.path(), "0.2.0-test"),
            Arc::new(NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
            tauri::async_runtime::handle().inner().clone(),
        );
        host.add(
            Manifest::from_toml(hello::MANIFEST).unwrap(),
            Launch::in_process(hello::server),
        )
        .unwrap();
        // 和入口同一把输入锁（生产里是 `foundation::game_chat::input_lock`）
        let lock = InputLock::new();
        let inject = Arc::new(RecordInject::default());
        host.set_input(InputPorts {
            lock: lock.clone(),
            inject: inject.clone(),
            foreground: Arc::new(front),
            send_window: Arc::new(|| Box::new(()) as Box<dyn std::any::Any + Send>),
        });
        let game = kotone_core::output::game_chat::ChatTarget::plain(
            "hello-game",
            "Hello Game",
            &["hello-game.exe"],
        );
        let settings = kotone_core::settings::Settings::default();
        let live = host.clone();
        let chat = GameChat::new(
            Arc::new(kotone_core::inject::StubInjector),
            Arc::new(HelloGame),
            lock,
            Arc::new(std::sync::RwLock::new(settings)),
        )
        .with_targets(move || vec![game.clone()])
        .with_note(|_, _| {})
        .with_live_methods(move || live_only(live.methods()))
        .with_method_callback(Arc::new(EntryCallback::for_host(host.clone())));

        let out = chat
            .send(ChatRequest::new("gg\nwp", Caller::companion()))
            .unwrap();
        assert_eq!(out.route, SendRoute::Method);
        assert_eq!(out.plugin.as_deref(), Some("hello"));
        assert_eq!(out.game, "hello-game");
        assert!(out.sent && out.sent_lines == 2, "{out:?}");
        let press = || Input::KeyPress {
            keys: "Enter".into(),
        };
        let typed = |text: &str| Input::Type { text: text.into() };
        assert_eq!(
            *inject.0.lock().unwrap(),
            [press(), typed("gg"), press(), press(), typed("wp"), press()]
        );
        // 按需起来的插件在跑；锁放开了（入口能再发）
        assert_eq!(host.status("hello").unwrap().status, Status::Running);
        assert!(chat
            .send(ChatRequest::new("gl", Caller::companion()))
            .is_ok());
        tauri::async_runtime::block_on(host.shutdown());
    }

    /// 插件标准里的键名（`kotone_plugin::bridge::key_known`，真假宿主共用）和 Kotone 发键那一处认的一样。
    #[cfg(windows)]
    #[test]
    fn plugin_key_names_are_the_ones_kotone_can_press() {
        use kotone_plugin::bridge::{key_known, KEY_NAMES};
        let mut names: Vec<String> = KEY_NAMES.iter().map(|n| n.to_string()).collect();
        names.extend(KEY_NAMES.iter().map(|n| n.to_uppercase()));
        names.extend(KEY_NAMES.iter().map(|n| format!("Ctrl+{n}")));
        for extra in [
            "a",
            "Z",
            "0",
            "9",
            "F1",
            "f12",
            "F13",
            "F24",
            "F25",
            "F0",
            "F",
            "Nope",
            "ab",
            "Ctrl+V",
            "Shift+Enter",
            "Ctrl+",
            "+",
            "Alt + Tab",
            "Shift+Nope",
            "é",
            "Num1",
        ] {
            names.push(extra.to_string());
        }
        for name in names {
            assert_eq!(
                key_known(&name),
                kotone_platform_windows::inject::key_spec_valid(&name),
                "{name}"
            );
        }
    }

    /// 插件的设置照 `config.json` 的样子存（ADR 066 第 2 期）：`plugins.<id>.settings` 和 `settingsVersion`，别的不动；
    /// 存进去、读出来一样；`secret`（宿主已经剔掉）不会出现在 config.json 里——这里用宿主真的保存一遍来看。
    #[test]
    fn plugin_settings_round_trip_through_config_json_without_secrets() {
        use kotone_plugin::host::settings::SettingsChange;
        use kotone_plugin::host::Services;

        /// 外壳那样存：一份 Settings（写回用 [`store_settings`]、读用 [`stored_settings`]），凭据在内存里。
        #[derive(Default)]
        struct Shell {
            settings: Mutex<kotone_core::settings::Settings>,
            secrets: Mutex<std::collections::BTreeMap<String, String>>,
        }
        impl Services for Shell {
            fn secret_get(&self, key: &str) -> Result<Option<String>, String> {
                Ok(self.secrets.lock().unwrap().get(key).cloned())
            }
            fn secret_set(&self, key: &str, value: Option<&str>) -> Result<(), String> {
                let mut secrets = self.secrets.lock().unwrap();
                match value {
                    Some(v) => secrets.insert(key.into(), v.into()),
                    None => secrets.remove(key),
                };
                Ok(())
            }
            fn plugin_settings(&self, plugin: &str) -> StoredSettings {
                stored_settings(&self.settings.lock().unwrap(), plugin)
            }
            fn save_plugin_settings(
                &self,
                plugin: &str,
                stored: &StoredSettings,
            ) -> Result<(), String> {
                store_settings(&mut self.settings.lock().unwrap(), plugin, stored);
                Ok(())
            }
        }

        let home = tempfile::tempdir().unwrap();
        let shell = Arc::new(Shell::default());
        shell.settings.lock().unwrap().plugins.insert(
            "hello".into(),
            kotone_core::settings::PluginConfig {
                enabled: Some(true),
                settings: json!({"trusted": "指纹"}).as_object().cloned().unwrap(),
                ..Default::default()
            },
        );
        let host = PluginHost::with_runtime(
            HostConfig::new(home.path(), "0.2.0-test"),
            shell.clone(),
            Arc::new(kotone_core::bus::Bus::default()),
            tauri::async_runtime::handle().inner().clone(),
        );
        // 第三方那样（独立进程）登记，不起它：hello 的保存前测试要起插件，这里换一份没有测试的清单
        let manifest = hello::MANIFEST.replace("[settings.test]\ntool = \"hello.check_token\"", "");
        host.add(
            Manifest::from_toml(&manifest).unwrap(),
            Launch::stdio("hello.exe", Vec::new()),
        )
        .unwrap();
        let secret = "外壳-口令-9";
        let change: SettingsChange = serde_json::from_value(json!({
            "values": {"tone": "正式"},
            "secrets": {"token": secret},
        }))
        .unwrap();
        let form = tauri::async_runtime::block_on(host.save_settings("hello", change)).unwrap();
        assert_eq!(form.values["tone"], "正式");
        assert!(form.secrets["token"].set);
        let settings = shell.settings.lock().unwrap().clone();
        let config = serde_json::to_string(&settings).unwrap();
        assert!(!config.contains(secret), "{config}");
        let hello = &serde_json::to_value(&settings).unwrap()["plugins"]["hello"];
        assert_eq!(
            hello["settings"],
            json!({"trusted": "指纹", "tone": "正式"})
        );
        assert_eq!(hello["settingsVersion"], 2);
        assert_eq!(hello["enabled"], true, "别的不动");
        assert_eq!(
            shell
                .secrets
                .lock()
                .unwrap()
                .get("plugin:hello:token")
                .map(String::as_str),
            Some(secret)
        );
        // 读回来一样（Settings 走一遍 JSON）
        let reread: kotone_core::settings::Settings = serde_json::from_str(&config).unwrap();
        assert_eq!(
            stored_settings(&reread, "hello"),
            shell.plugin_settings("hello")
        );
        // 诊断（诊断包的 plugin-host.json）里也没有
        assert!(!host.diagnostics(None).to_string().contains(secret));
    }

    /// 诊断里每个字符串的用户目录都换掉（日志行、状态快照、原因）。
    #[test]
    fn diagnostics_strings_hide_the_home_folder() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let home = home.to_string_lossy().into_owned();
        let mut value = json!({"plugins": [{"log": [format!("[1] stderr: {home}\\x")], "state": {"p": home.clone()}}]});
        redact_strings(&mut value);
        let text = value.to_string();
        assert!(!text.contains(&home.replace('\\', "/")), "{text}");
        assert!(text.contains("%USERPROFILE%"), "{text}");
    }
}
