//! 入口和方法（ADR 061“入口和方法”，锚点原则 6）：地基管入口（一个名字、一套权限、一把输入锁、一份回执）和原语，“这个游戏
//! 怎么做”是方法。三个入口共用这一份登记：
//!
//! | 入口 | 方法（第 2 步，照现在的来源接上） |
//! |---|---|
//! | `game_chat.send` | 英雄联盟插件的客户端接口（选人阶段，清单 `[[send_to_game]]`）；本体的按键发法 `keys`（读游戏配置）；Source 2 控制台通道 `console`（游戏配置声明了、这一行走得通才算） |
//! | `game_chat.read` | `screen`：截前台、有 `chat_region` 就只识别那块（以前的 `companion.read_chat`） |
//! | `game_voice.say` | 游戏语音插件的工具 `voice_chat.say` |
//!
//! - 方法登记成“入口 + 游戏 + 场景（选人阶段 / 对局中）”（[`Method`]）。
//! - 同一个入口有几个方法时（[`MethodTable::pick`]）：玩家给这个游戏选过的（[`MethodChoices`]）> 专门插件 > 游戏库 > 内置默认
//!   （[`Source`]）；同一档里只给某些游戏、某个场景的先于“哪个都行”的，再按登记的先后。
//! - **选中的方法失败了只回执失败，不自动换下一个重发**：`pick` 只交回一个方法，入口照它做（锚点“开工前查漏”）。
//! - “玩家按游戏改方法”这一期只有数据（设置 `gameMethods`）和判断，界面位置 ADR 069 定。
//! - 插件经桥的 `[[methods]]` 登记（ADR 065 第 3 期）：插件桥的宿主把清单里的方法换成 [`Method`]（按键数据是
//!   [`ChatKeys`]，工具是 [`Method::tool`]），插件停了、出错时撤掉；内置插件的老来源照旧由桌面端从内置插件表登记
//!   （`foundation/output/methods.rs`）。
//! - **工具类方法 = 入口回调**（ADR 065“入口回调”）：入口挑中插件的一个工具时，交给 [`MethodCallback`]——宿主拿到输入锁
//!   以后回调它，这一次调用期间借给它按键、打字、等待、检查前台这几个原语，持锁硬上限 3 秒，到时收回、按着的键松开，
//!   回执“插件方法超时”（[`MethodFailure::TimedOut`]）。失败只回执，不换下一个方法。

use std::collections::BTreeMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::Caller;
use crate::inject::CancelToken;
use crate::input_lock::InputBusy;
use crate::profile::{GameProfile, ProfileChannel};

/// 入口：发到游戏聊天。
pub const GAME_CHAT_SEND: &str = crate::catalog::output::GAME_CHAT;
/// 入口：读游戏聊天。
pub const GAME_CHAT_READ: &str = crate::catalog::output::GAME_CHAT_READ;
/// 入口：说到游戏语音里。
pub const GAME_VOICE_SAY: &str = crate::catalog::output::GAME_VOICE;

/// 内置的按键发法：读游戏配置（开聊天框键、频道、延时、打字还是粘贴）。
pub const KEYS: &str = "keys";
/// 内置的 Source 2 控制台通道：游戏配置声明了 `consoleChat`、这一行走得通（打开了开关、这次要发送……）才算能用的方法——入口
/// 挑方法时照这个筛（ADR 061 第 4 期审查后），走不通就挑按键；挑中了就不再换。
pub const CONSOLE: &str = "console";
/// 内置的读聊天：截前台窗口、有 `chat_region` 就只识别那块。
pub const SCREEN: &str = "screen";

/// 场景。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scene {
    /// 选人阶段（以及房间里：游戏客户端在前台）。
    ChampSelect,
    /// 对局中（游戏本身在前台）。
    InGame,
}

/// 方法是谁给的。先后：专门插件 > 游戏库 > 内置默认。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// 专门插件（插件 id）。
    Plugin(String),
    /// 游戏库插件（ADR 069；这一期还没有它给的方法）。
    GameLibrary,
    /// 本体内置的默认做法。
    Builtin,
}

impl Source {
    fn rank(&self) -> u8 {
        match self {
            Self::Plugin(_) => 0,
            Self::GameLibrary => 1,
            Self::Builtin => 2,
        }
    }
}

/// 一个方法：给哪个入口、哪些游戏、哪个场景，谁给的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    /// 在这个入口里唯一（玩家按游戏改选的就是它）：`keys`、`console`、`screen`、`lol/client`、`game-voice/voice_chat.say`。
    pub id: String,
    pub entry: String,
    /// 给哪些游戏（游戏配置 id）；空 = 哪个游戏都行。
    pub games: Vec<String>,
    /// 哪个场景；None = 都行。
    pub scene: Option<Scene>,
    pub source: Source,
    /// 插件的方法是它的一个工具时：工具名（入口执行时回调它，这一次调用期间借给它入口的本事，例如合成她的声音）。
    pub tool: Option<String>,
    /// 插件的方法是一段按键数据时（只给 `game_chat.send`）：地基照着按，插件不参与（[`ChatKeys::apply`]）。
    pub keys: Option<ChatKeys>,
}

/// 插件清单 `[[methods]]` 里的按键数据（发一行聊天的按键顺序，和游戏配置里的聊天键同一套时序）：地基照着按，插件不参与。
/// 插件标准那一侧的类型是 `kotone_plugin::KeySequence`（同形状，宿主一对一转换）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatKeys {
    /// 开聊天框的键；空 = 不按。
    pub open: String,
    /// 发送键；空 = 不按。
    pub send: String,
    pub pre_open_ms: u32,
    pub pre_paste_ms: u32,
    pub pre_send_ms: u32,
    /// true = 剪贴板粘贴；false = 逐字打。
    pub paste: bool,
    /// 频道（空 = 只有一个频道）。
    pub channels: Vec<ProfileChannel>,
}

impl ChatKeys {
    /// 照这段按键数据发：游戏配置的聊天键、时序、频道换成插件给的（认游戏、窗口那几样照旧用游戏配置的）。控制台通道不走
    /// （插件给的是按键数据）。
    pub fn apply(&self, game: &GameProfile) -> GameProfile {
        let mut wire = game.clone();
        wire.open_chat_key = self.open.clone();
        wire.send_key = self.send.clone();
        wire.pre_open_delay_ms = self.pre_open_ms;
        wire.pre_paste_delay_ms = self.pre_paste_ms;
        wire.pre_send_delay_ms = self.pre_send_ms;
        wire.prefer_clipboard_paste = self.paste;
        wire.channels = self.channels.clone();
        wire.console_chat = None;
        wire
    }
}

impl Method {
    /// 本体内置的方法。
    pub fn builtin(entry: &str, id: &str) -> Self {
        Self {
            id: id.to_string(),
            entry: entry.to_string(),
            games: Vec::new(),
            scene: None,
            source: Source::Builtin,
            tool: None,
            keys: None,
        }
    }

    /// 插件给的方法：id 是 `插件/名字`。
    pub fn plugin(entry: &str, plugin: &str, name: &str) -> Self {
        Self {
            id: format!("{plugin}/{name}"),
            source: Source::Plugin(plugin.to_string()),
            ..Self::builtin(entry, "")
        }
    }

    /// 插件的一个工具当方法（id 是 `插件/工具名`）。
    pub fn plugin_tool(entry: &str, plugin: &str, tool: &str) -> Self {
        Self {
            tool: Some(tool.to_string()),
            ..Self::plugin(entry, plugin, tool)
        }
    }

    /// 插件的一段按键数据当方法（只给 `game_chat.send`；id 是 `插件/名字`）。
    pub fn plugin_keys(plugin: &str, name: &str, keys: ChatKeys) -> Self {
        Self {
            keys: Some(keys),
            ..Self::plugin(GAME_CHAT_SEND, plugin, name)
        }
    }

    /// 发到游戏聊天：插件清单 `[[send_to_game]]` 登记的游戏客户端的聊天接口（选人阶段；id 是 `插件/client`）。
    pub fn chat_client(plugin: &str, game: &str) -> Self {
        Self::plugin(GAME_CHAT_SEND, plugin, "client")
            .for_games(&[game])
            .in_scene(Scene::ChampSelect)
    }

    pub fn for_games(mut self, games: &[&str]) -> Self {
        self.games = games.iter().map(|g| g.to_string()).collect();
        self
    }

    pub fn in_scene(mut self, scene: Scene) -> Self {
        self.scene = Some(scene);
        self
    }

    /// 给不给这个入口、这个游戏、这个场景用。`game` / `scene` 是 None（入口不知道）时：只给“哪个游戏 / 场景都行”的方法。
    pub fn applies(&self, entry: &str, game: Option<&str>, scene: Option<Scene>) -> bool {
        let game_ok =
            self.games.is_empty() || game.is_some_and(|g| self.games.iter().any(|m| m == g));
        let scene_ok = self.scene.is_none() || scene == self.scene;
        self.entry == entry && game_ok && scene_ok
    }

    /// 是哪个插件给的（内置、游戏库的是 None）。
    pub fn plugin_id(&self) -> Option<&str> {
        match &self.source {
            Source::Plugin(id) => Some(id),
            _ => None,
        }
    }

    /// 先后：专门插件 > 游戏库 > 内置默认；同一档里只给某些游戏的、只给某个场景的在前。**插件给的、没写游戏的方法排在内置
    /// 默认后面**（065 第 3 期审查：一个插件不能靠“哪个游戏都行”接管所有游戏的入口；游戏语音这种跨游戏的插件方法在没有
    /// 内置默认的入口里照样挑得到）。
    fn order(&self) -> (u8, bool, bool) {
        let rank = match &self.source {
            Source::Plugin(_) if self.games.is_empty() => 3,
            source => source.rank(),
        };
        (rank, self.games.is_empty(), self.scene.is_none())
    }
}

/// 玩家按游戏改的方法：游戏配置 id → 入口 → 方法 id（设置 `gameMethods`）。这一期只有数据和判断，界面位置 ADR 069 定。
pub type MethodChoices = BTreeMap<String, BTreeMap<String, String>>;

/// 登记的方法（三个入口共用一份）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MethodTable {
    methods: Vec<Method>,
}

impl MethodTable {
    /// 本体内置的方法：按键发法、控制台通道、截屏读聊天。
    pub fn builtin() -> Self {
        let mut table = Self::default();
        for method in [
            Method::builtin(GAME_CHAT_SEND, KEYS),
            Method::builtin(GAME_CHAT_SEND, CONSOLE).in_scene(Scene::InGame),
            Method::builtin(GAME_CHAT_READ, SCREEN),
        ] {
            table.register(method).expect("内置方法不重复");
        }
        table
    }

    /// 登记一个方法；同一个入口里 id 重复就拒绝。
    pub fn register(&mut self, method: Method) -> Result<(), String> {
        if self.get(&method.entry, &method.id).is_some() {
            return Err(format!("{} 已经有方法 {}", method.entry, method.id));
        }
        self.methods.push(method);
        Ok(())
    }

    pub fn get(&self, entry: &str, id: &str) -> Option<&Method> {
        self.methods.iter().find(|m| m.entry == entry && m.id == id)
    }

    pub fn all(&self) -> &[Method] {
        &self.methods
    }

    /// 这个入口、游戏、场景能用的方法，按先后排（专门插件 > 游戏库 > 内置默认；同一档里具体的在前，再按登记先后）。
    /// `usable` 再筛一道（例如控制台通道要游戏配置声明了才算）。
    pub fn candidates(
        &self,
        entry: &str,
        game: Option<&str>,
        scene: Option<Scene>,
        usable: impl Fn(&Method) -> bool,
    ) -> Vec<&Method> {
        let mut found: Vec<&Method> = self
            .methods
            .iter()
            .filter(|m| m.applies(entry, game, scene) && usable(m))
            .collect();
        // sort_by_key 是稳定的：同样先后的照登记顺序
        found.sort_by_key(|m| m.order());
        found
    }

    /// 选一个方法：玩家给这个游戏选过、而且这里能用的那个；否则排第一的。只交回一个——它失败了入口只回执失败，
    /// 不换下一个。
    pub fn pick(
        &self,
        entry: &str,
        game: Option<&str>,
        scene: Option<Scene>,
        choices: &MethodChoices,
        usable: impl Fn(&Method) -> bool,
    ) -> Option<&Method> {
        let candidates = self.candidates(entry, game, scene, usable);
        let chosen = game
            .and_then(|g| choices.get(g))
            .and_then(|by_entry| by_entry.get(entry));
        chosen
            .and_then(|id| candidates.iter().find(|m| &m.id == id).copied())
            .or_else(|| candidates.first().copied())
    }

    /// 这个插件的这个工具是哪个入口的方法（不是就 None）：入口回调期间借给它的本事（例如 `Host::synthesize`）只在这时放行。
    pub fn entry_of_tool(&self, plugin: &str, tool: &str) -> Option<&str> {
        self.methods
            .iter()
            .find(|m| m.plugin_id() == Some(plugin) && m.tool.as_deref() == Some(tool))
            .map(|m| m.entry.as_str())
    }

    /// 再登记一批（插件桥的宿主现在登记着的方法，ADR 065）：同一个入口里 id 已经有的跳过（先登记的算数）。
    pub fn with(mut self, more: impl IntoIterator<Item = Method>) -> Self {
        for method in more {
            if self.get(&method.entry, &method.id).is_none() {
                self.methods.push(method);
            }
        }
        self
    }
}

// ---------------------------------------------------------------- 入口回调（ADR 065 第 3 期）

/// 入口回调一次（入口挑中了插件的一个工具）。
#[derive(Debug, Clone)]
pub struct MethodCall {
    /// 挑中的方法（[`Method::tool`] 是要回调的工具）。
    pub method: Method,
    /// 谁在用这个入口（锁的占用者写它；排不上时告诉玩家是谁占着）。
    pub caller: Caller,
    /// 哪个游戏（游戏配置 id；入口知道的话）。
    pub game: Option<String>,
    /// 给工具的参数（每个入口的样子见插件标准第 6 节）。
    pub args: Value,
    /// 排输入锁最多排到什么时候（到了还没轮到就 [`MethodFailure::Busy`]）。
    pub wait_until: Instant,
    /// 调用方自己的取消（ADR 062 第 7 件：自动化 `chat()` 跟着程序停）：取消了就和“停下”一样收回这一次（松开按着的键），
    /// 回执“被停下”。
    pub cancel: CancelToken,
}

/// 入口回调成了：插件工具的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct MethodReply {
    pub text: String,
    pub structured: Option<Value>,
}

/// 入口回调没成。只回执，不换下一个方法（ADR 061）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MethodFailure {
    /// 持锁到了硬上限（3 秒），锁被收回、按着的键松开（ADR 065）。
    TimedOut,
    /// 被“停下”收回（ADR 062）。
    Stopped,
    /// 排输入锁排到时候还没轮到。
    Busy(InputBusy),
    /// 插件没在运行、没有这个工具、方法不是插件的工具。
    NotRunning(String),
    /// 插件的工具说失败了，或者别的（连接断了）。
    Failed(String),
}

/// 回执里的那句话（ADR 065：“插件方法超时”）。
pub const METHOD_TIMED_OUT: &str = "插件方法超时";

impl MethodFailure {
    pub fn code(&self) -> &'static str {
        match self {
            Self::TimedOut => "methodTimedOut",
            Self::Stopped => "methodStopped",
            Self::Busy(_) => "busy",
            Self::NotRunning(_) => "methodNotRunning",
            Self::Failed(_) => "methodFailed",
        }
    }
}

impl std::fmt::Display for MethodFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TimedOut => f.write_str(METHOD_TIMED_OUT),
            Self::Stopped => f.write_str("插件方法被停下了（按着的键已经松开，没做完的不补）"),
            Self::Busy(busy) => write!(f, "{busy}"),
            Self::NotRunning(why) | Self::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for MethodFailure {}

/// 回调插件的工具方法（宿主实现：插件桥，`kotone_plugin::host`）。阻塞；异步的调用方放进 `spawn_blocking`。
pub trait MethodCallback: Send + Sync {
    fn call(&self, call: MethodCall) -> Result<MethodReply, MethodFailure>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> MethodTable {
        let mut t = MethodTable::builtin();
        t.register(Method::chat_client("lol", "lol")).unwrap();
        t.register(Method::plugin_tool(
            GAME_VOICE_SAY,
            "game-voice",
            "voice_chat.say",
        ))
        .unwrap();
        t
    }

    fn ids(methods: Vec<&Method>) -> Vec<&str> {
        methods.into_iter().map(|m| m.id.as_str()).collect()
    }

    fn any(_: &Method) -> bool {
        true
    }

    /// ADR 061：方法登记成“入口 + 游戏 + 场景”；专门插件 > 游戏库 > 内置默认。
    #[test]
    fn methods_are_registered_by_entry_game_and_scene_and_ranked() {
        let mut t = table();
        // 选人阶段的英雄联盟：插件的客户端接口在前，按键垫底（玩家自己的语音输入在插件关着时照旧按键）
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("lol"), Some(Scene::ChampSelect), any)),
            ["lol/client", KEYS]
        );
        // 对局中：没有插件的方法；控制台通道（只给对局中）先于“哪里都行”的按键
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("lol"), Some(Scene::InGame), any)),
            [CONSOLE, KEYS]
        );
        // 控制台通道要游戏配置声明了才算
        assert_eq!(
            ids(
                t.candidates(GAME_CHAT_SEND, Some("lol"), Some(Scene::InGame), |m| m.id
                    != CONSOLE)
            ),
            [KEYS]
        );
        // 别的游戏的选人阶段：插件的方法只给英雄联盟
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("dota2"), Some(Scene::ChampSelect), any)),
            [KEYS]
        );
        // 游戏库给的排在专门插件后面、内置前面
        t.register(Method {
            source: Source::GameLibrary,
            ..Method::builtin(GAME_CHAT_SEND, "library-keys").for_games(&["lol"])
        })
        .unwrap();
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("lol"), Some(Scene::ChampSelect), any)),
            ["lol/client", "library-keys", KEYS]
        );
        // 读聊天、游戏语音各一个
        assert_eq!(ids(t.candidates(GAME_CHAT_READ, None, None, any)), [SCREEN]);
        assert_eq!(
            ids(t.candidates(GAME_VOICE_SAY, Some("lol"), Some(Scene::InGame), any)),
            ["game-voice/voice_chat.say"]
        );
        // 同一个入口里 id 不能重复
        assert!(t.register(Method::builtin(GAME_CHAT_SEND, KEYS)).is_err());
        assert!(t.register(Method::builtin(GAME_CHAT_READ, KEYS)).is_ok());
    }

    /// 065 第 3 期审查：插件给的、没写游戏的方法排在内置默认后面（不接管所有游戏的入口）；没有内置默认的入口（游戏语音）里
    /// 照样挑得到；写了游戏的照旧在内置前面。
    #[test]
    fn an_unscoped_plugin_method_ranks_after_the_builtin_default() {
        let mut t = MethodTable::builtin();
        t.register(Method::plugin_tool(GAME_CHAT_SEND, "farm", "farm.send"))
            .unwrap();
        t.register(Method::plugin_tool(GAME_CHAT_READ, "farm", "farm.read"))
            .unwrap();
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("lol"), Some(Scene::InGame), any)),
            [CONSOLE, KEYS, "farm/farm.send"]
        );
        assert_eq!(
            ids(t.candidates(GAME_CHAT_READ, Some("lol"), None, any)),
            [SCREEN, "farm/farm.read"]
        );
        t.register(Method::plugin_tool(GAME_CHAT_SEND, "farm", "farm.lol").for_games(&["lol"]))
            .unwrap();
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("lol"), Some(Scene::InGame), any)),
            ["farm/farm.lol", CONSOLE, KEYS, "farm/farm.send"]
        );
        // 游戏语音：只有插件给的，没写游戏照样挑到
        t.register(Method::plugin_tool(
            GAME_VOICE_SAY,
            "game-voice",
            "voice_chat.say",
        ))
        .unwrap();
        assert_eq!(
            t.pick(
                GAME_VOICE_SAY,
                Some("lol"),
                None,
                &MethodChoices::new(),
                any
            )
            .map(|m| m.id.as_str()),
            Some("game-voice/voice_chat.say")
        );
    }

    /// 玩家按游戏改的方法（只有数据和判断）：选的那个在这里能用就用它，否则照先后；只交回一个，失败了不换下一个。
    #[test]
    fn the_player_s_choice_for_a_game_wins_when_it_applies() {
        let t = table();
        let mut choices = MethodChoices::new();
        let pick = |choices: &MethodChoices, game: &str, scene| {
            t.pick(GAME_CHAT_SEND, Some(game), Some(scene), choices, any)
                .map(|m| m.id.clone())
        };
        assert_eq!(
            pick(&choices, "lol", Scene::ChampSelect).as_deref(),
            Some("lol/client")
        );
        assert_eq!(
            pick(&choices, "dota2", Scene::InGame).as_deref(),
            Some(CONSOLE)
        );
        // 玩家给 Dota 2 选了按键：不走控制台通道；别的游戏不受影响
        choices
            .entry("dota2".into())
            .or_default()
            .insert(GAME_CHAT_SEND.into(), KEYS.into());
        assert_eq!(
            pick(&choices, "dota2", Scene::InGame).as_deref(),
            Some(KEYS)
        );
        assert_eq!(
            pick(&choices, "cs2", Scene::InGame).as_deref(),
            Some(CONSOLE)
        );
        // 选的在这里用不了（给英雄联盟选了别的游戏的方法 / 没有的方法）：照先后
        choices
            .entry("lol".into())
            .or_default()
            .insert(GAME_CHAT_SEND.into(), "nope".into());
        assert_eq!(
            pick(&choices, "lol", Scene::ChampSelect).as_deref(),
            Some("lol/client")
        );
        // 没有能用的：None
        assert!(t
            .pick(GAME_VOICE_SAY, None, None, &choices, |_| false)
            .is_none());
    }

    /// 入口回调：游戏语音插件的 `voice_chat.say` 是 `game_voice.say` 的方法；别的工具、别的插件不是。
    #[test]
    fn a_plugin_tool_method_names_its_entry() {
        let t = table();
        assert_eq!(
            t.entry_of_tool("game-voice", "voice_chat.say"),
            Some(GAME_VOICE_SAY)
        );
        assert_eq!(t.entry_of_tool("game-voice", "voice_chat.test"), None);
        assert_eq!(t.entry_of_tool("lol", "voice_chat.say"), None);
        // 插件的客户端发法不是工具
        assert_eq!(t.entry_of_tool("lol", "client"), None);
    }

    #[test]
    fn scenes_are_written_like_the_rest_of_the_settings() {
        assert_eq!(
            serde_json::to_value([Scene::ChampSelect, Scene::InGame]).unwrap(),
            serde_json::json!(["champSelect", "inGame"])
        );
    }
}
