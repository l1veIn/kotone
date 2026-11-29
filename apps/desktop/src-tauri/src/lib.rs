//! Kotone Rust 核心：模块组装、共享状态与 IPC 命令。
//! 职责划分见 docs/development.md §5.1；IPC 契约见 §5.3（类型对齐 src/lib/ipc.ts）。

mod automation;
mod browser_cmd;
mod browser_view;
mod bubble;
mod companion;
mod exits;
mod floating;
mod foundation;
mod history_cmd;
mod overlay;
mod overlay_window;
mod plugins;
mod runtime_cmd;
mod startup;
mod system_cmd;
mod tray;
mod ui_open;
mod window;

pub(crate) use foundation::connections_cmd::*;
pub(crate) use foundation::diagnostics_cmd::*;
pub(crate) use foundation::events::*;
pub(crate) use foundation::models_cmd::*;
pub(crate) use foundation::settings_cmd::*;
pub(crate) use history_cmd::*;
pub(crate) use overlay_window::*;
pub(crate) use plugins::game_library::profiles_cmd::*;
pub(crate) use runtime_cmd::*;
pub(crate) use startup::*;
pub(crate) use system_cmd::*;
pub(crate) use window::*;

use std::sync::{Arc, Mutex, RwLock};

use tauri::{AppHandle, Emitter as TauriEventEmitter, Manager};

use foundation::hearing::HearingManager;
use foundation::hotkey::{HotkeyManager, HotkeyStatus, InputEnvironmentCheck};
use kotone_core::connection::{Connection, ConnectionResolver, SecretStore};
use kotone_core::inject::{FocusBackend, Injector};
use kotone_core::profile::{
    self, format_hotwords_export, GameProfile, HotwordMergeReport, ProfileDeleteOutcome,
};
use kotone_core::settings::{
    self, OverlayConfig, OverlayPosition, OverlayStyle, OverlayVisibility, Settings,
    SettingsRepository,
};
use kotone_core::{log, process_log};
use kotone_platform_windows::inject::{WinFocusBackend, WindowsInjector};
use kotone_platform_windows::{
    audio as platform_audio, autostart, elevation, fullscreen, playback,
};
use kotone_plugin_voice_input::VoiceInputExt;
use kotone_stt::hearing::audio::AudioDevice;
use kotone_stt::hearing::interaction::effective_hotkey_mode;
use kotone_stt::hearing::orchestrator::{Emitter, Orchestrator, OrchestratorState};
use kotone_stt::hearing::stt::{EngineInfo, EngineRegistry};
use kotone_stt::model;

/// 全局共享状态：settings 双端共享，orchestrator 是唯一业务状态所有者
pub struct SharedState {
    pub settings: Arc<RwLock<Settings>>,
    settings_repository: Arc<SettingsRepository>,
    settings_load_warning: Mutex<Option<String>>,
    pub orchestrator: Arc<Orchestrator>,
    pub engines: Arc<EngineRegistry>,
    pub processors: Arc<kotone_core::postprocess::ProcessorRegistry>,
    pub connections: Arc<dyn ConnectionResolver>,
    pub secrets: Arc<dyn SecretStore>,
    /// 发到游戏的唯一入口和那一把输入锁（ADR 041，`game_chat.rs`）：全进程只有这一份。
    pub game_chat: Arc<kotone_core::send_to_game::GameChat>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    companion::browser::forward_runtime_log();
    // 见函数注释：自启动提权必须先于单实例插件的互斥锁创建。
    #[cfg(windows)]
    auto_elevate_before_tauri_init();

    let startup_options = StartupOptions {
        onboarding: parse_onboarding_launch_mode(std::env::args()),
        background: has_background_flag(std::env::args()),
    };
    // 隔离实例（设了 KOTONE_HOME：开发、测试、外部 Agent 的独立实例）不参与单实例：
    // 否则正式安装在运行时，隔离实例一启动就把正式实例的窗口唤到前台然后退出。
    // 隔离实例的配置要自己关掉热键，免得和正式实例抢按键（见 scripts/manual-e2e/README.md）。
    let mut builder = tauri::Builder::default();
    if std::env::var_os("KOTONE_HOME").is_none() {
        builder = builder
            // 单实例：第二实例启动时唤起已有实例的设置窗口并退出自身，
            // 避免旧进程未退出导致热键「already registered」与 WebView2 类注册冲突
            .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
                // Agent 以后台方式再次启动：实例已在运行，保持静默，不唤起窗口、不抢焦点
                if has_background_flag(args.iter().map(String::as_str)) {
                    return;
                }
                if let Some(win) = app.get_webview_window("main") {
                    show_and_focus(&win);
                }
                // 测试时常从已在托盘运行的实例再次执行
                // `kotone.exe --onboarding=always`。第二实例不会进入 setup，
                // 因此必须把强制打开请求转发给现有设置窗口。
                if parse_onboarding_launch_mode(args.iter().map(String::as_str))
                    == OnboardingLaunchMode::Always
                {
                    let _ = app.emit_to("main", "kotone://open-onboarding", ());
                }
            }));
    }
    builder
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        // 关闭按钮不退出应用：main / overlay 窗口 CloseRequested 一律转 hide（托盘常驻）；
        // 仅托盘菜单「退出」（app.exit）真正结束进程。
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if matches!(window.label(), "overlay" | "danmaku") {
                    if let Some(win) = window.app_handle().get_webview_window(window.label()) {
                        hide_window(&win);
                    }
                } else {
                    let _ = window.hide();
                }
                api.prevent_close();
            }
        })
        .setup(move |app| {
            log::init();
            let previous_panic_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                log::log(&format!("panic: {info}"));
                previous_panic_hook(info);
            }));
            log::log(&format!(
                "startup: version={} elevated={} arch={}",
                env!("CARGO_PKG_VERSION"),
                elevation::is_elevated(),
                std::env::consts::ARCH
            ));
            tray::setup_tray(app.handle())?;
            app.manage(startup_options.clone());

            // 首次运行：默认配置 + 内置 profile 落盘（~/.kotone/）
            let loaded_settings = settings::load_with_diagnostic();
            let settings_load_warning = loaded_settings.warning;
            let mut settings = loaded_settings.settings;
            // 她的声音（ADR 048）：模型配置里的明文 Key（火山 Access Token、讯飞 APISecret）挪进凭据库，
            // 自定义语音接口以前的隐含默认值写明；改了就存盘。凭据库装给 kotone-core，引擎查“配好没有”时用。
            kotone_core::model_secrets::install(Arc::new(kotone_ai::secrets::KeyringSecretStore));
            let secrets_moved = kotone_core::model_secrets::migrate(
                &mut settings,
                &kotone_ai::secrets::KeyringSecretStore,
            );
            if (secrets_moved | foundation::tts_online::migrate_settings(&mut settings))
                && settings::save(&settings).is_err()
            {
                log::log("迁移语音设置以后没能存盘，下次启动再试");
            }
            process_log::set_recording_enabled(settings.diagnostics.recording);
            let mut app_started =
                process_log::ProcessEvent::new(process_log::app_session_id(), "app_started");
            app_started.context.engine_id = Some(settings.stt_engine.clone());
            app_started.context.model_id =
                Some(model::active_model_from(&settings, &settings.stt_engine));
            app_started.context.profile_id = settings.active_profile_id.clone();
            app_started.context.elevated = Some(elevation::is_elevated());
            let _ = process_log::record(app_started);

            // 自启动提权已前移到 run() 顶部（auto_elevate_before_tauri_init）：
            // 单实例插件初始化早于 setup，父进程若在此才 runas 退出，提权子进程
            // 会被单实例锁误判为第二实例而自杀，导致「双击无反应」。

            if let Err(e) = profile::ensure_builtin() {
                eprintln!("[kotone] 内置 profile 落盘失败: {e}");
            }

            // silero VAD 模型随二进制打包，首次启动解压到模型目录；
            // 失败仅记日志不阻断启动（one-shot 判停缺失时 begin 会报清晰错误）
            match model::ensure_vad_model() {
                Ok(written) => {
                    if written {
                        log::log("silero VAD 模型已写入模型目录");
                    }
                }
                Err(e) => log::log(&format!("silero VAD 模型写入失败: {e}")),
            }

            // 用量账本（usage.jsonl）：之后的在线调用都记进去。
            foundation::usage::start();
            // 0.1.x 升级后只用语音输入时不初始化琴音角色，启用她以后才初始化。
            let companion_enabled = !settings.ui.legacy_upgrade.voice_input_only();
            if companion_enabled {
                companion::roles::remember(&settings.agent.role_id);
            }
            let settings = Arc::new(RwLock::new(settings));
            let settings_repository = Arc::new(SettingsRepository::new(settings.clone()));
            let mut registry = EngineRegistry::new();
            kotone_stt::register_builtin(&mut registry);
            let engines = Arc::new(registry);
            let mut processor_registry = kotone_core::postprocess::ProcessorRegistry::new();
            let secrets: Arc<dyn SecretStore> = Arc::new(kotone_ai::secrets::KeyringSecretStore);
            let connections: Arc<dyn ConnectionResolver> = Arc::new(
                kotone_ai::secrets::SecretBackedResolver::new(settings.clone(), secrets.clone()),
            );
            if let Err(error) = kotone_postprocess::register_with_connections(
                &mut processor_registry,
                connections.clone(),
            ) {
                return Err(Box::<dyn std::error::Error>::from(error));
            }
            let processors = Arc::new(processor_registry);
            let emitter: Arc<dyn Emitter> = Arc::new(TauriEmitter {
                app: app.handle().clone(),
                vis_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                hidden_for_companion: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            });
            let injector: Arc<dyn Injector> = Arc::new(WindowsInjector);
            let focus: Arc<dyn FocusBackend> = Arc::new(WinFocusBackend);
            // 发到游戏的唯一入口和那一把输入锁（ADR 041 D4）：语音输入（经编排器）、game_chat.send、
            // 自动化的 chat()、game.act、按键程序共用这一份。
            let game_chat = kotone_core::send_to_game::GameChat::new(
                injector.clone(),
                focus.clone(),
                kotone_core::input_lock::InputLock::new(),
                settings.clone(),
            );
            // 前台是插件登记的窗口时交给插件的发法（ADR 041 D3：英雄联盟客户端，选英雄、房间里不按键）
            let providers = crate::foundation::game_chat::providers(app.handle());
            let game_chat = Arc::new(game_chat.with_providers(providers));
            // 语音唤醒（ADR 017）：唤醒后的那次会话改用唤醒线程转来的音频，其余照常开麦克风。
            let wake_runtime = foundation::hearing::wake::WakeRuntime::default();
            let audio_backend: Arc<dyn kotone_stt::hearing::audio::AudioBackend> =
                Arc::new(foundation::hearing::wake::WakeAudioBackend {
                    inner: Arc::new(platform_audio::CpalBackend),
                    handoff: wake_runtime.handoff(),
                });
            app.manage(wake_runtime);
            app.manage(companion::voice_ask::VoiceAsk::default());
            app.manage(bubble::BubbleRuntime::default());
            app.manage(companion::speech_screen::SpeechScreen::default());
            app.manage(foundation::computer_use::ComputerUse::default());
            app.manage(foundation::hearing::app_audio::VoiceListen::default());
            app.manage(companion::key_request::KeyRequests::default());
            app.manage(ui_open::UiOpenReplies::default());
            app.manage(companion::browser::BrowserRuntime::default());
            // 插件 MCP App 的回环代理（ADR 039 D5）：每个插件第一次显示 App 时才起
            app.manage(plugins::app_proxy::Proxies::default());
            let assistant_runtime =
                companion::assistant::initialize(app.handle(), settings.clone());

            // 地基·听（ADR 056）：麦克风、识别引擎注册表、识别会话；呼叫、唤醒、追问、同传都只问它就绪没有。
            // 就绪缓存在热键钩子读的那个原子量上：钩子、入场票据、编排器、呼叫、唤醒是同一份。
            let hearing = Arc::new(kotone_stt::hearing::Hearing::with_ready_cell(
                settings.clone(),
                engines.clone(),
                audio_backend.clone(),
                kotone_core::hotkey_options::hearing_ready_cell(),
            ));
            #[allow(unused_mut)] // vad-silero feature 关闭时无可变接线
            let mut orchestrator = Orchestrator::new(
                settings.clone(),
                engines.clone(),
                audio_backend,
                injector.clone(),
                focus,
                emitter,
            )
            // 听写听到以后（文字处理、发送、识别记录）：语音输入插件
            .with_processors(processors.clone())
            .with_secrets(secrets.clone())
            .with_settings_repository(settings_repository.clone())
            .with_send_to_game(game_chat.clone());
            if let Ok(scheduler) = &assistant_runtime.scheduler {
                orchestrator = orchestrator
                    .with_assistant(assistant_runtime.handler.clone(), scheduler.clone());
            }
            let capture_app = app.handle().clone();
            orchestrator = orchestrator.with_before_capture(Arc::new(move || {
                companion::assistant::before_capture(&capture_app)
            }));
            let capture_app = app.handle().clone();
            orchestrator = orchestrator.with_after_capture(Arc::new(move || {
                companion::assistant::after_capture(&capture_app)
            }));
            // VAD 接线（ADR-007）：vad-silero feature 开启时注入 silero 工厂；
            // 默认构建不接入——one-shot 模式 begin 会报清晰错误
            #[cfg(feature = "vad-silero")]
            {
                orchestrator.vad_factory = Some(kotone_stt::vad::silero_factory());
            }
            let orchestrator = orchestrator.into_arc();
            hearing.attach_sessions(orchestrator.clone());

            app.manage(SharedState {
                settings: settings.clone(),
                settings_repository,
                settings_load_warning: Mutex::new(settings_load_warning),
                orchestrator: orchestrator.clone(),
                engines,
                processors,
                connections,
                secrets,
                game_chat,
            });
            app.manage(HotkeyManager::new(app.handle(), orchestrator.clone()));
            app.manage(HearingManager::new(hearing));
            app.manage(ResourceMonitor(Mutex::new(sysinfo::System::new())));
            app.manage(overlay::OverlayManager::default());
            app.manage(assistant_runtime);
            app.manage(foundation::speech_models::SpeechModelManager::default());
            app.manage(foundation::ocr_engines::OcrEngines::new(app.handle()));
            app.manage(companion::companion::CompanionRuntime::default());
            app.manage(automation::AutomationManager::open());
            if companion_enabled {
                automation::ensure_builtin(app.handle());
            }
            automation::start_schedules(app.handle());
            // 内置琴音 Agent：对话存储与运行状态（ADR 014 / 015）
            app.manage(companion::agent::AgentRuntime::open(companion_enabled));
            // 上次退出时还压着、没记进对话的自动卡片：空下来接着记（ADR 039 D3）
            companion::agent::resume_held_cards(app.handle());
            // 插件（ADR 038）：各自开后台循环（英雄联盟：客户端开着时盯对局阶段，进加载界面先查这局的战绩）
            plugins::plugins::init(app.handle());
            if companion_enabled {
                // 琴音原来的名字和头像记进她的角色卡（只做一次）。
                companion::roles::migrate(app.handle());
                // 填充话（“我看看”“稍等哈”……）先合成好（ADR 029 §四）。等启动的事忙完再做。
                let fillers_app = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    companion::fillers::refresh(&fillers_app);
                });
            }
            // 对局复盘：订阅游戏中心的“一局结束了”就整理（agent.matchRecap，默认开）。
            plugins::game_library::recap::start(app.handle());
            // 游戏中心（ADR 036）：看进程和前台窗口，合成游戏状态、发游戏事件、按事件运行自动化。
            plugins::game_library::games::start(app.handle());
            // 只在游戏里管用的热键（ADR 054）：看最前面是不是认得的游戏
            foundation::hotkey_gate::start();
            // 先接上程序执行端口，再启动调度器（到点的程序才有人执行）。
            automation::attach(app.handle());
            companion::assistant::start(app.handle());
            // 可选本机工具服务：独立于 ASR 运行时，只在启动时读取开关（docs/tool-service.md）
            let tool_service_enabled = settings.read().unwrap().tool_service.enabled;
            exits::tool_service::start(app.handle(), tool_service_enabled);
            foundation::compatibility::start_fullscreen_monitor(app.handle().clone());
            foundation::compatibility::watch_input_refusals(app.handle().clone());

            // 启动时的窗口（设置、弹幕、气泡）在全部状态 manage() 之后才建：页面一加载就会发 IPC，
            // 走快速 IPC（ipc.localhost）时可能早于 setup 结束到达，命令取不到状态会崩溃。
            create_startup_windows(app.handle(), companion_enabled);
            for label in ["main", "overlay", "danmaku"] {
                if let Some(win) = app.get_webview_window(label) {
                    harden_webview(&win);
                }
            }
            // 开发调试：`pnpm tauri dev -- --console` 启动后自动打开 webview 控制台。
            // `open_devtools` 只在 Tauri 的开发构建中可用，必须从 release 编译中移除。
            #[cfg(debug_assertions)]
            {
                if std::env::args().any(|a| a == "--console") {
                    if let Some(win) = app.get_webview_window("main") {
                        win.open_devtools();
                    }
                }
            }
            overlay::reconcile(app.handle(), false);

            // 应用级热键（启动 / 停止 Kotone）：runtime 未运行时也必须生效，
            // 故在启动阶段就落到低级钩子上（未配置时空操作，不安装钩子）。
            {
                let manager = app.state::<HotkeyManager>();
                let app_hotkeys = settings.read().unwrap().clone();
                manager.apply_app_hotkeys(&app_hotkeys);
            }
            // “听”就绪没有（钩子读的那一份）、托盘、唤醒先对齐一次（ADR 056：在线识别有 Key 打开就就绪）。
            foundation::hearing::snapshot_and_emit(app.handle(), None);
            // 热键一直登记着（ADR 056）：要听的键在“听”没就绪时由钩子放行，按了只提示怎么启动（D8）。
            {
                let manager = app.state::<HotkeyManager>();
                let hearing_manager = app.state::<HearingManager>();
                let _configuration = hearing_manager.configuration_guard();
                let current = settings.read().unwrap().clone();
                if let Err(e) = manager.register_with_settings(
                    app.handle(),
                    &current.hotkey.key,
                    effective_hotkey_mode(&current),
                    &current,
                ) {
                    log::log(&format!("startup hotkey register failed: {e}"));
                }
            }
            tray::refresh(app.handle());

            // 本地模型默认不加载，只有开了「打开 Kotone 时加载」（ui.autoStart）才在启动时加载
            // （模型进内存，进度经 kotone://hearing 推送）。在线识别没有这一步。
            if foundation::hearing::should_load_on_launch(&settings.read().unwrap()) {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = foundation::hearing::load(&handle).await {
                        log::log(&format!("auto-load failed: {e}"));
                    }
                });
            }

            // 启动即显示设置窗口：全部窗口默认隐藏时，应用看起来像「没起来」。
            // 托盘常驻语义不变——关闭此窗口只是隐藏，进程仍在托盘。
            // 自动提权重启的场合此分支在提权子进程中执行，同样弹窗，符合预期。
            // `--background`（Agent 启动、开机自启）只驻留托盘，不显示窗口、不抢焦点：
            // 设置窗口建的时候就不要焦点（`focus: false`），这里也不显示它。
            let background = app.state::<StartupOptions>().background;
            if !background {
                if let Some(win) = app.get_webview_window("main") {
                    show_and_focus(&win);
                }
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ping,
            export_diagnostics,
            clear_diagnostics,
            log_frontend_error,
            get_startup_options,
            get_settings,
            get_overlay_health,
            get_overlay_state,
            list_post_processors,
            list_connection_presets,
            list_connections,
            upsert_connection,
            delete_connection,
            test_post_processing,
            get_settings_load_warning,
            update_settings,
            list_audio_devices,
            set_audio_device,
            list_stt_engines,
            set_stt_engine,
            get_engine_options,
            list_profiles,
            save_profile,
            export_hotwords,
            export_builtin_blocklist,
            import_hotwords,
            export_profile,
            import_profile,
            delete_profile,
            get_profile_icon,
            console_chat_status,
            console_chat_set,
            save_overlay_position,
            drag_overlay,
            overlay_pointer_enter,
            overlay_give_back,
            get_elevation_status,
            get_hotkey_status,
            check_input_environment,
            foundation::hotkey_table_cmd::get_hotkey_table,
            foundation::hotkey_table_cmd::check_hotkey,
            foundation::hotkey_table_cmd::set_hotkey,
            foundation::hotkey_table_cmd::set_hotkey_options,
            foundation::hotkey_table_cmd::add_hotkey,
            foundation::hotkey_bind::confirm_hotkey,
            foundation::hotkey_bind::hotkey_binding_options,
            foundation::hotkey_bind::save_custom_hotkey,
            foundation::hotkey_bind::remove_custom_hotkey,
            start_hotkey_capture,
            cancel_hotkey_capture,
            restart_as_admin,
            get_autostart_enabled,
            set_autostart_enabled,
            preview_sfx,
            list_models,
            download_model,
            cancel_download,
            get_model_install_guide,
            open_model_dest_dir,
            set_active_model,
            foundation::hearing::commands::hearing_status,
            foundation::hearing::commands::hearing_load,
            foundation::hearing::commands::hearing_unload,
            get_models_dir,
            set_models_dir,
            delete_model,
            open_models_dir,
            open_history_dir,
            open_external,
            get_history,
            clear_history,
            delete_history_record,
            read_history_audio,
            get_resource_usage,
            confirm_send,
            cancel_session,
            runtime_cmd::voice_input_trial_begin,
            runtime_cmd::voice_input_trial_finish,
            runtime_cmd::voice_input_trial_cancel,
            companion::assistant::list_speech_voices,
            companion::assistant::preview_reminder,
            foundation::speech_cmd::speech_providers,
            foundation::speech_cmd::speech_current,
            foundation::speech_cmd::model_secret_saved,
            foundation::speech_cmd::speech_key_save,
            foundation::speech_cmd::speech_key_clear,
            foundation::speech_cmd::speech_check,
            foundation::speech_cmd::speech_voices,
            foundation::speech_cmd::speech_try_voice,
            companion::assistant::assistant_call,
            companion::assistant::stop_speech,
            companion::assistant::get_danmaku,
            companion::assistant::finish_danmaku,
            foundation::speech_models::get_speech_model_status,
            foundation::speech_models::download_speech_model,
            foundation::hearing::wake::wake_status,
            bubble::bubble_snapshot,
            bubble::bubble_preview,
            floating::floating_current,
            floating::floating_layout,
            floating::floating_hover,
            floating::floating_input_focus,
            floating::floating_close,
            floating::floating_drag,
            floating::floating_reposition,
            foundation::hearing::wake::wake_download_model,
            foundation::speech_models::cancel_speech_model_download,
            automation::automation_runs,
            automation::automation_saved_list,
            plugins::game_library::games::game_state,
            automation::automation_get,
            automation::automation_save,
            automation::automation_confirm,
            automation::automation_tools,
            automation::automation_delete,
            automation::automation_run_saved,
            automation::automation_stop,
            foundation::usage::usage_summary,
            foundation::usage::usage_balance,
            foundation::usage::usage_conversation,
            companion::roles::roles_list,
            companion::roles::roles_get,
            companion::roles::roles_switch,
            companion::roles::roles_update,
            companion::roles::roles_create,
            companion::roles::roles_delete,
            companion::roles::roles_export,
            companion::roles::roles_import,
            companion::roles::roles_check_wake,
            companion::agent::agent_send,
            companion::workspace_cmd::workspace_overview,
            companion::key_request::agent_submit_key,
            ui_open::ui_open_reply,
            plugins::game_library::game_tools::game_icon,
            plugins::game_library::game_tools::launch_installed_game,
            companion::workspace_cmd::workspace_read,
            companion::workspace_cmd::workspace_write,
            companion::workspace_cmd::workspace_delete_game,
            companion::workspace_cmd::workspace_set_avatar,
            companion::workspace_cmd::workspace_avatar,
            companion::workspace_cmd::workspace_delete_skill,
            companion::workspace_cmd::workspace_import_skill,
            companion::workspace_cmd::workspace_open_dir,
            companion::agent::agent_stop,
            companion::call::call_active,
            companion::agent::agent_answer,
            companion::agent::agent_state,
            companion::agent::agent_tools,
            companion::agent::agent_conversation,
            companion::agent::agent_new_conversation,
            companion::agent::agent_select_conversation,
            companion::agent::agent_delete_conversation,
            companion::agent::agent_subagent_messages,
            companion::agent::agent_subagent_stop,
            companion::agent::agent_subagent_continue,
            companion::agent::agent_subagent_answer,
            companion::agent::agent_held_cards,
            companion::agent::auto_card_open,
            plugins::plugins_cmd::plugins_list,
            plugins::plugins_cmd::plugin_call,
            plugins::plugins_cmd::plugin_app,
            plugins::plugins_cmd::plugin_resource,
            plugins::mcp_servers_cmd::mcp_servers_preview,
            plugins::mcp_servers_cmd::mcp_servers_import_sources,
            plugins::mcp_servers_cmd::mcp_server_add,
            plugins::mcp_servers_cmd::mcp_server_remove,
            plugins::mcp_servers_cmd::mcp_server_trust,
            plugins::mcp_servers_cmd::mcp_server_reconnect,
            plugins::mcp_servers_cmd::mcp_server_set_key,
            plugins::mcp_servers_cmd::mcp_servers_reload,
            plugins::mcp_servers_cmd::mcp_servers_status,
            plugins::remote_plugins::remote_watch_set,
            plugins::remote_plugins::remote_watch_retry,
            plugins::remote_plugins::remote_watch_add,
            plugins::remote_plugins::remote_watch_remove,
            browser_cmd::browser_state,
            browser_cmd::browser_set_bounds,
            browser_cmd::browser_control,
            browser_cmd::browser_handover_done,
            browser_cmd::browser_clear_data,
            browser_cmd::browser_navigate,
            browser_cmd::browser_tab_new,
            browser_cmd::browser_tab_close,
            browser_cmd::browser_tab_select,
            browser_cmd::browser_extensions,
            browser_cmd::browser_extension_add,
            browser_cmd::browser_extension_remove,
            browser_cmd::browser_extension_toggle,
            browser_cmd::browser_probe,
            companion::agent::agent_set_permissions,
            companion::agent::agent_set_automation_hidden,
            companion::companion::companion_self_check,
            companion::companion::connection_self_check,
            companion::companion::connection_models,
            plugins::game_library::game_tools::installed_games,
            companion::companion::companion_status,
            companion::companion::companion_clear_chat_region,
            foundation::model_catalog::list_catalog_models,
            foundation::model_catalog::download_catalog_model,
            foundation::model_catalog::import_catalog_model,
            foundation::model_catalog::delete_catalog_model,
            foundation::model_catalog::activate_catalog_model,
            foundation::model_catalog::get_catalog_install_guide,
            foundation::model_catalog::open_catalog_model_dir,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Kotone application")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                exits::tool_service::shutdown(app);
                automation::shutdown(app);
                foundation::hearing::app_audio::stop_all(app);
                companion::assistant::shutdown(app);
                foundation::hearing::wake::shutdown(app);
            }
        });
}
