//! 发到游戏聊天的按键发法的录制快照（ADR 061 第 4 期的必须测试）：同一条消息、同一份聊天键 → 发出的按键、打字、剪贴板、
//! 每一次等待、挡键窗口、控制台通道写的那一行，和回执（给她 / 外部 Agent 的结果、没发出去的原因）。改走地基的电脑操作原语
//! 之前先存成快照（`snapshots/061-game-chat-before.json`），改完照同一份比——行为不变。
//!
//! 原语、前台、时钟都是假的：不发任何系统输入、不写游戏目录、不真睡。
//!
//! 游戏和聊天键以前是本体自带的游戏配置（`kotone_core::profile`，ADR 069 第 4 期删了）；第 2 期搬进游戏库时逐个游戏对拍过发的
//! 一模一样（`every_game_the_library_manages_sends_the_same_as_its_old_profile`，随游戏配置删了），现在照游戏库自带的数据拼
//! （[`builtin`]），快照不变。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use kotone_core::catalog::Caller;
use kotone_core::computer::input::{Inject, Input};
use kotone_core::inject::{
    CancelToken, ClipboardTransaction, FocusBackend, ForegroundInfo, InjectError, Injector,
    TargetWindow,
};
use kotone_core::input_lock::InputLock;
use kotone_core::output::game_chat::{
    ChannelPick, ChatRequest, Clock, ConsoleLine, GameChat, KeyPorts, KeysMethod, SendToGame,
};
use kotone_core::output::game_chat::{ChatTarget, ConsoleChat};
use kotone_core::settings::Settings;
use kotone_platform_windows::console_chat::{sanitize, say_line, Route, SAY_FILE};
use kotone_platform_windows::inject::WindowsKeyPorts;
use serde_json::{json, Map, Value};

const SNAPSHOT: &str = "src/foundation/snapshots/061-game-chat-before.json";
/// 061 第 4 期审查后追加的条目（对已核对等价的代码追加录制）。
const ADDED: &str = "061-4 审查后追加 · ";

/// 记下发生了什么（按顺序）。
#[derive(Default)]
struct Log(Mutex<Vec<String>>);

impl Log {
    fn push(&self, line: impl Into<String>) {
        self.0.lock().unwrap().push(line.into());
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// 一个场景里假原语怎么表现。
#[derive(Default, Clone)]
struct Setup {
    /// 第几次按键（从 0 数）失败、怎么失败
    key_fails: Option<(usize, InjectError)>,
    /// 第几次打字（从 0 数）失败
    type_fails: Option<(usize, InjectError)>,
    /// 剪贴板拿不到
    clipboard_fails: bool,
    /// 原语里第几次等待（从 1 数）时取消
    cancel_on_sleep: Option<usize>,
    /// 控制台通道：Ok = 走（cfg 目录、触发键、命令照配置算），Err = 不走的原因
    console: Option<Result<(), &'static str>>,
    /// 061-4 审查后追加：控制台通道用平台真的那一份（`WindowsKeyPorts` 的 `console_route`、`console_chat::send_with`），
    /// 只有选路换成临时 cfg 目录；Ok = 走，Err = 不走的原因
    real_console: Option<Result<(), &'static str>>,
}

/// 原语那一边共用的状态：按了几次、打了几次字、等了几次。
struct Prims {
    log: Arc<Log>,
    setup: Setup,
    keys: Mutex<usize>,
    types: Mutex<usize>,
    sleeps: Mutex<usize>,
    clipboard: Mutex<Option<String>>,
    cancel: Mutex<Option<CancelToken>>,
    /// 真的控制台通道写文件的临时 cfg 目录（按触发键时“游戏”读它）
    cfg_dir: Option<tempfile::TempDir>,
}

impl Prims {
    fn new(log: Arc<Log>, setup: Setup) -> Self {
        Self {
            log,
            keys: Mutex::new(0),
            types: Mutex::new(0),
            sleeps: Mutex::new(0),
            clipboard: Mutex::new(Some("玩家原来复制的".into())),
            cancel: Mutex::new(None),
            cfg_dir: setup.real_console.map(|_| tempfile::tempdir().unwrap()),
            setup,
        }
    }

    fn key(&self, keys: &str) -> Result<(), InjectError> {
        let n = {
            let mut k = self.keys.lock().unwrap();
            *k += 1;
            *k - 1
        };
        if let Some((at, error)) = &self.setup.key_fails {
            if *at == n {
                self.log.push(format!("按 {keys}：失败"));
                return Err(error.clone());
            }
        }
        self.log.push(format!("按 {keys}"));
        // 真的控制台通道：按触发键那一刻“游戏”读 kotone_say.cfg
        if let Some(dir) = &self.cfg_dir {
            if let Ok(line) = std::fs::read_to_string(dir.path().join(SAY_FILE)) {
                self.log
                    .push(format!("游戏读到 kotone_say.cfg：{}", line.trim_end()));
            }
        }
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<(), InjectError> {
        let n = {
            let mut t = self.types.lock().unwrap();
            *t += 1;
            *t - 1
        };
        if let Some((at, error)) = &self.setup.type_fails {
            if *at == n {
                self.log.push(format!("打字 {text}：失败"));
                return Err(error.clone());
            }
        }
        self.log.push(format!("打字 {text}"));
        Ok(())
    }

    fn sleep(&self, ms: u64) {
        let n = {
            let mut s = self.sleeps.lock().unwrap();
            *s += 1;
            *s
        };
        self.log.push(format!("等 {ms}"));
        if self.setup.cancel_on_sleep == Some(n) {
            if let Some(cancel) = self.cancel.lock().unwrap().as_ref() {
                self.log.push("（这时取消）");
                cancel.cancel();
            }
        }
    }

    fn clipboard_begin(
        &self,
        text: &str,
    ) -> Result<Box<dyn ClipboardTransaction + '_>, InjectError> {
        if self.setup.clipboard_fails {
            self.log.push("剪贴板：拿不到");
            return Err(InjectError::new("剪贴板里有不能备份的内容，没动它"));
        }
        let old = self.clipboard.lock().unwrap().replace(text.to_string());
        self.log.push(format!("剪贴板写入 {text}"));
        Ok(Box::new(FakeClipboard { prims: self, old }))
    }

    fn console_route(&self, profile: &ChatTarget) -> Result<Route, &'static str> {
        let setup = self
            .setup
            .console
            .expect("声明了控制台通道的场景要写明走不走");
        match setup {
            Ok(()) => {
                let console = profile.console_chat.as_ref().unwrap();
                let route = Route {
                    cfg_dir: std::path::PathBuf::from("游戏目录").join(&console.cfg_dir),
                    trigger_key: console.trigger_key.clone(),
                    command: profile.channel_strategy(None).console_command,
                };
                self.log
                    .push(format!("控制台通道：走（{}）", route.command));
                Ok(route)
            }
            Err(reason) => {
                self.log.push(format!("控制台通道：不走（{reason}）"));
                Err(reason)
            }
        }
    }

    /// 照 `console_chat::send`：整理文字 → 写 `kotone_say.cfg` → 按一下触发键（清空文件是另一个线程的事，不记）。
    fn console_send(
        &self,
        route: &Route,
        text: &str,
        press: &dyn Fn(&str) -> Result<(), InjectError>,
    ) -> Result<(), InjectError> {
        let text = sanitize(text).ok_or_else(|| InjectError::new("要发的文字是空的"))?;
        self.log.push(format!(
            "写 kotone_say.cfg：{}",
            say_line(&route.command, &text).trim_end()
        ));
        press(&route.trigger_key)
    }
}

struct FakeClipboard<'a> {
    prims: &'a Prims,
    old: Option<String>,
}

impl ClipboardTransaction for FakeClipboard<'_> {
    fn restore(&mut self) -> Result<(), InjectError> {
        *self.prims.clipboard.lock().unwrap() = self.old.take();
        self.prims.log.push("剪贴板恢复");
        Ok(())
    }
}

/// 挡键窗口：开、关都记下。
struct Window(Arc<Log>);

impl Drop for Window {
    fn drop(&mut self) {
        self.0.push("挡键窗口关");
    }
}

fn open_window(log: &Arc<Log>) -> Window {
    log.push("挡键窗口开");
    Window(log.clone())
}

// ---------- 生产的按键发法（地基的原语换成假的） ----------

/// 地基的按键原语（桌面是 `foundation/computer` 的 `WindowsInject`）。
struct Keys(Arc<Prims>);

impl Inject for Keys {
    fn send(&self, input: &Input) -> Result<(), InjectError> {
        match input {
            Input::KeyPress { keys } => self.0.key(keys),
            Input::Type { text } => self.0.type_text(text),
            other => panic!("发到游戏聊天只按键、打字：{other:?}"),
        }
    }
    fn key_known(&self, _: &str) -> bool {
        true
    }
}

/// 平台给的剪贴板、挡键窗口、等待、控制台通道的文件。第二项是平台真的那一份（只有控制台通道的选路换成临时目录）：
/// 061-4 审查后追加的场景用它的控制台通道。
struct Ports(Arc<Prims>, Option<WindowsKeyPorts>);

struct Console<'a> {
    prims: &'a Prims,
    route: Route,
}

impl ConsoleLine for Console<'_> {
    fn send(
        &self,
        text: &str,
        press: &dyn Fn(&str) -> Result<(), InjectError>,
    ) -> Result<(), InjectError> {
        self.prims.console_send(&self.route, text, press)
    }
}

impl KeyPorts for Ports {
    fn clipboard(&self, text: &str) -> Result<Box<dyn ClipboardTransaction + '_>, InjectError> {
        self.0.clipboard_begin(text)
    }
    fn send_window(&self) -> Box<dyn std::any::Any> {
        Box::new(open_window(&self.0.log))
    }
    fn console_route(
        &self,
        profile: &ChatTarget,
    ) -> Result<Box<dyn ConsoleLine + '_>, &'static str> {
        if let Some(real) = &self.1 {
            return real.console_route(profile);
        }
        let route = self.0.console_route(profile)?;
        Ok(Box::new(Console {
            prims: &self.0,
            route,
        }))
    }
    fn sleep_ms(&self, ms: u64) {
        self.0.sleep(ms)
    }
}

/// 生产的发法，原语换成假的。
fn method(prims: Arc<Prims>) -> Arc<dyn Injector> {
    let real = prims.setup.real_console.map(|decided| {
        let log = prims.log.clone();
        let dir = prims.cfg_dir.as_ref().unwrap().path().to_path_buf();
        WindowsKeyPorts::with_route(move |profile| {
            let command = profile.channel_strategy(None).console_command;
            match decided {
                Ok(()) => {
                    log.push(format!("控制台通道：走（{command}）"));
                    Ok(Route {
                        cfg_dir: dir.clone(),
                        trigger_key: profile.console_chat.as_ref().unwrap().trigger_key.clone(),
                        command,
                    })
                }
                Err(reason) => {
                    log.push(format!("控制台通道：不走（{reason}）"));
                    Err(reason)
                }
            }
        })
    });
    Arc::new(KeysMethod::new(
        Arc::new(Keys(prims.clone())),
        Arc::new(Ports(prims, real)),
    ))
}

// ---------- 入口这一边：前台、修饰键、时钟 ----------

struct Front {
    fg: Option<ForegroundInfo>,
    /// 每看一次修饰键弹出一个；空了 = 松开
    modifiers: Mutex<VecDeque<bool>>,
}

impl FocusBackend for Front {
    fn foreground_window(&self) -> Option<TargetWindow> {
        self.fg.as_ref().map(|f| f.window)
    }
    fn restore(&self, _: TargetWindow) -> bool {
        true
    }
    fn foreground_process_name(&self) -> Option<String> {
        self.fg.as_ref().and_then(|f| f.process.clone())
    }
    fn modifier_keys_down(&self) -> bool {
        self.modifiers.lock().unwrap().pop_front().unwrap_or(false)
    }
    fn foreground_info(&self) -> Option<ForegroundInfo> {
        self.fg.clone()
    }
}

/// 入口自己的等待（行间、等修饰键）也记进同一份流水。
struct Ticks {
    now: Mutex<Instant>,
    log: Arc<Log>,
}

impl Clock for Ticks {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }
    fn sleep(&self, duration: Duration) {
        *self.now.lock().unwrap() += duration;
        self.log.push(format!("入口等 {}", duration.as_millis()));
    }
}

struct Case {
    name: &'static str,
    profile: ChatTarget,
    process: &'static str,
    text: &'static str,
    channel: Option<&'static str>,
    send: bool,
    caller: Caller,
    modifiers: Vec<bool>,
    setup: Setup,
}

fn case(
    name: &'static str,
    profile: ChatTarget,
    process: &'static str,
    text: &'static str,
) -> Case {
    Case {
        name,
        profile,
        process,
        text,
        channel: None,
        send: true,
        caller: Caller::companion(),
        modifiers: Vec::new(),
        setup: Setup::default(),
    }
}

/// 游戏库自带的这个游戏的聊天键拼成的一行发法（游戏库关着时的数据退路读的同一份；[`NO_GAME_ID`] 是没对上游戏时那一份）。
/// 以前是本体自带的同 id 的游戏配置（ADR 069 第 4 期删了）。
///
/// [`NO_GAME_ID`]: kotone_core::known_games::NO_GAME_ID
fn builtin(id: &str) -> ChatTarget {
    use kotone_core::known_games::{NO_GAME_ID, NO_GAME_NAME};
    use kotone_core::output::method::ChatGame;
    use kotone_plugin_game_library::{chat::ANY, library::Library};
    let library = Library::builtin_only();
    let (key, game) = if id == NO_GAME_ID {
        (
            ANY,
            ChatGame {
                id: NO_GAME_ID.into(),
                name: NO_GAME_NAME.into(),
                process_names: Vec::new(),
            },
        )
    } else {
        let known = library.get(id).expect("游戏库自带这个游戏");
        (
            id,
            ChatGame {
                id: known.id,
                name: known.name,
                process_names: known.process_names,
            },
        )
    };
    let chat = library.chat(key).expect("游戏库有这个游戏的聊天键");
    kotone_plugin::host::chat_keys(&chat.keys).wire(&game)
}

/// Dota 2 声明了控制台通道（队伍 `say_team`、所有人 `say`）。
fn dota_with_console() -> ChatTarget {
    let mut dota = builtin("dota2");
    dota.console_chat = Some(ConsoleChat {
        cfg_dir: "game/dota/cfg".into(),
        trigger_key: "F23".into(),
    });
    for channel in &mut dota.channels {
        channel.console_command = Some(
            if channel.id == "all" {
                "say"
            } else {
                "say_team"
            }
            .into(),
        );
    }
    dota
}

fn cases() -> Vec<Case> {
    let lol = || builtin("lol");
    let mut paste = lol();
    paste.prefer_clipboard_paste = true;
    let mut slow = builtin("genshin");
    slow.prefer_clipboard_paste = true;
    let blocked = InjectError::with_input_blocked("SendInput 被系统拦截（0/2 成功）");
    let elevation =
        InjectError::with_needs_elevation(kotone_platform_windows::inject::ELEVATION_REQUIRED);
    vec![
        case(
            "英雄联盟 · 一行 · 队伍",
            lol(),
            "League of Legends.exe",
            "对面打野在下路",
        ),
        Case {
            channel: Some("all"),
            ..case(
                "英雄联盟 · 一行 · 所有人",
                lol(),
                "League of Legends.exe",
                "gg wp",
            )
        },
        Case {
            caller: Caller::tool_service(),
            ..case(
                "英雄联盟 · 三行",
                lol(),
                "League of Legends.exe",
                "亚索 5/0/2\n劫 0/4/1\n\n  盲僧 2/2/2  ",
            )
        },
        Case {
            send: false,
            ..case(
                "英雄联盟 · 只打进聊天框",
                lol(),
                "League of Legends.exe",
                "先别发",
            )
        },
        case(
            "英雄联盟 · 剪贴板粘贴",
            paste.clone(),
            "League of Legends.exe",
            "粘贴这句",
        ),
        Case {
            channel: Some("all"),
            ..case(
                "英雄联盟 · 剪贴板粘贴 · 两行 · 所有人",
                paste.clone(),
                "League of Legends.exe",
                "第一句\n第二句",
            )
        },
        case(
            "原神 · 剪贴板 · 自己的延时",
            slow,
            "YuanShen.exe",
            "一起打周本吗",
        ),
        case("CS2 · 一行", builtin("cs2"), "cs2.exe", "rush B"),
        Case {
            channel: Some("all"),
            ..case("CS2 · 所有人", builtin("cs2"), "cs2.exe", "nice try")
        },
        Case {
            setup: Setup {
                console: Some(Ok(())),
                ..Setup::default()
            },
            ..case(
                "Dota 2 · 控制台通道",
                dota_with_console(),
                "dota2.exe",
                "推中 \"一起\"",
            )
        },
        Case {
            channel: Some("all"),
            setup: Setup {
                console: Some(Ok(())),
                ..Setup::default()
            },
            ..case(
                "Dota 2 · 控制台通道 · 所有人 · 两行",
                dota_with_console(),
                "dota2.exe",
                "gg\n下次再来",
            )
        },
        Case {
            setup: Setup {
                console: Some(Err("autoexec.cfg 里没有 Kotone 那一行")),
                ..Setup::default()
            },
            ..case(
                "Dota 2 · 控制台通道不通 → 按键",
                dota_with_console(),
                "dota2.exe",
                "撤退",
            )
        },
        Case {
            send: false,
            setup: Setup {
                console: Some(Err("这次只打字不发送")),
                ..Setup::default()
            },
            ..case(
                "Dota 2 · 只打进聊天框（不走控制台）",
                dota_with_console(),
                "dota2.exe",
                "草稿",
            )
        },
        Case {
            setup: Setup {
                key_fails: Some((0, elevation)),
                ..Setup::default()
            },
            ..case("要管理员权限", lol(), "League of Legends.exe", "gg")
        },
        Case {
            setup: Setup {
                type_fails: Some((1, blocked.clone())),
                ..Setup::default()
            },
            ..case(
                "第二行打字被拦",
                lol(),
                "League of Legends.exe",
                "第一行\n第二行\n第三行",
            )
        },
        Case {
            setup: Setup {
                key_fails: Some((0, blocked)),
                ..Setup::default()
            },
            ..case(
                "控制台通道按触发键被拦",
                dota_with_console(),
                "dota2.exe",
                "推中",
            )
        }
        .with_console(),
        Case {
            setup: Setup {
                clipboard_fails: true,
                ..Setup::default()
            },
            ..case(
                "剪贴板拿不到",
                paste.clone(),
                "League of Legends.exe",
                "粘贴这句",
            )
        },
        Case {
            setup: Setup {
                cancel_on_sleep: Some(1),
                ..Setup::default()
            },
            ..case(
                "开聊天框后的等待里取消",
                lol(),
                "League of Legends.exe",
                "gg",
            )
        },
        Case {
            setup: Setup {
                cancel_on_sleep: Some(2),
                ..Setup::default()
            },
            ..case(
                "剪贴板粘贴前取消",
                paste.clone(),
                "League of Legends.exe",
                "粘贴这句",
            )
        },
        Case {
            setup: Setup {
                cancel_on_sleep: Some(2),
                ..Setup::default()
            },
            ..case(
                "发送前的等待里取消 · 两行",
                lol(),
                "League of Legends.exe",
                "一\n二",
            )
        },
        Case {
            modifiers: vec![true, true, true, false],
            caller: Caller::Player,
            ..case(
                "修饰键按着 30 毫秒",
                lol(),
                "League of Legends.exe",
                "等我松开",
            )
        },
        Case {
            caller: Caller::Player,
            ..case(
                "玩家在记事本里（通用）",
                builtin(kotone_core::known_games::NO_GAME_ID),
                "notepad.exe",
                "记事本里也能发",
            )
        },
        Case {
            text: "😀 emoji 和 \u{1F680}",
            ..case("emoji", lol(), "League of Legends.exe", "")
        },
        // ---------- 061-4 审查后追加：控制台通道用平台真的那一份（写临时 cfg 目录里的 kotone_say.cfg、经地基原语按触发键） ----------
        Case {
            setup: Setup {
                real_console: Some(Ok(())),
                ..Setup::default()
            },
            ..case(
                "061-4 审查后追加 · Dota 2 · 真的控制台通道 · 两行",
                dota_with_console(),
                "dota2.exe",
                "推中 \"一起\"\n  走  ",
            )
        },
        Case {
            channel: Some("all"),
            setup: Setup {
                real_console: Some(Ok(())),
                ..Setup::default()
            },
            ..case(
                "061-4 审查后追加 · Dota 2 · 真的控制台通道 · 所有人",
                dota_with_console(),
                "dota2.exe",
                "gg",
            )
        },
        Case {
            setup: Setup {
                real_console: Some(Err("autoexec.cfg 里没有 Kotone 那一行")),
                ..Setup::default()
            },
            ..case(
                "061-4 审查后追加 · Dota 2 · 真的控制台通道走不通 → 按键",
                dota_with_console(),
                "dota2.exe",
                "撤退",
            )
        },
        Case {
            setup: Setup {
                real_console: Some(Ok(())),
                key_fails: Some((
                    0,
                    InjectError::with_input_blocked("SendInput 被系统拦截（0/2 成功）"),
                )),
                ..Setup::default()
            },
            ..case(
                "061-4 审查后追加 · Dota 2 · 真的控制台通道 · 触发键被拦",
                dota_with_console(),
                "dota2.exe",
                "推中",
            )
        },
    ]
}

impl Case {
    /// 控制台通道按触发键被拦：走控制台。
    fn with_console(mut self) -> Self {
        self.setup.console = Some(Ok(()));
        self
    }
}

/// 照这个游戏的聊天键当样例发一次（`with_targets`，它在运行）。以前是游戏配置（ADR 069 第 4 期删了）。
fn run(case: &Case) -> Value {
    let log = Arc::new(Log::default());
    let prims = Arc::new(Prims::new(log.clone(), case.setup.clone()));
    let front = Arc::new(Front {
        fg: Some(ForegroundInfo {
            window: TargetWindow(7),
            process: Some(case.process.into()),
            own_process: false,
        }),
        modifiers: Mutex::new(case.modifiers.iter().copied().collect()),
    });
    let profile = case.profile.clone();
    let settings = Settings::default();
    // 以前设置里“选中的游戏配置”现在是游戏库状态里在运行的游戏（“通用”不是游戏）
    let running: Vec<String> = (profile.id != kotone_core::known_games::NO_GAME_ID)
        .then(|| profile.id.clone())
        .into_iter()
        .collect();
    let chat = GameChat::new(
        method(prims.clone()),
        front,
        InputLock::new(),
        Arc::new(RwLock::new(settings)),
    );
    let chat = chat
        .with_targets(move || {
            vec![
                profile.clone(),
                builtin(kotone_core::known_games::NO_GAME_ID),
            ]
        })
        .with_running(move || running.clone())
        .with_clock(Arc::new(Ticks {
            now: Mutex::new(Instant::now()),
            log: log.clone(),
        }))
        .with_note(|_, _| {});
    let mut request = ChatRequest::new(case.text, case.caller.clone());
    request.send = case.send;
    request.channel = case.channel.map(|id| ChannelPick {
        id: id.into(),
        for_game: None,
    });
    *prims.cancel.lock().unwrap() = Some(request.cancel.clone());
    let result = match chat.send(request) {
        Ok(outcome) => {
            let mut value = super::result_json(&outcome, case.send);
            // 排队等锁的毫秒数按真实时间算（等修饰键的那部分已经在流水里）
            value.as_object_mut().unwrap().remove("waitedMs");
            value
        }
        Err(failure) => json!({"code": failure.code(), "message": failure.to_string()}),
    };
    json!({"events": log.take(), "result": result})
}

fn recorded() -> Map<String, Value> {
    cases()
        .iter()
        .map(|case| (case.name.to_string(), run(case)))
        .collect()
}

/// 同一条消息、同一个游戏配置 → 和改之前发出的一样（按键、打字、剪贴板、等待、挡键窗口、控制台那一行、回执）。
/// 快照不存在时只在 `KOTONE_WRITE_GAME_CHAT_SNAPSHOT=1` 下写一份（改之前那一次）。
#[test]
fn the_keys_method_sends_the_same_as_before() {
    let now = recorded();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let mut was: Map<String, Value> = serde_json::from_str(&text).unwrap();
            // 已有的条目一字不差（一条都不许少）；审查后追加的新条目（名字以 ADDED 开头）只在
            // KOTONE_WRITE_GAME_CHAT_SNAPSHOT=1 时追加进去
            for name in was.keys() {
                assert!(now.contains_key(name), "{name} 不见了");
            }
            let write = std::env::var("KOTONE_WRITE_GAME_CHAT_SNAPSHOT").as_deref() == Ok("1");
            let mut added = false;
            for (name, value) in &now {
                match was.get(name) {
                    Some(old) => assert_eq!(old, value, "{name} 和改之前不一样"),
                    None => {
                        assert!(
                            write && name.starts_with(ADDED),
                            "{name} 不在快照里（只许追加审查后的新条目）"
                        );
                        was.insert(name.clone(), value.clone());
                        added = true;
                    }
                }
            }
            if added {
                let mut text = serde_json::to_string_pretty(&Value::Object(was)).unwrap();
                text.push('\n');
                std::fs::write(&path, text).unwrap();
            }
        }
        Err(_) => {
            assert_eq!(
                std::env::var("KOTONE_WRITE_GAME_CHAT_SNAPSHOT").as_deref(),
                Ok("1"),
                "录制快照要在改之前存一份"
            );
            let mut text = serde_json::to_string_pretty(&Value::Object(now)).unwrap();
            text.push('\n');
            std::fs::write(&path, text).unwrap();
        }
    }
}

/// 游戏库停着（关掉、崩了、还没起：状态表里没有它写的认得的游戏，插件桥也没登记它的按键方法）时，发聊天退回游戏库关着时的
/// 数据退路，读游戏库的数据（ADR 069 第 2 期下半审查：**锚点第 68 行与原则 6 的取舍待玩家定**，定之前“玩家看到的不变”）：认游戏
/// 照游戏库的数据，按键和照这个游戏的聊天键直接发的一模一样（以前比的是旧的游戏配置，ADR 069 第 4 期删了）；热词也还在。游戏库
/// 在跑时不退回（插件桥登记着，不会两份）。
///
/// 这条原来叫 `without_the_game_library_nothing_is_pressed`（游戏库关着时回执“没有方法”、一个键都不按）：审查按锚点第 68 行改成
/// 现在的退回行为，不是放宽。
#[test]
fn with_the_game_library_stopped_chat_falls_back_to_its_data() {
    use crate::plugins::game_library::library::{fallback_methods_with, hotwords_of, DataFallback};
    use kotone_core::known_games::{games_or_library_in, library_running_in};
    use kotone_plugin_game_library::library::Library;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let store = kotone_core::state::StateStore::new();
    let namespaces = vec![kotone_plugin_game_library::ID.to_string()];
    assert!(!library_running_in(&store, &namespaces), "游戏库停着");
    assert!(
        fallback_methods_with(true, Some(&Library::open(&data))).is_empty(),
        "游戏库在跑时不退回"
    );
    let games = games_or_library_in(
        &store,
        &namespaces,
        Some(&DataFallback(Library::open(&data))),
    );
    assert!(!games.is_empty(), "数据退路认得游戏库的游戏");
    for game in &games {
        let profile = builtin(&game.id);
        let process: &'static str = Box::leak(game.process_names[0].clone().into_boxed_str());
        let case = case(
            "游戏库停着",
            profile,
            process,
            "对面打野在下路
第二行",
        );
        let before = run(&case);
        let log = Arc::new(Log::default());
        let prims = Arc::new(Prims::new(log.clone(), case.setup.clone()));
        let front = Arc::new(Front {
            fg: Some(ForegroundInfo {
                window: TargetWindow(7),
                process: Some(process.into()),
                own_process: false,
            }),
            modifiers: Mutex::default(),
        });
        let (known, library) = (games.clone(), data.clone());
        let chat = GameChat::new(
            method(prims),
            front,
            InputLock::new(),
            Arc::new(RwLock::new(Settings::default())),
        )
        .with_games(move || known.clone())
        .with_running(Vec::new)
        // 插件桥里没有游戏库的方法，只有退回的那一份
        .with_live_methods(move || fallback_methods_with(false, Some(&Library::open(&library))))
        .with_clock(Arc::new(Ticks {
            now: Mutex::new(Instant::now()),
            log: log.clone(),
        }))
        .with_note(|_, _| {});
        let mut request = ChatRequest::new(case.text, case.caller.clone());
        request.send = case.send;
        let outcome = chat.send(request).unwrap();
        let mut result = super::result_json(&outcome, case.send);
        result.as_object_mut().unwrap().remove("waitedMs");
        let after = json!({"events": log.take(), "result": result});
        assert_eq!(after, before, "{}", game.id);
        assert_eq!(outcome.sent_lines, 2, "{}", game.id);
    }
    // 热词还在（自带热词的游戏）
    let library = Library::open(&data);
    let with_words = games
        .iter()
        .find(|g| !library.hotwords(&g.id).is_empty())
        .expect("游戏库自带热词");
    assert_eq!(
        hotwords_of(&library, &with_words.id),
        library.hotwords(&with_words.id)
    );
    assert_eq!(
        hotwords_of(&library, kotone_core::known_games::NO_GAME_ID),
        library.hotwords(kotone_plugin_game_library::chat::ANY)
    );
}

/// 入口的行间等待时把程序停下（“停下”第 3 件置位程序的取消）。
struct StopsTheProgram {
    now: Mutex<Instant>,
    log: Arc<Log>,
    stop_program: Box<dyn Fn() + Send + Sync>,
}

impl Clock for StopsTheProgram {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }
    fn sleep(&self, duration: Duration) {
        *self.now.lock().unwrap() += duration;
        self.log.push(format!("入口等 {}", duration.as_millis()));
        self.log.push("（这时停下程序）");
        (self.stop_program)();
    }
}

/// ADR 062 第 7 件：自动化 `chat()` 发三行（请求照程序 `chat()` 那样建，取消用程序自己的），第一行发完、行间等的时候程序被
/// 停下：停在下一行之前（第二、三行一个键都不按），回执照实说发了 1 行。
#[test]
fn a_program_s_chat_stops_before_the_next_line_when_the_program_is_stopped() {
    let log = Arc::new(Log::default());
    let prims = Arc::new(Prims::new(log.clone(), Setup::default()));
    let front = Arc::new(Front {
        fg: Some(ForegroundInfo {
            window: TargetWindow(7),
            process: Some("League of Legends.exe".into()),
            own_process: false,
        }),
        modifiers: Mutex::default(),
    });
    let profile = builtin("lol");
    let settings = Settings::default();
    let (request, stop_program) = crate::automation::program_chat_for_test(
        "第一行\n第二行\n第三行",
        Caller::automation("喊话", kotone_core::catalog::Author::Player),
    );
    let chat = GameChat::new(
        method(prims),
        front,
        InputLock::new(),
        Arc::new(RwLock::new(settings)),
    )
    .with_targets(move || {
        vec![
            profile.clone(),
            builtin(kotone_core::known_games::NO_GAME_ID),
        ]
    })
    .with_clock(Arc::new(StopsTheProgram {
        now: Mutex::new(Instant::now()),
        log: log.clone(),
        stop_program: Box::new(stop_program),
    }))
    .with_note(|_, _| {});
    let outcome = chat.send(request).unwrap();
    assert!(outcome.stopped.is_some(), "{outcome:?}");
    assert_eq!(outcome.sent_lines, 1);
    assert_eq!(outcome.lines.len(), 3);
    let events = log.take();
    let stopped_at = events.iter().position(|e| e == "（这时停下程序）").unwrap();
    assert!(events[..stopped_at].contains(&"打字 第一行".to_string()));
    assert!(
        !events[stopped_at..]
            .iter()
            .any(|e| e.starts_with("按 ") || e.starts_with("打字")),
        "停下以后一个键都没按：{events:?}"
    );
}
