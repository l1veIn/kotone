//! Kotone Rust 核心：模块组装、共享状态与 IPC 命令。
//! 职责划分见 docs/development.md §5.1；IPC 契约见 §5.3（类型对齐 src/lib/ipc.ts）。

mod automation;
mod browser_cmd;
mod browser_view;
mod bubble;
mod companion;
mod exits;
mod foundation;
mod plugins;
mod startup;
mod system_cmd;
mod tray;
mod ui_open;
mod window;

pub(crate) use foundation::bus::HearingEmitter;
pub(crate) use foundation::connections_cmd::*;
pub(crate) use foundation::diagnostics_cmd::*;
pub(crate) use foundation::models_cmd::*;
pub(crate) use foundation::settings_cmd::*;
pub(crate) use startup::*;
pub(crate) use system_cmd::*;
pub(crate) use window::*;

use std::sync::{Arc, Mutex, RwLock};

use tauri::{AppHandle, Emitter as TauriEventEmitter, Manager};

use foundation::hearing::HearingManager;
use foundation::hotkey::{HotkeyManager, HotkeyStatus, InputEnvironmentCheck};
use kotone_core::connection::{Connection, ConnectionResolver, SecretStore};
use kotone_core::inject::{FocusBackend, Injector};
use kotone_core::settings::{self, Settings, SettingsRepository};
use kotone_core::{log, process_log};
use kotone_platform_windows::inject::{WinFocusBackend, WindowsKeyPorts};
use kotone_platform_windows::{audio as platform_audio, autostart, elevation, playback};
use kotone_stt::hearing::audio::AudioDevice;
use kotone_stt::hearing::orchestrator::{Emitter, Orchestrator};
use kotone_stt::hearing::stt::{EngineInfo, EngineRegistry};
use kotone_stt::model;

/// 全局共享状态：settings 双端共享，orchestrator 是唯一业务状态所有者
pub struct SharedState {
    pub settings: Arc<RwLock<Settings>>,
    settings_repository: Arc<SettingsRepository>,
    settings_load_warning: Mutex<Option<String>>,
    pub orchestrator: Arc<Orchestrator>,
    pub engines: Arc<EngineRegistry>,
    pub connections: Arc<dyn ConnectionResolver>,
    pub secrets: Arc<dyn SecretStore>,
    /// 发到游戏的唯一入口和那一把输入锁（ADR 041，`game_chat.rs`）：全进程只有这一份。
    pub game_chat: Arc<kotone_core::output::game_chat::GameChat>,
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
        // 关闭按钮不退出应用：main / 弹幕窗口 CloseRequested 一律转 hide（托盘常驻）；
        // 仅托盘菜单「退出」（app.exit）真正结束进程。
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == foundation::overlay::PASSTHROUGH {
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

            // 首次运行：默认配置（~/.kotone/）
            let loaded_settings = settings::load_with_diagnostic();
            let settings_load_warning = loaded_settings.warning;
            let mut settings = loaded_settings.settings;
            // 她的声音（ADR 048）：模型配置里的明文 Key（火山 Access Token、讯飞 APISecret）挪进凭据库，
            // 自定义语音接口以前的隐含默认值写明；改了就存盘。凭据库装给 kotone-core，引擎查“配好没有”时用。
            kotone_core::model_secrets::install(Arc::new(kotone_ai::secrets::KeyringSecretStore));
            // 她的设置说明 `plugins.*` 里“现有插件”那一段照内置插件的清单生成（第 4 步 9e-2，地基不认插件）
            plugins::host::builtin::guide_her_settings();
            // 启动时的设置升级只存一次（`upgrade_on_start` 先读配置文件原文：对局复盘的旧开关 `agent.matchRecap`，ADR 069
            // 第 3 期删掉，复盘成了游戏库自带的自动化，开关就是那一条的开关——读进来时已经丢掉、照默认（开），玩家关过的给
            // “变了什么”记一笔，ADR 072；旧的“自动卡片”总开关 `agent.autoCards.enabled` 同样，ADR 068 收尾；前面哪样迁移先存了盘，
            // 原文里就看不到它们了）
            let upgraded = kotone_core::upgrade::upgrade_on_start(
                &settings::config_path(),
                &mut settings,
                |settings| {
                    let secrets_moved = kotone_core::model_secrets::migrate(
                        settings,
                        &kotone_ai::secrets::KeyringSecretStore,
                    );
                    let voice_changed = foundation::tts_online::migrate_settings(settings);
                    // 玩家按游戏选过的本体发聊天方法（`keys` / `console`，ADR 069 第 2 期下半删掉）换成游戏库的（ADR 072）
                    let retired = kotone_core::output::method::retire_builtin_chat_methods(
                        &mut settings.game_methods,
                        plugins::game_library::library::chat_method_id,
                    );
                    // 0.1 的文字处理、识别记录（ADR 070 第 1 期搬进语音输入插件）：换成插件的设置，以前的记录复制一份进插件
                    let (voice_input_changed, voice_input_notes) = plugins::voice_input::upgrade(
                        settings,
                        &kotone_core::settings::kotone_dir(),
                    );
                    // 0.1 / rc 的游戏语音设置（第 4 步 3b 搬上插件桥，ADR 068）：换成插件的设置，记下的原来的默认麦克风写进插件
                    let (game_voice_changed, game_voice_notes) = plugins::game_voice::upgrade(
                        settings,
                        &kotone_core::settings::kotone_dir(),
                    );
                    // 0.1 / rc 的网易云音乐设置、推送开关（第 4 步 4a 搬上插件桥，ADR 068）：换成插件清单第 1 版的设置
                    let (music_changed, music_notes) =
                        plugins::music::upgrade(settings, &kotone_core::settings::kotone_dir());
                    // 0.1 / rc 的原神设置、推送开关、老插件目录里的接收端地址和备份（第 4 步 5a 搬上插件桥，ADR 068）
                    let (genshin_changed, genshin_notes) =
                        plugins::genshin::upgrade(settings, &kotone_core::settings::kotone_dir());
                    // 0.1 / rc 的 CS2 设置、推送开关、端口和令牌、写 cfg 前的备份（第 4 步 7a 搬上插件桥，ADR 068）
                    let (cs2_changed, cs2_notes) =
                        plugins::cs2::upgrade(settings, &kotone_core::settings::kotone_dir());
                    // 0.1 / rc 的同传设置（第 4 步 6a 搬上插件桥，ADR 068）：换成插件清单第 1 版的设置；以前的推送开关
                    // “这局的同传”（6c 删了推送）去掉，关过的记一笔
                    let (interpreter_changed, interpreter_notes) =
                        plugins::interpreter::upgrade(settings);
                    // 英雄联盟对局中的六个推送开关（第 4 步 8b-1 删了推送，成了自带的自动化）去掉，关过的记一笔
                    let (lol_changed, mut lol_notes) = plugins::lol::upgrade(settings);
                    // 英雄联盟搬上插件桥（第 4 步 8d-2b，ADR 068）：旧插件表存的设置（第 0 版）换成清单第 1 版、偏好写进插件的
                    // 数据目录；旧数据目录里的卡片快照、统计缓存带过去。排在上一步后面（关过三选一的 watchAugments 先搬成关）
                    let (lol_bridge_changed, lol_bridge_notes) = plugins::lol::upgrade_to_bridge(
                        settings,
                        &kotone_core::settings::kotone_dir(),
                    );
                    lol_notes.extend(lol_bridge_notes);
                    let changed = secrets_moved
                        | voice_changed
                        | !retired.is_empty()
                        | voice_input_changed
                        | game_voice_changed
                        | music_changed
                        | genshin_changed
                        | cs2_changed
                        | interpreter_changed
                        | lol_changed
                        | lol_bridge_changed;
                    let mut notes = retired;
                    notes.extend(voice_input_notes);
                    notes.extend(game_voice_notes);
                    notes.extend(music_notes);
                    notes.extend(genshin_notes);
                    notes.extend(cs2_notes);
                    notes.extend(interpreter_notes);
                    notes.extend(lol_notes);
                    (changed, notes)
                },
            );
            match upgraded {
                Ok(notes) if !notes.is_empty() => {
                    for note in &notes {
                        log::log(&format!("升级（ADR 072）：{note}"));
                    }
                    foundation::hotkey_bind::remember_upgrade_notes(&notes);
                }
                Ok(_) => {}
                Err(_) => log::log("启动时迁移设置以后没能存盘，下次启动再试"),
            }
            process_log::set_recording_enabled(settings.diagnostics.recording);
            let mut app_started =
                process_log::ProcessEvent::new(process_log::app_session_id(), "app_started");
            app_started.context.engine_id = Some(settings.stt_engine.clone());
            app_started.context.model_id =
                Some(model::active_model_from(&settings, &settings.stt_engine));
            // 现在在玩的游戏（游戏库的状态；启动时一般还没有，ADR 069 第 4 期以前记“当前游戏配置”）
            app_started.context.profile_id = kotone_core::known_games::current();
            app_started.context.elevated = Some(elevation::is_elevated());
            let _ = process_log::record(app_started);

            // 自启动提权已前移到 run() 顶部（auto_elevate_before_tauri_init）：
            // 单实例插件初始化早于 setup，父进程若在此才 runas 退出，提权子进程
            // 会被单实例锁误判为第二实例而自杀，导致「双击无反应」。

            // 认游戏、启动、图标、自己加的游戏只认游戏库的（ADR 069 第 2 期）：第一次从旧的游戏配置搬一次（旧目录不删）；登记
            // 游戏库关着时的数据退路（待玩家定）。内置的游戏配置不再落盘（ADR 069 第 4 期删了）
            plugins::game_library::library::init();
            // 她的游戏记忆：旧的游戏配置里玩家写的陪玩说明搬一次（ADR 072，伙伴那一块）
            companion::game_notes::upgrade();
            // 识别时的热词经桥向插件要（ADR 069 第 2 期下半）
            plugins::host::install_hotwords();
            // 权限表（ADR 059）：第一次从原来的地方导入（她的权限、两个开关、browser-sites.json，旧文件不删）；以后以表为准，
            // 她那一行照 config.json 刷新（「设置 → 权限」页改的就是它）
            kotone_core::permissions::store::current(
                &settings.agent.permissions,
                &kotone_core::known_games::games_or_library(),
            );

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
            companion::roles::remember(&settings.agent.role_id);
            let settings = Arc::new(RwLock::new(settings));
            let settings_repository = Arc::new(SettingsRepository::new(settings.clone()));
            let mut registry = EngineRegistry::new();
            kotone_stt::register_builtin(&mut registry);
            let engines = Arc::new(registry);
            let secrets: Arc<dyn SecretStore> = Arc::new(kotone_ai::secrets::KeyringSecretStore);
            let connections: Arc<dyn ConnectionResolver> = Arc::new(
                kotone_ai::secrets::SecretBackedResolver::new(settings.clone(), secrets.clone()),
            );
            let emitter: Arc<dyn Emitter> = Arc::new(HearingEmitter {
                app: app.handle().clone(),
            });
            // 本体的按键发法（ADR 061 第 4 期）：按键、打字经地基电脑操作的那一处（foundation/computer 的 WindowsInject），
            // 剪贴板、挡键窗口、控制台通道的文件由平台给
            let injector: Arc<dyn Injector> =
                Arc::new(kotone_core::output::game_chat::KeysMethod::new(
                    Arc::new(foundation::computer::session::WindowsInject),
                    Arc::new(WindowsKeyPorts::new()),
                ));
            let focus: Arc<dyn FocusBackend> = Arc::new(WinFocusBackend);
            // 发到游戏的唯一入口和那一把输入锁（ADR 041 D4）：game_chat.send、自动化的 chat()、game.act、
            // 按键程序共用这一份。
            let game_chat = kotone_core::output::game_chat::GameChat::new(
                injector.clone(),
                focus.clone(),
                kotone_core::input_lock::InputLock::new(),
                settings.clone(),
            );
            // 方法登记（ADR 061 第 4 期）：三个入口共用那一份；插件桥新宿主里的方法每次挑时现取，挑中工具方法就回调
            // 插件（ADR 065 第 3 期）。前台是插件登记的窗口时交给插件（ADR 041 D3：英雄联盟客户端，选英雄、房间里不按键）：
            // 第 4 步 8d-2b 起是英雄联盟经桥登记的窗口方法（8c），以前老插件表的发法（`with_providers`）8d-2b 不接了、8d-3 连入口那一头一起删了
            let game_chat = Arc::new(
                game_chat
                    .with_methods(foundation::output::methods::table().clone())
                    .with_live_methods(foundation::output::methods::live)
                    .with_method_callback(Arc::new(plugins::host::EntryCallback::global()))
                    // 发出去了：「设置 → 声音」的发送音效（ADR 070 第 2 期：谁发的都响）
                    .with_on_sent({
                        let app = app.handle().clone();
                        move |_| foundation::bus::play_send_sound(&app)
                    }),
            );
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
            app.manage(foundation::computer::ComputerUse::default());
            app.manage(foundation::hearing::app_audio::VoiceListen::default());
            app.manage(companion::key_request::KeyRequests::default());
            app.manage(ui_open::UiOpenReplies::default());
            app.manage(companion::browser::BrowserRuntime::default());
            // 插件 MCP App 的回环代理（ADR 039 D5）：每个插件第一次显示 App 时才起
            app.manage(plugins::host::apps_proxy::Proxies::default());
            let assistant_runtime =
                companion::assistant::initialize(app.handle(), settings.clone());
            // 地基的输出（ADR 061）：唯一的说话队列和弹幕位置（开麦前后要记“玩家在说话”，先建好）
            // 当前会话（锚点地基表）：现在是哪段会话、它的角色是谁由伙伴登记（对话归伙伴；输出用它的角色的声音）
            app.manage(foundation::session::init(companion::roles::current_session));
            // 说话队列的参数照设置（`kotone.output.speech.*`，ADR 073）；改了在设置保存时换进去
            let speech_settings = settings.read().unwrap().output.speech;
            app.manage(foundation::output::init(
                companion::voice_reply::remember_spoken,
                speech_settings,
            ));
            // 覆盖层（ADR 074）：穿透层上的弹幕位置、哪几层有内容
            app.manage(foundation::overlay::init());

            // 地基·听（ADR 056）：麦克风、识别引擎注册表、识别会话；呼叫、唤醒、追问、同传都只问它就绪没有。
            // 就绪缓存在热键钩子读的那个原子量上：钩子、入场票据、编排器、呼叫、唤醒是同一份。
            let hearing = Arc::new(kotone_stt::hearing::Hearing::with_ready_cell(
                settings.clone(),
                engines.clone(),
                audio_backend.clone(),
                kotone_core::hotkey_options::hearing_ready_cell(),
            ));
            #[allow(unused_mut)] // vad-silero feature 关闭时无可变接线
            let mut orchestrator =
                Orchestrator::new(settings.clone(), engines.clone(), audio_backend, emitter)
                    .with_secrets(secrets.clone());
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
                connections,
                secrets,
                game_chat,
            });
            app.manage(HotkeyManager::new(app.handle(), orchestrator.clone()));
            app.manage(HearingManager::new(hearing));
            app.manage(ResourceMonitor(Mutex::new(sysinfo::System::new())));
            app.manage(assistant_runtime);
            app.manage(foundation::speech_models::SpeechModelManager::default());
            app.manage(foundation::ocr_engines::OcrEngines::new(app.handle()));
            app.manage(foundation::output::game_chat_read::ChatTracking::default());
            app.manage(automation::AutomationManager::open());
            // 本体不再内置任何自动化（ADR 067 第 5 期）：以前装进玩家库里的那几条处理一次（升级，只做一次）
            automation::retire_builtins(app.handle());
            // 游戏中心的 `game.*` 不会再发生（ADR 069 第 4 期）：玩家写的自动化的触发照游戏库的对照表改写一次（升级，只做一次）
            automation::rename_retired_events(app.handle());
            automation::start_schedules(app.handle());
            // 内置琴音 Agent：对话存储与运行状态（ADR 014 / 015）
            app.manage(companion::agent::AgentRuntime::open());
            // 上次退出时还压着、没记进对话的自动卡片：空下来接着记（ADR 039 D3）
            companion::agent::resume_held_cards(app.handle());
            // 事件总线（ADR 057）：插件发事件以前装上事件目录、接上订阅方（界面出口、自动化的触发）
            foundation::bus::start(app.handle());
            // 能力目录（ADR 058）：“现在在玩什么”从这里开始记总线上的游戏事件（游戏中心开始发以前）
            foundation::catalog::start();
            automation::start_triggers(app.handle());
            // 状态条件触发（ADR 075 第 3 期）：订阅状态表里开着的 on.when 用到的命名空间
            automation::start_state_triggers(app.handle());
            // 插件（ADR 038）：各自开后台循环（英雄联盟：客户端开着时盯对局阶段，进加载界面先查这局的战绩）
            plugins::plugins::init();
            // 插件桥的新宿主（ADR 065 第 2 期）：现在里面还没有插件，内置插件第 4 步迁过来
            plugins::host::init(app.handle());
            // “听”和插件的现状一变就写进状态表的 kotone 命名空间（ADR 075 第 3 期）：插件宿主起来以后先写一次
            foundation::catalog::start_live(app.handle());
            // 热键只剩两种（ADR 063 第 2 期）：以前的“调一个工具”“打开一个页面”热键变成自动化，在登记热键以前
            foundation::hotkey_bind::upgrade_on_start(app.handle());
            // 琴音原来的名字和头像记进她的角色卡（只做一次）。
            companion::roles::migrate(app.handle());
            // 填充话（“我看看”“稍等哈”……）先合成好（ADR 029 §四）。等启动的事忙完再做。
            let fillers_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                companion::fillers::refresh(&fillers_app);
            });
            // 游戏中心（ADR 036）ADR 069 第 4 期删了：看进程和前台窗口、游戏开了关了的事件是游戏库插件的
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
            create_startup_windows(app.handle());
            for label in ["main", foundation::overlay::PASSTHROUGH] {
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
                if let Err(e) = manager.register_with_settings(app.handle(), &current) {
                    log::log(&format!("startup hotkey register failed: {e}"));
                }
            }
            tray::refresh(app.handle());

            // 本地模型默认不加载，只有开了「打开 Kotone 时加载」（ui.autoStart）才在启动时加载
            // （模型进内存，进度经总线上的 hearing.status 推送）。在线识别没有这一步。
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
            list_connection_presets,
            list_connections,
            upsert_connection,
            delete_connection,
            get_settings_load_warning,
            update_settings,
            list_audio_devices,
            set_audio_device,
            list_stt_engines,
            set_stt_engine,
            get_engine_options,
            get_elevation_status,
            get_hotkey_status,
            check_input_environment,
            foundation::hotkey_table_cmd::get_hotkey_table,
            foundation::hotkey_table_cmd::check_hotkey,
            foundation::hotkey_table_cmd::set_hotkey,
            foundation::hotkey_table_cmd::set_hotkey_options,
            foundation::hotkey_table_cmd::add_hotkey,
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
            open_external,
            get_resource_usage,
            foundation::output::voice::list_speech_voices,
            foundation::output::deliver::preview_reminder,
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
            foundation::overlay::danmaku::get_danmaku,
            foundation::overlay::danmaku::finish_danmaku,
            foundation::overlay::annotations::get_overlay_annotations,
            foundation::stop::debug_stop_everything,
            foundation::speech_models::get_speech_model_status,
            foundation::speech_models::download_speech_model,
            foundation::hearing::wake::wake_status,
            bubble::bubble_snapshot,
            bubble::bubble_preview,
            foundation::overlay::floating::floating_current,
            foundation::overlay::floating::floating_layout,
            foundation::overlay::floating::floating_hover,
            foundation::overlay::floating::floating_input_focus,
            foundation::overlay::floating::floating_close,
            foundation::overlay::floating::floating_drag,
            foundation::overlay::floating::floating_reposition,
            foundation::hearing::wake::wake_download_model,
            foundation::speech_models::cancel_speech_model_download,
            automation::automation_runs,
            automation::automation_saved_list,
            automation::automation_get,
            automation::automation_save,
            automation::automation_confirm,
            automation::automation_tools,
            automation::automation_delete,
            automation::automation_instance_set,
            automation::grants::plugin_automation_grants,
            automation::grants::plugin_automation_grant_set,
            automation::automation_plugin_copies,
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
            foundation::output::ask_player::ask_player_answer,
            foundation::output::ask_player::ask_player_pending,
            foundation::config_cmd::config_undo,
            foundation::config_cmd::config_catalog_search,
            foundation::permissions_cmd::permissions_external_agents,
            foundation::permissions_cmd::permissions_set_external_trust,
            foundation::permissions_cmd::permissions_overview,
            foundation::permissions_cmd::permissions_set_game,
            foundation::permissions_cmd::permissions_revoke_site,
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
            plugins::host::plugin_host_list,
            plugins::host::plugin_host_restart,
            plugins::host::plugin_settings_form,
            plugins::host::plugin_settings_save,
            plugins::host::plugin_host_call_dev,
            plugins::plugins_cmd::plugin_call,
            plugins::plugins_cmd::plugin_page_clicked,
            plugins::plugins_cmd::plugin_app,
            plugins::plugins_cmd::plugin_resource,
            plugins::plugins_cmd::plugin_save_download,
            plugins::game_library::known_games,
            plugins::host::mcp_servers_cmd::mcp_servers_preview,
            plugins::host::mcp_servers_cmd::mcp_servers_import_sources,
            plugins::host::mcp_servers_cmd::mcp_server_add,
            plugins::host::mcp_servers_cmd::mcp_server_remove,
            plugins::host::mcp_servers_cmd::mcp_server_trust,
            plugins::host::mcp_servers_cmd::mcp_server_reconnect,
            plugins::host::mcp_servers_cmd::mcp_server_set_key,
            plugins::host::mcp_servers_cmd::mcp_servers_reload,
            plugins::host::mcp_servers_cmd::mcp_servers_status,
            plugins::host::third_party::remote_watch_retry,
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
            companion::companion::companion_status,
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
                plugins::host::shutdown();
            }
        });
}
