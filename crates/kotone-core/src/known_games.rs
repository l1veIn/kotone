//! 认得哪些游戏（ADR 069 第 2 期）：怎么认一个游戏（进程名）、怎么启动、图标，以及玩家自己加的游戏，唯一的来源是游戏库插件。
//!
//! 地基不放游戏知识（锚点原则 1）：这里只有“一个游戏的数据长什么样”和“从哪拿”的口子，不写任何游戏 id、插件 id。两条路：
//!
//! - **运行时（[`games`]）**：地基照游戏数据上的标记做事（[`KnownGame::needs_elevated_input`] → 提权提示、
//!   [`KnownGame::exclusive_fullscreen`] → 独占全屏保护），认前台是不是游戏（热键的“只在游戏里”）也看这一份。读的是共享世界
//!   状态表里**声明了游戏信号的内置插件**的命名空间的 `known`（和 `on_game` 认“游戏开了 / 关了”同一个机制，外壳登记从哪几个
//!   命名空间读，[`read_from`]）：游戏库插件关了、崩了，宿主清空它的命名空间，这些就不生效（ADR 069、锚点原则 5：能力经插件桥）。
//! - **过渡（[`install`] / [`library`]，第 4 步第 1e 期删）**：外壳把游戏库插件的 crate 直接登记进来，只给 1e 要删的旧东西用——
//!   旧的游戏配置（`crate::profile`）读的时候把认游戏那几项盖上游戏库的、存的时候写穿到游戏库，所以旧游戏中心、旧设置页「游戏」
//!   页、`game.*` 旧工具读到的也是游戏库的。命令行 `kotone-cli` 没登记，照旧读文件。

use std::sync::{Arc, RwLock};

use crate::state::StateStore;

/// 状态表里认得的游戏那一项（插件命名空间下的 `known`）。
pub const STATE_KEY: &str = "known";

/// 游戏库里的一个游戏（地基要用的那几项）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownGame {
    pub id: String,
    pub name: String,
    /// 认这个游戏的进程名（大小写不敏感地比；空 = 认不出它的窗口）。
    #[serde(default)]
    pub process_names: Vec<String>,
    /// 玩家填的启动路径（程序、快捷方式或启动器链接；空 = 由游戏库按本机装了的游戏找）。
    #[serde(default)]
    pub launch_path: String,
    /// 图标文件名（游戏库存着；字节用 [`Library::icon`] 拿，扩展名就是格式）。
    #[serde(default)]
    pub icon: Option<String>,
    /// 这个游戏可能以管理员身份运行：Kotone 不是管理员身份时往里打字、按键会被 Windows 拦下（UIPI），地基看到它在前面就提示。
    #[serde(default)]
    pub needs_elevated_input: bool,
    /// 这个游戏可能用独占全屏：地基看到它独占全屏时收起覆盖层、提示一次。
    #[serde(default)]
    pub exclusive_fullscreen: bool,
}

impl KnownGame {
    /// 这个进程是不是这个游戏的（没有进程名的认不出任何进程）。
    pub fn matches(&self, process: &str) -> bool {
        self.process_names
            .iter()
            .any(|p| p.eq_ignore_ascii_case(process))
    }
}

/// 玩家在旧页面上改的那几项（写穿到游戏库）：标记不在这里，游戏库照原来的（新游戏用默认）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameEdit {
    pub id: String,
    pub name: String,
    pub process_names: Vec<String>,
    pub launch_path: String,
    /// 图标文件名：和游戏库里的一样 = 不动；None = 去掉图标；别的名字不认（照原来的）。要换图标给 `icon` 参数。
    pub icon: Option<String>,
}

/// 新图标：扩展名（`png` / `jpg` / `webp`）和字节（调用方验过是这种图）。
#[derive(Debug, Clone, Copy)]
pub struct IconFile<'a> {
    pub extension: &'a str,
    pub bytes: &'a [u8],
}

/// 游戏库（外壳登记的实现调游戏库插件的 crate）。**过渡**：只给第 1e 期要删的旧游戏配置那一套用（见模块说明）。
pub trait Library: Send + Sync {
    /// 认得的全部游戏：游戏库自带的（玩家去掉的不算、玩家改过的照改过的）加上玩家自己加的。
    fn games(&self) -> Vec<KnownGame>;
    /// 一个游戏的图标字节。
    fn icon(&self, id: &str) -> Option<Vec<u8>>;
    /// 改一个游戏（没有就加成玩家自己的游戏）。
    fn save(&self, edit: &GameEdit, icon: Option<IconFile<'_>>) -> Result<(), String>;
    /// 去掉一个游戏：玩家自己加的删掉；游戏库自带的不再认（不再出现）。
    fn remove(&self, id: &str) -> Result<(), String>;
    /// 游戏库自带的游戏恢复原样（玩家改过的、去掉的都恢复）。
    fn reset(&self, id: &str) -> Result<(), String>;
}

static LIBRARY: RwLock<Option<Arc<dyn Library>>> = RwLock::new(None);

/// 外壳启动时登记游戏库（过渡，第 1e 期删）。
pub fn install(library: Arc<dyn Library>) {
    *LIBRARY.write().unwrap_or_else(|e| e.into_inner()) = Some(library);
}

/// 登记了的游戏库（过渡，第 1e 期删；没登记是 None：命令行、单元测试）。
pub fn library() -> Option<Arc<dyn Library>> {
    LIBRARY.read().unwrap_or_else(|e| e.into_inner()).clone()
}

type Sources = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

static SOURCES: RwLock<Option<Sources>> = RwLock::new(None);

/// 外壳登记：认得的游戏从哪几个命名空间读（每次读时问一次：声明了游戏信号的内置插件，插件登记、卸载会变）。
pub fn read_from(namespaces: impl Fn() -> Vec<String> + Send + Sync + 'static) {
    *SOURCES.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(namespaces));
}

/// 认得的全部游戏：进程里那张状态表（[`crate::state::global`]）里登记的命名空间的 `known`（没登记、插件关着时是空的）。
pub fn games() -> Vec<KnownGame> {
    let sources = SOURCES.read().unwrap_or_else(|e| e.into_inner()).clone();
    match sources {
        Some(namespaces) => games_in(crate::state::global(), &namespaces()),
        None => Vec::new(),
    }
}

/// [`games`]：这张表、这几个命名空间（按顺序；读不懂的项跳过）。
pub fn games_in(store: &StateStore, namespaces: &[String]) -> Vec<KnownGame> {
    namespaces
        .iter()
        .filter_map(|ns| store.get(ns, Some(STATE_KEY)).ok().flatten())
        .filter_map(|value| match value {
            serde_json::Value::Array(items) => Some(items),
            _ => None,
        })
        .flatten()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect()
}

/// 这个进程是哪个游戏的（按游戏库的顺序，第一个对上的）。
pub fn by_process<'a>(games: &'a [KnownGame], process: &str) -> Option<&'a KnownGame> {
    games.iter().find(|g| g.matches(process))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, processes: &[&str]) -> KnownGame {
        KnownGame {
            id: id.into(),
            name: id.into(),
            process_names: processes.iter().map(|p| p.to_string()).collect(),
            launch_path: String::new(),
            icon: None,
            needs_elevated_input: false,
            exclusive_fullscreen: false,
        }
    }

    /// 按进程名认游戏：大小写不敏感；没有进程名的认不出任何进程；第一个对上的算。
    #[test]
    fn finds_games_by_process() {
        let games = [
            game("a", &[]),
            game("b", &["B.exe"]),
            game("c", &["b.EXE", "c.exe"]),
        ];
        assert_eq!(
            by_process(&games, "b.exe").map(|g| g.id.as_str()),
            Some("b")
        );
        assert_eq!(
            by_process(&games, "C.exe").map(|g| g.id.as_str()),
            Some("c")
        );
        assert!(by_process(&games, "x.exe").is_none());
        assert!(!games[0].matches(""));
    }

    /// 运行时从状态表读：登记的命名空间的 `known`；插件的命名空间清空了（关了、崩了）就什么都不认。
    #[test]
    fn reads_known_games_from_the_state_table() {
        use crate::state::Owner;
        let store = StateStore::new();
        let ns = vec!["games-plugin".to_string(), "other".to_string()];
        assert!(games_in(&store, &ns).is_empty());
        store
            .put(
                &Owner::plugin("games-plugin"),
                "games-plugin",
                serde_json::json!({"known": [
                    {"id": "x", "name": "X", "processNames": ["x.exe"], "needsElevatedInput": true, "exclusiveFullscreen": false},
                    "读不懂的跳过"
                ], "running": []}),
            )
            .unwrap();
        let games = games_in(&store, &ns);
        assert_eq!(games.len(), 1);
        assert!(games[0].needs_elevated_input && !games[0].exclusive_fullscreen);
        assert!(games[0].matches("X.EXE"));
        assert!(
            games_in(&store, &["other".to_string()]).is_empty(),
            "只读登记的命名空间"
        );
        store.clear("games-plugin");
        assert!(games_in(&store, &ns).is_empty(), "插件关了：不认");
    }

    /// 存的样子：camelCase，标记缺省是 false（老数据没有这两项）。
    #[test]
    fn reads_camel_case_with_default_flags() {
        let g: KnownGame = serde_json::from_value(
            serde_json::json!({"id": "x", "name": "X", "processNames": ["x.exe"]}),
        )
        .unwrap();
        assert_eq!(g.process_names, ["x.exe"]);
        assert!(!g.needs_elevated_input && !g.exclusive_fullscreen);
        assert_eq!(g.launch_path, "");
    }
}
