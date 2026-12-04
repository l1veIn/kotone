//! 入口回调和共享资源（ADR 065 第 3 期）。
//!
//! - **方法登记**（[`PluginHost::methods`]）：插件清单的 `[[methods]]` 换成地基的方法（`kotone_core::output::method`），
//!   和本体内置的、老来源的方法一起挑（挑选规则、回执照 ADR 061 不变）。插件被玩家关了、停了、出错了，它的方法撤掉。
//! - **按键数据类方法**：地基照着按（`ChatKeys::apply`，入口 `game_chat.send` 那边），插件不参与。
//! - **工具类方法 = 入口回调**（[`PluginHost::call_method`]）：宿主回调插件的工具，`tools/call` 的 `_meta.kotone/entry` 里带
//!   这一次的令牌（[`crate::bridge::EntryMeta`]）。**这一次调用期间**插件拿令牌经桥借按键、打字、等待、检查前台
//!   （`kotone/input.*`），实际走 ADR 060 的同一套电脑操作（[`Hands`] + 宿主给的 `Inject`）和权限
//!   （[`super::Services::permit_input`]）。输入锁的占用者是用这个入口的那一方，“这一次”是插件方法。
//! - **`game_chat.send` 整段拿锁、3 秒硬上限**：先拿输入锁再回调，拿锁时声明持有上限 [`super::Limits::method_hold`]（默认
//!   3 秒），到时输入锁自己收回（ADR 060 的 `revoke`），按着的键松开，这次算失败，回执“插件方法超时”。
//! - **`game_voice.say`、`game_chat.read` 只在借原语那一刻拿锁**（玩家 2026-12-02 定，ADR 065“入口回调”）：回调本身不拿锁，
//!   时限按工具调用的算（[`super::Limits::tool_timeout`]，报进度延长，总上限 [`super::Limits::tool_max`]），到时同样回执
//!   “插件方法超时”。借按键、打字时才拿锁（排不上回“键盘被占着”），按完放锁；按下不松的键没松完时一直拿着那一次锁（见
//!   [`Borrow`]）。同一个插件的同一个入口一次回调一个（两句话不同时进虚拟麦克风）：排着的时间算进时限（最多排一个
//!   `tool_timeout`，排掉的从 `tool_max` 里扣）。
//! - 宿主的两处拿锁都用 `InputLock::acquire_detached`：守卫在阻塞线程池里拿、跨 `await` 留着，不按线程号防重入（否则下一个
//!   分到同一条池线程的会被错当成重入、马上回“占着”）。
//! - “停下”（输入锁整个收回，或者 [`PluginHost::stop_methods`]）、调用方自己取消：同样收回，回执“被停下”。收回以后宿主给插件
//!   发 MCP 的 `notifications/cancelled`；令牌立刻作废，之后再用一律 `not_here`；按着的键先松开、再放锁。失败只回执，不换
//!   下一个方法（ADR 061）。
//! - **合成**：`game_voice.say` 的方法在回调里带令牌能用（`kotone/voice.synthesize`），回调外照旧拒绝。
//! - **共享资源**（[`PluginHost::resources`]、[`PluginHost::avoid_zones`]）：清单 `[[resources]]` 声明的才给。屏幕区域是
//!   覆盖层的默认避让区（ADR 074）；扬声器、麦克风各管桥上的一样东西（`companion.audible`、`microphone.state`）；热键给
//!   自带自动化的热键触发（ADR 067 接的时候查这里；`plugin validate` 已经要求用热键触发的要声明）。

use std::any::Any;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kotone_core::computer::input::{Hands, Inject, Input};
use kotone_core::inject::ForegroundInfo;
use kotone_core::input_lock::{
    InputBusy, InputGuard, InputHolder, InputLock, InputUse, Lease, LockError, RevokeReason,
    INPUT_LOCK_WAIT,
};
use kotone_core::output::game_chat::{ChannelSpec, ConsoleChat};
use kotone_core::output::method::{
    ChatKeys, Method, MethodCall, MethodFailure, MethodReply, Scene, Source, GAME_CHAT_SEND,
    GAME_VOICE_SAY,
};
use kotone_core::overlay::{AvoidZone, Space as OverlaySpace};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::connection::EntryTiming;
use super::{CallError, Managed, PluginHost, Status};
use crate::bridge::{EntryMeta, ENTRY_META};
use crate::manifest::{Resource, ResourceKind, Scene as ManifestScene, Space};

/// 宿主借给入口回调的电脑操作（外壳给：那一把输入锁、唯一一处发键、前台；测试给假的，不发真系统输入）。
#[derive(Clone)]
pub struct InputPorts {
    /// 那一把输入锁（和 `game_chat.send`、`game.act`、按键程序共用）。
    pub lock: Arc<InputLock>,
    /// 真正把按键发出去的那一处（ADR 060：桌面只有 `WindowsInject` 一处）。
    pub inject: Arc<dyn Inject>,
    /// 现在的前台窗口。
    pub foreground: Arc<dyn Fn() -> Option<ForegroundInfo> + Send + Sync>,
    /// 打开 ADR 032 的发送窗口（挡住玩家的按下，免得玩家按的键混进聊天框）：丢掉返回的守卫就关上。`game_chat.send` 的回调
    /// 第一次借按键、打字时打开，这一次结束时关上（外壳是 `kotone_platform_windows::input_gate::SendWindow`）。
    pub send_window: Arc<dyn Fn() -> Box<dyn Any + Send> + Send + Sync>,
}

/// 这一次回调结束时丢掉的发送窗口守卫。
type WindowGuard = Mutex<Option<Box<dyn Any + Send>>>;

/// 正在进行的一次入口回调（按令牌记在插件名下）。
pub(crate) struct Callback {
    pub(crate) entry: String,
    pub(crate) game: Option<String>,
    /// 借出去的手：整段拿锁的一直经那一次锁按；借的那一刻才拿锁的，每次经借到的那一次锁按。锁被收回时松开它按着的，之后再按
    /// 都失败。
    pub(crate) hands: Hands,
    /// 怎么拿输入锁（入口不同，做法不同）。
    hold: Hold,
    /// 这一次结束了（调用完、超时、停下、插件停了）：令牌作废。
    pub(crate) done: CancellationToken,
    /// “停下”（[`PluginHost::stop_methods`]）。
    pub(crate) stop: CancellationToken,
    pub(crate) foreground: Arc<dyn Fn() -> Option<ForegroundInfo> + Send + Sync>,
    /// `game_voice.say` 这一次要说的那句话：合成只放行这一句、只放行一次（拿走就没了）。
    pub(crate) say: Mutex<Option<String>>,
    send_window: Arc<dyn Fn() -> Box<dyn Any + Send> + Send + Sync>,
    window: WindowGuard,
}

/// 入口回调怎么拿输入锁（ADR 065“入口回调”）。
enum Hold {
    /// 整段拿着（`game_chat.send`）：回调前拿到的那一次，持锁硬上限 [`super::Limits::method_hold`]。
    Whole(Arc<Lease>),
    /// 只在借按键、打字的那一刻拿（`game_voice.say`、`game_chat.read`）。
    Borrow(Borrow),
}

/// 只在借原语那一刻拿锁的回调借锁的规矩：
///
/// - 按一下、打字：拿锁（排队最多 [`Borrow::wait`]，排不上回“键盘被占着”）、按完放锁。
/// - 按下不松（`key_down`）：拿锁，**按着的键没松完就一直拿着这一次锁**，等 `key_up` 把按着的都松了才放；回调结束、超时、
///   停下时先松键再放锁。这样另一方拿到锁之前插件按着的键一定已经松开（按住说话键时别人往聊天里打的字不会被它带歪），按住的
///   键也不会因为半路放锁被松掉；回调里其余时间（合成、播放、等待）锁是空的。
/// - 松开（`key_up`）没拿着锁时不拿锁（“松开键不拿锁”，`kotone_core::input_lock`）。
struct Borrow {
    lock: Arc<InputLock>,
    holder: InputHolder,
    /// 每次借最多排多久（每次都按 `INPUT_LOCK_WAIT` 重新算，和发游戏聊天排锁一样长）。
    wait: Duration,
    /// 借到的锁最多拿到什么时候（这一次回调的总上限：工具调用的 [`super::Limits::tool_max`]）。
    until: Instant,
    /// 调用方自己的取消（排锁时也看）。
    cancel: kotone_core::inject::CancelToken,
    /// 同一次回调里桥上来的几个请求一个一个借（排锁、按、放锁是一整段）。
    turn: Mutex<()>,
    /// 现在借着的那一次锁（按下的键没松完时一直拿着）。
    held: Mutex<Option<Borrowed>>,
    /// 借着的锁被别人收回了（“停下”收回输入锁、持有到了上限）：为什么。
    revoked: Arc<Mutex<Option<RevokeReason>>>,
}

/// 借着的那一次锁。
struct Borrowed {
    guard: InputGuard,
    /// 是自己放的（不是被收回）：收回时登记的“这一次结束”不算数。
    finishing: Arc<AtomicBool>,
}

/// 借给入口回调的按键原语（经桥的 `input.key` / `input.type`）。
pub(crate) enum Op {
    Press(String),
    Down(String),
    Up(String),
    Type(String),
}

/// 借原语没成。
pub(crate) enum Refused {
    /// 这一次已经结束、被收回（超时、停下）：没按出去的不补。
    Gone(String),
    /// 排输入锁排到时候还没轮到。
    Busy(InputBusy),
    /// 发不出去。
    Failed(String),
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Callback {
    /// 还能用（没结束、没被停下、锁没被收回）。
    pub(crate) fn live(&self) -> bool {
        !self.done.is_cancelled() && !self.stop.is_cancelled() && self.revoked().is_none()
    }

    /// 发游戏聊天的回调第一次借按键、打字时打开发送窗口（ADR 032：挡住玩家的按下），这一次结束时关上。别的入口不开（游戏语音
    /// 按住说话键时不能吞玩家在游戏里的按键）。
    pub(crate) fn guard_send(&self) {
        if self.entry != GAME_CHAT_SEND {
            return;
        }
        let mut window = self.window.lock().unwrap_or_else(|p| p.into_inner());
        if window.is_none() {
            *window = Some((self.send_window)());
        }
    }

    /// 合成这一句行不行：是 `game_voice.say` 这一次要说的那句，而且还没合成过。
    pub(crate) fn take_say(&self, text: &str) -> bool {
        if self.entry != GAME_VOICE_SAY {
            return false;
        }
        let mut say = self.say.lock().unwrap_or_else(|p| p.into_inner());
        if say.as_deref() == Some(text) {
            *say = None;
            return true;
        }
        false
    }

    /// 经借出去的手做一下。
    fn act(&self, op: &Op) -> Result<(), String> {
        let hands = &self.hands;
        match op {
            Op::Press(keys) => hands.send(Input::KeyPress { keys: keys.clone() }),
            Op::Down(keys) => hands.key_down(keys),
            Op::Up(keys) => hands.key_up(keys),
            Op::Type(text) => hands.send(Input::Type { text: text.clone() }),
        }
    }

    /// 借一下按键、打字（经桥的 `input.key` / `input.type`，权限已经查过）。整段拿锁的直接经那一次锁按；借的那一刻才拿锁的
    /// 照 [`Borrow`] 的规矩拿锁（排锁会阻塞，放进阻塞线程）。
    pub(crate) async fn input(self: Arc<Self>, op: Op) -> Result<(), Refused> {
        match &self.hold {
            Hold::Whole(lease) => {
                self.guard_send();
                self.act(&op).map_err(|why| {
                    if lease.revoked().is_some() {
                        Refused::Gone(why)
                    } else {
                        Refused::Failed(why)
                    }
                })
            }
            Hold::Borrow(_) => tokio::task::spawn_blocking(move || self.borrow_and_act(&op))
                .await
                .unwrap_or_else(|e| Err(Refused::Failed(format!("借键盘的线程出错：{e}")))),
        }
    }

    /// [`Hold::Borrow`]：拿锁（按着的键没松完时接着用手里那一次）、按、按着的都松了就放锁。阻塞。
    fn borrow_and_act(&self, op: &Op) -> Result<(), Refused> {
        let Hold::Borrow(borrow) = &self.hold else {
            return Err(Refused::Failed("不是借的那一刻才拿锁的回调".into()));
        };
        let _turn = locked(&borrow.turn);
        if !self.live() {
            return Err(Refused::Gone("这一次已经结束".into()));
        }
        let mut held = locked(&borrow.held);
        if held.is_none() {
            if let Op::Up(keys) = op {
                // 松开键不拿锁
                return self.hands.key_up(keys).map_err(Refused::Failed);
            }
            let (done, stop, cancel) = (&self.done, &self.stop, &borrow.cancel);
            let now = Instant::now();
            let guard = borrow
                .lock
                .acquire_detached(
                    borrow.holder.clone(),
                    now + borrow.wait,
                    &|| done.is_cancelled() || stop.is_cancelled() || cancel.is_cancelled(),
                    borrow.until.saturating_duration_since(now),
                )
                .map_err(|error| match error {
                    LockError::Busy(busy) => Refused::Busy(busy),
                    LockError::ProgramRunning => Refused::Busy(InputBusy {
                        holder: None,
                        waited_ms: 0,
                    }),
                    LockError::Cancelled | LockError::Revoked(_) => {
                        Refused::Gone("排锁的时候这一次结束了".into())
                    }
                })?;
            let lease = guard.lease().clone();
            // 先登记松键、再登记“这一次结束”：收回时先把按着的键松完，等着的那一边才醒
            self.hands.with_lease(&lease, || ());
            let finishing = Arc::new(AtomicBool::new(false));
            {
                let (finishing, revoked, done) =
                    (finishing.clone(), borrow.revoked.clone(), self.done.clone());
                let weak = Arc::downgrade(&lease);
                lease.on_revoke(Arc::new(move || {
                    if finishing.load(Ordering::SeqCst) {
                        return;
                    }
                    let reason = weak
                        .upgrade()
                        .and_then(|l| l.revoked())
                        .unwrap_or(RevokeReason::Revoked);
                    locked(&revoked).get_or_insert(reason);
                    done.cancel();
                }));
            }
            if !self.live() {
                // 刚拿到就结束了：马上放
                finishing.store(true, Ordering::SeqCst);
                guard.finish();
                return Err(Refused::Gone("这一次已经结束".into()));
            }
            *held = Some(Borrowed { guard, finishing });
        }
        let Some(lease) = held.as_ref().map(|h| h.guard.lease().clone()) else {
            return Err(Refused::Failed("借着的锁不见了".into()));
        };
        let result = self.hands.with_lease(&lease, || self.act(op));
        let gone = lease.revoked().is_some();
        if !gone && !self.hands.holding() {
            // 按着的都松了：放锁
            if let Some(borrowed) = held.take() {
                borrowed.finishing.store(true, Ordering::SeqCst);
                borrowed.guard.finish();
            }
        }
        result.map_err(|why| {
            if gone {
                Refused::Gone(why)
            } else {
                Refused::Failed(why)
            }
        })
    }

    /// [`Hold::Borrow`] 的回调结束：还借着锁（按着的键没松完）就先松键、再放锁。阻塞。
    fn end_borrow(&self) {
        let Hold::Borrow(borrow) = &self.hold else {
            return;
        };
        let _turn = locked(&borrow.turn);
        if let Some(borrowed) = locked(&borrow.held).take() {
            borrowed.finishing.store(true, Ordering::SeqCst);
            borrowed.guard.finish();
        }
    }

    /// 锁被收回的原因（整段拿着的那一次，或者借着的那一次被别人收回）。
    fn revoked(&self) -> Option<RevokeReason> {
        match &self.hold {
            Hold::Whole(lease) => lease.revoked(),
            Hold::Borrow(borrow) => *locked(&borrow.revoked),
        }
    }
}

// 这一次的令牌：插件 id 下唯一，别人猜不到也没用（只认这个插件自己正在进行的回调）。
fn new_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(n);
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!("{:016x}{n:x}", hasher.finish())
}

/// 插件给的按键数据 → 地基的按键数据（同形状，一对一）。
pub fn chat_keys(keys: &crate::manifest::KeySequence) -> ChatKeys {
    ChatKeys {
        open: keys.open.clone(),
        send: keys.send.clone(),
        pre_open_ms: keys.pre_open_ms,
        pre_paste_ms: keys.pre_paste_ms,
        pre_send_ms: keys.pre_send_ms,
        paste: keys.paste,
        channels: keys
            .channels
            .iter()
            .map(|c| ChannelSpec {
                id: c.id.clone(),
                display_name: c.label.clone(),
                open_chat_key: c.open.clone(),
                text_prefix: c.prefix.clone(),
                default: c.default,
                console_command: c.console.clone(),
            })
            .collect(),
        console: keys.console.as_ref().map(|c| ConsoleChat {
            cfg_dir: c.cfg_dir.clone(),
            trigger_key: c.trigger_key.clone(),
        }),
    }
}

/// 方法的短名（清单里的名字去掉 `插件.` 前缀）。
fn short_name<'a>(plugin: &str, method: &'a crate::manifest::Method) -> &'a str {
    method
        .name
        .strip_prefix(plugin)
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or(&method.name)
}

/// 清单的方法 → 地基的方法（id 是 `插件/短名`）。`keys_in_state` 的方法不在这里（[`state_methods`]：按状态表里的游戏展开）。
pub(crate) fn method_of(plugin: &str, method: &crate::manifest::Method) -> Method {
    let short = short_name(plugin, method);
    let entry = method.entry.as_str();
    let games: Vec<&str> = method.games.iter().map(String::as_str).collect();
    let mut out = match (&method.keys, &method.tool) {
        (Some(keys), _) => Method::plugin_keys(plugin, short, chat_keys(keys)),
        (None, Some(tool)) => Method {
            id: format!("{plugin}/{short}"),
            ..Method::plugin_tool(entry, plugin, tool)
        },
        (None, None) => Method::plugin(entry, plugin, short),
    };
    out.entry = entry.to_string();
    out = out.for_games(&games);
    if let Some(scene) = method.scene {
        out = out.in_scene(match scene {
            ManifestScene::ChampSelect => Scene::ChampSelect,
            ManifestScene::InGame => Scene::InGame,
        });
    }
    // 选人阶段经客户端发的窗口（第 4 步 8c；只认 Kotone 自己带的插件，宿主的 `methods` 里筛）
    out.windows = method.windows.clone();
    out
}

/// 选人阶段经客户端发的方法（`windows`）要的数据开关（清单方法的 `needs`）有没有关着的：有就是原因（“英雄联盟插件的“读客户端
/// 数据”关着”，和以前 `[[send_to_game]]` 的同一句）。
fn window_needs_off(
    services: &dyn super::Services,
    manifest: &crate::Manifest,
    method: &Method,
) -> Option<String> {
    let declared = manifest
        .methods
        .iter()
        .find(|m| method_of(&manifest.id, m).id == method.id)?;
    declared
        .needs
        .iter()
        .find(|source| !services.source_enabled(&manifest.id, source))
        .map(|source| {
            let name = manifest
                .sources
                .iter()
                .find(|s| &s.id == source)
                .map_or(source.as_str(), |s| s.name.as_str());
            format!("{}插件的“{name}”关着", manifest.name)
        })
}

/// `keys_in_state` 的方法：插件状态表里那一项（`{ "<游戏 id>": 按键数据, "*": 默认 }`）每个游戏一个方法，id 是
/// `插件/短名:游戏`；`*` 那一份不限游戏。每次挑方法时现读（插件改了就跟着变、清空了就撤掉）；哪个游戏的按键数据不对
/// （照清单 `keys` 的规矩查，[`crate::validate::key_sequence_problems`]）、游戏 id 不合规矩的那个游戏不登记。
///
/// 只给 Kotone 自己带的、声明了游戏信号的插件（游戏库）展开（宿主的 `methods` 里筛；`plugin validate` 也不让第三方插件写
/// `keys_in_state`）：`*` 等于接管所有没有专门插件的游戏。
pub fn state_methods(
    plugin: &str,
    method: &crate::manifest::Method,
    state: Option<&serde_json::Value>,
) -> Vec<Method> {
    let short = short_name(plugin, method);
    let Some(games) = state.and_then(serde_json::Value::as_object) else {
        return Vec::new();
    };
    games
        .iter()
        .filter_map(|(game, value)| {
            if game != crate::manifest::ANY_GAME && !crate::naming::valid_game_id(game) {
                return None;
            }
            let keys: crate::manifest::KeySequence = serde_json::from_value(value.clone()).ok()?;
            if !crate::validate::key_sequence_problems(&keys).is_empty() {
                return None;
            }
            let mut out = Method::plugin_keys(plugin, &format!("{short}:{game}"), chat_keys(&keys));
            if game != crate::manifest::ANY_GAME {
                out = out.for_games(&[game.as_str()]);
            }
            if let Some(scene) = method.scene {
                out = out.in_scene(match scene {
                    ManifestScene::ChampSelect => Scene::ChampSelect,
                    ManifestScene::InGame => Scene::InGame,
                });
            }
            Some(out)
        })
        .collect()
}

/// 清单方法上的频道两样（ADR 070）：切频道的工具照抄；选的频道照状态表那一项（`{ "<游戏 id>": "<频道 id>" }`）给只给一个游戏的
/// 方法（“没对上游戏时”那一份不带：它不知道是哪个游戏）。
pub fn with_channels(
    methods: Vec<Method>,
    method: &crate::manifest::Method,
    chosen: Option<&serde_json::Value>,
) -> Vec<Method> {
    methods
        .into_iter()
        .map(|mut out| {
            out.channel_next = method.channel_next.clone();
            if let [game] = out.games.as_slice() {
                out.chosen_channel = chosen
                    .and_then(|c| c.get(game))
                    .and_then(serde_json::Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string);
            }
            out
        })
        .collect()
}

impl PluginHost {
    /// 外壳给电脑操作（输入锁、发键、前台）。不给的宿主里入口回调一律“这里没有电脑操作”。
    pub fn set_input(&self, ports: InputPorts) {
        *self.shared.input.lock().unwrap_or_else(|p| p.into_inner()) = Some(ports);
    }

    /// 插件现在登记着的方法（和地基的方法登记一起挑）：被玩家关了、停了、出错了的插件不算（撤掉）。
    ///
    /// Kotone 自己带的、声明了游戏信号的插件（游戏库，ADR 069；和地基读认得的游戏是同一个认法）给的按键数据记成
    /// [`Source::GameLibrary`]：排在专门插件后面，回执里不写插件（和以前本体的按键发法一样）。
    ///
    /// 选人阶段经客户端发的方法（清单 `windows`，第 4 步 8c）只认 Kotone 自己带的插件（第三方的不带窗口）；它们在插件被关了、
    /// 停了、出错了、要的数据开关（`needs`）关着时**照样登记，带着用不了的原因**（[`Method::off`]：挑方法时不算它；前台是它的
    /// 窗口时入口照“开关关着”的规矩回）。
    pub fn methods(&self) -> Vec<Method> {
        let services = &self.shared.services;
        let state = &self.shared.state;
        // 先抄一份再看开关：外壳的 `source_enabled` 会回来读宿主的清单（再拿这把锁），拿着锁问它会卡死
        let plugins: Vec<Arc<super::Managed>> = self.shared.plugins();
        let mut off_windows = Vec::new();
        for m in plugins.iter().filter(|m| m.launch.builtin()) {
            let off = if !services.plugin_enabled(m.id()) {
                Some(format!("{}插件关着", m.manifest.name))
            } else if matches!(m.life().status, Status::Stopped | Status::Error) {
                Some(format!("{}插件没在运行", m.manifest.name))
            } else {
                None
            };
            let Some(off) = off else { continue };
            off_windows.extend(
                m.manifest
                    .methods
                    .iter()
                    .filter(|method| !method.windows.is_empty())
                    .map(|method| Method {
                        off: Some(off.clone()),
                        ..method_of(m.id(), method)
                    }),
            );
        }
        let mut live: Vec<Method> = plugins
            .iter()
            .filter(|m| services.plugin_enabled(m.id()))
            .filter(|m| !matches!(m.life().status, Status::Stopped | Status::Error))
            .flat_map(|m| {
                let library =
                    m.launch.builtin() && m.manifest.events.iter().any(|e| e.signal.is_some());
                m.manifest
                    .methods
                    .iter()
                    .flat_map(|method| {
                        let found = match &method.keys_in_state {
                            // 只认游戏库的（见 [`state_methods`]）
                            Some(_) if !library => Vec::new(),
                            Some(key) => {
                                let value = state.get(m.id(), Some(key)).ok().flatten();
                                state_methods(m.id(), method, value.as_ref())
                            }
                            None => vec![method_of(m.id(), method)],
                        };
                        let chosen = method
                            .channel_in_state
                            .as_ref()
                            .and_then(|key| state.get(m.id(), Some(key)).ok().flatten());
                        with_channels(found, method, chosen.as_ref())
                    })
                    // 控制台通道只给 Kotone 自己带的插件（第三方插件的按键数据里写了也不认，照按键发）
                    .map(|mut method| {
                        if !m.launch.builtin() {
                            if let Some(keys) = method.keys.as_mut() {
                                keys.console = None;
                                for channel in &mut keys.channels {
                                    channel.console_command = None;
                                }
                            }
                        }
                        method
                    })
                    .map(|method| {
                        if library && method.keys.is_some() {
                            Method {
                                source: Source::GameLibrary,
                                ..method
                            }
                        } else {
                            method
                        }
                    })
                    // 选人阶段经客户端发的窗口只认 Kotone 自己带的插件；要的数据开关关着时带上原因
                    .map(|mut method| {
                        if !m.launch.builtin() {
                            method.windows.clear();
                        } else if !method.windows.is_empty() {
                            method.off = window_needs_off(services.as_ref(), &m.manifest, &method);
                        }
                        method
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        live.append(&mut off_windows);
        live
    }

    /// 这个插件在清单里声明的共享资源（没声明的拿不到）。
    pub fn resources(&self, plugin: &str) -> Vec<Resource> {
        self.shared
            .get(plugin)
            .map(|m| m.manifest.resources.clone())
            .unwrap_or_default()
    }

    /// 游戏插件声明的默认避让区（`kind = "screen_region"`，覆盖层用，ADR 074）：`(只给哪个游戏, 避让区)`，避让区的 id 是
    /// `插件.资源 id`。被玩家关了的插件不算；清单没声明的插件一块都没有。
    pub fn avoid_zones(&self) -> Vec<(Option<String>, AvoidZone)> {
        let services = &self.shared.services;
        // 锁外问外壳（`plugin_enabled`）：见 `Shared::plugins`
        self.shared
            .plugins()
            .into_iter()
            .filter(|m| services.plugin_enabled(m.id()))
            .flat_map(|m| {
                m.manifest
                    .resources
                    .iter()
                    .filter(|r| r.kind == ResourceKind::ScreenRegion)
                    .filter_map(|r| {
                        let zone = AvoidZone {
                            id: format!("{}.{}", m.id(), r.id),
                            space: match r.space? {
                                Space::Screen => OverlaySpace::Screen,
                                Space::Game => OverlaySpace::Game,
                            },
                            rect: r.rect?,
                            label: r.label.clone().unwrap_or_default(),
                        };
                        Some((r.game.clone(), zone))
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// 入口回调（ADR 065“入口回调”）：回调插件的工具方法，这一次调用期间借原语给它。`game_chat.send` 先拿输入锁、整段拿着，
    /// 持锁硬上限 [`super::Limits::method_hold`]；`game_voice.say`、`game_chat.read` 不先拿锁，时限按工具调用的算，借按键、
    /// 打字那一刻才拿锁（[`Borrow`]）。插件的结果就是回执；失败只回执，不换下一个方法。
    pub async fn call_method(&self, call: MethodCall) -> Result<MethodReply, MethodFailure> {
        let asked = Instant::now();
        let not_running = |why: String| MethodFailure::NotRunning(why);
        let (Some(plugin), Some(tool)) = (call.method.plugin_id(), call.method.tool.as_deref())
        else {
            return Err(not_running(format!(
                "{} 不是插件的工具方法",
                call.method.id
            )));
        };
        let managed = self
            .shared
            .get(plugin)
            .ok_or_else(|| not_running(format!("没有插件 {plugin}")))?;
        let Some(entry) = managed
            .manifest
            .methods
            .iter()
            .find(|m| m.tool.as_deref() == Some(tool) && m.entry.as_str() == call.method.entry)
            .map(|m| m.entry)
        else {
            return Err(not_running(format!(
                "插件 {plugin} 的清单里没有把 {tool} 登记成 {} 的方法",
                call.method.entry
            )));
        };
        if !self.shared.services.plugin_enabled(plugin) {
            return Err(not_running(format!("插件 {plugin} 被玩家关了")));
        }
        let ports = self
            .shared
            .input
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| not_running("这里没有电脑操作，插件方法用不了".into()))?;
        let conn = self
            .shared
            .clone()
            .ready(&managed)
            .await
            .map_err(|e| not_running(e.to_string()))?;
        let limits = self.shared.config.limits.clone();
        let whole = entry.holds_lock_throughout();

        let token = new_token();
        let stop = CancellationToken::new();
        let done = CancellationToken::new();
        let holder = InputHolder::new(call.caller.clone(), InputUse::PluginMethod);
        let unqueue = || {
            managed
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&token);
        };
        let (guard, hold, hands, turn, timing) = if whole {
            // 拿锁（阻塞地排队，放进阻塞线程）；排队时被“停下”也不等了
            let waiting = stop.clone();
            let lock = ports.lock.clone();
            let wait_until = call.wait_until;
            let caller_cancel = call.cancel.clone();
            let method_hold = limits.method_hold;
            managed
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(token.clone(), stop.clone());
            let acquired = tokio::task::spawn_blocking(move || {
                lock.acquire_detached(
                    holder,
                    wait_until,
                    &|| waiting.is_cancelled() || caller_cancel.is_cancelled(),
                    method_hold,
                )
            })
            .await;
            if !matches!(acquired, Ok(Ok(_))) {
                unqueue();
            }
            let guard = match acquired {
                Ok(Ok(guard)) => guard,
                Ok(Err(LockError::Busy(busy))) => return Err(MethodFailure::Busy(busy)),
                Ok(Err(LockError::ProgramRunning)) => {
                    return Err(MethodFailure::Busy(InputBusy {
                        holder: None,
                        waited_ms: 0,
                    }))
                }
                Ok(Err(LockError::Cancelled | LockError::Revoked(_))) => {
                    return Err(MethodFailure::Stopped)
                }
                Err(e) => return Err(MethodFailure::Failed(format!("拿输入锁的线程出错：{e}"))),
            };
            // 借出去的手；锁被收回时（到点、停下）令牌跟着作废
            let lease = guard.lease().clone();
            // 先登记松键、再登记“令牌作废”：收回时先把按着的键松完，等着的那一边才醒
            let hands = Hands::leased(ports.inject.clone(), &lease);
            {
                let done = done.clone();
                lease.on_revoke(Arc::new(move || done.cancel()));
            }
            // 收回由输入锁到点自己做（和发言、game.act 同一个看守），这一次不报进度、不延长；再垫一个稍晚的闹钟
            let timing = EntryTiming::Hold(limits.method_hold + Duration::from_millis(500));
            (Some(guard), Hold::Whole(lease), hands, None, timing)
        } else {
            // 不先拿锁。同一个插件的这个入口一个一个来（两句话不同时进虚拟麦克风）：排着的时候算进这一次的时限——最多排
            // 一个工具默认时限，排掉的时间从总上限里扣；排的时候“停下”、调用方取消也不排了
            let queued = Instant::now();
            let turn = managed
                .turns
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(entry.as_str().to_string())
                .or_default()
                .clone();
            managed
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(token.clone(), stop.clone());
            let caller_cancel = call.cancel.clone();
            let cancelled = async {
                while !caller_cancel.is_cancelled() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let got = tokio::select! {
                got = turn.lock_owned() => Ok(got),
                _ = stop.cancelled() => Err(MethodFailure::Stopped),
                _ = cancelled => Err(MethodFailure::Stopped),
                _ = tokio::time::sleep(limits.tool_timeout) => Err(MethodFailure::TimedOut),
            };
            let turn = match got {
                Ok(turn) => turn,
                Err(failure) => {
                    unqueue();
                    return Err(failure);
                }
            };
            // 借按键、打字那一刻才拿锁：每次借都最多排 INPUT_LOCK_WAIT
            let borrow = Borrow {
                lock: ports.lock.clone(),
                holder,
                wait: INPUT_LOCK_WAIT,
                until: queued + limits.tool_max,
                cancel: call.cancel.clone(),
                turn: Mutex::new(()),
                held: Mutex::new(None),
                revoked: Arc::new(Mutex::new(None)),
            };
            // 时限照工具调用的：默认时限、报进度延长，总上限扣掉排掉的时间
            let timing = EntryTiming::Tool {
                timeout: limits.tool_timeout,
                max: limits.tool_max.saturating_sub(queued.elapsed()),
            };
            (
                None,
                Hold::Borrow(borrow),
                Hands::new(ports.inject.clone()),
                Some(turn),
                timing,
            )
        };

        let callback = Arc::new(Callback {
            entry: call.method.entry.clone(),
            game: call.game.clone(),
            hands,
            hold,
            done: done.clone(),
            stop: stop.clone(),
            foreground: ports.foreground.clone(),
            say: Mutex::new(
                (call.method.entry == GAME_VOICE_SAY)
                    .then(|| call.args.get("text").and_then(|t| t.as_str()))
                    .flatten()
                    .map(str::to_string),
            ),
            send_window: ports.send_window.clone(),
            window: Mutex::new(None),
        });
        // 先记进正在进行的，再从排队的里拿掉：“停下”任何时候来都找得到它（同一个 stop 令牌）
        managed
            .callbacks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(token.clone(), callback.clone());
        unqueue();
        // 调用方自己取消（自动化 `chat()` 跟着程序停，ADR 062 第 7 件）：和“停下”一样收回这一次
        let watch = {
            let (stop, done, cancel) = (stop.clone(), done.clone(), call.cancel.clone());
            tokio::spawn(async move {
                loop {
                    if cancel.is_cancelled() {
                        stop.cancel();
                        return;
                    }
                    tokio::select! {
                        _ = done.cancelled() => return,
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                    }
                }
            })
        };
        let meta = serde_json::to_value(EntryMeta {
            token: token.clone(),
            entry: call.method.entry.clone(),
            game: call.game.clone(),
        })
        .unwrap_or_default();
        managed.log.line(
            "kotone",
            &format!("入口回调 {} → {tool}", call.method.entry),
        );

        enum Ended {
            Called(Result<super::ToolOutcome, CallError>),
            Revoked,
            Stopped,
            Overdue,
        }
        let started = Instant::now();
        let args = hold_deadline(call.args.clone(), whole, asked, limits.method_hold);
        // 收回、停下、时限（[`EntryTiming`]）任何一个先到，连接那边就给插件发 `notifications/cancelled`
        let ended = match conn
            .call_tool_until(
                tool,
                args,
                json!({ ENTRY_META: meta }),
                &done,
                &stop,
                timing,
            )
            .await
        {
            Some(result) => Ended::Called(result),
            None if stop.is_cancelled() => Ended::Stopped,
            None if done.is_cancelled() => Ended::Revoked,
            None => Ended::Overdue,
        };
        // 先看收回的原因，再收尾
        let revoked = callback.revoked();
        if matches!(ended, Ended::Stopped | Ended::Overdue) && revoked.is_none() {
            // 停下 / 看守没到点：自己收回这一次（松开按着的键，之后再按都失败）
            if let Some(guard) = &guard {
                guard.revoke();
            }
        }
        let revoked = revoked.or(match ended {
            Ended::Stopped => Some(RevokeReason::Revoked),
            Ended::Overdue => Some(RevokeReason::TimedOut),
            _ => None,
        });
        // 令牌作废；正常结束时也松开它还按着的（经这一次锁：在路上的那一下按完才松，之后再按都失败），先松键再放锁
        done.cancel();
        managed
            .callbacks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&token);
        match guard {
            Some(guard) => guard.finish(),
            None => {
                let callback = callback.clone();
                let _ = tokio::task::spawn_blocking(move || callback.end_borrow()).await;
            }
        }
        watch.abort();
        // 这个入口轮到下一个
        drop(turn);
        // 发送窗口关上（守卫丢掉时要等一小段尾巴，放到阻塞线程里）
        let window = callback
            .window
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(window) = window {
            let _ = tokio::task::spawn_blocking(move || drop(window)).await;
        }
        let took = started.elapsed().as_millis();
        let outcome = match (revoked, ended) {
            (Some(RevokeReason::TimedOut), _) => Err(MethodFailure::TimedOut),
            (Some(RevokeReason::Revoked), _) => Err(MethodFailure::Stopped),
            (None, Ended::Called(Ok(outcome))) if outcome.is_error => Err(tool_failure(
                outcome.text,
                outcome.structured.as_ref(),
                !call.method.windows.is_empty(),
            )),
            (None, Ended::Called(Ok(outcome))) => Ok(MethodReply {
                text: outcome.text,
                structured: outcome.structured,
            }),
            (None, Ended::Called(Err(CallError::Timeout(_)))) => Err(MethodFailure::TimedOut),
            (None, Ended::Called(Err(e @ CallError::NotRunning { .. }))) => {
                Err(MethodFailure::NotRunning(e.to_string()))
            }
            (None, Ended::Called(Err(e))) => Err(MethodFailure::Failed(e.to_string())),
            (None, _) => Err(MethodFailure::TimedOut),
        };
        managed.log.line(
            "kotone",
            &format!(
                "入口回调 {tool}：{}（{took} 毫秒）",
                match &outcome {
                    Ok(_) => "做完了".to_string(),
                    Err(failure) => failure.to_string(),
                }
            ),
        );
        outcome
    }

    /// “停下”时取消所有正在进行的入口回调（收回锁、松开按着的键，回执“被停下”），连排着队等锁的也取消。返回取消了几个。
    pub(crate) fn cancel_callbacks(&self) -> usize {
        let mut count = 0;
        for managed in self.shared.lock_plugins().values() {
            for callback in managed
                .callbacks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values()
            {
                callback.stop.cancel();
                count += 1;
            }
            for waiting in managed
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values()
            {
                waiting.cancel();
                count += 1;
            }
        }
        count
    }
}

/// 某个插件声明了这一种共享资源没有。
pub(crate) fn declares(managed: &Managed, kind: ResourceKind) -> bool {
    managed.manifest.resources.iter().any(|r| r.kind == kind)
}

/// 入口回调这一次（令牌）对不对：是这个插件自己正在进行的、还没结束的。
pub(crate) fn callback_of(managed: &Managed, token: &str) -> Option<Arc<Callback>> {
    managed
        .callbacks
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(token)
        .filter(|c| c.live())
        .cloned()
}

#[cfg(test)]
mod channel_tests {
    use super::*;

    /// ADR 070 第 2 期：清单里发聊天方法的 `channel_next` 带到每个登记的方法上；`channel_in_state` 那一项里给这个游戏选的频道
    /// 成了只管这一个游戏的方法的 `chosen_channel`（不限游戏的、没选过的没有）。
    #[test]
    fn chat_methods_carry_the_chosen_channel_and_the_switch_tool() {
        let declared: crate::manifest::Method = toml::from_str(
            "name = \"farm.chat\"\nentry = \"game_chat.send\"\nkeys_in_state = \"chat\"\nchannel_in_state = \"channel\"\nchannel_next = \"farm.channel.next\"\n",
        )
        .unwrap();
        let methods = vec![
            Method::plugin(GAME_CHAT_SEND, "farm", "chat:lol").for_games(&["lol"]),
            Method::plugin(GAME_CHAT_SEND, "farm", "chat:dota2").for_games(&["dota2"]),
            Method::plugin(GAME_CHAT_SEND, "farm", "chat:*"),
        ];
        let chosen = json!({"lol": "all", "dota2": ""});
        let out = with_channels(methods, &declared, Some(&chosen));
        let chosen: Vec<Option<&str>> = out.iter().map(|m| m.chosen_channel.as_deref()).collect();
        assert_eq!(chosen, [Some("all"), None, None]);
        assert!(out
            .iter()
            .all(|m| m.channel_next.as_deref() == Some("farm.channel.next")));
    }
}

/// 插件的工具说没做成（`isError`）→ 入口回调的失败。登记了窗口的选人阶段方法（第 4 步 8c 评审）：`structuredContent.code` 带上
/// 原因的种类（[`MethodFailure::Refused`]，入口照以前客户端发法的 `stopped.code` 回）；别的方法、没写 `code` 的照旧。
fn tool_failure(text: String, structured: Option<&Value>, window_method: bool) -> MethodFailure {
    let message = if text.is_empty() {
        "插件说没做成".to_string()
    } else {
        text
    };
    let code = structured
        .filter(|_| window_method)
        .and_then(|s| s.get("code"))
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty() && c.len() <= 64)
        .map(str::to_string);
    match code {
        Some(code) => MethodFailure::Refused { code, message },
        None => MethodFailure::Failed(message),
    }
}

/// 整段拿着输入锁的入口（`game_chat.send`）：参数里的 `deadlineMs`（入口交出来时离截止还有多少毫秒）照拿到锁、回调插件这一刻
/// 再收一次——扣掉排锁花的时间，不超过持锁上限 [`super::Limits::method_hold`]（第 4 步 8c 评审：插件照它判断“来不及就不开始”）。
/// 别的入口、没带 `deadlineMs` 的原样交出去。
fn hold_deadline(mut args: Value, whole: bool, asked: Instant, hold: Duration) -> Value {
    if !whole {
        return args;
    }
    if let Some(given) = args.get("deadlineMs").and_then(Value::as_u64) {
        let waited = asked.elapsed().as_millis() as u64;
        let left = given.saturating_sub(waited).min(hold.as_millis() as u64);
        args["deadlineMs"] = Value::from(left);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 第 4 步 8c 评审：窗口方法 `isError` 时 `structuredContent.code` 带着原因的种类；别的方法、没写的照旧；`deadlineMs` 照
    /// 排锁花的时间、持锁上限收一次。
    #[test]
    fn window_method_failures_keep_their_code_and_the_deadline_is_clamped() {
        let coded = json!({"code": "clientNoReply"});
        assert_eq!(
            tool_failure("可能已经发出去了".into(), Some(&coded), true),
            MethodFailure::Refused {
                code: "clientNoReply".into(),
                message: "可能已经发出去了".into()
            }
        );
        assert_eq!(
            tool_failure("没发".into(), Some(&coded), false),
            MethodFailure::Failed("没发".into())
        );
        assert_eq!(
            tool_failure(String::new(), None, true),
            MethodFailure::Failed("插件说没做成".into())
        );
        assert_eq!(
            tool_failure("x".into(), Some(&json!({"code": ""})), true),
            MethodFailure::Failed("x".into())
        );

        let hold = Duration::from_secs(3);
        let now = Instant::now();
        let args = |ms: u64| json!({"lines": ["gg"], "deadlineMs": ms});
        assert_eq!(
            hold_deadline(args(10_000), true, now, hold)["deadlineMs"],
            3000
        );
        let left = hold_deadline(args(2000), true, now, hold)["deadlineMs"]
            .as_u64()
            .unwrap();
        assert!((1900..=2000).contains(&left), "{left}");
        // 排锁花掉的时间扣掉
        let asked = Instant::now() - Duration::from_millis(1500);
        let left = hold_deadline(args(2000), true, asked, hold)["deadlineMs"]
            .as_u64()
            .unwrap();
        assert!(left <= 500, "{left}");
        // 别的入口、没带的原样
        assert_eq!(hold_deadline(args(10_000), false, now, hold), args(10_000));
        assert_eq!(
            hold_deadline(json!({"lines": []}), true, now, hold),
            json!({"lines": []})
        );
    }
}
