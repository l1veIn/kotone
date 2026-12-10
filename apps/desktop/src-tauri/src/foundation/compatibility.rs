//! Windows 游戏兼容性监测：UIPI 提权状态与独占全屏浮窗保护。

use std::sync::OnceLock;

use tauri::{AppHandle, Emitter, Manager};

use kotone_core::known_games::{self, KnownGame};
use kotone_core::log;
use kotone_platform_windows::{elevation, fullscreen, inject as platform_inject};

use crate::SharedState;

/// 游戏兼容状态：提权链路 + 当前激活 profile 是否处于独占全屏。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ElevationStatus {
    pub elevated: bool,
    pub active_game_elevated: Option<bool>,
    /// 当前游戏是否处于独占全屏；无活动游戏或系统调用失败时为 null。
    pub active_game_fullscreen: Option<bool>,
    /// 当前平台是否支持提权语义（仅 Windows）。
    pub supported: bool,
    /// 管理员身份的说明现在是第几版（设置里的 `adminPromptRevision` 比它小 = 窗口里要先说明一次，ADR 044 D1）。
    /// 隔离实例（设了 KOTONE_HOME）是 0：不参与默认管理员，不说明。
    pub admin_prompt_revision: u32,
    /// 这次启动里已经发现的“用不了”（[`ELEVATION_NEEDED_EVENT`]）：`foreground`（管理员身份的游戏在前面）/
    /// `blocked`（打字或按键真的被拦了）；没有为 null。窗口晚打开时据此补上提示。
    pub notice: Option<&'static str>,
}

/// 认得的游戏（唯一的来源是游戏库，ADR 069 第 2 期）。提权检查、独占全屏监控、“前面是不是游戏”共用这一份；哪个游戏要查
/// 照游戏数据上的标记（`needs_elevated_input`、`exclusive_fullscreen`），这里不写任何游戏。
fn games() -> Vec<KnownGame> {
    known_games::games()
}

/// 当前在玩的游戏（游戏库的状态：在前台的认得的游戏，没有就是最早开的那个，`known_games::current`；ADR 069 第 4 期以前是
/// 设置里的“当前游戏配置”，游戏中心开游戏时切过去）。
fn active_game(_state: &SharedState) -> Option<KnownGame> {
    active_in(games(), known_games::current().as_deref())
}

fn active_in(games: Vec<KnownGame>, active: Option<&str>) -> Option<KnownGame> {
    let active = active?;
    games.into_iter().find(|g| g.id == active)
}

/// 这个程序是不是要做提权提示的游戏：标了 `needs_elevated_input` 的游戏的进程。
fn needs_elevated_input(games: &[KnownGame], process: &str) -> bool {
    games
        .iter()
        .any(|g| g.needs_elevated_input && g.matches(process))
}

/// 这个游戏正在跑的进程（没有进程名的认不出：None，不误报）。
fn pid_of(game: &KnownGame) -> Option<u32> {
    game.process_names
        .iter()
        .find_map(|name| platform_inject::find_pid_by_name(name))
}

/// 当前游戏正在跑的进程。提权检查与独占全屏监控共用这一真源。
pub(crate) fn active_game_pid(state: &SharedState) -> Option<u32> {
    active_game(state).as_ref().and_then(pid_of)
}

/// 当前游戏是不是独占全屏：只看标了 `exclusive_fullscreen` 的游戏。
fn active_game_fullscreen(state: &SharedState) -> Option<bool> {
    let game = active_game(state).filter(|g| g.exclusive_fullscreen)?;
    pid_of(&game).and_then(|pid| {
        if platform_inject::foreground_pid() == Some(pid) {
            fullscreen::is_exclusive_fullscreen_active()
        } else {
            Some(false)
        }
    })
}

pub(crate) fn elevation_status(state: &SharedState) -> ElevationStatus {
    // 提权检查只看标了 `needs_elevated_input` 的游戏
    let active_game_pid = active_game(state)
        .filter(|g| g.needs_elevated_input)
        .as_ref()
        .and_then(pid_of);
    ElevationStatus {
        elevated: elevation::is_elevated(),
        active_game_elevated: active_game_pid.and_then(elevation::is_process_elevated),
        active_game_fullscreen: active_game_fullscreen(state),
        supported: cfg!(windows),
        admin_prompt_revision: if isolated() {
            0
        } else {
            elevation::ADMIN_PROMPT_REVISION
        },
        notice: NOTICE.get().copied(),
    }
}

/// Kotone 不是管理员身份（UAC 点了“否”、或者关着“启动时以管理员身份运行”）而管理员身份的游戏在前面时
/// （ADR 044 D1），通知主窗口说清楚哪些用不了、给“以管理员身份重开”。载荷 `{reason}`：`foreground`
/// （发现前面是管理员身份的游戏）/ `blocked`（打字或按键真的被拦下了，[`platform_inject::elevation_refusal`]，
/// 她自己也会从工具结果里看到原因，用语音告诉玩家）。每次启动最多说一次。
pub(crate) const ELEVATION_NEEDED_EVENT: &str = "kotone://elevation-needed";

/// 隔离实例（设了 KOTONE_HOME：开发、测试、外部 Agent 的独立实例）：不参与默认管理员（见 `startup.rs`）。
fn isolated() -> bool {
    std::env::var_os("KOTONE_HOME").is_some()
}

/// 这次启动已经说过的那一次（[`ElevationStatus::notice`]）。
static NOTICE: OnceLock<&'static str> = OnceLock::new();

fn notify_elevation_needed(app: &AppHandle, reason: &'static str) {
    if NOTICE.set(reason).is_ok() {
        log::log(&format!("elevation: notice {reason}"));
        let _ = app.emit(
            ELEVATION_NEEDED_EVENT,
            serde_json::json!({ "reason": reason }),
        );
    }
}

/// 这个程序的窗口是不是要提示的游戏的：标了 `needs_elevated_input` 的游戏的进程，或者插件清单 `[[methods]]` 登记了要往里打字的窗口。
fn is_game_window(process: &str) -> bool {
    is_game_window_in(&games(), method_windows(), process)
}

fn is_game_window_in(games: &[KnownGame], method_windows: &[String], process: &str) -> bool {
    needs_elevated_input(games, process)
        || method_windows
            .iter()
            .any(|w| w.eq_ignore_ascii_case(process))
}

/// 内置插件清单 `[[methods]]` 登记的窗口（插件声明要在特定客户端窗口里发聊天时使用）。
/// 英雄联盟选人阶段客户端发聊天已移除，目前没有内置插件声明窗口；保留此检查以兼容后续声明 `windows` 的插件。
fn method_windows() -> &'static [String] {
    static WINDOWS: OnceLock<Vec<String>> = OnceLock::new();
    WINDOWS.get_or_init(|| {
        crate::plugins::host::builtin::BUILTINS
            .iter()
            .filter_map(|b| kotone_plugin::Manifest::from_toml(b.manifest).ok())
            .flat_map(|m| m.methods.into_iter().flat_map(|method| method.windows))
            .collect()
    })
}

/// 打字 / 按键被拦下时说一次；Kotone 不是管理员身份时，每 2 秒看一次前面是不是管理员身份的游戏，看到了说一次就停。
pub(crate) fn watch_input_refusals(app: AppHandle) {
    let refused = app.clone();
    platform_inject::set_elevation_listener(move || {
        notify_elevation_needed(&refused, "blocked");
    });
    if !cfg!(windows) || elevation::is_elevated() || isolated() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kotone-elevation-watch".into())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if NOTICE.get().is_some() {
                break;
            }
            let Some(pid) = platform_inject::foreground_pid() else {
                continue;
            };
            if pid == std::process::id() || elevation::is_process_elevated(pid) != Some(true) {
                continue;
            }
            let Some(name) = platform_inject::process_name_from_pid(pid) else {
                continue;
            };
            if is_game_window(&name) {
                notify_elevation_needed(&app, "foreground");
                break;
            }
        });
}

/// 设置窗口隐藏/停留在其它分页时仍监控活动游戏。检测到独占全屏后发事件（设置页记住提示）。
/// （原来还会藏起语音输入的输入条，输入条删了，ADR 056 第 2 期。）任务随 AppHandle 生命周期结束，
/// 不持有任何设置锁跨 await。
pub(crate) fn start_fullscreen_monitor(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut warned = false;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let Some(state) = app.try_state::<SharedState>() else {
                break;
            };
            // 覆盖层的穿透层有内容时，游戏一进独占全屏就收起（ADR 074）：平时穿透层空着，这里不多查
            if crate::foundation::overlay::has_content(&app)
                && crate::foundation::overlay::exclusive_fullscreen()
            {
                crate::foundation::overlay::on_exclusive_fullscreen(&app);
            }
            let is_fullscreen = active_game_fullscreen(&state) == Some(true);
            if is_fullscreen && !warned {
                warned = true;
                let _ = app.emit(
                    "kotone://fullscreen-warning",
                    serde_json::json!({ "exclusiveFullscreen": true }),
                );
                log::log("exclusive fullscreen game detected");
            } else if !is_fullscreen && warned {
                warned = false;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, process: &str, elevated: bool, fullscreen: bool) -> KnownGame {
        KnownGame {
            id: id.into(),
            name: id.into(),
            process_names: vec![process.into()],
            launch_path: String::new(),
            icon: None,
            needs_elevated_input: elevated,
            exclusive_fullscreen: fullscreen,
            chat_region: None,
        }
    }

    /// 内置插件清单 `[[methods]]` 登记的窗口会被识别为游戏窗口（忽略大小写）；
    /// 英雄联盟选人阶段客户端发聊天已移除，当前没有内置插件声明客户端窗口，无关进程也不算。
    #[test]
    fn method_windows_are_recognized_as_game_windows() {
        assert!(method_windows().is_empty());
        let games = vec![game("lol", "League of Legends.exe", true, true)];
        let client_windows = vec![kotone_plugin_lol::client::CLIENT_PROCESS.to_string()];
        assert!(is_game_window_in(
            &games,
            &client_windows,
            "league of legends.exe"
        ));
        assert!(is_game_window_in(
            &games,
            &client_windows,
            &kotone_plugin_lol::client::CLIENT_PROCESS.to_ascii_lowercase()
        ));
        assert!(!is_game_window_in(
            &games,
            &[],
            kotone_plugin_lol::client::CLIENT_PROCESS
        ));
        assert!(!is_game_window("notepad.exe"));
    }

    /// ADR 069 第 2 期：哪个游戏要提权提示、独占全屏保护照游戏库数据上的标记，地基这里不写游戏。游戏库自带的游戏都标着（和
    /// 有标记以前一样：地基对所有认得的游戏都查），玩家自己加的缺省也标着；去掉标记的不查。
    #[test]
    fn the_checks_follow_the_flags_on_the_game_data() {
        let games = vec![
            game("a", "A.exe", true, true),
            game("b", "B.exe", false, false),
        ];
        assert!(needs_elevated_input(&games, "a.EXE"));
        assert!(!needs_elevated_input(&games, "B.exe"), "没标的不提示");
        assert!(!needs_elevated_input(&games, "C.exe"));
        assert_eq!(
            active_in(games.clone(), Some("b")).map(|g| g.exclusive_fullscreen),
            Some(false)
        );
        assert!(active_in(games.clone(), None).is_none());
        // 游戏库写进状态表的那一份（地基运行时读的）：自带的游戏都标着两个
        let store = kotone_core::state::StateStore::new();
        let tracker = kotone_plugin_game_library::watch::Tracker::new(
            kotone_plugin_game_library::watch::known_games(),
        );
        let id = kotone_plugin_game_library::ID;
        store
            .put(&kotone_core::state::Owner::plugin(id), id, tracker.state())
            .unwrap();
        let builtin = known_games::games_in(&store, &[id.to_string()]);
        assert_eq!(builtin.len(), 6);
        for g in &builtin {
            assert!(g.exclusive_fullscreen, "{}", g.id);
            let expect_elevated = g.id != "delta-force";
            assert_eq!(g.needs_elevated_input, expect_elevated, "{}", g.id);
            for process in &g.process_names {
                assert_eq!(
                    needs_elevated_input(&builtin, process),
                    expect_elevated,
                    "{}: {process}",
                    g.id
                );
            }
        }
    }
}
