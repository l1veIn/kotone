//! 认游戏、启动、图标、玩家自己加的游戏（ADR 069 第 2 期）：唯一的来源是游戏库插件的数据。
//!
//! - **运行时**，地基（独占全屏、提权提示、热键的“只在游戏里”）经插件桥：读状态表里**声明了游戏信号的内置插件**的命名空间的
//!   `known`（游戏库写的，[`game_signal_plugins`]；和 `on_game` 认“游戏开了 / 关了”同一个机制，本体不写插件 id、事件名），照游戏
//!   数据上的标记做。游戏库被玩家关了、崩了，宿主清空它的命名空间，这些就不生效（ADR 069：关掉游戏库，热键的“只在游戏里”就
//!   不触发了）。
//! - **游戏库关着时的数据退路（待玩家定）**：游戏库没在跑时，发聊天、识别的热词、聊天区、热键冲突检查、`game.act` 认游戏
//!   照旧读游戏库的数据（外壳经插件的 crate 只读同一份文件，[`DataFallback`]、[`fallback_methods`]、[`fallback_hotwords`]）。
//!   锚点第 68 行（关掉游戏库只影响靠它的事件触发的东西）与原则 6（地基不写游戏知识）的取舍待玩家定（进度日志 1c）；定之前取
//!   “玩家看到的不变”。只读：改游戏库的数据只有游戏库自己（它的页面、工具）。ADR 069 第 4 期删了旧的游戏配置那一套写穿的口子。
//! - 升级到 0.2.0（ADR 072 搬迁表）：第一次启动时游戏库从旧的游戏配置目录搬玩家自己加的游戏、自带游戏改过的几项（只搬一次，
//!   游戏库在自己的数据里记着），记几笔给“0.2.0 变了什么”那一页。旧的游戏配置目录（`~/.kotone/profiles/`）不删。

use std::path::PathBuf;
use std::sync::Arc;

use kotone_core::known_games::KnownGame;
use kotone_plugin_game_library::chat::ANY;
use kotone_plugin_game_library::library::Library;

/// 游戏库的数据目录：宿主给插件分配的 `<KOTONE_HOME>/plugins/<id>/data`（`PluginHost::plugin_dir` 同一个规矩，测试锁着）。
pub(crate) fn data_dir() -> PathBuf {
    kotone_core::settings::kotone_dir()
        .join("plugins")
        .join(kotone_plugin_game_library::ID)
        .join("data")
}

/// 声明了游戏信号（清单 `[[events]] signal`）的内置插件：地基从它们的状态表命名空间读认得的游戏。
pub(crate) fn game_signal_plugins(host: &kotone_plugin::host::PluginHost) -> Vec<String> {
    host.ids()
        .into_iter()
        .filter(|id| host.builtin(id) == Some(true))
        .filter(|id| {
            host.manifest(id)
                .is_some_and(|m| m.events.iter().any(|e| e.signal.is_some()))
        })
        .collect()
}

/// 启动时（读认得的游戏的那些以前）：搬一次旧的游戏配置；地基运行时从状态表读认得的游戏；游戏库关着时的数据退路（待玩家定）
/// 登记上。
pub(crate) fn init() {
    kotone_core::known_games::read_from(|| {
        crate::plugins::host::host()
            .map(game_signal_plugins)
            .unwrap_or_default()
    });
    let library = Library::open(data_dir());
    let profiles = kotone_core::settings::kotone_dir().join("profiles");
    match library.import_old_profiles(&profiles) {
        Ok(Some(notes)) => {
            for note in &notes {
                kotone_core::log::log(&format!("游戏库升级（ADR 069 / 072）：{note}"));
            }
            crate::foundation::hotkey_bind::remember_upgrade_notes(&notes);
        }
        Ok(None) => {}
        // 没搬完的下次启动再搬（旧的游戏配置目录不删）
        Err(error) => kotone_core::log::log(&format!(
            "游戏库升级（ADR 069 / 072）：旧的游戏配置没搬完，下次启动再来：{error}"
        )),
    }
    // 聊天键、频道、控制台、等待、粘贴、热词、聊天区（ADR 069 第 2 期下半，搬迁表那一行；和上面分开记，只搬一次）
    match library.import_old_chat(&profiles) {
        Ok(Some(notes)) => {
            for note in &notes {
                kotone_core::log::log(&format!("游戏库升级（ADR 069 / 072）：{note}"));
            }
            crate::foundation::hotkey_bind::remember_upgrade_notes(&notes);
        }
        Ok(None) => {}
        Err(error) => kotone_core::log::log(&format!(
            "游戏库升级（ADR 069 / 072）：旧的聊天键、热词没搬完，下次启动再来：{error}"
        )),
    }
    // 游戏库关着时的数据退路（待玩家定）
    let _ = OPENED.set(data_dir());
    kotone_core::known_games::install_fallback(Arc::new(DataFallback(library)));
}

/// 启动时登记的游戏库数据目录（[`fallback_methods`]、[`fallback_hotwords`] 用；测试、命令行里没有）。
static OPENED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// 游戏库的按键数据经宿主的登记规矩（`kotone_plugin::host::state_methods`，清单里 `keys_in_state` 的那个方法）成为方法：和游戏库
/// 在跑时插件桥登记的一模一样（同 id、同游戏、记成游戏库的方法）。
pub(crate) fn methods_from(library: &Library) -> Vec<kotone_core::output::method::Method> {
    use kotone_core::output::method::{Method, Source};
    use kotone_plugin_game_library as plugin;
    let manifest =
        kotone_plugin::Manifest::from_toml(plugin::MANIFEST).expect("游戏库的清单写对了");
    let state = serde_json::to_value(library.chat_methods()).unwrap_or_default();
    manifest
        .methods
        .iter()
        .filter(|m| m.keys_in_state.is_some())
        .flat_map(|m| kotone_plugin::host::state_methods(plugin::ID, m, Some(&state)))
        .map(|m| Method {
            source: Source::GameLibrary,
            ..m
        })
        .collect()
}

/// 游戏库给这个游戏（旧的“通用” = 没对上游戏时那一份）登记的按键方法的 id（和插件桥登记的同一个规矩，`gameMethods` 升级用）。
pub(crate) fn chat_method_id(game: &str) -> String {
    use kotone_plugin_game_library as plugin;
    let manifest =
        kotone_plugin::Manifest::from_toml(plugin::MANIFEST).expect("游戏库的清单写对了");
    let method = manifest
        .methods
        .iter()
        .find(|m| m.keys_in_state.is_some())
        .expect("游戏库登记了状态表里的按键数据");
    let short = method
        .name
        .strip_prefix(plugin::ID)
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or(&method.name);
    format!("{}/{short}:{}", plugin::ID, library_id(game))
}

/// 游戏库没在跑（玩家关了、崩了、还没起来）时发聊天的方法：游戏库关着时的数据退路，直接读游戏库的数据（[`methods_from`]）；在跑
/// 时是空的（插件桥登记着）。**锚点第 68 行（关掉游戏库只影响靠它的事件触发的东西）与原则 6（地基不写游戏知识）的取舍待玩家定
/// （进度日志 1c）**：定之前取“玩家看到的不变”，关了游戏库发聊天照旧。
pub(crate) fn fallback_methods() -> Vec<kotone_core::output::method::Method> {
    let library = OPENED.get().map(Library::open);
    fallback_methods_with(
        kotone_core::known_games::library_running(),
        library.as_ref(),
    )
}

/// [`fallback_methods`]：游戏库在不在跑、游戏库关着时的数据退路（待玩家定）读的哪一份数据。
pub(crate) fn fallback_methods_with(
    running: bool,
    library: Option<&Library>,
) -> Vec<kotone_core::output::method::Method> {
    match library {
        Some(library) if !running => methods_from(library),
        _ => Vec::new(),
    }
}

/// 游戏库没在跑时识别的热词（同 [`fallback_methods`]，待玩家定）：这个游戏（[`ANY`] / 旧的“通用” = 没对上游戏时）游戏库里的热词。
pub(crate) fn fallback_hotwords(game: &str) -> Vec<String> {
    OPENED
        .get()
        .map(|dir| hotwords_of(&Library::open(dir), game))
        .unwrap_or_default()
}

/// [`fallback_hotwords`]：这一份数据。
pub(crate) fn hotwords_of(library: &Library, game: &str) -> Vec<String> {
    library.hotwords(library_id(game))
}

/// 游戏库关着时的数据退路（待玩家定）：只读游戏库的数据文件，认得的游戏（`kotone_core::known_games::games_or_library`）。
pub(crate) struct DataFallback(pub(crate) Library);

pub(crate) fn known(game: kotone_plugin_game_library::library::Game) -> KnownGame {
    KnownGame {
        id: game.id,
        name: game.name,
        process_names: game.process_names,
        launch_path: game.launch_path,
        icon: game.icon,
        needs_elevated_input: game.needs_elevated_input,
        exclusive_fullscreen: game.exclusive_fullscreen,
        chat_region: game.chat_region.map(region),
    }
}

fn region(r: kotone_plugin_game_library::chat::Region) -> kotone_core::known_games::ChatRegion {
    kotone_core::known_games::ChatRegion {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    }
}

/// 没对上游戏时（`NO_GAME_ID`，以前的“通用”）= 游戏库里没对上游戏时那一份。
fn library_id(id: &str) -> &str {
    if id == kotone_core::known_games::NO_GAME_ID {
        ANY
    } else {
        id
    }
}

impl kotone_core::known_games::Fallback for DataFallback {
    fn games(&self) -> Vec<KnownGame> {
        self.0.games().into_iter().map(known).collect()
    }

    /// 游戏库没在跑时认“现在在玩的游戏”用（`known_games::current_game`，1c 的退路）。
    fn foreground_process(&self) -> Option<String> {
        kotone_platform_windows::inject::foreground_process_name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::known_games::Fallback as _;

    /// 外壳算的数据目录就是宿主分配给插件的那个（插件自己经握手拿到的）。
    #[tokio::test]
    async fn the_data_dir_is_the_one_the_host_gives_the_plugin() {
        let host = kotone_plugin::host::PluginHost::new(
            kotone_plugin::host::HostConfig::new(kotone_core::settings::kotone_dir(), "0.2.0-test"),
            Arc::new(NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
        );
        assert_eq!(
            host.plugin_dir(kotone_plugin_game_library::ID).join("data"),
            data_dir()
        );
        struct NoServices;
        impl kotone_plugin::host::Services for NoServices {}
    }

    /// 游戏库关着时的数据退路（待玩家定）读的就是游戏库的数据：认得的游戏、两个兼容标记、聊天区和游戏库自己读到的一样
    /// （只读；ADR 069 第 4 期删了旧页面写穿的那一半）。
    #[test]
    fn the_fallback_reads_the_game_library() {
        let dir = tempfile::tempdir().unwrap();
        let fallback = DataFallback(Library::open(dir.path()));
        let builtin = fallback.games();
        assert!(!builtin.is_empty());
        assert!(builtin
            .iter()
            .all(|g| g.needs_elevated_input && g.exclusive_fullscreen));
        let library = Library::open(dir.path());
        assert_eq!(
            builtin.iter().map(|g| g.id.clone()).collect::<Vec<_>>(),
            library
                .games()
                .into_iter()
                .map(|g| g.id)
                .collect::<Vec<_>>(),
            "插件自己读到的是同一份"
        );
    }

    /// `gameMethods` 升级换成的方法 id 就是游戏库登记的那个（每个游戏、旧的“通用” = `*`）。
    #[test]
    fn the_upgraded_method_id_is_the_one_the_library_registers() {
        let methods = methods_from(&Library::builtin_only());
        assert!(!methods.is_empty());
        for method in &methods {
            let game = method
                .games
                .first()
                .map_or(kotone_core::known_games::NO_GAME_ID, String::as_str);
            assert_eq!(chat_method_id(game), method.id);
        }
    }
}
