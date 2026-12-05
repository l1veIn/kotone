//! 入口和方法（ADR 061“入口和方法”，锚点原则 6）：地基管入口（一个名字、一套权限、一把输入锁、一份回执）和原语，“这个游戏
//! 怎么做”是方法。三个入口共用这一份登记：
//!
//! | 入口 | 方法 |
//! |---|---|
//! | `game_chat.send` | 插件经桥登记的按键数据（清单 `keys`，或者写在插件状态表里、按游戏给的 `keys_in_state`：游戏库给每个游戏和“没对上游戏时”的那一份，ADR 069 第 2 期）、插件的工具（英雄联盟插件选人阶段经客户端的聊天接口发的，是清单 `[[methods]]` 里登记了窗口的那种，第 4 步 8c） |
//! | `game_chat.read` | `screen`：截前台、游戏数据里有聊天区就只识别那块（以前的 `companion.read_chat`） |
//! | `game_voice.say` | 插件经桥登记的工具（清单 `[[methods]]`）：内置的游戏语音插件的 `game-voice.say`，第三方插件也能登记 |
//!
//! - 方法登记成“入口 + 游戏 + 场景（选人阶段 / 对局中）”（[`Method`]）。
//! - 同一个入口有几个方法时（[`MethodTable::pick`]）：玩家给这个游戏选过的（[`MethodChoices`]）> 专门插件 > 游戏库 > 内置默认
//!   （[`Source`]）；同一档里只给某些游戏、某个场景的先于“哪个都行”的，再按登记的先后。
//! - **地基不再写死“回车 → 打字 → 回车”**（ADR 069 第 2 期、原则 6）：发聊天的按键数据都是插件给的（没有专门插件的游戏由游戏库
//!   给，连“没对上游戏时”的默认也是游戏库里的一份数据）；地基只照着按（[`ChatKeys::wire`]）。游戏库关着、又没有别的插件给方法时，
//!   `game_chat.send` 回执“没有发这个游戏聊天的方法”。Source 2 控制台通道是按键数据里可选的一段（[`ChatKeys::console`]），走得通
//!   就走、走不通照按键发。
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
use crate::output::game_chat::{ChannelSpec, ChatTarget, ConsoleChat};

/// 入口：发到游戏聊天。
pub const GAME_CHAT_SEND: &str = crate::catalog::output::GAME_CHAT;
/// 入口：读游戏聊天。
pub const GAME_CHAT_READ: &str = crate::catalog::output::GAME_CHAT_READ;
/// 入口：说到游戏语音里。
pub const GAME_VOICE_SAY: &str = crate::catalog::output::GAME_VOICE;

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
    /// 游戏库插件（ADR 069 第 2 期：声明了游戏信号的内置插件，宿主照这个认，本体不写插件 id）。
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
    /// 在这个入口里唯一（玩家按游戏改选的就是它）：`screen`、`lol/client`、`game-voice/game-voice.say`、
    /// `game-library/chat:dota2`。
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
    /// 只给 `game_chat.send`（ADR 070 第 2 期，清单 `[[methods]]` 的 `channel_in_state`）：给这个游戏选的频道（插件状态表里
    /// 现读）。自动化发聊天、不写频道时照它（[`super::game_chat::ChatRequest::follow_chosen`]）；伙伴、外部 Agent 照旧是默认频道。
    pub chosen_channel: Option<String>,
    /// 只给 `game_chat.send`（清单 `[[methods]]` 的 `channel_next`）：切到下一个频道的工具（这个插件 `[[tools]]` 里的全名，参数
    /// `{game}`）。地基的 `game_chat.channel_next` 照现在的游戏挑出方法、调它，本体不写插件名。
    pub channel_next: Option<String>,
    /// 只给 `game_chat.send` 的选人阶段工具方法（清单 `[[methods]]` 的 `windows`，第 4 步 8c）：游戏客户端的窗口（进程名）。
    /// 替玩家发言时前台（语音输入开始收音的那个窗口）是这些窗口，就经这个方法发（插件经客户端接口发，不按键）。
    pub windows: Vec<String>,
    /// 这个方法现在用不了的原因（插件被关了、它要的数据开关关着；第 4 步 8c，只有带 `windows` 的方法才这样登记着）。
    /// 挑方法时不算它（[`MethodTable::candidates`]）；前台是它的窗口时：替玩家发言的回“开关关着”，玩家自己的语音输入照旧按键。
    pub off: Option<String>,
}

/// 插件给的按键数据（清单 `[[methods]]` 的 `keys`，或者插件状态表里按游戏给的 `keys_in_state`）：发一行聊天的按键顺序，地基
/// 照着按，插件不参与。插件标准那一侧的类型是 `kotone_plugin::KeySequence`（同形状，宿主一对一转换）。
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
    pub channels: Vec<ChannelSpec>,
    /// Source 2 控制台通道（可选）：走得通就走，走不通照按键发。
    pub console: Option<ConsoleChat>,
}

/// 发到哪个游戏（游戏库认出来的，或者没对上游戏时的“通用”）：按键数据照它拼成注入器要的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatGame {
    pub id: String,
    pub name: String,
    /// 认这个游戏的进程名（控制台通道按它找游戏的安装目录）。
    pub process_names: Vec<String>,
}

impl ChatKeys {
    /// 照这段按键数据拼成注入器要的一行发法（聊天键、时序、频道、控制台通道是插件给的；游戏的名字、进程名是认出来的那个游戏的）。
    pub fn wire(&self, game: &ChatGame) -> ChatTarget {
        ChatTarget {
            id: game.id.clone(),
            display_name: game.name.clone(),
            process_names: game.process_names.clone(),
            open_chat_key: self.open.clone(),
            send_key: self.send.clone(),
            pre_open_delay_ms: self.pre_open_ms,
            pre_paste_delay_ms: self.pre_paste_ms,
            pre_send_delay_ms: self.pre_send_ms,
            prefer_clipboard_paste: self.paste,
            channels: self.channels.clone(),
            console_chat: self.console.clone(),
        }
    }

    /// 一行发法里的按键数据（测试：拿 [`ChatTarget`] 样例当插件给的按键数据）。
    pub fn of_target(target: &ChatTarget) -> Self {
        Self {
            open: target.open_chat_key.clone(),
            send: target.send_key.clone(),
            pre_open_ms: target.pre_open_delay_ms,
            pre_paste_ms: target.pre_paste_delay_ms,
            pre_send_ms: target.pre_send_delay_ms,
            paste: target.prefer_clipboard_paste,
            channels: target.channels.clone(),
            console: target.console_chat.clone(),
        }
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
            chosen_channel: None,
            channel_next: None,
            windows: Vec::new(),
            off: None,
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

    /// 游戏库给的一段按键数据（id 是 `插件/名字`，排在专门插件后面、内置默认前面）。
    pub fn library_keys(plugin: &str, name: &str, keys: ChatKeys) -> Self {
        Self {
            source: Source::GameLibrary,
            ..Self::plugin_keys(plugin, name, keys)
        }
    }

    pub fn for_games(mut self, games: &[&str]) -> Self {
        self.games = games.iter().map(|g| g.to_string()).collect();
        self
    }

    pub fn in_scene(mut self, scene: Scene) -> Self {
        self.scene = Some(scene);
        self
    }

    /// 选人阶段经客户端发的窗口（进程名）。
    pub fn in_windows(mut self, windows: &[&str]) -> Self {
        self.windows = windows.iter().map(|w| w.to_string()).collect();
        self
    }

    /// 这个程序（进程名，不分大小写）是不是这个方法登记的窗口。
    pub fn covers_window(&self, process: &str) -> bool {
        self.windows.iter().any(|w| w.eq_ignore_ascii_case(process))
    }

    /// 给不给这个入口、这个游戏、这个场景用。`game` / `scene` 是 None（入口不知道）时：只给“哪个游戏 / 场景都行”的方法。
    pub fn applies(&self, entry: &str, game: Option<&str>, scene: Option<Scene>) -> bool {
        let game_ok =
            self.games.is_empty() || game.is_some_and(|g| self.games.iter().any(|m| m == g));
        let scene_ok = self.scene.is_none() || scene == self.scene;
        self.entry == entry && game_ok && scene_ok
    }

    /// 是哪个插件给的（内置、游戏库的是 None：游戏库的按键数据和以前本体的按键发法一样，回执里不写插件）。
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

/// 0.2.0 以前本体的两个发聊天方法（ADR 069 第 2 期下半删掉）：玩家在 `gameMethods` 里存过的这两个 id 升级时换掉。
const RETIRED_KEYS: &str = "keys";
const RETIRED_CONSOLE: &str = "console";

/// 升级（ADR 072）：`gameMethods` 里存过的本体按键发法 `keys` 换成这个游戏在游戏库里的按键方法（`library_method(游戏)` 给 id），
/// 控制台通道 `console` 删掉（控制台现在是按键数据的一部分，走不了就按键发）。返回给“0.2.0 变了什么”那一页的几笔（没存过是空的）。
pub fn retire_builtin_chat_methods(
    choices: &mut MethodChoices,
    library_method: impl Fn(&str) -> String,
) -> Vec<crate::upgrade::notes::Said> {
    use crate::upgrade::notes::Said;
    let mut notes = Vec::new();
    for (game, entries) in choices.iter_mut() {
        let Some(id) = entries.get(GAME_CHAT_SEND).cloned() else {
            continue;
        };
        if id == RETIRED_KEYS {
            let now = library_method(game);
            // 变化：换了写法
            notes.push(Said::changed(format!(
                "「{game}」发游戏聊天选的“按键”换成了游戏库里这个游戏的按键数据（{now}）"
            )));
            entries.insert(GAME_CHAT_SEND.to_string(), now);
        } else if id == RETIRED_CONSOLE {
            entries.remove(GAME_CHAT_SEND);
            // 去掉了的
            notes.push(Said::reset(format!(
                "「{game}」发游戏聊天选的“控制台通道”去掉了：控制台通道现在是游戏库按键数据的一部分，走不了时按键发"
            )));
        }
    }
    choices.retain(|_, entries| !entries.is_empty());
    notes
}

/// 登记的方法（三个入口共用一份）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MethodTable {
    methods: Vec<Method>,
}

impl MethodTable {
    /// 本体内置的方法：只有截屏读聊天（聊天区是游戏的数据）。发聊天的按键数据都是插件给的（ADR 069 第 2 期）。
    pub fn builtin() -> Self {
        let mut table = Self::default();
        table
            .register(Method::builtin(GAME_CHAT_READ, SCREEN))
            .expect("内置方法不重复");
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
    /// 现在用不了的（[`Method::off`]）不算。`usable` 再筛一道（例如控制台通道要游戏配置声明了才算）。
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
            .filter(|m| m.off.is_none() && m.applies(entry, game, scene) && usable(m))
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
    /// 到了时限（`game_chat.send` 持锁硬上限 3 秒；`game_voice.say`、`game_chat.read` 工具调用的时限），这一次收回、按着的键
    /// 松开（ADR 065）。
    TimedOut,
    /// 被“停下”收回（ADR 062）。
    Stopped,
    /// 排输入锁排到时候还没轮到。
    Busy(InputBusy),
    /// 插件没在运行、没有这个工具、方法不是插件的工具。
    NotRunning(String),
    /// 插件的工具说失败了，或者别的（连接断了）。
    Failed(String),
    /// 插件的工具说没做成，并在 `structuredContent.code` 里写了原因的种类（第 4 步 8c 评审：宿主只给登记了窗口的选人阶段方法
    /// 带这个，值和以前客户端发法的 `stopped.code` 同一组，入口照它回 `ChatFailure::Provider`）。对外的 [`Self::code`] 和
    /// [`Self::Failed`] 一样是 `methodFailed`，话是插件给的。
    Refused { code: String, message: String },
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
            Self::Failed(_) | Self::Refused { .. } => "methodFailed",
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
            Self::Refused { message, .. } => f.write_str(message),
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

    fn keys(open: &str) -> ChatKeys {
        ChatKeys {
            open: open.into(),
            send: "Enter".into(),
            pre_open_ms: 20,
            pre_paste_ms: 20,
            pre_send_ms: 100,
            paste: false,
            channels: Vec::new(),
            console: None,
        }
    }

    /// 游戏库给的：没对上游戏时的默认（哪个游戏都行）和 Dota 2 自己的一份（ADR 069 第 2 期）。
    const DEFAULT: &str = "game-library/chat:*";
    const DOTA: &str = "game-library/chat:dota2";

    fn table() -> MethodTable {
        let mut t = MethodTable::builtin();
        t.register(Method::library_keys(
            "game-library",
            "chat:*",
            keys("Enter"),
        ))
        .unwrap();
        t.register(
            Method::library_keys("game-library", "chat:dota2", keys("Enter")).for_games(&["dota2"]),
        )
        .unwrap();
        // 英雄联盟插件选人阶段经客户端发的（清单 `[[methods]] lol.chat_client`；第 4 步 8d-3 以前这里是老插件表
        // `[[send_to_game]]` 的 `lol/client`，同一件事）
        t.register(
            Method::plugin(GAME_CHAT_SEND, "lol", "chat_client")
                .for_games(&["lol"])
                .in_scene(Scene::ChampSelect),
        )
        .unwrap();
        t.register(Method::plugin_tool(
            GAME_VOICE_SAY,
            "game-voice",
            "game-voice.say",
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

    /// 地基不写死发聊天的按键（ADR 069 第 2 期）：内置的只剩截屏读聊天。
    #[test]
    fn the_foundation_has_no_chat_keys_of_its_own() {
        let t = MethodTable::builtin();
        assert!(t
            .candidates(GAME_CHAT_SEND, Some("dota2"), Some(Scene::InGame), any)
            .is_empty());
        assert_eq!(ids(t.candidates(GAME_CHAT_READ, None, None, any)), [SCREEN]);
    }

    /// ADR 061：方法登记成“入口 + 游戏 + 场景”；专门插件 > 游戏库 > 内置默认。
    #[test]
    fn methods_are_registered_by_entry_game_and_scene_and_ranked() {
        let mut t = table();
        // 选人阶段的英雄联盟：插件的客户端接口在前，游戏库的默认按键垫底（玩家自己的语音输入在插件关着时照旧按键）
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("lol"), Some(Scene::ChampSelect), any)),
            ["lol/chat_client", DEFAULT]
        );
        // 对局中：没有插件的方法；游戏库里这个游戏自己的一份先于“哪个都行”的默认
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("dota2"), Some(Scene::InGame), any)),
            [DOTA, DEFAULT]
        );
        assert_eq!(
            ids(
                t.candidates(GAME_CHAT_SEND, Some("dota2"), Some(Scene::InGame), |m| m.id
                    != DOTA)
            ),
            [DEFAULT]
        );
        // 别的游戏的选人阶段：插件的方法只给英雄联盟
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("cs2"), Some(Scene::ChampSelect), any)),
            [DEFAULT]
        );
        // 专门插件给的按键数据排在游戏库前面
        t.register(
            Method::plugin_keys("dota-plugin", "chat", keys("Shift+Enter")).for_games(&["dota2"]),
        )
        .unwrap();
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("dota2"), Some(Scene::InGame), any)),
            ["dota-plugin/chat", DOTA, DEFAULT]
        );
        // 内置的排在游戏库后面
        t.register(Method::builtin(GAME_CHAT_SEND, "builtin-keys"))
            .unwrap();
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("cs2"), Some(Scene::InGame), any)),
            [DEFAULT, "builtin-keys"]
        );
        // 读聊天、游戏语音各一个
        assert_eq!(ids(t.candidates(GAME_CHAT_READ, None, None, any)), [SCREEN]);
        assert_eq!(
            ids(t.candidates(GAME_VOICE_SAY, Some("lol"), Some(Scene::InGame), any)),
            ["game-voice/game-voice.say"]
        );
        // 同一个入口里 id 不能重复
        assert!(t.register(Method::builtin(GAME_CHAT_READ, SCREEN)).is_err());
        assert!(t.register(Method::builtin(GAME_CHAT_SEND, SCREEN)).is_ok());
    }

    /// 065 第 3 期审查：插件给的、没写游戏的方法排在默认后面（不接管所有游戏的入口）；没有默认的入口（游戏语音）里
    /// 照样挑得到；写了游戏的照旧在前面。
    #[test]
    fn an_unscoped_plugin_method_ranks_after_the_builtin_default() {
        let mut t = table();
        t.register(Method::plugin_tool(GAME_CHAT_SEND, "farm", "farm.send"))
            .unwrap();
        t.register(Method::plugin_tool(GAME_CHAT_READ, "farm", "farm.read"))
            .unwrap();
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("dota2"), Some(Scene::InGame), any)),
            [DOTA, DEFAULT, "farm/farm.send"]
        );
        assert_eq!(
            ids(t.candidates(GAME_CHAT_READ, Some("lol"), None, any)),
            [SCREEN, "farm/farm.read"]
        );
        t.register(Method::plugin_tool(GAME_CHAT_SEND, "farm", "farm.lol").for_games(&["lol"]))
            .unwrap();
        assert_eq!(
            ids(t.candidates(GAME_CHAT_SEND, Some("lol"), Some(Scene::InGame), any)),
            ["farm/farm.lol", DEFAULT, "farm/farm.send"]
        );
        // 游戏语音：只有插件给的，没写游戏照样挑到
        assert_eq!(
            t.pick(
                GAME_VOICE_SAY,
                Some("lol"),
                None,
                &MethodChoices::new(),
                any
            )
            .map(|m| m.id.as_str()),
            Some("game-voice/game-voice.say")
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
            Some("lol/chat_client")
        );
        assert_eq!(
            pick(&choices, "dota2", Scene::InGame).as_deref(),
            Some(DOTA)
        );
        // 玩家给 Dota 2 选了默认那一份：不用 Dota 2 自己的；别的游戏不受影响
        choices
            .entry("dota2".into())
            .or_default()
            .insert(GAME_CHAT_SEND.into(), DEFAULT.into());
        assert_eq!(
            pick(&choices, "dota2", Scene::InGame).as_deref(),
            Some(DEFAULT)
        );
        assert_eq!(
            pick(&choices, "lol", Scene::ChampSelect).as_deref(),
            Some("lol/chat_client")
        );
        // 选的在这里用不了（给英雄联盟选了别的游戏的方法 / 没有的方法）：照先后
        choices
            .entry("lol".into())
            .or_default()
            .insert(GAME_CHAT_SEND.into(), DOTA.into());
        assert_eq!(
            pick(&choices, "lol", Scene::ChampSelect).as_deref(),
            Some("lol/chat_client")
        );
        // 没有能用的：None
        assert!(t
            .pick(GAME_VOICE_SAY, None, None, &choices, |_| false)
            .is_none());
    }

    /// 按键数据照认出来的游戏拼成注入器的一行发法：键、时序、频道、控制台通道是插件给的，名字、进程名是游戏的。
    #[test]
    fn key_data_becomes_the_wire_for_the_recognised_game() {
        let mut data = keys("U");
        data.paste = true;
        data.console = Some(ConsoleChat {
            cfg_dir: "game/x/cfg".into(),
            trigger_key: "F23".into(),
        });
        let game = ChatGame {
            id: "x".into(),
            name: "X".into(),
            process_names: vec!["x.exe".into()],
        };
        let wire = data.wire(&game);
        assert_eq!(
            (
                wire.id.as_str(),
                wire.display_name.as_str(),
                wire.process_names.as_slice()
            ),
            ("x", "X", &["x.exe".to_string()][..])
        );
        assert_eq!(
            (wire.open_chat_key.as_str(), wire.send_key.as_str()),
            ("U", "Enter")
        );
        assert!(wire.prefer_clipboard_paste && wire.console_chat.is_some());
        assert_eq!(ChatKeys::of_target(&wire), data);
    }

    /// 入口回调：游戏语音插件的 `game-voice.say` 是 `game_voice.say` 的方法；别的工具、别的插件不是。
    #[test]
    fn a_plugin_tool_method_names_its_entry() {
        let t = table();
        assert_eq!(
            t.entry_of_tool("game-voice", "game-voice.say"),
            Some(GAME_VOICE_SAY)
        );
        assert_eq!(t.entry_of_tool("game-voice", "game-voice.test"), None);
        assert_eq!(t.entry_of_tool("lol", "game-voice.say"), None);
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

    /// ADR 072 升级：存过的本体按键发法换成游戏库的按键方法，控制台通道删掉，别的不动；记几笔。
    #[test]
    fn retired_chat_method_choices_are_upgraded() {
        let mut choices = MethodChoices::new();
        let pick = |id: &str| BTreeMap::from([(GAME_CHAT_SEND.to_string(), id.to_string())]);
        choices.insert("farmsim".into(), pick("keys"));
        choices.insert("dotalike".into(), pick("console"));
        choices.insert("other".into(), pick("someone/client"));
        let notes = retire_builtin_chat_methods(&mut choices, |game| format!("lib/chat:{game}"));
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert_eq!(choices["farmsim"][GAME_CHAT_SEND], "lib/chat:farmsim");
        assert!(
            !choices.contains_key("dotalike"),
            "只选了控制台的那一项整个去掉"
        );
        assert_eq!(choices["other"][GAME_CHAT_SEND], "someone/client");
        assert!(retire_builtin_chat_methods(&mut choices, |g| g.to_string()).is_empty());
    }
}
