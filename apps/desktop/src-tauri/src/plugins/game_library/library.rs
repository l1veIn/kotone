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

use kotone_core::known_games::{GameChatData, GameEdit, IconFile, KnownGame};
use kotone_plugin::manifest::{ChatChannel, ConsoleKeys, KeySequence};
use kotone_plugin_game_library::chat::{Region, ANY};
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
    // 过渡，第 1e 期删（旧游戏中心、旧「游戏」页写穿、game.* 旧工具；游戏库没在跑时的退回）
    let _ = OPENED.set(data_dir());
    kotone_core::known_games::install(Arc::new(Port(library)));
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

/// 游戏库没在跑（玩家关了、崩了、还没起来）时发聊天的方法：经过渡口子直接读游戏库的数据（[`methods_from`]）；在跑时是空的
/// （插件桥登记着）。**锚点第 68 行（关掉游戏库只影响靠它的事件触发的东西）与原则 6（地基不写游戏知识）的取舍待玩家定（进度
/// 日志 1c）**：定之前取“玩家看到的不变”，关了游戏库发聊天照旧。第 1e 期删过渡口子时一起定。
pub(crate) fn fallback_methods() -> Vec<kotone_core::output::method::Method> {
    let library = OPENED.get().map(Library::open);
    fallback_methods_with(
        kotone_core::known_games::library_running(),
        library.as_ref(),
    )
}

/// [`fallback_methods`]：游戏库在不在跑、过渡口子读的哪一份数据。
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

/// 地基的按键数据 → 插件标准的按键数据（旧页面写穿用；反过来是 `kotone_plugin::host::chat_keys`）。
fn key_sequence(keys: &kotone_core::output::method::ChatKeys) -> KeySequence {
    KeySequence {
        open: keys.open.clone(),
        send: keys.send.clone(),
        pre_open_ms: keys.pre_open_ms,
        pre_paste_ms: keys.pre_paste_ms,
        pre_send_ms: keys.pre_send_ms,
        paste: keys.paste,
        channels: keys
            .channels
            .iter()
            .map(|c| ChatChannel {
                id: c.id.clone(),
                label: c.display_name.clone(),
                open: c.open_chat_key.clone().filter(|k| !k.is_empty()),
                prefix: c.text_prefix.clone().filter(|p| !p.is_empty()),
                default: c.default,
                console: c.console_command.clone().filter(|c| !c.is_empty()),
            })
            .collect(),
        console: keys.console.as_ref().map(|c| ConsoleKeys {
            cfg_dir: c.cfg_dir.clone(),
            trigger_key: c.trigger_key.clone(),
        }),
    }
}

/// 旧的游戏配置里“通用”那一份 = 游戏库里没对上游戏时那一份。
fn library_id(id: &str) -> &str {
    if id == kotone_core::known_games::NO_GAME_ID {
        ANY
    } else {
        id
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

    fn chat(&self, id: &str) -> Option<GameChatData> {
        let chat = self.0.chat(library_id(id))?;
        Some(GameChatData {
            keys: kotone_plugin::host::chat_keys(&chat.keys),
            hotwords: chat.hotwords,
            removed_builtin_hotwords: chat.removed_builtin_hotwords,
            chat_region: chat.chat_region.map(region),
        })
    }

    fn save_chat(&self, id: &str, data: &GameChatData) -> Result<(), String> {
        let region = data.chat_region.map(|r| Region {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        });
        self.0.save_chat(
            library_id(id),
            &key_sequence(&data.keys),
            &data.hotwords,
            region,
        )?;
        // 识别时的热词记一小会儿：改了就清掉
        kotone_core::hotwords::forget();
        Ok(())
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

    /// ADR 069 第 2 期下半：旧页面（游戏配置）读写的聊天键、热词、聊天区经这个口子读写游戏库；以前的“通用”那一份是游戏库里
    /// 没对上游戏时那一份（`*`）。按键数据来回转一遍不变。
    #[test]
    fn the_port_reads_and_writes_chat_data() {
        use kotone_core::known_games::{ChatRegion, NO_GAME_ID};
        let dir = tempfile::tempdir().unwrap();
        let port = Port(Library::open(dir.path()));
        let library = Library::open(dir.path());
        for game in library.games() {
            let chat = port.chat(&game.id).unwrap();
            assert_eq!(
                key_sequence(&chat.keys),
                library.chat(&game.id).unwrap().keys,
                "{}",
                game.id
            );
        }
        let generic = port.chat(NO_GAME_ID).expect("通用那一份");
        assert_eq!(key_sequence(&generic.keys), library.chat(ANY).unwrap().keys);

        let mut edited = generic.clone();
        edited.keys.pre_send_ms = 120;
        edited.hotwords = vec!["自己加的词".into()];
        port.save_chat(NO_GAME_ID, &edited).unwrap();
        let again = Library::open(dir.path()).chat(ANY).unwrap();
        assert_eq!(again.keys.pre_send_ms, 120);
        assert_eq!(again.hotwords, ["自己加的词"]);

        // 一个游戏的聊天区（读聊天时只识别的那一块）
        let first = library.games()[0].id.clone();
        let mut game = port.chat(&first).unwrap();
        game.chat_region = Some(ChatRegion {
            x: 0.0,
            y: 0.5,
            width: 0.4,
            height: 0.5,
        });
        port.save_chat(&first, &game).unwrap();
        assert_eq!(port.chat(&first).unwrap(), game);
        let known = port.games().into_iter().find(|g| g.id == first).unwrap();
        assert_eq!(known.chat_region, game.chat_region);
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
