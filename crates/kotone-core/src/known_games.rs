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
/// 状态表里在运行的游戏（游戏 id 的数组，按开始的先后）。
pub const RUNNING_KEY: &str = "running";
/// 状态表里在前台的游戏（游戏 id）。
pub const FOREGROUND_KEY: &str = "foreground";

/// 前台不是认得的游戏时，发到游戏聊天的回执里写的“游戏”（以前通用游戏配置的 id 和名字；不是一个游戏，用的是游戏库里
/// “没对上游戏时”的那份按键数据）。
pub const NO_GAME_ID: &str = "generic";
pub const NO_GAME_NAME: &str = "通用（任意前台窗口）";

/// 窗口客户区内的相对区域（左上原点，均为 0..=1 的比例）：读游戏聊天时只识别这一块（游戏的数据，ADR 069 第 2 期）。
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRegion {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ChatRegion {
    pub fn validate(&self) -> Result<(), String> {
        let ok = |v: f64| v.is_finite() && (0.0..=1.0).contains(&v);
        if !(ok(self.x) && ok(self.y) && ok(self.width) && ok(self.height))
            || self.width < 0.02
            || self.height < 0.02
            || self.x + self.width > 1.0001
            || self.y + self.height > 1.0001
        {
            return Err("聊天框区域必须在窗口范围内（0 到 1 的比例）".into());
        }
        Ok(())
    }
}

/// 游戏库里的一个游戏（地基要用的那几项）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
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
    /// 读游戏聊天时只识别的那一块（`game_chat.read` 的内置截屏方法照它；没有 = 整窗识别）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_region: Option<ChatRegion>,
}

impl KnownGame {
    /// 这个进程是不是这个游戏的（没有进程名的认不出任何进程）。
    pub fn matches(&self, process: &str) -> bool {
        self.process_names
            .iter()
            .any(|p| p.eq_ignore_ascii_case(process))
    }
}

/// 一个游戏的聊天方法和热词（过渡：旧的游戏配置读的时候盖上、存的时候写穿，第 1e 期删）。游戏 id 是 [`NO_GAME_ID`] 时是
/// 游戏库里“没对上游戏时”的那一份。
#[derive(Debug, Clone, PartialEq)]
pub struct GameChatData {
    pub keys: crate::output::method::ChatKeys,
    /// 生效的热词（自带的去掉玩家删的，加上玩家加的）。
    pub hotwords: Vec<String>,
    /// 玩家删掉的自带热词。
    pub removed_builtin_hotwords: Vec<String>,
    pub chat_region: Option<ChatRegion>,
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
    /// 一个游戏的聊天方法和热词（[`NO_GAME_ID`] = 没对上游戏时那一份；没有这个游戏是 None）。
    fn chat(&self, id: &str) -> Option<GameChatData>;
    /// 存一个游戏的聊天方法和热词（热词给生效的整张表，游戏库自己算玩家加了、删了哪些）。
    fn save_chat(&self, id: &str, data: &GameChatData) -> Result<(), String>;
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

/// 游戏库在跑：登记的命名空间里有人写了 `known`（游戏库起来就写；关掉、崩了宿主清空，还没起来时没有）。
pub fn library_running() -> bool {
    let sources = SOURCES.read().unwrap_or_else(|e| e.into_inner()).clone();
    sources.is_some_and(|namespaces| library_running_in(crate::state::global(), &namespaces()))
}

/// [`library_running`]：这张表、这几个命名空间。
pub fn library_running_in(store: &StateStore, namespaces: &[String]) -> bool {
    namespaces
        .iter()
        .any(|ns| matches!(store.get(ns, Some(STATE_KEY)), Ok(Some(_))))
}

/// 认得的游戏，游戏库没在跑时也认（ADR 069 第 2 期下半审查）：游戏库在跑时读状态表（[`games`]），没在跑（关掉、崩了、还没起）
/// 时退回过渡口子（[`library`]，插件关着也在）。权限表按游戏的“不许”、发聊天、读聊天的聊天区、热键冲突里的游戏按键用这一份
/// ——“不许”不能因为游戏库关了就放行；后几样是**锚点第 68 行（关掉游戏库只影响靠它的事件触发的东西）与原则 6（地基不写游戏
/// 知识）的取舍，待玩家定（进度日志 1c）**，定之前取“玩家看到的不变”。热键的“只在游戏里”、提权提示、独占全屏保护照 [`games`]
/// （ADR 069 明写它们随游戏库关掉）。第 1e 期删过渡口子时一起定。
pub fn games_or_library() -> Vec<KnownGame> {
    let sources = SOURCES.read().unwrap_or_else(|e| e.into_inner()).clone();
    let namespaces = sources.map(|n| n()).unwrap_or_default();
    games_or_library_in(crate::state::global(), &namespaces, library().as_deref())
}

/// [`games_or_library`]：这张表、这几个命名空间、这个过渡口子。
pub fn games_or_library_in(
    store: &StateStore,
    namespaces: &[String],
    library: Option<&dyn Library>,
) -> Vec<KnownGame> {
    if library_running_in(store, namespaces) {
        return games_in(store, namespaces);
    }
    library.map(|l| l.games()).unwrap_or_default()
}

/// 在运行的游戏（状态表里登记的命名空间的 `running`，按开始的先后；插件关着时是空的）。
pub fn running() -> Vec<String> {
    let sources = SOURCES.read().unwrap_or_else(|e| e.into_inner()).clone();
    match sources {
        Some(namespaces) => running_in(crate::state::global(), &namespaces()),
        None => Vec::new(),
    }
}

/// [`running`]：这张表、这几个命名空间。
pub fn running_in(store: &StateStore, namespaces: &[String]) -> Vec<String> {
    namespaces
        .iter()
        .filter_map(|ns| store.get(ns, Some(RUNNING_KEY)).ok().flatten())
        .filter_map(|value| serde_json::from_value::<Vec<String>>(value).ok())
        .flatten()
        .collect()
}

/// 在前台的游戏（状态表里登记的命名空间的 `foreground`；没有游戏在前台、插件关着时是 None）。
pub fn foreground() -> Option<String> {
    let sources = SOURCES.read().unwrap_or_else(|e| e.into_inner()).clone();
    sources.and_then(|namespaces| foreground_in(crate::state::global(), &namespaces()))
}

/// [`foreground`]：这张表、这几个命名空间。
pub fn foreground_in(store: &StateStore, namespaces: &[String]) -> Option<String> {
    namespaces
        .iter()
        .filter_map(|ns| store.get(ns, Some(FOREGROUND_KEY)).ok().flatten())
        .find_map(|value| value.as_str().map(str::to_string))
}

/// “现在在玩的游戏”：在前台的，没有就是最早开的那个在运行的（识别要热词时按它，ADR 069）。都没有是 None。
pub fn current() -> Option<String> {
    foreground().or_else(|| running().into_iter().next())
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
            chat_region: None,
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

    /// 在运行的、在前台的游戏也从同一份状态读；插件清空了就都没有。
    #[test]
    fn reads_running_and_foreground_from_the_state_table() {
        use crate::state::Owner;
        let store = StateStore::new();
        let ns = vec!["games-plugin".to_string()];
        assert!(running_in(&store, &ns).is_empty());
        assert_eq!(foreground_in(&store, &ns), None);
        store
            .put(
                &Owner::plugin("games-plugin"),
                "games-plugin",
                serde_json::json!({"known": [], "running": ["a", "b"], "foreground": "b"}),
            )
            .unwrap();
        assert_eq!(running_in(&store, &ns), ["a", "b"]);
        assert_eq!(foreground_in(&store, &ns).as_deref(), Some("b"));
        store.clear("games-plugin");
        assert!(running_in(&store, &ns).is_empty());
        assert_eq!(foreground_in(&store, &ns), None);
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
