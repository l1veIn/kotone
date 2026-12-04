//! 可选的本机 Agent 工具服务的桌面生命周期（docs/tool-service.md）。
//!
//! - 服务对象**常驻**（内置 Agent 在进程内调用同一份工具实现，ADR 014 §3）；
//!   `toolService.enabled` 只决定是否对外监听 HTTP 并发布描述文件，只在启动时读取，
//!   默认关闭，修改后需重启桌面端。
//! - 与 ASR 运行时互相独立：不借用 start/stop_runtime，运行时 Stopped 时照常服务；
//!   `system.status` 只读取当前相位用于展示。
//! - 服务从不显示、移动或聚焦窗口；CLI 直连本服务，不会再次启动 kotone.exe。
//! - `RunEvent::Exit` 时同步删除本实例的描述文件并停止服务。日志只记录端口与实例 ID，不记录凭证。
//! - OCR：统一模型清单里的每个本地 PP-OCRv5 包各是一个后端，读取 `<模型根>/ocr/<模型 ID>`
//!   （设置页或 `kotone-cli ocr install --model <id>` 安装，每次调用重新校验，安装后无需重启）；
//!   DeepSeek 在线后端在 OCR 清单里绑定连接（旧的 `toolService.ocr.deepseekConnectionId`
//!   仍然有效）后才就绪，API key 来自系统凭据库。本地与在线互不降级。
//! - 应用级工具（`app.*`、`runtime.*`、`say`、`assistant.submit`）经 [`DesktopHost`]
//!   调用桌面能力；助手入口在 `assistant.route = agent` 时经 [`submit_user_request`] 把原文
//!   转交 Agent；运行时相位变化经 [`publish`] 发布到事件总线。
//! - 配置类工具（设置、模型、连接、profile、热键、系统、历史、诊断）经 `invoke` 交给
//!   `foundation::catalog::invoke_from`，按能力目录里的 `owner` 交给各块（ADR 058 第 3 期），与设置页调用同一批命令函数。

use std::sync::{Arc, Mutex};

use crate::companion::assistant;
use crate::foundation::{hearing, ocr_engines};
use crate::plugins::host::apps as plugin_apps;
use crate::plugins::plugins;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use kotone_core::log;
use kotone_core::ocr::OcrBackend;
use kotone_platform_windows::tool_host::WindowsToolHost;
use kotone_platform_windows::window_tools::WindowsWindowObserver;
use kotone_tools::artifacts::SystemClock;
use kotone_tools::host::{AppHost, HostFuture, HostInvokeFuture};
use kotone_tools::{discovery, RunningToolService, ServiceDeps, ToolService};

#[derive(Default)]
struct Slot {
    /// 常驻的服务（内置 Agent 与对外监听共用）。
    service: Option<Arc<ToolService>>,
    maintenance: Option<tokio::task::JoinHandle<()>>,
    /// 对外 HTTP 监听（`toolService.enabled`）。
    running: Option<RunningToolService>,
    /// 应用已进入退出流程：此后才完成启动的服务立即关闭，不留下描述文件。
    closed: bool,
}

#[derive(Default)]
pub struct ToolServiceState(Mutex<Slot>);

/// 在 setup 共享状态就绪后调用：创建常驻服务；`enabled` 时再对外监听。
pub fn start(app: &AppHandle, enabled: bool) {
    app.manage(ToolServiceState::default());
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let phase_app = handle.clone();
        let deps = ServiceDeps {
            instance_id: kotone_tools::ids::new_id("inst"),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            observer: Arc::new(WindowsWindowObserver),
            // 地基的截屏（ADR 058：只有一条路；外部 Agent 的照旧严格）
            capturer: Arc::new(crate::foundation::screen::ScreenCapturer),
            local_model_phase: Arc::new(move || {
                phase_app
                    .try_state::<hearing::HearingManager>()
                    .map(|manager| manager.hearing.phase().as_str().to_string())
                    .unwrap_or_else(|| "unknown".into())
            }),
            limits: crate::foundation::catalog::service_limits(),
            clock: Arc::new(SystemClock),
            ocr_backends: ocr_backends(&handle),
            host: Arc::new(DesktopHost {
                app: handle.clone(),
            }),
        };
        // 挂在进程里那一条事件总线上（ADR 057）：总线上给外部 Agent 的事都进对外事件流；照外壳合成的那一份能力目录
        // 列工具（ADR 058）
        let service = ToolService::new_with_catalog(
            deps,
            kotone_core::bus::shared(),
            crate::foundation::catalog::catalog().clone(),
        );
        let maintenance = service.spawn_maintenance();
        service.publish_event(
            "app.started",
            json!({"instanceId": service.instance_id(), "pid": std::process::id()}),
        );
        // 后台做一次 OCR 后端就绪检查（模型哈希、凭据读取），不阻塞启动与异步线程
        let refresh = service.clone();
        tauri::async_runtime::spawn_blocking(move || {
            refresh.refresh_ocr_readiness();
        });
        let Some(state) = handle.try_state::<ToolServiceState>() else {
            service.close();
            maintenance.abort();
            return;
        };
        {
            let mut slot = state.0.lock().unwrap();
            if slot.closed {
                service.close();
                maintenance.abort();
                return;
            }
            slot.service = Some(service.clone());
            slot.maintenance = Some(maintenance);
        }
        log::log(&format!(
            "tool service: resident instance={}",
            service.instance_id()
        ));
        if !enabled {
            log::log("tool service: not listening (toolService.enabled=false)");
            return;
        }
        let dir = discovery::default_dir();
        match RunningToolService::serve(service, Arc::new(WindowsToolHost), &dir).await {
            Ok(mut running) => {
                log::log(&format!(
                    "tool service: listening on {} instance={}",
                    running.local_addr(),
                    running.instance_id()
                ));
                let mut slot = state.0.lock().unwrap();
                if slot.closed {
                    running.shutdown_now();
                } else {
                    slot.running = Some(running);
                }
            }
            Err(error) => log::log(&format!("tool service: failed to listen: {error}")),
        }
    });
}

/// 组装 OCR 后端：统一模型清单里的全部本地包（目录随启动时的 settings.models.dir）与
/// DeepSeek 在线后端（每次识别时按当前设置解析连接）。与陪玩流程共用同一批实例。
fn ocr_backends(app: &AppHandle) -> Vec<Arc<dyn OcrBackend>> {
    let (Some(engines), Some(shared)) = (
        app.try_state::<ocr_engines::OcrEngines>(),
        app.try_state::<crate::SharedState>(),
    ) else {
        return Vec::new();
    };
    let settings = shared.settings.read().unwrap().clone();
    engines.all(&settings)
}

/// 除了玩家谁做都一定被拒的，工具服务在问玩家之前就拒（不弹一张权限卡片、玩家点了允许再失败）。以前有插件页面上替玩家对她说话的
/// 按钮（ADR 061 第 3 期，同传的开始 / 停止：第 4 步 6b 删了，首页改跑同传自带的自动化）、游戏配置里的两个开关（`profiles.save` /
/// `profiles.delete`，ADR 069 第 4 期随 `profiles.*` 删了）；现在没有了，钩子留着（工具服务的接口）。
fn player_only(
    _caller: &kotone_core::catalog::Caller,
    _tool: &str,
    _args: &Value,
) -> Option<String> {
    None
}

/// 以前（6a）测“同传页面替玩家说话的按钮，外部 Agent 调在问之前就拒、它自己的页面照旧”。第 4 步 6b 这两个按钮
/// （`interpreter.page.start / stop`）连同只读的 `interpreter.page.status` 都删了：外部 Agent 根本看不到、调不到（不用等到问玩家），
/// 它自己的页面也调不到（首页改跑同传自带的自动化）。6c 起同传一个工具都不给外部 Agent。
#[cfg(test)]
#[test]
fn page_buttons_that_speak_for_the_player_are_refused_before_asking() {
    let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_interpreter::MANIFEST).unwrap();
    let external: Vec<String> = hosted_tool_specs(&kotone_core::settings::Settings::default())
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    // 列表是真的（有别的插件的工具）；同传一个都不给外部 Agent：以前给的旧的显示一句（`interpreter.show`）第 4 步 6c 删了
    // （ADR 071 第 3 期“删掉的”），以前这里查它还在
    assert!(!external.is_empty());
    assert!(
        !external.iter().any(|n| n.starts_with("interpreter.")),
        "{external:?}"
    );
    for tool in [
        "interpreter.page.start",
        "interpreter.page.stop",
        "interpreter.page.status",
    ] {
        assert!(manifest.tools.iter().all(|t| t.name != tool), "{tool}");
        assert!(
            !external.iter().any(|n| n == tool),
            "外部 Agent 的列表里没有 {tool}"
        );
        assert_eq!(
            player_only(
                &kotone_core::catalog::Caller::external_connection("Claude", "c-123"),
                tool,
                &serde_json::json!({})
            ),
            None,
            "没有这个工具了：不用在这里拦"
        );
    }
}

/// 手动真机测试（`scripts/manual-e2e`）：**只在调试版、只在隔离的数据目录（设了 `KOTONE_HOME`）里**，启动 Kotone 时环境变量
/// `KOTONE_AGENT_CONNECTION` 给的那条连接算玩家设过完全信任（脚本用同一个环境变量跑 `kotone.exe tools call` 准备隔离实例，
/// 不用每步点确认卡片）。发布版没有这一条：外部 Agent 自己启动 Kotone 时带上这个变量也给不了自己信任。
fn test_trusted(caller: &kotone_core::catalog::Caller) -> bool {
    #[cfg(debug_assertions)]
    {
        use std::sync::OnceLock;
        static TRUSTED: OnceLock<Option<String>> = OnceLock::new();
        let trusted = TRUSTED.get_or_init(|| {
            let isolated = std::env::var_os("KOTONE_HOME").is_some_and(|h| !h.is_empty());
            kotone_tools::client::AgentIdentity::from_env()
                .filter(|_| isolated)
                .map(|me| me.connection_id())
        });
        if let (
            Some(trusted),
            kotone_core::catalog::Caller::ExternalAgent {
                connection: Some(c),
                ..
            },
        ) = (trusted, caller)
        {
            return trusted == c;
        }
    }
    let _ = caller;
    false
}

/// 桌面宿主：把应用级工具接到真实的运行时、退出、交付与助手入口。
struct DesktopHost {
    app: AppHandle,
}

impl AppHost for DesktopHost {
    fn app_info(&self) -> Value {
        let background = self
            .app
            .try_state::<crate::StartupOptions>()
            .map(|o| o.background)
            .unwrap_or(false);
        let route = self
            .app
            .try_state::<crate::SharedState>()
            .map(|s| s.settings.read().unwrap().assistant.route)
            .unwrap_or_default();
        json!({
            "host": "desktop",
            "launch": if background { "background" } else { "normal" },
            "assistantRoute": route,
            "kotoneHome": kotone_core::settings::kotone_dir().display().to_string(),
        })
    }

    fn hearing_status(&self) -> Value {
        match hearing::current_status(&self.app, None) {
            Some(status) => serde_json::to_value(status).unwrap_or(Value::Null),
            None => json!({"phase": "unknown"}),
        }
    }

    fn hearing_load(&self) -> HostFuture<'_, Value> {
        Box::pin(async move {
            let status = hearing::load(&self.app).await?;
            serde_json::to_value(status).map_err(|e| e.to_string())
        })
    }

    fn hearing_unload(&self) -> HostFuture<'_, Value> {
        Box::pin(async move {
            // 在线识别没有“加载 / 卸下”（ADR 056），卸了玩家在界面上也找不到地方再打开。
            let remote = self
                .app
                .try_state::<crate::SharedState>()
                .is_some_and(|state| hearing::asr_is_remote(&state.settings.read().unwrap()));
            if remote {
                return Err(hearing::ONLINE_HAS_NO_LOAD.into());
            }
            let status = hearing::unload(&self.app).await?;
            serde_json::to_value(status).map_err(|e| e.to_string())
        })
    }

    fn request_quit(&self) -> Result<(), String> {
        let app = self.app.clone();
        // 先让本次响应送出，再走与托盘「退出」相同的路径（RunEvent::Exit 关闭工具服务）
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            log::log("tool service: app.quit requested");
            app.exit(0);
        });
        Ok(())
    }

    /// 外部 Agent 的 `say`（ADR 061）：排地基唯一的说话队列，来源“外部 Agent · 名字”，urgency / expires / fallback 照它给的。
    fn say(
        &self,
        say: kotone_core::output::args::Say,
        caller: &kotone_core::catalog::Caller,
    ) -> HostFuture<'_, Value> {
        use crate::foundation::output::deliver::{self, By};
        let by = By::say(caller.clone(), deliver::source_of(caller), &say);
        Box::pin(async move {
            deliver::deliver(
                &self.app,
                say.text,
                vec![kotone_core::output::DeliveryKind::Voice],
                by,
            )
            .await?;
            Ok(json!({"spoken": true}))
        })
    }

    fn assistant_submit(&self, text: String) -> HostFuture<'_, Value> {
        Box::pin(async move {
            let plan = assistant::submit_text(&self.app, text, "assistant-tool").await?;
            serde_json::to_value(plan).map_err(|e| e.to_string())
        })
    }

    fn supports_invoke(&self) -> bool {
        true
    }

    /// 开着的插件的工具：宿主执行、经 `invoke` 调。本体用 ToolSpec 登记的（`game_chat.send`，ADR 039 D2）在能力目录里
    /// （ADR 058），工具服务照目录列，不从这里列。
    fn plugin_tools(&self) -> Vec<Value> {
        let Some(state) = self.app.try_state::<crate::SharedState>() else {
            return Vec::new();
        };
        let settings = state.settings.read().unwrap().clone();
        hosted_tool_specs(&settings)
    }

    fn invoke(&self, tool: &str, args: Value) -> HostInvokeFuture<'_> {
        let tool = tool.to_string();
        Box::pin(async move { crate::foundation::catalog::invoke(&self.app, &tool, args).await })
    }

    fn invoke_until(
        &self,
        tool: &str,
        args: Value,
        deadline: std::time::Instant,
    ) -> HostInvokeFuture<'_> {
        let tool = tool.to_string();
        Box::pin(async move {
            crate::foundation::catalog::invoke_until(&self.app, &tool, args, Some(deadline)).await
        })
    }

    fn invoke_from(
        &self,
        tool: &str,
        args: Value,
        deadline: std::time::Instant,
        caller: &kotone_core::catalog::Caller,
    ) -> HostInvokeFuture<'_> {
        let tool = tool.to_string();
        let caller = caller.clone();
        Box::pin(async move {
            crate::foundation::catalog::invoke_from(&self.app, &tool, args, Some(deadline), &caller)
                .await
        })
    }

    /// 外部 Agent 这一次照权限表（ADR 059 第 2 期）：存着的那张表（她的规则照设置刷新、这一刻的游戏配置、同意过的网站、
    /// 玩家设的完全信任）；`game.act` 落在最近一次 `game.look` 的那个游戏里（那个游戏“不许操作”就拒）。
    fn permission(
        &self,
        caller: &kotone_core::catalog::Caller,
        request: &kotone_core::permissions::Request,
    ) -> kotone_core::permissions::Decision {
        if test_trusted(caller) {
            return kotone_core::permissions::Decision::Allow;
        }
        let scope = (request.name == kotone_core::permissions::GAME_ACT)
            .then(|| crate::foundation::computer::latest_scope(&self.app))
            .flatten();
        kotone_core::permissions::store::table().decide(caller, request, scope.as_ref())
    }

    /// 只有玩家能做的，问之前就拒（[`player_only`]）。
    fn player_only(
        &self,
        caller: &kotone_core::catalog::Caller,
        tool: &str,
        args: &Value,
    ) -> Option<String> {
        player_only(caller, tool, args)
    }

    /// 问玩家：她那张确认卡片，写明哪个外部 Agent（`companion::agent::ask_for_external_agent`）。
    fn ask_player(
        &self,
        ask: kotone_tools::permission::PlayerAsk,
    ) -> kotone_tools::permission::AskFuture<'_> {
        Box::pin(crate::companion::agent::ask_for_external_agent(
            &self.app, ask,
        ))
    }

    /// 插件做成 MCP App 的页面（ADR 039 D5，`plugins/host/apps.rs`）：`kotone.exe mcp` 的 `resources/list`。
    fn resources(&self) -> Vec<Value> {
        let Some(state) = self.app.try_state::<crate::SharedState>() else {
            return Vec::new();
        };
        let settings = state.settings.read().unwrap().clone();
        plugin_apps::list(&settings)
    }

    /// `resources/read`：没有、关着、还不是 App 都算“没有这个资源”。
    fn read_resource(&self, uri: &str) -> HostInvokeFuture<'_> {
        let read = match self.app.try_state::<crate::SharedState>() {
            Some(state) => {
                let settings = state.settings.read().unwrap().clone();
                plugin_apps::read(&settings, uri).map(|r| r.content())
            }
            None => Err("Kotone 还没准备好".to_string()),
        };
        Box::pin(async move { read.map_err(kotone_tools::host::HostError::InvalidArguments) })
    }
}

/// 工具服务里由宿主执行、能力目录里还没有的工具（调用经 `invoke` 到 `foundation::catalog::invoke_from`）：开着的插件的（ADR 038；ADR 065
/// 以后也进目录）。本体的 `game_chat.send` 在目录里（ADR 058）。
pub(crate) fn hosted_tool_specs(settings: &kotone_core::settings::Settings) -> Vec<Value> {
    plugins::service_specs(settings)
}

/// 常驻的服务（启动早期尚未就绪、或应用正在退出时为 None）。
pub fn service(app: &AppHandle) -> Option<Arc<ToolService>> {
    let state = app.try_state::<ToolServiceState>()?;
    let slot = state.0.lock().unwrap();
    slot.service.clone()
}

/// 把用户经助手入口说/写的话转交外部 Agent（`user.request`）。没有对外监听时报错
/// （外部 Agent 连不上，请求只会过期）。
pub fn submit_user_request(app: &AppHandle, text: &str, source: &str) -> Result<Value, String> {
    let listening = {
        let Some(state) = app.try_state::<ToolServiceState>() else {
            return Err(not_listening());
        };
        let slot = state.0.lock().unwrap();
        slot.running
            .as_ref()
            .map(|running| running.service().clone())
    };
    match listening {
        Some(service) => service.submit_user_request(text, source),
        None => Err(not_listening()),
    }
}

fn not_listening() -> String {
    "转交 Agent 需要开启工具服务（toolService.enabled）并重启 Kotone".into()
}

/// `RunEvent::Exit`：删除本实例描述文件、停止接受连接、丢弃内存产物。
pub fn shutdown(app: &AppHandle) {
    let Some(state) = app.try_state::<ToolServiceState>() else {
        return;
    };
    let (running, service, maintenance) = {
        let mut slot = state.0.lock().unwrap();
        slot.closed = true;
        (
            slot.running.take(),
            slot.service.take(),
            slot.maintenance.take(),
        )
    };
    // 先关监听（同时关闭服务、删除描述文件），再兜底关闭常驻服务与维护任务。
    if let Some(mut running) = running {
        running.shutdown_now();
    }
    if let Some(service) = service {
        service.close();
    }
    if let Some(maintenance) = maintenance {
        maintenance.abort();
    }
    log::log("tool service: stopped");
}
