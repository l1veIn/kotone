//! 认游戏、启动、图标、玩家自己加的游戏（ADR 069 第 2 期）：唯一的来源是游戏库插件的数据。
//!
//! - **运行时**，地基（独占全屏、提权提示、热键的“只在游戏里”）经插件桥：读状态表里**声明了游戏信号的内置插件**的命名空间的
//!   `known`（游戏库写的，[`game_signal_plugins`]；和 `on_game` 认“游戏开了 / 关了”同一个机制，本体不写插件 id、事件名），照游戏
//!   数据上的标记做。游戏库被玩家关了、崩了，宿主清空它的命名空间，这些就不生效（ADR 069：关掉游戏库，热键的“只在游戏里”就
//!   不触发了）。
//! - **游戏库关着时的数据退路**：仅保留 `known_games::games_or_library` 所需最小只读退路（[`DataFallback`]），
//!   用于权限表防绕过、`game.act` 认游戏与聊天区。聊天键、频道与热词已完全收归语音输入插件，不再从游戏库提供退路。
//! - 升级到 0.2.0（ADR 072 搬迁表）：第一次启动时游戏库从旧的游戏配置目录搬玩家自己加的游戏、自带游戏改过的几项（只搬一次，
//!   游戏库在自己的数据里记着），记几笔给“0.2.0 变了什么”那一页。旧的游戏配置目录（`~/.kotone/profiles/`）不删。

use std::path::PathBuf;
use std::sync::Arc;

use kotone_core::known_games::KnownGame;
use kotone_plugin_game_library::library::{Library, Region};

/// 游戏库的数据目录：宿主给插件分配的 `<KOTONE_HOME>/plugins/<id>/data`（`PluginHost::plugin_dir` 同一个规矩，测试锁着）。
pub(crate) fn data_dir() -> PathBuf {
    crate::startup::upgrade::game_library_dir(&kotone_core::settings::kotone_dir())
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

/// 启动时（读认得的游戏的那些以前）：搬一次旧的游戏配置；地基运行时从状态表读认得的游戏；
/// 登记只读游戏列表退路（供 `known_games::games_or_library` 权限表防绕过与认游戏使用）。
pub(crate) fn init() {
    kotone_core::known_games::read_from(|| {
        crate::plugins::host::host()
            .map(game_signal_plugins)
            .unwrap_or_default()
    });
    // 升级（ADR 069 / 072）：搬自己加的游戏、改过的几项（只搬一次；和升级链测试同一份）
    // 这一步崩了只记一笔（`startup::upgrade::guarded`），退路照样登记上
    let home = kotone_core::settings::kotone_dir();
    let library =
        crate::startup::upgrade::guarded(&home, crate::startup::upgrade::STEP_GAME_LIBRARY, || {
            crate::startup::upgrade::game_library(&home).0
        })
        .unwrap_or_else(|| Library::open(data_dir()));
    kotone_core::known_games::install_fallback(Arc::new(DataFallback(library)));
}

/// 游戏库关着时的只读游戏列表退路：只读游戏库的数据文件，供 `kotone_core::known_games::games_or_library` 使用。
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

fn region(r: Region) -> kotone_core::known_games::ChatRegion {
    kotone_core::known_games::ChatRegion {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    }
}

impl kotone_core::known_games::Fallback for DataFallback {
    fn games(&self) -> Vec<KnownGame> {
        self.0.games().into_iter().map(known).collect()
    }

    /// 游戏库没在跑时认“现在在玩的游戏”用（`known_games::current_game`）。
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

    /// 游戏库关着时的只读退路读的就是游戏库的数据：认得的游戏、两个兼容标记、聊天区和游戏库自己读到的一样。
    #[test]
    fn the_fallback_reads_the_game_library() {
        let dir = tempfile::tempdir().unwrap();
        let fallback = DataFallback(Library::open(dir.path()));
        let builtin = fallback.games();
        assert!(!builtin.is_empty());
        assert!(builtin.iter().all(|g| g.exclusive_fullscreen));
        assert!(builtin.iter().any(|g| g.needs_elevated_input));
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
}
