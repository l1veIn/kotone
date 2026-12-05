//! 启动：命令行参数（后台、新手向导）、启动前自动提权、创建启动时的窗口。

use super::*;

#[path = "startup_upgrade.rs"]
pub(crate) mod upgrade;

/// 启动时如何处理新手向导。
///
/// - auto：仅配置中尚未完成时显示（正式用户默认）
/// - always：本次强制显示，但不重置持久化完成标记（回归测试）
/// - never：本次强制跳过（自动化/故障排查）
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OnboardingLaunchMode {
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartupOptions {
    pub(crate) onboarding: OnboardingLaunchMode,
    /// `--background`：只驻留托盘，不打开设置窗口、不抢焦点（供 Agent / `kotone-cli app launch`）。
    pub(crate) background: bool,
}

pub(crate) fn has_background_flag<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|a| a.as_ref() == "--background")
}

pub(crate) fn parse_onboarding_launch_mode<I, S>(args: I) -> OnboardingLaunchMode
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut mode = OnboardingLaunchMode::Auto;
    let mut expect_value = false;
    for arg in args {
        let arg = arg.as_ref();
        let value = if expect_value {
            expect_value = false;
            Some(arg)
        } else if arg == "--onboarding" {
            expect_value = true;
            None
        } else {
            arg.strip_prefix("--onboarding=")
        };
        mode = match value {
            Some("always") => OnboardingLaunchMode::Always,
            Some("never") => OnboardingLaunchMode::Never,
            Some("auto") => OnboardingLaunchMode::Auto,
            _ => mode,
        };
    }
    mode
}

#[tauri::command]
pub(crate) fn get_startup_options(options: tauri::State<StartupOptions>) -> StartupOptions {
    options.inner().clone()
}

/// 单实例插件（tauri-plugin-single-instance 2.4 的 Windows 实现，`platform_impl/windows.rs`）用的名字和转交格式：
/// 互斥锁 `{identifier}-sim`、消息窗口类名 `-sic` / 标题 `-siw`、`WM_COPYDATA` 的 dwData 1542、
/// 内容 `工作目录|参数1|参数2…\0`。插件升级时 `single_instance_protocol_is_pinned` 会提醒回来核对。
const SINGLE_INSTANCE_ID: &str = "com.l1vein.kotone";
const SINGLE_INSTANCE_COPYDATA: usize = 1542;

#[cfg(windows)]
fn single_instance_window() -> (String, String) {
    (
        format!("{SINGLE_INSTANCE_ID}-sic"),
        format!("{SINGLE_INSTANCE_ID}-siw"),
    )
}

/// 自启动提权要的两项（`runAsAdminOnStart`、`adminPromptRevision`）：只读配置原文、不写盘（`settings::peek_elevation`）。启动时在
/// 升级前的备份之前读，升级链测试也从这一步开始跑。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn elevation_prefs(config: &std::path::Path) -> (bool, u32) {
    settings::peek_elevation(config)
}

/// 自启动提权（§10 R-1、ADR 044 D1）：已经用现在的说法问过、设置开启、当前未提权且不是后台启动（`--background`）时，
/// runas 重启自身并立即退出。
/// 还没问过（`adminPromptRevision` 旧）时不重开：窗口里先说明一句（`AdminExplainDialog`），玩家点「好」再弹 UAC。
///
/// 必须在 Tauri Builder 初始化之前执行：单实例插件在插件初始化阶段创建
/// 命名互斥锁，若在 setup() 里才 runas，未提权父进程已持有该锁——提权子进程
/// 会把自己当成「第二实例」，把参数转发给正在退出的父进程后自杀，父进程随后
/// 也退出，表现为「双击后没有任何窗口」（0.1.4 用户反馈）。在这里提前判定并
/// std::process::exit，父进程从不触碰单实例锁 / WebView2，子进程是唯一实例。
///
/// 已经有一个 Kotone 在跑时不弹 UAC（只是要把它的窗口唤出来）：打得开它的互斥锁就交给单实例插件转交；
/// 打不开（它是管理员身份、这次是普通权限，ADR 044 默认管理员以后最常见：玩家再双击图标）时插件会以为
/// 自己是第一个、再起一份，所以这里照插件的格式自己转交（管理员那份在 [`create_startup_windows`] 里放开了
/// `WM_COPYDATA`），然后退出。
///
/// 防循环：子进程带 ELEVATED_RETRY_ARG 标记；用户取消 UAC 时 ShellExecuteExW
/// 直接返回错误，本进程按普通权限继续启动（不退出）。
#[cfg(windows)]
pub(crate) fn auto_elevate_before_tauri_init() {
    // 隔离实例（设了 KOTONE_HOME：开发、测试、外部 Agent 的独立实例）不参与默认管理员，和不参与单实例一样：
    // 不弹 UAC、窗口里也不说明（`compatibility::elevation_status` 报的版本是 0）
    if std::env::var_os("KOTONE_HOME").is_some() {
        return;
    }
    // 只读原文里的两项、不写盘（升级前的备份在后面，`settings::load` 读配置会写盘，第 4 步 10b 审查）
    let (run_as_admin_on_start, admin_prompt_revision) = elevation_prefs(&settings::config_path());
    let elevated = elevation::is_elevated();
    match elevation::running_instance(&format!("{SINGLE_INSTANCE_ID}-sim")) {
        elevation::RunningInstance::None => {}
        elevation::RunningInstance::Reachable => return,
        elevation::RunningInstance::Elevated => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let args = std::env::args().collect::<Vec<_>>().join("|");
            let (class, title) = single_instance_window();
            let payload = format!("{}|{args}", cwd.to_string_lossy());
            if !elevation::forward_to_instance(&class, &title, SINGLE_INSTANCE_COPYDATA, &payload) {
                eprintln!("[kotone] 管理员身份的 Kotone 在运行，没能把窗口唤出来");
            }
            std::process::exit(0);
        }
    }
    // 后台启动（--background）不弹 UAC：安全桌面会把玩家从全屏游戏里拽出来（ADR 043 D6 同一条规矩）
    if !elevation::should_auto_elevate(
        run_as_admin_on_start,
        admin_prompt_revision,
        elevated,
        elevation::retry_marker_present(),
        has_background_flag(std::env::args()),
    ) {
        return;
    }
    match elevation::restart_for_auto_elevate() {
        Ok(()) => {
            // 提权副本已拉起：立刻退出，不做任何 Tauri/WebView2 初始化。
            std::process::exit(0);
        }
        Err(e) => eprintln!("[kotone] 自动提权重启失败: {e}"),
    }
}

/// 建启动时就要有的窗口（`tauri.conf.json` 里标了 `create: false`）：覆盖层的穿透层（弹幕）、悬浮窗（她一开口就要出来）、主窗口。
///
/// 这些窗口建的时候都藏着，配置里都是 `focus: false`：建窗口时要焦点，WebView2 会把键盘焦点移进还藏着的
/// 窗口（wry 的 `MoveFocus`），把它激活成前台，`--background` 启动就抢走了游戏或终端的焦点。要显示设置窗口的
/// 地方（正常启动、托盘、第二个实例、点悬浮窗里的卡片）都用 [`show_and_focus`]。
pub(crate) fn create_startup_windows(app: &tauri::AppHandle) {
    // 管理员身份运行时（ADR 044）：让普通权限再打开的那一次也能把窗口唤出来（见 auto_elevate_before_tauri_init）
    #[cfg(windows)]
    if elevation::is_elevated() && std::env::var_os("KOTONE_HOME").is_none() {
        let (class, title) = single_instance_window();
        if let Err(e) = elevation::allow_unelevated_messages(&class, &title) {
            log::log(&format!(
                "startup: allow second-instance messages failed: {e}"
            ));
        }
    }
    for label in [
        crate::foundation::overlay::PASSTHROUGH,
        crate::foundation::overlay::floating::LABEL,
        "main",
    ] {
        if app.get_webview_window(label).is_some() {
            continue;
        }
        let Some(config) = app
            .config()
            .app
            .windows
            .iter()
            .find(|config| config.label == label)
            .cloned()
        else {
            log::log(&format!("startup: missing window configuration {label}"));
            continue;
        };
        match tauri::WebviewWindowBuilder::from_config(app, &config)
            .and_then(|builder| builder.build())
        {
            // 覆盖层的穿透层（弹幕、屏幕标注）：鼠标穿透（原来在 assistant::start 里设，那时窗口还没建），不进截图（ADR 074
            // “穿透层与悬浮窗一律设 WDA_EXCLUDEFROMCAPTURE”：她 game.look 不会认到自己画的框；代价是录屏、直播里也看不到
            // 弹幕和标注）。调试版里真机脚本设 KOTONE_OVERLAY_CAPTURABLE=1 才截得到它（照悬浮窗的 KOTONE_FLOATING_CAPTURABLE；
            // 发行版不认）。建好就连同 WebView2 控制器一起藏起来（wry 建的控制器默认是“可见”的，窗口没显示也照样当可见的页面
            // 跑）：第一次有内容之前空着的穿透层零开销（ADR 074 第 3 期审查后）。
            Ok(window) if label == crate::foundation::overlay::PASSTHROUGH => {
                let _ = window.set_ignore_cursor_events(true);
                if !(cfg!(debug_assertions)
                    && std::env::var_os("KOTONE_OVERLAY_CAPTURABLE").is_some())
                {
                    crate::exclude_from_capture(&window);
                }
                crate::hide_window(&window);
            }
            Ok(_) => {}
            Err(e) => log::log(&format!("startup: create window {label} failed: {e}")),
        }
    }
}

/// 启动时的设置升级（ADR 072 搬迁表里改 `config.json` 的那几行）：`kotone_core::upgrade::upgrade_on_start` 读进设置以后、存盘以前
/// 调它，改了设置返回 true，带上给“0.2.0 变了什么”的几笔。顺序就是启动的顺序（`lib.rs` 的 setup 调它；外壳的升级链测试
/// `automation::upgrade_chain_tests` 也调它，测的就是启动时真跑的这一段）。`home` 是 `KOTONE_HOME`（插件的旧数据从这里搬），
/// `secrets` 是凭据库（模型配置里的明文 Key 挪进去）。
pub(crate) fn upgrade_settings(
    settings: &mut Settings,
    home: &std::path::Path,
    secrets: &dyn SecretStore,
) -> (bool, Vec<kotone_core::upgrade::notes::Said>) {
    let secrets_moved = kotone_core::model_secrets::migrate(settings, secrets);
    let voice_changed = foundation::tts_online::migrate_settings(settings);
    // 玩家按游戏选过的本体发聊天方法（`keys` / `console`，ADR 069 第 2 期下半删掉）换成游戏库的（ADR 072）
    let retired = kotone_core::output::method::retire_builtin_chat_methods(
        &mut settings.game_methods,
        plugins::game_library::library::chat_method_id,
    );
    // 0.1 的文字处理、识别记录（ADR 070 第 1 期搬进语音输入插件）：换成插件的设置，以前的记录复制一份进插件
    let (voice_input_changed, voice_input_notes) = plugins::voice_input::upgrade(settings, home);
    // 0.1 / rc 的游戏语音设置（第 4 步 3b 搬上插件桥，ADR 068）：换成插件的设置，记下的原来的默认麦克风写进插件
    let (game_voice_changed, game_voice_notes) = plugins::game_voice::upgrade(settings, home);
    // 0.1 / rc 的网易云音乐设置、推送开关（第 4 步 4a 搬上插件桥，ADR 068）：换成插件清单第 1 版的设置
    let (music_changed, music_notes) = plugins::music::upgrade(settings, home);
    // 0.1 / rc 的原神设置、推送开关、老插件目录里的接收端地址和备份（第 4 步 5a 搬上插件桥，ADR 068）
    let (genshin_changed, genshin_notes) = plugins::genshin::upgrade(settings, home);
    // 0.1 / rc 的 CS2 设置、推送开关、端口和令牌、写 cfg 前的备份（第 4 步 7a 搬上插件桥，ADR 068）
    let (cs2_changed, cs2_notes) = plugins::cs2::upgrade(settings, home);
    // 0.1 / rc 的同传设置（第 4 步 6a 搬上插件桥，ADR 068）：换成插件清单第 1 版的设置；以前的推送开关
    // “这局的同传”（6c 删了推送）去掉，关过的记一笔
    let (interpreter_changed, interpreter_notes) = plugins::interpreter::upgrade(settings);
    // 英雄联盟对局中的六个推送开关（第 4 步 8b-1 删了推送，成了自带的自动化）去掉，关过的记一笔
    let (lol_changed, mut lol_notes) = plugins::lol::upgrade(settings);
    // 英雄联盟搬上插件桥（第 4 步 8d-2b，ADR 068）：旧插件表存的设置（第 0 版）换成清单第 1 版、偏好写进插件的
    // 数据目录；旧数据目录里的卡片快照、统计缓存带过去。排在上一步后面（关过三选一的 watchAugments 先搬成关）
    let (lol_bridge_changed, lol_bridge_notes) = plugins::lol::upgrade_to_bridge(settings, home);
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
}

#[cfg(test)]
mod startup_options_tests {
    use super::{has_background_flag, parse_onboarding_launch_mode, OnboardingLaunchMode};
    use kotone_platform_windows::elevation::{should_auto_elevate, ADMIN_PROMPT_REVISION};

    /// 后台启动（外部 Agent、`kotone-cli app launch`）不弹 UAC；正常打开、开机自启（Run 键没有参数）照旧。
    #[test]
    fn background_launches_never_auto_elevate() {
        let decide = |args: &[&str]| {
            should_auto_elevate(
                true,
                ADMIN_PROMPT_REVISION,
                false,
                false,
                has_background_flag(args.iter().copied()),
            )
        };
        assert!(!decide(&["kotone.exe", "--background"]));
        assert!(!decide(&[
            "kotone.exe",
            "--onboarding=never",
            "--background"
        ]));
        assert!(decide(&["kotone.exe"]), "开机自启 / 双击图标");
        assert!(decide(&["kotone.exe", "--onboarding=always"]));
    }

    /// 自己转交给管理员身份的实例时照抄了单实例插件的名字和格式：identifier 改了、插件升级了都要回来核对。
    #[test]
    fn single_instance_protocol_is_pinned() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], super::SINGLE_INSTANCE_ID);
        let lock: Vec<&str> = include_str!("../../../../Cargo.lock")
            .lines()
            .map(str::trim)
            .collect();
        let at = lock
            .iter()
            .position(|l| *l == r#"name = "tauri-plugin-single-instance""#)
            .expect("Cargo.lock 里有 tauri-plugin-single-instance");
        assert_eq!(
            lock[at + 1],
            r#"version = "2.4.3""#,
            "tauri-plugin-single-instance 升级了：核对它的互斥锁名、消息窗口名和 WM_COPYDATA 格式（startup.rs）"
        );
    }

    #[test]
    fn onboarding_mode_defaults_to_auto() {
        assert_eq!(
            parse_onboarding_launch_mode(["kotone.exe"]),
            OnboardingLaunchMode::Auto
        );
    }

    #[test]
    fn onboarding_mode_accepts_equals_and_split_forms() {
        assert_eq!(
            parse_onboarding_launch_mode(["kotone.exe", "--onboarding=always"]),
            OnboardingLaunchMode::Always
        );
        assert_eq!(
            parse_onboarding_launch_mode(["kotone.exe", "--onboarding", "never"]),
            OnboardingLaunchMode::Never
        );
    }

    #[test]
    fn invalid_onboarding_mode_keeps_last_valid_value() {
        assert_eq!(
            parse_onboarding_launch_mode([
                "kotone.exe",
                "--onboarding=always",
                "--onboarding=invalid",
            ]),
            OnboardingLaunchMode::Always
        );
    }
}
