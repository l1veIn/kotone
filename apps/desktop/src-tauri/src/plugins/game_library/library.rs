//! 认游戏、启动、图标、玩家自己加的游戏（ADR 069 第 2 期）：唯一的来源是游戏库插件的数据。
//!
//! - **运行时**，地基（独占全屏、提权提示、热键的“只在游戏里”）经插件桥：读状态表里**声明了游戏信号的内置插件**的命名空间的
//!   `known`（游戏库写的，[`game_signal_plugins`]；和 `on_game` 认“游戏开了 / 关了”同一个机制，本体不写插件 id、事件名），照游戏
//!   数据上的标记做。游戏库被玩家关了、崩了，宿主清空它的命名空间，这些就不生效（ADR 069：关掉游戏库，热键的“只在游戏里”就
//!   不触发了）。
//! - **过渡（第 1e 期删）**：外壳经插件的 crate 直接读写同一份数据（`kotone_plugin_game_library::library::Library`，和插件自己用的
//!   同一份代码、同一个文件，同一个进程里有一把写锁），登记成 `kotone_core::known_games::install`，只给 1e 要删的旧东西用——
//!   旧的游戏配置（`kotone_core::profile`）读的时候盖上认游戏那几项、存的时候写穿过来，所以旧游戏中心、旧设置页「游戏」页、
//!   `game.*` / `profiles.*` 旧工具看到的、改的都是游戏库的（游戏库关着时它们照旧读得到）。命令行 `kotone-cli` 照旧读文件；
//! - 升级到 0.2.0（ADR 072 搬迁表）：第一次启动时游戏库从旧的游戏配置目录搬玩家自己加的游戏、自带游戏改过的几项（只搬一次，
//!   游戏库在自己的数据里记着），记几笔给“0.2.0 变了什么”那一页。

use std::path::PathBuf;
use std::sync::Arc;

use kotone_core::known_games::{GameEdit, IconFile, KnownGame};
use kotone_plugin_game_library::library::{Edit, Icon, Library};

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

/// 启动时（读游戏配置的那些以前）：搬一次旧的游戏配置；地基运行时从状态表读认得的游戏；旧的游戏配置那一套（过渡）直接接游戏库。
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
        // 没搬进来的自己加的游戏不会被藏起来：旧的游戏配置照文件列出游戏库里没有的（`profile::merge_with_library`）
        Err(error) => kotone_core::log::log(&format!(
            "游戏库升级（ADR 069 / 072）：旧的游戏配置没搬完，下次启动再来：{error}"
        )),
    }
    // 过渡，第 1e 期删（旧游戏中心、旧「游戏」页写穿、game.* 旧工具）
    kotone_core::known_games::install(Arc::new(Port(library)));
}

/// 旧的游戏配置那一套的口子 → 游戏库（过渡，第 1e 期删）。
pub(crate) struct Port(pub(crate) Library);

pub(crate) fn known(game: kotone_plugin_game_library::library::Game) -> KnownGame {
    KnownGame {
        id: game.id,
        name: game.name,
        process_names: game.process_names,
        launch_path: game.launch_path,
        icon: game.icon,
        needs_elevated_input: game.needs_elevated_input,
        exclusive_fullscreen: game.exclusive_fullscreen,
    }
}

impl kotone_core::known_games::Library for Port {
    fn games(&self) -> Vec<KnownGame> {
        self.0.games().into_iter().map(known).collect()
    }

    fn icon(&self, id: &str) -> Option<Vec<u8>> {
        self.0.icon(id)
    }

    fn save(&self, edit: &GameEdit, icon: Option<IconFile<'_>>) -> Result<(), String> {
        let edit = Edit {
            id: edit.id.clone(),
            name: edit.name.clone(),
            process_names: edit.process_names.clone(),
            launch_path: edit.launch_path.clone(),
            icon: edit.icon.clone(),
        };
        let icon = icon.map(|i| Icon {
            extension: i.extension,
            bytes: i.bytes,
        });
        self.0.save(&edit, icon).map(|_| ())
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        self.0.remove(id)
    }

    fn reset(&self, id: &str) -> Result<(), String> {
        self.0.reset(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::known_games::Library as _;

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

    /// 地基的口子经游戏库读写：旧页面改的写穿过去、读回来的是游戏库的；去掉、恢复照游戏库的规矩。
    #[test]
    fn the_port_reads_and_writes_the_game_library() {
        let dir = tempfile::tempdir().unwrap();
        let port = Port(Library::open(dir.path()));
        let builtin = port.games();
        assert!(!builtin.is_empty());
        assert!(builtin
            .iter()
            .all(|g| g.needs_elevated_input && g.exclusive_fullscreen));
        port.save(
            &GameEdit {
                id: "mine".into(),
                name: "我的".into(),
                process_names: vec!["Mine.exe".into()],
                launch_path: "D:/mine.exe".into(),
                icon: None,
            },
            None,
        )
        .unwrap();
        let mine = port.games().into_iter().find(|g| g.id == "mine").unwrap();
        assert_eq!(mine.process_names, ["Mine.exe"]);
        assert_eq!(mine.launch_path, "D:/mine.exe");
        assert_eq!(
            Library::open(dir.path()).get("mine").map(|g| g.name),
            Some("我的".into()),
            "插件自己读到的是同一份"
        );
        let first = builtin[0].id.clone();
        port.remove(&first).unwrap();
        assert!(!port.games().iter().any(|g| g.id == first));
        port.reset(&first).unwrap();
        assert!(port.games().iter().any(|g| g.id == first));
        port.remove("mine").unwrap();
        assert!(!port.games().iter().any(|g| g.id == "mine"));
    }
}
