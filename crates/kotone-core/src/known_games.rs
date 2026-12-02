//! 认得哪些游戏（ADR 069 第 2 期）：怎么认一个游戏（进程名）、怎么启动、图标，以及玩家自己加的游戏，唯一的来源是游戏库插件。
//!
//! 地基不放游戏知识（锚点原则 1）：这里只有“一个游戏的数据长什么样”和“从哪拿”的口子，不写任何游戏 id、插件 id。两条路：
//!
//! - **运行时（[`games`]）**：地基照游戏数据上的标记做事（[`KnownGame::needs_elevated_input`] → 提权提示、
//!   [`KnownGame::exclusive_fullscreen`] → 独占全屏保护），认前台是不是游戏（热键的“只在游戏里”）也看这一份。读的是共享世界
//!   状态表里**声明了游戏信号的内置插件**的命名空间的 `known`（和 `on_game` 认“游戏开了 / 关了”同一个机制，外壳登记从哪几个
//!   命名空间读，[`read_from`]）：游戏库插件关了、崩了，宿主清空它的命名空间，这些就不生效（ADR 069、锚点原则 5：能力经插件桥）。
//! - **游戏库关着时的数据退路（[`install_fallback`] / [`fallback`]，待玩家定）**：外壳把游戏库插件的数据（只读）登记进来。
//!   游戏库没在跑（玩家关了、崩了、还没起）时，权限表按游戏的“不许”、发聊天、读聊天的聊天区、热键冲突检查、热词照旧认得游戏
//!   （[`games_or_library`]）。这是锚点第 68 行（关掉游戏库只影响靠它的事件触发的东西）与原则 6（无专门插件的游戏由游戏库给默认
//!   数据）的取舍，**待玩家定**（进度日志第 4 步 1c）；定之前取“玩家看到的不变”。只读：游戏库的数据只有游戏库自己改。

use std::path::Path;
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
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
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
    /// 图标文件名（游戏库存着，扩展名就是格式）。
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

/// 游戏库关着时的数据退路（外壳登记的实现只读游戏库插件的数据，见模块说明；待玩家定）。
pub trait Fallback: Send + Sync {
    /// 认得的全部游戏：游戏库自带的（玩家去掉的不算、玩家改过的照改过的）加上玩家自己加的。
    fn games(&self) -> Vec<KnownGame>;
    /// 前台窗口的进程名（[`current_game`] 在游戏库没在跑时按它认游戏，和 1c 的退路一致）；问不到是 None。
    fn foreground_process(&self) -> Option<String> {
        None
    }
}

static FALLBACK: RwLock<Option<Arc<dyn Fallback>>> = RwLock::new(None);

/// 外壳启动时登记游戏库关着时的数据退路（待玩家定，见模块说明）。
pub fn install_fallback(fallback: Arc<dyn Fallback>) {
    *FALLBACK.write().unwrap_or_else(|e| e.into_inner()) = Some(fallback);
}

/// 登记了的数据退路（没登记是 None：命令行、单元测试）。
pub fn fallback() -> Option<Arc<dyn Fallback>> {
    FALLBACK.read().unwrap_or_else(|e| e.into_inner()).clone()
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
/// 时退回数据退路（[`fallback`]，插件关着也在）。权限表按游戏的“不许”、发聊天、读聊天的聊天区、热键冲突里的游戏按键用这一份
/// ——“不许”不能因为游戏库关了就放行；后几样是**锚点第 68 行（关掉游戏库只影响靠它的事件触发的东西）与原则 6（地基不写游戏
/// 知识）的取舍，待玩家定（进度日志 1c）**，定之前取“玩家看到的不变”。热键的“只在游戏里”、提权提示、独占全屏保护照 [`games`]
/// （ADR 069 明写它们随游戏库关掉）。
pub fn games_or_library() -> Vec<KnownGame> {
    let sources = SOURCES.read().unwrap_or_else(|e| e.into_inner()).clone();
    let namespaces = sources.map(|n| n()).unwrap_or_default();
    games_or_library_in(crate::state::global(), &namespaces, fallback().as_deref())
}

/// [`games_or_library`]：这张表、这几个命名空间、这个数据退路。
pub fn games_or_library_in(
    store: &StateStore,
    namespaces: &[String],
    fallback: Option<&dyn Fallback>,
) -> Vec<KnownGame> {
    if library_running_in(store, namespaces) {
        return games_in(store, namespaces);
    }
    fallback.map(|l| l.games()).unwrap_or_default()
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
    let sources = SOURCES.read().unwrap_or_else(|e| e.into_inner()).clone();
    sources.and_then(|namespaces| current_in(crate::state::global(), &namespaces()))
}

/// [`current`]：这张表、这几个命名空间。
pub fn current_in(store: &StateStore, namespaces: &[String]) -> Option<String> {
    foreground_in(store, namespaces).or_else(|| running_in(store, namespaces).into_iter().next())
}

/// 现在在玩的游戏的数据。游戏库在跑：照它的状态（[`current`]），在 [`games_or_library`] 里查（游戏库报了、数据里查不到时只有
/// id，名字也是 id）。游戏库没在跑（关掉、崩了、还没起）：前台窗口的进程在数据退路认得的游戏里找（和发聊天、热词同一条 1c 的
/// 退路，待玩家定）。都没有是 None——不是一个游戏，不要拿 [`NO_GAME_ID`] 当游戏交给她（审查 3）。ADR 069 第 4 期以前这里是
/// 设置里的“当前游戏配置”（删了）。
pub fn current_game() -> Option<KnownGame> {
    let sources = SOURCES.read().unwrap_or_else(|e| e.into_inner()).clone();
    let namespaces = sources.map(|n| n()).unwrap_or_default();
    current_game_in(crate::state::global(), &namespaces, fallback().as_deref())
}

/// [`current_game`]：这张表、这几个命名空间、这个数据退路。
pub fn current_game_in(
    store: &StateStore,
    namespaces: &[String],
    fallback: Option<&dyn Fallback>,
) -> Option<KnownGame> {
    let games = games_or_library_in(store, namespaces, fallback);
    if library_running_in(store, namespaces) {
        let id = current_in(store, namespaces)?;
        return Some(
            games
                .into_iter()
                .find(|g| g.id == id)
                .unwrap_or_else(|| KnownGame {
                    name: id.clone(),
                    id,
                    ..KnownGame::default()
                }),
        );
    }
    let process = fallback?.foreground_process()?;
    by_process(&games, &process).cloned()
}

/// 记着最近一次在玩的游戏的文件（Kotone 目录下，`{"id": "<游戏 id>"}`）。以前设置里的“当前游戏配置”一直
/// 记着，没在玩游戏时她的附注和这个游戏的记忆照它附上；ADR 069 第 4 期删了它，改记这里（审查 3，保守：玩家看到的不变）。
pub const LAST_PLAYED_FILE: &str = "last-game.json";

/// 最近一次在玩的游戏（[`LAST_PLAYED_FILE`]）；没记过是 None。
pub fn last_played() -> Option<String> {
    last_played_in(&crate::settings::kotone_dir())
}

/// [`last_played`]：这个目录。
pub fn last_played_in(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(LAST_PLAYED_FILE)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value["id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != NO_GAME_ID)
        .map(str::to_string)
}

/// 记下现在在玩的游戏（和记着的一样不写）。返回写没写。
pub fn remember_played(id: &str) -> bool {
    remember_played_in(&crate::settings::kotone_dir(), id)
}

/// [`remember_played`]：这个目录。
pub fn remember_played_in(dir: &Path, id: &str) -> bool {
    let id = id.trim();
    if id.is_empty() || id == NO_GAME_ID || last_played_in(dir).as_deref() == Some(id) {
        return false;
    }
    let _ = std::fs::create_dir_all(dir);
    match std::fs::write(
        dir.join(LAST_PLAYED_FILE),
        serde_json::json!({ "id": id }).to_string(),
    ) {
        Ok(()) => true,
        Err(error) => {
            crate::log::log(&format!("known_games: 记最近在玩的游戏失败：{error}"));
            false
        }
    }
}

/// 现在在玩的游戏（[`current_game`]），没有就是最近一次在玩的（[`last_played`]，在 [`games_or_library`] 里查，查不到只有
/// id）。她的附注（“当前游戏”）和附上的这个游戏的记忆用它（以前一直记着的“当前游戏配置”）；都没有是 None。
pub fn playing_or_last() -> Option<KnownGame> {
    current_game().or_else(|| {
        let id = last_played()?;
        Some(
            games_or_library()
                .into_iter()
                .find(|g| g.id == id)
                .unwrap_or_else(|| KnownGame {
                    name: id.clone(),
                    id,
                    ..KnownGame::default()
                }),
        )
    })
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
        assert_eq!(current_in(&store, &ns).as_deref(), Some("b"), "在前台的");
        assert_eq!(foreground_in(&store, &ns).as_deref(), Some("b"));
        // 没有在前台的：最早开的那个（1c 定的“现在在玩的游戏”）
        store
            .put(
                &Owner::plugin("games-plugin"),
                "games-plugin",
                serde_json::json!({"known": [], "running": ["a", "b"]}),
            )
            .unwrap();
        assert_eq!(current_in(&store, &ns).as_deref(), Some("a"), "最早开的");
        store.clear("games-plugin");
        assert_eq!(current_in(&store, &ns), None);
        assert!(running_in(&store, &ns).is_empty());
        assert_eq!(foreground_in(&store, &ns), None);
    }

    struct Data {
        games: Vec<KnownGame>,
        front: Option<&'static str>,
    }

    impl Fallback for Data {
        fn games(&self) -> Vec<KnownGame> {
            self.games.clone()
        }
        fn foreground_process(&self) -> Option<String> {
            self.front.map(str::to_string)
        }
    }

    /// ADR 069 第 4 期审查 3：现在在玩的游戏。游戏库在跑时照它的状态（前台的，没有就最早开的；数据里查不到只有 id）；
    /// 没在跑时按前台进程在数据退路里找（1c 的退路）；都没有是 None，不拿“没对上游戏”的占位当游戏。
    #[test]
    fn the_current_game_follows_the_library_or_the_front_window() {
        use crate::state::Owner;
        let store = StateStore::new();
        let ns = vec!["games-plugin".to_string()];
        let data = Data {
            games: vec![game("a", &["a.exe"]), game("b", &["b.exe"])],
            front: Some("B.exe"),
        };
        // 游戏库没在跑：前台是 b 的进程
        assert_eq!(current_game_in(&store, &ns, Some(&data)).unwrap().id, "b");
        let elsewhere = Data {
            games: data.games.clone(),
            front: Some("notepad.exe"),
        };
        assert_eq!(current_game_in(&store, &ns, Some(&elsewhere)), None);
        assert_eq!(
            current_game_in(&store, &ns, None),
            None,
            "没登记退路（命令行）"
        );
        // 游戏库在跑：照它的状态，前台窗口不算
        store
            .put(
                &Owner::plugin("games-plugin"),
                "games-plugin",
                serde_json::json!({"known": [{"id": "a", "name": "A", "processNames": ["a.exe"]}], "running": ["a"]}),
            )
            .unwrap();
        assert_eq!(current_game_in(&store, &ns, Some(&data)).unwrap().name, "A");
        store
            .put(
                &Owner::plugin("games-plugin"),
                "games-plugin",
                serde_json::json!({"known": [], "running": ["c"]}),
            )
            .unwrap();
        let c = current_game_in(&store, &ns, Some(&data)).unwrap();
        assert_eq!(
            (c.id.as_str(), c.name.as_str()),
            ("c", "c"),
            "数据里查不到：只有 id"
        );
        store
            .put(
                &Owner::plugin("games-plugin"),
                "games-plugin",
                serde_json::json!({"known": [], "running": []}),
            )
            .unwrap();
        assert_eq!(
            current_game_in(&store, &ns, Some(&data)),
            None,
            "游戏库在跑、没有游戏"
        );
    }

    /// 审查 3：最近一次在玩的游戏记在 Kotone 目录下，和记着的一样不写；“没对上游戏”的占位、空的不记。
    #[test]
    fn the_last_played_game_is_remembered() {
        let dir = std::env::temp_dir().join(format!("kotone-last-game-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(last_played_in(&dir), None);
        assert!(!remember_played_in(&dir, NO_GAME_ID));
        assert!(!remember_played_in(&dir, "  "));
        assert_eq!(last_played_in(&dir), None);
        assert!(remember_played_in(&dir, "a"));
        assert!(!remember_played_in(&dir, "a"), "一样的不写");
        assert_eq!(last_played_in(&dir).as_deref(), Some("a"));
        assert!(remember_played_in(&dir, "b"));
        assert_eq!(last_played_in(&dir).as_deref(), Some("b"));
        std::fs::write(dir.join(LAST_PLAYED_FILE), "坏的").unwrap();
        assert_eq!(last_played_in(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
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
