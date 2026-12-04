//! 发到游戏的入口：假注入器 / 假前台 / 假时钟，不发系统输入、不真睡、不写盘。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use super::*;
use crate::catalog::Author;
use crate::inject::TargetWindow;

/// 睡觉只往前拨，记下每次睡多久。
struct FakeClock {
    now: Mutex<Instant>,
    slept: Mutex<Vec<u64>>,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(Instant::now()),
            slept: Mutex::new(Vec::new()),
        })
    }
    fn advance(&self, ms: u64) {
        *self.now.lock().unwrap() += Duration::from_millis(ms);
    }
    fn slept(&self) -> Vec<u64> {
        self.slept.lock().unwrap().clone()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }
    fn sleep(&self, duration: Duration) {
        *self.now.lock().unwrap() += duration;
        self.slept.lock().unwrap().push(duration.as_millis() as u64);
    }
}

type Hook = Box<dyn FnMut(usize) + Send>;

/// 前台、修饰键、切回窗口；和注入器共用一份流水。
struct Screen {
    events: Arc<Mutex<Vec<String>>>,
    fg: Mutex<Option<ForegroundInfo>>,
    /// 每看一次修饰键弹出一个；空了 = 松开
    modifiers: Mutex<VecDeque<bool>>,
    always_down: AtomicBool,
    /// `window_info`：不在前台的窗口（语音输入开始收音的那个）
    windows: Mutex<Vec<ForegroundInfo>>,
}

impl FocusBackend for Screen {
    fn foreground_window(&self) -> Option<TargetWindow> {
        self.fg.lock().unwrap().as_ref().map(|f| f.window)
    }
    fn restore(&self, target: TargetWindow) -> bool {
        self.events
            .lock()
            .unwrap()
            .push(format!("restore:{}", target.0));
        true
    }
    fn foreground_process_name(&self) -> Option<String> {
        self.fg
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|f| f.process.clone())
    }
    fn modifier_keys_down(&self) -> bool {
        self.always_down.load(Ordering::SeqCst)
            || self.modifiers.lock().unwrap().pop_front().unwrap_or(false)
    }
    fn foreground_info(&self) -> Option<ForegroundInfo> {
        self.fg.lock().unwrap().clone()
    }
    fn window_info(&self, window: TargetWindow) -> Option<ForegroundInfo> {
        self.windows
            .lock()
            .unwrap()
            .iter()
            .find(|w| w.window == window)
            .cloned()
    }
}

/// 记下每一行（开框键|文字|发送键）的注入器；可以设走哪条路、第几行失败、每行之后做点什么。
struct Keys {
    events: Arc<Mutex<Vec<String>>>,
    route: SendRoute,
    fail_on: Option<usize>,
    calls: Mutex<usize>,
    after: Mutex<Option<Hook>>,
}

impl Injector for Keys {
    fn send(&self, _: &str, _: &ChatTarget, _: CancelToken) -> Result<(), InjectError> {
        unreachable!("入口调 send_line")
    }
    fn send_line(
        &self,
        text: &str,
        profile: &ChatTarget,
        _cancel: CancelToken,
    ) -> Result<SendRoute, InjectError> {
        let n = {
            let mut calls = self.calls.lock().unwrap();
            *calls += 1;
            *calls - 1
        };
        if self.fail_on == Some(n) {
            return Err(InjectError::with_input_blocked("输入被系统拦截"));
        }
        self.events.lock().unwrap().push(format!(
            "{}|{text}|{}",
            profile.open_chat_key, profile.send_key
        ));
        if let Some(hook) = self.after.lock().unwrap().as_mut() {
            hook(n);
        }
        Ok(self.route)
    }
}

struct Rig {
    chat: GameChat,
    clock: Arc<FakeClock>,
    screen: Arc<Screen>,
    keys: Arc<Keys>,
    events: Arc<Mutex<Vec<String>>>,
    settings: Arc<RwLock<Settings>>,
}

impl Rig {
    fn new(active: Option<&str>, fg: Option<ForegroundInfo>) -> Self {
        Self::with(active, fg, SendRoute::Keys, None)
    }

    fn with(
        active: Option<&str>,
        fg: Option<ForegroundInfo>,
        route: SendRoute,
        fail_on: Option<usize>,
    ) -> Self {
        Self::build(active, fg, route, fail_on, Vec::new())
    }

    fn build(
        active: Option<&str>,
        fg: Option<ForegroundInfo>,
        route: SendRoute,
        fail_on: Option<usize>,
        providers: Vec<Arc<dyn ChatProvider>>,
    ) -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let screen = Arc::new(Screen {
            events: events.clone(),
            fg: Mutex::new(fg),
            modifiers: Mutex::new(VecDeque::new()),
            always_down: AtomicBool::new(false),
            windows: Mutex::new(Vec::new()),
        });
        let keys = Arc::new(Keys {
            events: events.clone(),
            route,
            fail_on,
            calls: Mutex::new(0),
            after: Mutex::new(None),
        });
        let settings = Settings::default();
        let clock = FakeClock::new();
        let settings = Arc::new(RwLock::new(settings));
        // “选中的游戏”（以前设置里的“当前游戏配置”）现在是游戏库状态里在运行的游戏（ADR 069）
        let running: Vec<String> = active
            .filter(|id| *id != crate::known_games::NO_GAME_ID)
            .map(String::from)
            .into_iter()
            .collect();
        let chat = GameChat::new(
            keys.clone(),
            screen.clone(),
            InputLock::new(),
            settings.clone(),
        )
        .with_targets(games)
        .with_running(move || running.clone())
        .with_clock(clock.clone())
        .with_note(|_, _| {})
        .with_providers(providers);
        Self {
            chat,
            clock,
            screen,
            keys,
            events,
            settings,
        }
    }

    /// 玩家给 `game` 的 `game_chat.send` 选了方法 `method`（ADR 061 第 4 期：只有数据，界面 ADR 069 定）。
    fn choose(&self, game: &str, method: &str) {
        self.settings
            .write()
            .unwrap()
            .game_methods
            .entry(game.into())
            .or_default()
            .insert(super::method::GAME_CHAT_SEND.into(), method.into());
    }

    fn after_line(&self, hook: impl FnMut(usize) + Send + 'static) {
        *self.keys.after.lock().unwrap() = Some(Box::new(hook));
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
}

/// 游戏库里英雄联盟那一份按键数据（测试拿旧配置当游戏库的数据，[`GameChat::with_profiles`]）。
const LOL_KEYS: &str = "samples/chat:lol";

fn games() -> Vec<ChatTarget> {
    vec![sample_lol(), sample_dota2(), sample_cs2(), sample_generic()]
}

fn fg(process: &str) -> Option<ForegroundInfo> {
    Some(ForegroundInfo {
        window: TargetWindow(7),
        process: Some(process.into()),
        own_process: false,
    })
}

const LOL: &str = "League of Legends.exe";

fn ask(text: &str, caller: Caller) -> ChatRequest {
    ChatRequest::new(text, caller)
}

fn all(for_game: Option<&str>) -> Option<ChannelPick> {
    Some(ChannelPick {
        id: CHANNEL_ALL.into(),
        for_game: for_game.map(String::from),
    })
}

// ---------- 挑游戏配置（前台检测） ----------

#[test]
fn one_line_goes_to_the_default_channel_of_the_foreground_game() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let out = rig.chat.send(ask("  gg  ", Caller::companion())).unwrap();
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
    assert_eq!((out.game.as_str(), out.channel.as_str()), ("lol", "team"));
    assert_eq!(out.channel_name, "队伍");
    assert!(out.sent && out.sent_lines == 1 && out.stopped.is_none());
    assert_eq!(out.route, SendRoute::Keys);
    let json = out.to_json();
    assert_eq!(json["route"], "keys");
    assert_eq!(json["channel"], "team");
    assert_eq!(json["sentLines"], 1);
    assert!(json.get("stopped").is_none() && json.get("channelFellBack").is_none());
}

#[test]
fn the_foreground_game_wins_over_the_selected_one() {
    // 选中英雄联盟、前台是 Dota 2：按 Dota 2 的配置发（今天按英雄联盟的发）
    let rig = Rig::new(Some("lol"), fg("dota2.exe"));
    let out = rig.chat.send(ask("推中", Caller::companion())).unwrap();
    assert_eq!(out.game, "dota2");
    // CS2 开聊天框是 U：配置真的换了
    let rig = Rig::new(Some("lol"), fg("cs2.exe"));
    rig.chat
        .send(ask("rush B", Caller::tool_service()))
        .unwrap();
    assert_eq!(rig.events(), ["U|rush B|Enter"]);
}

#[test]
fn speaking_for_the_player_needs_a_game_in_front_but_the_player_is_never_refused() {
    let rig = Rig::new(Some("lol"), fg("chrome.exe"));
    for speaker in [
        Caller::companion(),
        Caller::tool_service(),
        Caller::automation("a-1", Author::Player),
    ] {
        let err = rig.chat.send(ask("gg", speaker)).unwrap_err();
        assert!(matches!(err, ChatFailure::NotAGame { .. }), "{err:?}");
        assert_eq!(
            err.to_string(),
            "前台是 chrome.exe，不是「League of Legends」：请先切到游戏，再让我替你发言"
        );
    }
    assert!(rig.events().is_empty(), "一个键都没按");
    // 语音输入：玩家自己在这个窗口按的键，照旧发（用选中的配置）
    let out = rig.chat.send(ask("gg", Caller::Player)).unwrap();
    assert_eq!(out.game, "lol");
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
}

#[test]
fn foreground_refusals_are_the_old_rules() {
    // 原来桌面端 foreground_refusal / foreground_target_info 的规则（companion.rs 的测试搬过来）
    // 认得的游戏、在运行的游戏（以前的“选中的游戏配置”）都是游戏库的状态（ADR 069）
    let list = known(&games());
    let lol = vec!["lol".to_string()];
    let generic: Vec<String> = Vec::new();
    let pick = |f: Option<ForegroundInfo>, running: &[String]| {
        pick_game(f.as_ref(), &list, running, &Caller::companion())
    };
    assert!(matches!(
        pick(fg("explorer.exe"), &lol),
        Err(ChatFailure::Desktop)
    ));
    assert!(matches!(pick(None, &lol), Err(ChatFailure::NoForeground)));
    let nameless = Some(ForegroundInfo {
        window: TargetWindow(1),
        process: None,
        own_process: false,
    });
    assert!(matches!(pick(nameless, &lol), Err(ChatFailure::Desktop)));
    assert!(matches!(
        pick(fg("notepad.exe"), &lol),
        Err(ChatFailure::NotAGame { .. })
    ));
    assert_eq!(pick(fg(LOL), &lol).unwrap().id, "lol");
    let own = Some(ForegroundInfo {
        window: TargetWindow(1),
        process: Some("kotone.exe".into()),
        own_process: true,
    });
    assert!(matches!(pick(own, &generic), Err(ChatFailure::OwnWindow)));
    // 没有游戏在玩：除了桌面和 Kotone 自己，前台是什么都行
    assert_eq!(pick(fg("SomeGame.exe"), &generic).unwrap().id, "generic");
    assert!(matches!(
        pick(fg("Explorer.EXE"), &generic),
        Err(ChatFailure::Desktop)
    ));
    // 玩家：没有前台信息也照旧用在玩的那个
    assert_eq!(
        pick_game(None, &list, &lol, &Caller::Player).unwrap().id,
        "lol"
    );
}

/// 认得的游戏（游戏库的状态）。
fn known(profiles: &[ChatTarget]) -> Vec<crate::known_games::KnownGame> {
    profiles
        .iter()
        .filter(|p| p.id != crate::known_games::NO_GAME_ID)
        .map(|p| crate::known_games::KnownGame {
            id: p.id.clone(),
            name: p.display_name.clone(),
            process_names: p.process_names.clone(),
            launch_path: String::new(),
            icon: None,
            needs_elevated_input: false,
            exclusive_fullscreen: false,
            chat_region: None,
        })
        .collect()
}

#[test]
fn the_game_comes_from_the_library_state_and_profiles_are_not_listed() {
    // 没有游戏在玩、不知道前台是谁：用游戏库里“没对上游戏时”的那份按键数据。认得的游戏、在运行的游戏都从游戏库的状态
    // （内存里）读，ADR 069 起不列游戏配置文件（编排器测试不碰 ~/.kotone）；在运行的游戏照样问一次
    let read = Arc::new(AtomicBool::new(false));
    let flag = read.clone();
    let rig = Rig::new(None, None);
    let chat = rig.chat.with_running(move || {
        flag.store(true, Ordering::SeqCst);
        Vec::new()
    });
    let out = chat.send(ask("hi", Caller::Player)).unwrap();
    assert_eq!(out.game, "generic");
    assert_eq!(out.game_name, crate::known_games::NO_GAME_NAME);
    assert!(read.load(Ordering::SeqCst));

    // 不读盘：插件桥登记着游戏库的按键数据时，旧的游戏配置那一份（with_profiles 的来源，生产里是读盘列出来的）一次都不取
    let listed = Arc::new(AtomicBool::new(false));
    let flag = listed.clone();
    let Rig { chat, events, .. } = Rig::new(None, None);
    let chat = chat
        .with_targets(move || {
            flag.store(true, Ordering::SeqCst);
            games()
        })
        .with_games(Vec::new)
        .with_running(Vec::new)
        .with_live_methods(|| {
            vec![Method::library_keys(
                "lib",
                "chat:*",
                ChatKeys::of_target(&sample_generic()),
            )]
        });
    let out = chat.send(ask("hi", Caller::Player)).unwrap();
    assert!(out.sent, "{out:?}");
    assert_eq!(out.game, "generic");
    assert_eq!(*events.lock().unwrap(), ["Enter|hi|Enter"]);
    assert!(!listed.load(Ordering::SeqCst), "旧的游戏配置被列了");
}

// ---------- 修饰键（评估 #2） ----------

#[test]
fn held_modifiers_are_waited_for_then_the_line_is_sent() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    rig.screen
        .modifiers
        .lock()
        .unwrap()
        .extend([true, true, true]);
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert!(out.sent);
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
    assert!(out.waited_ms >= 20, "{out:?}");
}

#[test]
fn modifiers_held_for_a_second_send_nothing() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    rig.screen.always_down.store(true, Ordering::SeqCst);
    let started = rig.clock.now();
    let err = rig.chat.send(ask("gg", Caller::Player)).unwrap_err();
    assert!(matches!(err, ChatFailure::ModifiersHeld), "{err:?}");
    assert_eq!(err.code(), "modifiersHeld");
    assert!(rig.events().is_empty(), "一个键都没按，也没切窗口");
    assert!(rig.clock.now() - started >= MODIFIER_WAIT);
}

#[test]
fn shift_pressed_between_lines_is_waited_for_too() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let screen = rig.screen.clone();
    rig.after_line(move |n| {
        if n == 0 {
            // 第一行发完、第二行之前玩家按下 Shift（这时挡键窗口是关的）
            screen.modifiers.lock().unwrap().extend([true, true]);
        }
    });
    let out = rig
        .chat
        .send(ask("第一行\n第二行", Caller::companion()))
        .unwrap();
    assert_eq!(rig.events(), ["Enter|第一行|Enter", "Enter|第二行|Enter"]);
    assert!(out.sent);
    let slept = rig.clock.slept();
    assert_eq!(slept[0], 65, "行间隔：{slept:?}");
    assert!(slept[1..].contains(&10), "第二行之前等了修饰键：{slept:?}");
}

// ---------- 频道 ----------

#[test]
fn all_uses_the_all_channel_key_and_a_game_without_all_sends_nothing() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let mut request = ask("gg", Caller::companion());
    request.channel = all(None);
    let out = rig.chat.send(request).unwrap();
    assert_eq!(rig.events(), ["Shift+Enter|gg|Enter"]);
    assert_eq!(
        (out.channel.as_str(), out.channel_name.as_str()),
        ("all", "所有人")
    );

    // 通用配置没有“所有人”：发给更多人不能悄悄退
    let rig = Rig::new(Some("generic"), fg("SomeGame.exe"));
    let mut request = ask("gg", Caller::companion());
    request.channel = all(None);
    let err = rig.chat.send(request).unwrap_err();
    assert!(matches!(err, ChatFailure::NoSuchChannel { .. }), "{err:?}");
    assert!(err.to_string().contains("没有「所有人」频道"), "{err}");
    assert!(rig.events().is_empty());
    // 要“队伍”而没有：发给更少的人，退回默认频道
    let mut request = ask("gg", Caller::companion());
    request.channel = Some(ChannelPick {
        id: CHANNEL_TEAM.into(),
        for_game: None,
    });
    let out = rig.chat.send(request).unwrap();
    assert_eq!(out.channel, "default");
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
}

#[test]
fn team_is_not_replaced_by_a_default_that_is_all() {
    let mut game = sample_lol();
    game.channels.retain(|c| c.id == CHANNEL_ALL);
    game.channels[0].default = true;
    let pick = ChannelPick {
        id: CHANNEL_TEAM.into(),
        for_game: None,
    };
    assert!(matches!(
        pick_channel(&game, Some(&pick)),
        Err(ChatFailure::NoSuchChannel { .. })
    ));
}

#[test]
fn a_voice_channel_chosen_in_another_game_falls_back_to_the_default() {
    // 原来语音输入 resolve_send_strategy 的规则（插件的测试搬过来）
    let lol = sample_lol();
    let (s, fell_back) = pick_channel(&lol, all(Some("lol")).as_ref()).unwrap();
    assert_eq!(
        (s.id.as_str(), s.open_chat_key.as_str()),
        ("all", "Shift+Enter")
    );
    assert!(!fell_back);
    let generic = sample_generic();
    let (s, fell_back) = pick_channel(&generic, all(Some("lol")).as_ref()).unwrap();
    assert!(s.is_default && fell_back);
    assert_eq!(s.open_chat_key, generic.open_chat_key);
    let (s, fell_back) = pick_channel(&lol, None).unwrap();
    assert_eq!(s.id, "team");
    assert!(!fell_back);
    // 选的是默认频道本身：谈不上“退回”
    let team_in_lol = ChannelPick {
        id: CHANNEL_TEAM.into(),
        for_game: Some("lol".into()),
    };
    let (s, fell_back) = pick_channel(&sample_dota2(), Some(&team_in_lol)).unwrap();
    assert_eq!(s.id, "team");
    assert!(!fell_back);
}

#[test]
fn the_chosen_channel_picks_the_console_command() {
    let mut dota = sample_dota2();
    dota.channels[0].console_command = Some("say_team".into());
    dota.channels[1].console_command = Some("say".into());
    let (s, _) = pick_channel(&dota, all(None).as_ref()).unwrap();
    let wire = dota.for_channel(&s);
    assert_eq!(wire.open_chat_key, "Shift+Enter");
    assert_eq!(wire.channel_strategy(None).console_command, "say");
    let (s, _) = pick_channel(&dota, None).unwrap();
    assert_eq!(
        dota.for_channel(&s).channel_strategy(None).console_command,
        "say_team"
    );
}

// ---------- 多行 ----------

#[test]
fn lines_are_split_trimmed_and_limited() {
    assert_eq!(
        split_lines(" 亚索 2/0/1 \r\n\n 劫 0/2/0\r", true).unwrap(),
        ["亚索 2/0/1", "劫 0/2/0"]
    );
    assert!(matches!(
        split_lines(" \n \r\n", true),
        Err(ChatFailure::EmptyText)
    ));
    let eleven = ["x"; 11].join("\n");
    assert!(matches!(
        split_lines(&eleven, true),
        Err(ChatFailure::TooManyLines { lines: 11, max: 10 })
    ));
    assert!(split_lines(&["x"; 10].join("\n"), true).is_ok());
    let long = format!("ok\n{}", "字".repeat(201));
    assert!(matches!(
        split_lines(&long, true),
        Err(ChatFailure::LineTooLong { line: 2, max: 200 })
    ));
    assert!(split_lines(&"字".repeat(200), true).is_ok());
    assert!(matches!(
        split_lines("a\nb", false),
        Err(ChatFailure::MultiLineWithoutSend)
    ));
    assert!(split_lines("a", false).is_ok());
}

#[test]
fn lines_go_out_in_order_with_65_ms_between_them() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let out = rig
        .chat
        .send(ask("一\n二\n三", Caller::companion()))
        .unwrap();
    assert_eq!(
        rig.events(),
        ["Enter|一|Enter", "Enter|二|Enter", "Enter|三|Enter"]
    );
    assert_eq!(rig.clock.slept(), [65, 65], "最后一行之后不等");
    assert_eq!((out.lines.len(), out.sent_lines), (3, 3));
}

#[test]
fn bad_text_presses_nothing() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let mut request = ask("a\nb", Caller::companion());
    request.send = false;
    let err = rig.chat.send(request).unwrap_err();
    assert!(err.is_invalid_arguments());
    assert!(rig.events().is_empty());
}

#[test]
fn send_false_types_without_the_send_key() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let mut request = ask("先别发", Caller::tool_service());
    request.send = false;
    let out = rig.chat.send(request).unwrap();
    assert_eq!(rig.events(), ["Enter|先别发|"]);
    assert!(out.sent);
}

// ---------- 停下来的几种情况：说清楚，不重试 ----------

#[test]
fn a_foreground_change_between_lines_stops_and_says_what_was_not_sent() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let screen = rig.screen.clone();
    rig.after_line(move |_| {
        // 第一行发完，玩家切到了别的窗口
        *screen.fg.lock().unwrap() = Some(ForegroundInfo {
            window: TargetWindow(99),
            process: Some("chrome.exe".into()),
            own_process: false,
        });
    });
    let out = rig.chat.send(ask("一\n二", Caller::companion())).unwrap();
    assert_eq!(rig.events(), ["Enter|一|Enter"], "没往新窗口里按键");
    assert!(!out.sent);
    assert_eq!(out.sent_lines, 1);
    assert!(matches!(out.stopped, Some(ChatFailure::ForegroundChanged)));
    let json = out.to_json();
    assert_eq!(json["sent"], false);
    assert_eq!(json["stopped"]["code"], "foregroundChanged");
    assert_eq!(
        json["stopped"]["message"],
        "后面 1 行没发：前台换了窗口，没往新窗口里发"
    );
}

#[test]
fn an_injection_failure_on_the_first_line_is_an_error_and_later_is_partial() {
    let rig = Rig::with(Some("lol"), fg(LOL), SendRoute::Keys, Some(0));
    let err = rig
        .chat
        .send(ask("一\n二", Caller::companion()))
        .unwrap_err();
    assert_eq!(err.code(), "inputBlocked");
    assert!(rig.events().is_empty());

    let rig = Rig::with(Some("lol"), fg(LOL), SendRoute::Keys, Some(1));
    let out = rig
        .chat
        .send(ask("一\n二\n三", Caller::companion()))
        .unwrap();
    assert_eq!(out.sent_lines, 1);
    assert_eq!(rig.events(), ["Enter|一|Enter"], "失败以后不再发、不重试");
    assert!(matches!(out.stopped, Some(ChatFailure::Inject(_))));
}

#[test]
fn no_line_is_started_that_cannot_finish_before_the_deadline() {
    // 期限太短：一行都不开始，一个键都不按
    let rig = Rig::new(Some("lol"), fg(LOL));
    let mut request = ask("gg", Caller::tool_service());
    request.deadline = Some(rig.clock.now() + Duration::from_millis(50));
    let err = rig.chat.send(request).unwrap_err();
    assert!(matches!(err, ChatFailure::TimeUp), "{err:?}");
    assert!(rig.events().is_empty());

    // 够发一行、不够发两行：发一行，说时间到了（调用方拿到的结果是真的）
    let rig = Rig::new(Some("lol"), fg(LOL));
    let clock = rig.clock.clone();
    rig.after_line(move |_| clock.advance(300));
    let estimate = estimate_line(&sample_lol(), "一");
    assert!(estimate < Duration::from_millis(600), "{estimate:?}");
    let mut request = ask("一\n二", Caller::tool_service());
    request.deadline = Some(rig.clock.now() + Duration::from_millis(600));
    let out = rig.chat.send(request).unwrap();
    assert_eq!(out.sent_lines, 1);
    assert!(matches!(out.stopped, Some(ChatFailure::TimeUp)));
    assert_eq!(out.to_json()["stopped"]["code"], "timeUp");
}

#[test]
fn cancelling_between_lines_stops() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let request = ask("一\n二", Caller::Player);
    let cancel = request.cancel.clone();
    rig.after_line(move |_| cancel.cancel());
    let out = rig.chat.send(request).unwrap();
    assert_eq!(out.sent_lines, 1);
    assert!(matches!(out.stopped, Some(ChatFailure::Cancelled)));
}

#[test]
fn the_route_is_reported() {
    let rig = Rig::with(Some("dota2"), fg("dota2.exe"), SendRoute::Console, None);
    let out = rig.chat.send(ask("推中", Caller::companion())).unwrap();
    assert_eq!(out.route, SendRoute::Console);
    assert_eq!(out.to_json()["route"], "console");
}

// ---------- 切回窗口（D5）和锁 ----------

#[test]
fn going_back_to_the_window_happens_inside_the_entry_before_typing() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let mut request = ask("gg", Caller::Player);
    request.restore = Some(RestoreFocus {
        window: TargetWindow(42),
        settle: Duration::from_millis(30),
    });
    rig.chat.send(request).unwrap();
    assert_eq!(rig.events(), ["restore:42", "Enter|gg|Enter"]);
    assert_eq!(rig.clock.slept(), [30]);
}

#[test]
fn modifiers_that_never_come_up_do_not_switch_the_window() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    rig.screen.always_down.store(true, Ordering::SeqCst);
    let mut request = ask("gg", Caller::Player);
    request.restore = Some(RestoreFocus {
        window: TargetWindow(42),
        settle: Duration::ZERO,
    });
    assert!(rig.chat.send(request).is_err());
    assert!(rig.events().is_empty(), "等修饰键失败：不切窗口");
}

/// 语音输入推送卡片上的“重发”（ADR 043 D10，`strict_target`）：玩家在聊天里点的，前台是 Kotone 自己。切不回要发去的
/// 那个窗口就不发，前台是 Kotone 自己 / 桌面 / 没有前台也不发——一个键都不按；切回来了照常发。不带它的语音输入照旧
/// “前台是什么窗就往哪发”。
#[test]
fn a_strict_resend_never_types_into_kotone_or_another_window() {
    let own = |window| {
        Some(ForegroundInfo {
            window: TargetWindow(window),
            process: Some("kotone.exe".into()),
            own_process: true,
        })
    };
    let strict = |restore: Option<usize>| {
        let mut request = ask("gg", Caller::Player);
        request.strict_target = true;
        request.restore = restore.map(|window| RestoreFocus {
            window: TargetWindow(window),
            settle: Duration::ZERO,
        });
        request
    };
    // 切回去了、游戏就在前台（悬浮窗里点的；或者切过去了）：照常发
    let rig = Rig::new(Some("lol"), fg(LOL));
    let out = rig.chat.send(strict(Some(7))).unwrap();
    assert_eq!(out.game, "lol");
    assert_eq!(rig.events(), ["restore:7", "Enter|gg|Enter"]);

    // 要切回的窗口切不过来（前台还是 Kotone 自己）：不发
    let rig = Rig::new(Some("lol"), own(1));
    let failure = rig.chat.send(strict(Some(42))).unwrap_err();
    assert!(matches!(failure, ChatFailure::WindowGone), "{failure:?}");
    assert_eq!(failure.code(), "windowGone");
    assert_eq!(rig.events(), ["restore:42"], "一个键都没按");

    // 不知道要发去哪个窗口（重启过）：前台是 Kotone 自己、桌面都不发
    let rig = Rig::new(Some("lol"), own(1));
    assert!(matches!(
        rig.chat.send(strict(None)).unwrap_err(),
        ChatFailure::OwnWindow
    ));
    let rig = Rig::new(None, fg("explorer.exe"));
    assert!(matches!(
        rig.chat.send(strict(None)).unwrap_err(),
        ChatFailure::Desktop
    ));
    let rig = Rig::new(None, None);
    assert!(matches!(
        rig.chat.send(strict(None)).unwrap_err(),
        ChatFailure::NoForeground
    ));
    assert!(rig.events().is_empty());

    // 不带 strict_target 的语音输入：照旧发到现在的前台（玩家拍板过）
    let rig = Rig::new(Some("lol"), own(1));
    let mut request = ask("gg", Caller::Player);
    request.restore = Some(RestoreFocus {
        window: TargetWindow(42),
        settle: Duration::ZERO,
    });
    assert!(rig.chat.send(request).is_ok());
}

#[test]
fn someone_else_holding_the_lock_past_the_deadline_is_busy_and_nothing_is_pressed() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let lock = rig.chat.lock().clone();
    let (held, release) = (
        Arc::new(std::sync::Barrier::new(2)),
        Arc::new(AtomicBool::new(false)),
    );
    let holder = {
        let (held, release) = (held.clone(), release.clone());
        std::thread::spawn(move || {
            let _guard = lock
                .acquire_for(InputHolder::new(
                    Caller::companion(),
                    InputUse::GameAct { actions: 1 },
                ))
                .unwrap();
            held.wait();
            while !release.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    held.wait();
    let mut request = ask("gg", Caller::Player);
    request.deadline = Some(rig.clock.now() + Duration::from_millis(100));
    let err = rig.chat.send(request).unwrap_err();
    release.store(true, Ordering::SeqCst);
    holder.join().unwrap();
    let ChatFailure::Busy(busy) = &err else {
        panic!("{err:?}")
    };
    assert_eq!(
        busy.holder,
        Some(InputHolder::new(
            Caller::companion(),
            InputUse::GameAct { actions: 1 }
        ))
    );
    assert!(err.to_string().starts_with("她正在操作游戏"), "{err}");
    assert!(rig.events().is_empty());
}

/// 评估 #3 的回归：两个人同时发，一个发完另一个才开始（真时间、真线程）。
#[test]
fn two_speakers_at_the_same_time_never_interleave() {
    struct Slow(Arc<Mutex<Vec<String>>>);
    impl Injector for Slow {
        fn send(&self, text: &str, _: &ChatTarget, _: CancelToken) -> Result<(), InjectError> {
            for step in ["open", "text", "send"] {
                self.0.lock().unwrap().push(format!("{step}:{text}"));
                std::thread::sleep(Duration::from_millis(15));
            }
            Ok(())
        }
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let screen = Arc::new(Screen {
        events: Arc::new(Mutex::new(Vec::new())),
        fg: Mutex::new(fg(LOL)),
        modifiers: Mutex::new(VecDeque::new()),
        always_down: AtomicBool::new(false),
        windows: Mutex::new(Vec::new()),
    });
    let settings = Settings {
        ..Settings::default()
    };
    let chat = Arc::new(
        GameChat::new(
            Arc::new(Slow(log.clone())),
            screen,
            InputLock::new(),
            Arc::new(RwLock::new(settings)),
        )
        .with_targets(games)
        .with_note(|_, _| {}),
    );
    let start = Arc::new(std::sync::Barrier::new(2));
    let speakers = [("A1\nA2", Caller::companion()), ("B1", Caller::Player)].map(|(text, who)| {
        let (chat, start) = (chat.clone(), start.clone());
        std::thread::spawn(move || {
            start.wait();
            chat.send(ChatRequest::new(text, who)).unwrap()
        })
    });
    for s in speakers {
        assert!(s.join().unwrap().sent);
    }
    let log = log.lock().unwrap().clone();
    let one = |t: &str| ["open", "text", "send"].map(|s| format!("{s}:{t}"));
    let a: Vec<String> = one("A1").into_iter().chain(one("A2")).collect();
    let b: Vec<String> = one("B1").into_iter().collect();
    let a_then_b: Vec<String> = a.iter().chain(&b).cloned().collect();
    let b_then_a: Vec<String> = b.iter().chain(&a).cloned().collect();
    assert!(log == a_then_b || log == b_then_a, "交错了：{log:?}");
}

// ---------- 插件的发法（D3，第 2 期） ----------

const CLIENT: &str = "LeagueClientUx.exe";

/// 假的“英雄联盟客户端”发法：登记客户端窗口，记下收到的每一次，按设好的结果回（不设 = 全发了）。
struct FakeClient {
    spec: SendToGameSpec,
    off: Mutex<Option<String>>,
    reply: Mutex<Option<Result<ChatSent, ChatStop>>>,
    got: Mutex<Vec<ChatSend>>,
}

impl ChatProvider for FakeClient {
    fn plugin(&self) -> &str {
        "lol"
    }
    fn spec(&self) -> &SendToGameSpec {
        &self.spec
    }
    fn off(&self) -> Option<String> {
        self.off.lock().unwrap().clone()
    }
    fn send(&self, request: ChatSend) -> Result<ChatSent, ChatStop> {
        let (lines, channel) = (request.lines.len(), request.channel.clone());
        self.got.lock().unwrap().push(request);
        self.reply.lock().unwrap().clone().unwrap_or(Ok(ChatSent {
            channel,
            channel_name: "选英雄的聊天".into(),
            sent_lines: lines,
            stopped: None,
        }))
    }
}

fn client_rig(fg: Option<ForegroundInfo>) -> (Rig, Arc<FakeClient>) {
    let client = Arc::new(FakeClient {
        spec: SendToGameSpec {
            game: "lol".into(),
            windows: vec![CLIENT.into()],
            needs: vec!["client".into(), "chat".into()],
        },
        off: Mutex::new(None),
        reply: Mutex::new(None),
        got: Mutex::new(Vec::new()),
    });
    let rig = Rig::build(
        Some("lol"),
        fg,
        SendRoute::Keys,
        None,
        vec![client.clone() as Arc<dyn ChatProvider>],
    );
    (rig, client)
}

fn asked(client: &FakeClient) -> usize {
    client.got.lock().unwrap().len()
}

#[test]
fn the_client_window_goes_to_the_plugin_and_no_key_is_pressed() {
    let (rig, client) = client_rig(fg(CLIENT));
    let out = rig
        .chat
        .send(ask("亚索 5/0/2\n劫 0/4/1", Caller::companion()))
        .unwrap();
    assert!(rig.events().is_empty(), "一个键都没按：{:?}", rig.events());
    assert_eq!(out.route, SendRoute::Client);
    assert_eq!(out.plugin.as_deref(), Some("lol"));
    assert_eq!(
        (out.game.as_str(), out.game_name.as_str()),
        ("lol", "League of Legends")
    );
    assert_eq!(
        (out.channel.as_str(), out.channel_name.as_str()),
        ("team", "选英雄的聊天")
    );
    assert!(out.sent && out.sent_lines == 2 && out.stopped.is_none());
    let got = client.got.lock().unwrap();
    assert_eq!(got.len(), 1, "交给插件一次");
    assert_eq!(got[0].lines, ["亚索 5/0/2", "劫 0/4/1"], "宿主整理好的行");
    assert_eq!(
        (got[0].game.as_str(), got[0].channel.as_str()),
        ("lol", "team")
    );
    let json = out.to_json();
    assert_eq!(json["route"], "client");
    assert_eq!(json["plugin"], "lol");
    assert_eq!(json["sentLines"], 2);
    // 走通用发法时没有 plugin 字段（只加不改）
    let (rig, _) = client_rig(fg(LOL));
    assert!(rig
        .chat
        .send(ask("gg", Caller::companion()))
        .unwrap()
        .to_json()
        .get("plugin")
        .is_none());
}

#[test]
fn the_plugin_takes_no_lock_waits_for_no_modifier_and_switches_no_window() {
    let (rig, client) = client_rig(fg(LOL));
    // 开始收音的窗口是客户端（现在前台已经是游戏）
    rig.screen.windows.lock().unwrap().push(ForegroundInfo {
        window: TargetWindow(42),
        process: Some(CLIENT.into()),
        own_process: false,
    });
    rig.screen.always_down.store(true, Ordering::SeqCst);
    let lock = rig.chat.lock().clone();
    let (held, release) = (
        Arc::new(std::sync::Barrier::new(2)),
        Arc::new(AtomicBool::new(false)),
    );
    let holder = {
        let (held, release) = (held.clone(), release.clone());
        std::thread::spawn(move || {
            let _guard = lock
                .acquire_for(InputHolder::new(
                    Caller::companion(),
                    InputUse::GameAct { actions: 1 },
                ))
                .unwrap();
            held.wait();
            while !release.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    held.wait();
    let mut request = ask("我们打龙", Caller::Player);
    request.restore = Some(RestoreFocus {
        window: TargetWindow(42),
        settle: Duration::from_millis(30),
    });
    let deadline = rig.clock.now() + Duration::from_millis(100);
    request.deadline = Some(deadline);
    let out = rig.chat.send(request);
    release.store(true, Ordering::SeqCst);
    holder.join().unwrap();
    let out = out.unwrap();
    assert_eq!(out.route, SendRoute::Client, "锁被占着、修饰键按着也照发");
    assert!(
        rig.events().is_empty(),
        "没切窗口、没按键：{:?}",
        rig.events()
    );
    assert!(rig.clock.slept().is_empty(), "没等修饰键、没等切窗口");
    assert_eq!(out.waited_ms, 0);
    assert_eq!(client.got.lock().unwrap()[0].deadline, deadline);
}

#[test]
fn the_window_where_the_player_started_talking_decides() {
    // 开始收音在游戏里、发的时候前台是客户端：照旧按键发回游戏（插件不管）
    let (rig, client) = client_rig(fg(CLIENT));
    rig.screen.windows.lock().unwrap().push(ForegroundInfo {
        window: TargetWindow(42),
        process: Some(LOL.into()),
        own_process: false,
    });
    let mut request = ask("gg", Caller::Player);
    request.restore = Some(RestoreFocus {
        window: TargetWindow(42),
        settle: Duration::ZERO,
    });
    let out = rig.chat.send(request).unwrap();
    assert_eq!(out.route, SendRoute::Keys);
    assert_eq!(rig.events(), ["restore:42", "Enter|gg|Enter"]);
    assert_eq!(asked(&client), 0);
    // 开始收音的窗口没了：看现在的前台
    let (rig, client) = client_rig(fg(CLIENT));
    let mut request = ask("gg", Caller::Player);
    request.restore = Some(RestoreFocus {
        window: TargetWindow(77),
        settle: Duration::ZERO,
    });
    assert_eq!(rig.chat.send(request).unwrap().route, SendRoute::Client);
    assert_eq!(asked(&client), 1);
}

#[test]
fn the_game_window_and_kotone_itself_are_not_the_plugins() {
    let (rig, client) = client_rig(fg(LOL));
    let out = rig.chat.send(ask("一\n二", Caller::companion())).unwrap();
    assert_eq!(out.route, SendRoute::Keys, "对局里照旧是通用发法");
    assert_eq!(rig.events(), ["Enter|一|Enter", "Enter|二|Enter"]);
    assert_eq!(asked(&client), 0);
    let own = Some(ForegroundInfo {
        window: TargetWindow(1),
        process: Some(CLIENT.into()),
        own_process: true,
    });
    let (rig, client) = client_rig(own);
    let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert!(matches!(err, ChatFailure::OwnWindow), "{err:?}");
    assert_eq!(asked(&client), 0);
}

#[test]
fn a_switched_off_plugin_refuses_speaking_for_the_player_but_the_player_types() {
    let (rig, client) = client_rig(fg(CLIENT));
    *client.off.lock().unwrap() = Some("英雄联盟插件的「在客户端里发聊天」关着".into());
    for speaker in [
        Caller::companion(),
        Caller::tool_service(),
        Caller::automation("a-1", Author::Player),
    ] {
        let err = rig.chat.send(ask("gg", speaker)).unwrap_err();
        assert!(matches!(err, ChatFailure::ProviderOff { .. }), "{err:?}");
        assert_eq!(err.code(), "providerOff");
        assert_eq!(
            err.to_string(),
            "前台是 LeagueClientUx.exe，英雄联盟插件的「在客户端里发聊天」关着，这次没替你发：打开它，或者切到游戏里再让我替你发言"
        );
    }
    assert!(rig.events().is_empty(), "替玩家发言的不往客户端里按键");
    assert_eq!(asked(&client), 0);
    // 玩家自己的语音输入：前台是什么窗就往哪发（照旧按键）
    let out = rig.chat.send(ask("gg", Caller::Player)).unwrap();
    assert_eq!(out.route, SendRoute::Keys);
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
    assert_eq!(asked(&client), 0);
}

#[test]
fn a_plugin_failure_is_final_and_never_falls_back_to_keys() {
    let (rig, client) = client_rig(fg(CLIENT));
    *client.reply.lock().unwrap() = Some(Err(ChatStop::new(
        StopCode::ClientNoReply,
        "客户端没在期限内回话：这句可能已经发出去了，先看一眼聊天，别再发一遍",
    )));
    let err = rig
        .chat
        .send(ask("gg", Caller::tool_service()))
        .unwrap_err();
    assert!(matches!(err, ChatFailure::Provider(_)), "{err:?}");
    assert_eq!(err.code(), "clientNoReply");
    assert!(err.to_string().contains("可能已经发出去了"), "{err}");
    assert!(rig.events().is_empty(), "不退回按键");
    assert_eq!(asked(&client), 1, "只问一次，不重试");

    // 发了一部分：照实说
    *client.reply.lock().unwrap() = Some(Ok(ChatSent {
        channel: "team".into(),
        channel_name: "选英雄的聊天".into(),
        sent_lines: 1,
        stopped: Some(ChatStop::new(
            StopCode::ClientRejected,
            "客户端没收下第二行",
        )),
    }));
    let out = rig
        .chat
        .send(ask("一\n二", Caller::tool_service()))
        .unwrap();
    assert!(!out.sent);
    assert_eq!(out.sent_lines, 1);
    let json = out.to_json();
    assert_eq!(json["sent"], false);
    assert_eq!(json["stopped"]["code"], "clientRejected");
    assert_eq!(
        json["stopped"]["message"],
        "后面 1 行没发：客户端没收下第二行"
    );

    // Ok 却一行都没发：当作没发
    *client.reply.lock().unwrap() = Some(Ok(ChatSent {
        channel: "team".into(),
        channel_name: "选英雄的聊天".into(),
        sent_lines: 0,
        stopped: None,
    }));
    let err = rig
        .chat
        .send(ask("gg", Caller::tool_service()))
        .unwrap_err();
    assert_eq!(err.code(), "clientRejected");
    assert!(rig.events().is_empty());
}

#[test]
fn only_typing_into_the_chat_box_is_refused_where_the_plugin_sends() {
    let (rig, client) = client_rig(fg(CLIENT));
    let mut request = ask("先别发", Caller::companion());
    request.send = false;
    let err = rig.chat.send(request).unwrap_err();
    assert!(matches!(err, ChatFailure::NoDraftHere), "{err:?}");
    assert_eq!(err.code(), "noDraftHere");
    assert!(!err.is_invalid_arguments(), "不是参数写错了，是这里做不到");
    assert!(rig.events().is_empty());
    assert_eq!(asked(&client), 0);
}

#[test]
fn the_channel_handed_to_the_plugin_is_already_worked_out() {
    let (rig, client) = client_rig(fg(CLIENT));
    let send = |channel: Option<ChannelPick>| {
        let mut request = ask("gg", Caller::Player);
        request.channel = channel;
        let out = rig.chat.send(request).unwrap();
        let got = client.got.lock().unwrap().last().unwrap().channel.clone();
        (got, out.channel_fell_back)
    };
    assert_eq!(
        send(None),
        ("team".to_string(), false),
        "缺省 = 英雄联盟的默认频道"
    );
    assert_eq!(send(all(None)), ("all".to_string(), false));
    assert_eq!(send(all(Some("lol"))), ("all".to_string(), false));
    // 语音输入记的是 Dota 2 的“所有人”：在英雄联盟里退回默认频道
    assert_eq!(send(all(Some("dota2"))), ("team".to_string(), true));
    let lol = sample_lol();
    assert_eq!(requested_channel(&lol, None), ("team".to_string(), false));
}

#[test]
fn cancelled_before_the_plugin_is_asked_sends_nothing() {
    let (rig, client) = client_rig(fg(CLIENT));
    let request = ask("gg", Caller::Player);
    request.cancel.cancel();
    let err = rig.chat.send(request).unwrap_err();
    assert!(matches!(err, ChatFailure::Cancelled), "{err:?}");
    assert_eq!(asked(&client), 0);
}

/// ADR 060 第 2 期：发到一半输入锁被收回（“停下”，从别的线程）——正在打的那一行打完（收回等它），锁才交给下一个人，
/// 下一个人的按键不和这一行交错；后面的行不发、事后也不补，回执写“被收回”。（审查后补：以前这一行不在锁的这一次里，
/// 收回以后锁马上交出去，这一行还在打。）
#[test]
fn a_revoked_lock_stops_the_remaining_lines_without_resending() {
    let rig = Rig::new(Some("lol"), fg(LOL));
    let lock = rig.chat.lock().clone();
    let events = rig.events.clone();
    let threads = Arc::new(Mutex::new(Vec::new()));
    let spawned = threads.clone();
    rig.after_line(move |n| {
        if n != 0 {
            return;
        }
        // 第一行打到一半：别的线程收回
        let revoker = {
            let lock = lock.clone();
            std::thread::spawn(move || assert!(lock.revoke(), "发言正拿着锁"))
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        // 收回以后才来排队的下一个人（排在收回之前的会被取消）
        let next = {
            let lock = lock.clone();
            let events = events.clone();
            std::thread::spawn(move || {
                let _g = lock
                    .acquire_for(InputHolder::new(
                        Caller::automation("连发", Author::Player),
                        InputUse::Keys,
                    ))
                    .unwrap();
                events.lock().unwrap().push("next holder presses".into());
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(100));
        events.lock().unwrap().push("line 0 finishes".into());
        spawned.lock().unwrap().extend([revoker, next]);
    });
    let outcome = rig
        .chat
        .send(ask("第一行\n第二行\n第三行", Caller::companion()))
        .unwrap();
    for t in std::mem::take(&mut *threads.lock().unwrap()) {
        t.join().unwrap();
    }
    assert_eq!(outcome.sent_lines, 1);
    assert!(!outcome.sent);
    let stopped = outcome.stopped.expect("后面的没发");
    assert!(
        matches!(
            stopped,
            ChatFailure::Revoked(crate::input_lock::RevokeReason::Revoked)
        ),
        "{stopped:?}"
    );
    assert_eq!(stopped.code(), "revoked");
    assert_eq!(stopped.to_string(), "键盘被收回了，没发的不补");
    assert_eq!(
        rig.events(),
        [
            "Enter|第一行|Enter",
            "line 0 finishes",
            "next holder presses"
        ],
        "这一行打完才轮到下一个人，后面的行不发"
    );
}

// ---------- 入口和方法（ADR 061 第 4 期） ----------

/// 插件的发法登记成 `game_chat.send` 的方法（英雄联盟、选人阶段），和内置的按键、控制台通道在同一份登记里。
#[test]
fn the_plugin_s_client_is_registered_as_a_method() {
    let (rig, _) = client_rig(fg(CLIENT));
    let ids: Vec<&str> = rig
        .chat
        .methods()
        .all()
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids, [method::SCREEN, "lol/client"]);
    let client = rig
        .chat
        .methods()
        .get(method::GAME_CHAT_SEND, "lol/client")
        .unwrap();
    assert_eq!(client.scene, Some(Scene::ChampSelect));
    assert_eq!(client.games, ["lol"]);
}

/// 玩家给英雄联盟选了按键（只有数据）：客户端在前台时也不交给插件，照按键发；插件的方法选中时失败了只回执失败、不换成按键。
#[test]
fn the_player_s_choice_picks_the_method_and_a_failure_is_not_retried_another_way() {
    // 缺省：插件的方法；它失败了只回执失败，一个键都不按
    let (rig, client) = client_rig(fg(CLIENT));
    *client.reply.lock().unwrap() =
        Some(Err(ChatStop::new(StopCode::ClientRejected, "客户端说不行")));
    let failure = rig.chat.send(ask("gg", Caller::Player)).unwrap_err();
    assert_eq!(failure.code(), "clientRejected");
    assert_eq!(asked(&client), 1);
    assert!(rig.events().is_empty(), "没换成按键：{:?}", rig.events());

    // 玩家给英雄联盟选了按键（游戏库里英雄联盟那一份）：不交给插件，照按键发
    let (rig, client) = client_rig(fg(CLIENT));
    rig.choose("lol", LOL_KEYS);
    let out = rig.chat.send(ask("gg", Caller::Player)).unwrap();
    assert_eq!(out.route, SendRoute::Keys);
    assert_eq!(asked(&client), 0);
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);

    // 选了一个这里用不了的方法：照先后（插件的方法）
    let (rig, client) = client_rig(fg(CLIENT));
    rig.choose("lol", "nope");
    assert_eq!(
        rig.chat.send(ask("gg", Caller::Player)).unwrap().route,
        SendRoute::Client
    );
    assert_eq!(asked(&client), 1);
}

/// 声明了控制台通道的游戏：缺省挑 `console`，这一行走得通就走它（不按键）；走不通就筛掉、挑按键（注入器拿到的游戏配置不带
/// 控制台通道）——不是“控制台失败了换按键”：走通了、发的时候失败只回执失败。玩家给这个游戏选了按键：根本不问控制台通道。
#[test]
fn a_console_game_picks_the_console_only_when_it_is_usable() {
    struct Seen {
        events: Mutex<Vec<String>>,
        reachable: bool,
        fails: bool,
    }
    impl Injector for Seen {
        fn send(&self, _: &str, _: &ChatTarget, _: CancelToken) -> Result<(), InjectError> {
            unreachable!("入口调 send_line")
        }
        fn send_line(
            &self,
            text: &str,
            profile: &ChatTarget,
            _: CancelToken,
        ) -> Result<SendRoute, InjectError> {
            self.events.lock().unwrap().push(format!(
                "keys:{text}:console={}",
                profile.console_chat.is_some()
            ));
            Ok(SendRoute::Keys)
        }
        fn console(&self, _: &ChatTarget) -> Result<crate::inject::ConsoleSend<'_>, &'static str> {
            self.events.lock().unwrap().push("问控制台".into());
            if !self.reachable {
                return Err("autoexec.cfg 里没有 Kotone 那一行");
            }
            Ok(Box::new(move |text: &str| {
                self.events.lock().unwrap().push(format!("console:{text}"));
                if self.fails {
                    Err(InjectError::with_input_blocked("触发键被拦"))
                } else {
                    Ok(())
                }
            }))
        }
    }
    let mut dota = sample_dota2();
    dota.console_chat = Some(crate::output::game_chat::ConsoleChat {
        cfg_dir: "game/dota/cfg".into(),
        trigger_key: "F23".into(),
    });
    let run = |choice: Option<&str>, reachable: bool, fails: bool| {
        let seen = Arc::new(Seen {
            events: Mutex::new(Vec::new()),
            reachable,
            fails,
        });
        let screen = Arc::new(Screen {
            events: Arc::new(Mutex::new(Vec::new())),
            fg: Mutex::new(fg("dota2.exe")),
            modifiers: Mutex::new(VecDeque::new()),
            always_down: AtomicBool::new(false),
            windows: Mutex::new(Vec::new()),
        });
        let mut settings = Settings::default();
        if let Some(choice) = choice {
            settings
                .game_methods
                .entry("dota2".into())
                .or_default()
                .insert(method::GAME_CHAT_SEND.into(), choice.into());
        }
        let profiles = vec![dota.clone(), sample_generic()];
        let chat = GameChat::new(
            seen.clone(),
            screen,
            InputLock::new(),
            Arc::new(RwLock::new(settings)),
        )
        .with_targets(move || profiles.clone())
        .with_clock(FakeClock::new())
        .with_note(|_, _| {});
        let result = chat.send(ask("推中", Caller::companion()));
        let events = seen.events.lock().unwrap().clone();
        (result, events)
    };
    // 缺省、走得通：走控制台，不按键
    let (out, events) = run(None, true, false);
    assert_eq!(out.unwrap().route, SendRoute::Console);
    assert_eq!(events, ["问控制台", "console:推中"]);
    // 玩家选了这个游戏那一份按键数据也一样（控制台通道是按键数据里的一段，ADR 069 第 2 期）
    assert_eq!(
        run(Some("samples/chat:dota2"), true, false).1,
        ["问控制台", "console:推中"]
    );
    // 走不通：筛掉，挑按键（游戏配置不带控制台通道）
    let (out, events) = run(None, false, false);
    assert_eq!(out.unwrap().route, SendRoute::Keys);
    assert_eq!(events, ["问控制台", "keys:推中:console=false"]);
    // 走得通、发的时候失败：只回执失败，不换按键
    let (out, events) = run(None, true, true);
    assert_eq!(out.unwrap_err().code(), "inputBlocked");
    assert_eq!(events, ["问控制台", "console:推中"]);
    // 玩家选了一份没有控制台通道的按键数据：不问控制台通道
    assert_eq!(
        run(Some("samples/chat:*"), true, false).1,
        ["keys:推中:console=false"]
    );
    // 没声明控制台通道的游戏：选了别的游戏的那份也只按自己的键（这里用不了，照先后）
    let rig = Rig::new(Some("lol"), fg(LOL));
    rig.choose("lol", "samples/chat:dota2");
    assert_eq!(
        rig.chat.send(ask("gg", Caller::companion())).unwrap().route,
        SendRoute::Keys
    );
}

// ---------- 插件桥登记的方法（ADR 065 第 3 期） ----------

/// 插件桥现在登记着的方法（测试里可以改：插件停了就撤掉）。
fn live_methods(rig: Rig, methods: Arc<Mutex<Vec<Method>>>) -> Rig {
    let live = methods.clone();
    Rig {
        chat: rig
            .chat
            .with_live_methods(move || live.lock().unwrap().clone()),
        ..rig
    }
}

fn farm_keys() -> Method {
    Method::plugin_keys(
        "farm",
        "farm.chat_keys",
        method::ChatKeys {
            open: "Shift+Enter".into(),
            send: "Enter".into(),
            pre_open_ms: 0,
            pre_paste_ms: 0,
            pre_send_ms: 0,
            paste: false,
            channels: vec![crate::output::game_chat::ChannelSpec {
                id: "team".into(),
                display_name: "农场队伍".into(),
                open_chat_key: Some("Y".into()),
                text_prefix: Some("/t ".into()),
                default: true,
                console_command: None,
            }],
            console: None,
        },
    )
    .for_games(&["lol"])
    .in_scene(Scene::InGame)
}

/// 按键数据类方法：地基照着按（开框键、发送键、频道换成插件给的），插件不参与；插件的方法撤掉以后照旧按游戏配置。
#[test]
fn a_plugin_s_key_data_is_pressed_by_the_foundation() {
    let methods = Arc::new(Mutex::new(vec![farm_keys()]));
    let rig = live_methods(Rig::new(Some("lol"), fg(LOL)), methods.clone());
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(rig.events(), ["Y|/t gg|Enter"]);
    assert_eq!(out.route, SendRoute::Keys);
    assert_eq!(out.plugin.as_deref(), Some("farm"));
    assert_eq!(out.channel_name, "农场队伍");
    // 只给英雄联盟：Dota 2 照游戏配置
    rig.events.lock().unwrap().clear();
    *rig.screen.fg.lock().unwrap() = fg("dota2.exe");
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.plugin, None);
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
    // 插件停了：方法撤掉，英雄联盟也照游戏配置
    rig.events.lock().unwrap().clear();
    *rig.screen.fg.lock().unwrap() = fg(LOL);
    methods.lock().unwrap().clear();
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.plugin, None);
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
    // 玩家给英雄联盟选了按键：插件的按键数据不用
    methods.lock().unwrap().push(farm_keys());
    rig.choose("lol", LOL_KEYS);
    rig.events.lock().unwrap().clear();
    rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
}

/// 假的插件桥：记下每次回调，按预设回。
struct FakeCallback {
    calls: Mutex<Vec<MethodCall>>,
    reply: Mutex<Result<method::MethodReply, MethodFailure>>,
}

impl MethodCallback for FakeCallback {
    fn call(&self, call: MethodCall) -> Result<method::MethodReply, MethodFailure> {
        self.calls.lock().unwrap().push(call);
        self.reply.lock().unwrap().clone()
    }
}

/// 工具类方法 = 入口回调：挑中了就交给插件桥（它拿锁、回调插件），入口自己不按键；失败只回执（“插件方法超时”），不换按键。
#[test]
fn a_plugin_tool_method_is_called_back_and_its_failure_is_only_reported() {
    let tool =
        Method::plugin_tool(method::GAME_CHAT_SEND, "farm", "farm.send_chat").for_games(&["lol"]);
    let methods = Arc::new(Mutex::new(vec![tool]));
    let callback = Arc::new(FakeCallback {
        calls: Mutex::new(Vec::new()),
        reply: Mutex::new(Ok(method::MethodReply {
            text: "发了".into(),
            structured: None,
        })),
    });
    let rig = live_methods(Rig::new(Some("lol"), fg(LOL)), methods.clone());
    let rig = Rig {
        chat: rig.chat.with_method_callback(callback.clone()),
        ..rig
    };
    let out = rig
        .chat
        .send(ask("中路没了\n小心", Caller::companion()))
        .unwrap();
    assert!(rig.events().is_empty(), "入口自己不按键");
    assert_eq!(out.route, SendRoute::Method);
    assert_eq!(out.to_json()["route"], "method");
    assert_eq!(out.plugin.as_deref(), Some("farm"));
    assert_eq!((out.sent, out.sent_lines), (true, 2));
    {
        let calls = callback.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.method.tool.as_deref(), Some("farm.send_chat"));
        assert_eq!(call.caller, Caller::companion());
        assert_eq!(call.game.as_deref(), Some("lol"));
        assert_eq!(
            call.args,
            json!({"text": "中路没了\n小心", "lines": ["中路没了", "小心"], "channel": "team", "send": true})
        );
        assert!(call.wait_until <= Instant::now() + INPUT_LOCK_WAIT);
    }
    // 超时：回执“插件方法超时”，不换按键
    *callback.reply.lock().unwrap() = Err(MethodFailure::TimedOut);
    let error = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert_eq!(error.to_string(), "插件方法超时");
    assert_eq!(error.code(), "methodTimedOut");
    assert!(rig.events().is_empty(), "失败了也不退回按键");
    // 没有插件桥（没接回调）：只回执，不按键
    let bare = live_methods(Rig::new(Some("lol"), fg(LOL)), methods.clone());
    let error = bare.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert_eq!(error.code(), "methodNotRunning");
    assert!(bare.events().is_empty());
    // 方法撤掉了：照旧按键
    methods.lock().unwrap().clear();
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.route, SendRoute::Keys);
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
    assert_eq!(callback.calls.lock().unwrap().len(), 2);
}

/// 065 第 3 期审查：插件桥的方法 068 以前不进选人阶段（不挤掉英雄联盟老的客户端发法）；没写游戏的插件方法排在内置默认
/// 后面（不接管所有游戏）；调用方自己取消了这一次，回“已取消”。
#[test]
fn bridge_methods_stay_out_of_champ_select_and_unscoped_ones_do_not_take_over() {
    let callback = Arc::new(FakeCallback {
        calls: Mutex::new(Vec::new()),
        reply: Mutex::new(Ok(method::MethodReply {
            text: "发了".into(),
            structured: None,
        })),
    });
    // 选人阶段：插件桥登记了给英雄联盟选人阶段的工具方法，照旧走老的客户端发法
    let champ = Method::plugin_tool(method::GAME_CHAT_SEND, "farm", "farm.send_chat")
        .for_games(&["lol"])
        .in_scene(Scene::ChampSelect);
    let methods = Arc::new(Mutex::new(vec![champ]));
    let (rig, client) = client_rig(fg(CLIENT));
    let rig = live_methods(rig, methods.clone());
    let rig = Rig {
        chat: rig.chat.with_method_callback(callback.clone()),
        ..rig
    };
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.route, SendRoute::Client);
    assert_eq!(asked(&client), 1);
    assert!(callback.calls.lock().unwrap().is_empty());
    // 插件桥的选人阶段方法不进现在的登记（老的客户端发法 `lol/client` 照旧在）
    let current = rig.chat.current_methods();
    assert!(current.get(method::GAME_CHAT_SEND, "lol/client").is_some());
    assert!(current.all().iter().all(|m| m.plugin_id() != Some("farm")));
    // 对局中：没写游戏的插件工具方法不接管，照旧按键（内置默认在前）
    *methods.lock().unwrap() = vec![Method::plugin_tool(
        method::GAME_CHAT_SEND,
        "farm",
        "farm.send_chat",
    )];
    *rig.screen.fg.lock().unwrap() = fg(LOL);
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.route, SendRoute::Keys);
    assert!(callback.calls.lock().unwrap().is_empty());
    // 写了游戏的：挑中，调用方的取消令牌跟着交过去；被调用方取消时回“已取消”
    *methods.lock().unwrap() =
        vec![
            Method::plugin_tool(method::GAME_CHAT_SEND, "farm", "farm.send_chat")
                .for_games(&["lol"]),
        ];
    *callback.reply.lock().unwrap() = Err(MethodFailure::Stopped);
    let request = ask("gg", Caller::companion());
    let cancel = request.cancel.clone();
    let error = rig.chat.send(request).unwrap_err();
    assert_eq!(error.code(), "methodStopped", "被“停下”收回");
    {
        let calls = callback.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(!calls[0].cancel.is_cancelled());
        cancel.cancel();
        assert!(calls[0].cancel.is_cancelled(), "交过去的是调用方那一个令牌");
    }
    // 调用方自己取消了：回“已取消”，不再回调
    let request = ask("gg", Caller::companion());
    request.cancel.cancel();
    assert_eq!(rig.chat.send(request).unwrap_err().code(), "cancelled");
    assert_eq!(callback.calls.lock().unwrap().len(), 1);
}

/// 测试样例：以前内置游戏配置里的聊天键（ADR 069 第 4 期删了内置的游戏配置，数据在游戏库插件；这里只当测试数据）。
fn sample_cs2() -> crate::output::game_chat::ChatTarget {
    {
        let mut g = crate::output::game_chat::ChatTarget::two_channels(
            "cs2",
            "Counter-Strike 2",
            &["cs2.exe"],
        );
        g.open_chat_key = "U".into();
        g.channels[1].open_chat_key = Some("Y".into());
        g
    }
}
fn sample_dota2() -> crate::output::game_chat::ChatTarget {
    crate::output::game_chat::ChatTarget::two_channels("dota2", "Dota 2", &["dota2.exe"])
}
fn sample_generic() -> crate::output::game_chat::ChatTarget {
    crate::output::game_chat::ChatTarget::plain("generic", "通用（任意前台窗口）", &[])
}
fn sample_lol() -> crate::output::game_chat::ChatTarget {
    crate::output::game_chat::ChatTarget::two_channels(
        "lol",
        "League of Legends",
        &["League of Legends.exe"],
    )
}

// ---------- 选的频道、切频道、发出去的回调（ADR 070 第 2 期） ----------

/// 农场插件的按键数据：队伍、所有人两个频道；玩家“切换频道”切到了 `chosen`，切频道的工具是 `farm.channel.next`。
fn farm_two_channels(chosen: Option<&str>) -> Method {
    let channel =
        |id: &str, name: &str, key: &str, default: bool| crate::output::game_chat::ChannelSpec {
            id: id.into(),
            display_name: name.into(),
            open_chat_key: Some(key.into()),
            text_prefix: None,
            default,
            console_command: None,
        };
    let mut method = farm_keys();
    if let Some(keys) = method.keys.as_mut() {
        keys.channels = vec![
            channel("team", "农场队伍", "Y", true),
            channel("all", "农场所有人", "U", false),
        ];
    }
    method.chosen_channel = chosen.map(String::from);
    method.channel_next = Some("farm.channel.next".into());
    method
}

/// 明写跟着选的频道的（`follow_chosen`：程序里 `chat(text, {channel = "chosen"})`）照这个游戏选的频道发；写了频道的照写的；
/// 没写的自动化、她、外部 Agent（不跟）照旧默认频道。
#[test]
fn automations_follow_the_chosen_channel_and_others_keep_the_default() {
    let methods = Arc::new(Mutex::new(vec![farm_two_channels(Some("all"))]));
    let rig = live_methods(Rig::new(Some("lol"), fg(LOL)), methods);
    let caller = Caller::automation("farm.talk", Author::Plugin { id: "farm".into() });
    assert_eq!(
        rig.chat.send(ask("gg", caller.clone())).unwrap().channel,
        "team",
        "自动化不写频道、没说跟着选的：默认频道"
    );
    let mut follow = ask("gg", caller.clone());
    follow.follow_chosen = true;
    let out = rig.chat.send(follow).unwrap();
    assert_eq!(out.channel, "all");
    let mut written = ask("gg", caller);
    written.follow_chosen = true;
    written.channel = Some(ChannelPick {
        id: CHANNEL_TEAM.into(),
        for_game: None,
    });
    assert_eq!(rig.chat.send(written).unwrap().channel, "team");
    assert_eq!(
        rig.chat
            .send(ask("gg", Caller::companion()))
            .unwrap()
            .channel,
        "team"
    );
    assert_eq!(
        rig.events(),
        ["Y|gg|Enter", "U|gg|Enter", "Y|gg|Enter", "Y|gg|Enter"]
    );
}

/// 切频道照前台的游戏挑出来的那个发法声明的工具；发法没声明的说清楚。
#[test]
fn channel_next_asks_the_picked_method_s_tool() {
    let methods = Arc::new(Mutex::new(vec![farm_two_channels(None)]));
    let rig = live_methods(Rig::new(Some("lol"), fg(LOL)), methods.clone());
    let (game, _, tool) = rig.chat.channel_next_target(&Caller::companion()).unwrap();
    assert_eq!((game.as_str(), tool.as_str()), ("lol", "farm.channel.next"));
    methods.lock().unwrap()[0].channel_next = None;
    let err = rig
        .chat
        .channel_next_target(&Caller::companion())
        .unwrap_err();
    assert!(err.contains("没有切频道"), "{err}");
}

/// 发出去了（真按了发送键、至少一行）才调“发出去了”（外壳放发送音效）；只打字不发、没发出去的不调。
#[test]
fn on_sent_fires_only_for_lines_really_sent() {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let rig = Rig::new(Some("lol"), fg(LOL));
    let seen = sent.clone();
    let rig = Rig {
        chat: rig
            .chat
            .with_on_sent(move |out: &ChatOutcome| seen.lock().unwrap().push(out.sent_lines)),
        ..rig
    };
    rig.chat.send(ask("gg", Caller::Player)).unwrap();
    let mut typed = ask("先别发", Caller::Player);
    typed.send = false;
    rig.chat.send(typed).unwrap();
    *rig.screen.fg.lock().unwrap() = fg("explorer.exe");
    assert!(rig.chat.send(ask("gg", Caller::companion())).is_err());
    assert_eq!(*sent.lock().unwrap(), [1]);
}

/// 玩家自己的语音输入（`players_voice`：玩家按热键触发的、Kotone 自带插件带的自动化里的 `chat()`）和 0.1 一样：前台是
/// 别的程序、Kotone 自己也照发（前台是什么窗就往哪发，用在玩的游戏的按键）；同一条自动化不是这样来的照旧拦。
#[test]
fn the_players_own_voice_input_is_never_refused_for_the_window_in_front() {
    let caller = Caller::automation("farm.talk", Author::Plugin { id: "farm".into() });
    let voice = |text: &str| {
        let mut request = ask(text, caller.clone());
        request.players_voice = true;
        request
    };
    let own = Some(ForegroundInfo {
        window: TargetWindow(1),
        process: Some("kotone.exe".into()),
        own_process: true,
    });
    for front in [fg("discord.exe"), fg("explorer.exe"), own] {
        let rig = Rig::new(Some("lol"), front.clone());
        let out = rig.chat.send(voice("gg")).unwrap();
        assert_eq!(out.game, "lol", "{front:?}");
        assert_eq!(rig.events(), ["Enter|gg|Enter"], "{front:?}");

        let rig = Rig::new(Some("lol"), front.clone());
        assert!(
            rig.chat.send(ask("gg", caller.clone())).is_err(),
            "替玩家发言的照旧拦：{front:?}"
        );
        assert!(rig.events().is_empty());
    }
}

/// 在玩的游戏（“重发”不知道发回哪个窗口时找它的窗口）：在运行的那个；没有在运行的是 None。
#[test]
fn playing_is_the_running_game() {
    let rig = Rig::new(Some("lol"), fg("discord.exe"));
    assert_eq!(rig.chat.playing().map(|g| g.id).as_deref(), Some("lol"));
    let rig = Rig::new(None, fg(LOL));
    assert!(rig.chat.playing().is_none());
}

// ---------- 插件桥登记了窗口的选人阶段方法（第 4 步 8c） ----------

/// 农场插件经客户端发的选人阶段方法：登记了客户端窗口 [`CLIENT`]，给英雄联盟。
fn farm_client() -> Method {
    Method::plugin_tool(method::GAME_CHAT_SEND, "farm", "farm.client_send")
        .for_games(&["lol"])
        .in_scene(Scene::ChampSelect)
        .in_windows(&[CLIENT])
}

/// 回 `reply` 的假插件桥。
fn callback_replying(reply: Result<method::MethodReply, MethodFailure>) -> Arc<FakeCallback> {
    Arc::new(FakeCallback {
        calls: Mutex::new(Vec::new()),
        reply: Mutex::new(reply),
    })
}

/// 客户端回的：两行都发了，选英雄的聊天。
fn client_sent() -> Result<method::MethodReply, MethodFailure> {
    Ok(method::MethodReply {
        text: "发了".into(),
        structured: Some(json!({"sentLines": 2, "channel": "team", "channelName": "选英雄的聊天"})),
    })
}

/// 一个装好的入口：前台 `fg`，插件桥登记着 `methods`，回调 `callback`。
fn window_rig(
    fg: Option<ForegroundInfo>,
    methods: Vec<Method>,
    callback: Arc<FakeCallback>,
) -> (Rig, Arc<Mutex<Vec<Method>>>) {
    let methods = Arc::new(Mutex::new(methods));
    let rig = live_methods(Rig::new(Some("lol"), fg), methods.clone());
    let rig = Rig {
        chat: rig.chat.with_method_callback(callback),
        ..rig
    };
    (rig, methods)
}

/// 前台是登记的窗口：经插件桥回调这个方法（插件经客户端发，入口不按键），回执和以前的客户端发法一样是 `client`，频道照插件说的。
#[test]
fn a_registered_client_window_goes_to_the_plugin_method() {
    let callback = callback_replying(client_sent());
    let (rig, _) = window_rig(fg(CLIENT), vec![farm_client()], callback.clone());
    let out = rig
        .chat
        .send(ask("亚索 5/0/2\n劫 0/4/1", Caller::companion()))
        .unwrap();
    assert!(rig.events().is_empty(), "一个键都没按：{:?}", rig.events());
    assert_eq!(out.route, SendRoute::Client);
    assert_eq!(out.to_json()["route"], "client");
    assert_eq!(out.plugin.as_deref(), Some("farm"));
    assert_eq!(
        (out.game.as_str(), out.game_name.as_str()),
        ("lol", "League of Legends")
    );
    assert_eq!(
        (out.channel.as_str(), out.channel_name.as_str()),
        ("team", "选英雄的聊天")
    );
    assert!(out.sent && out.sent_lines == 2);
    {
        let calls = callback.calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "交给插件一次");
        assert_eq!(calls[0].method.id, "farm/farm.client_send");
        assert_eq!(calls[0].method.tool.as_deref(), Some("farm.client_send"));
        assert_eq!(calls[0].game.as_deref(), Some("lol"));
        assert_eq!(calls[0].args["lines"], json!(["亚索 5/0/2", "劫 0/4/1"]));
        assert_eq!(calls[0].args["send"], json!(true));
    }
    // 进程名不分大小写
    *rig.screen.fg.lock().unwrap() = fg("leagueclientux.EXE");
    assert_eq!(
        rig.chat
            .send(ask("gg", Caller::tool_service()))
            .unwrap()
            .route,
        SendRoute::Client
    );
    // 对局里（前台是游戏）照旧按键，不经这个方法
    *rig.screen.fg.lock().unwrap() = fg(LOL);
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.route, SendRoute::Keys);
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
    assert_eq!(callback.calls.lock().unwrap().len(), 2);
    // 选人阶段的方法在现在的登记里（选人阶段挑得到它）
    assert!(rig
        .chat
        .current_methods()
        .get(method::GAME_CHAT_SEND, "farm/farm.client_send")
        .is_some());
}

/// 开关关着（插件被关了、它要的数据开关关着：宿主登记时带着原因）：她、外部 Agent、自动化回“开关关着”，不往客户端里按键、
/// 不回调；玩家自己的语音输入照旧按键（和以前 `[[send_to_game]]` 的 `off()` 一样）。
#[test]
fn a_switched_off_window_method_refuses_speakers_but_the_player_types() {
    let callback = callback_replying(client_sent());
    let mut off = farm_client();
    off.off = Some("农场插件的“读客户端”关着".into());
    let (rig, _) = window_rig(fg(CLIENT), vec![off], callback.clone());
    for speaker in [
        Caller::companion(),
        Caller::tool_service(),
        Caller::automation("a-1", Author::Player),
    ] {
        let err = rig.chat.send(ask("gg", speaker)).unwrap_err();
        assert!(matches!(err, ChatFailure::ProviderOff { .. }), "{err:?}");
        assert_eq!(err.code(), "providerOff");
        assert_eq!(
            err.to_string(),
            "前台是 LeagueClientUx.exe，农场插件的“读客户端”关着，这次没替你发：打开它，或者切到游戏里再让我替你发言"
        );
    }
    assert!(rig.events().is_empty(), "替玩家发言的不往客户端里按键");
    // 玩家自己的语音输入：前台是什么窗就往哪发（照旧按键）
    let out = rig.chat.send(ask("gg", Caller::Player)).unwrap();
    assert_eq!(out.route, SendRoute::Keys);
    assert_eq!(rig.events(), ["Enter|gg|Enter"]);
    assert!(callback.calls.lock().unwrap().is_empty(), "关着的不回调");
    // 关着的不算进挑方法
    assert!(rig
        .chat
        .current_methods()
        .candidates(
            method::GAME_CHAT_SEND,
            Some("lol"),
            Some(Scene::ChampSelect),
            |_| true
        )
        .iter()
        .all(|m| m.plugin_id() != Some("farm")));
}

/// 看语音输入开始收音的那个窗口（和以前的客户端发法一样）；Kotone 自己的窗口不归插件；只打进聊天框（`send = false`）在客户端
/// 里做不到。
#[test]
fn the_window_where_talking_started_decides_and_kotone_is_not_the_client() {
    let callback = callback_replying(client_sent());
    let (rig, _) = window_rig(fg(CLIENT), vec![farm_client()], callback.clone());
    rig.screen.windows.lock().unwrap().push(ForegroundInfo {
        window: TargetWindow(42),
        process: Some(LOL.into()),
        own_process: false,
    });
    let mut request = ask("gg", Caller::Player);
    request.restore = Some(RestoreFocus {
        window: TargetWindow(42),
        settle: Duration::ZERO,
    });
    let out = rig.chat.send(request).unwrap();
    assert_eq!(out.route, SendRoute::Keys);
    assert_eq!(rig.events(), ["restore:42", "Enter|gg|Enter"]);
    assert!(callback.calls.lock().unwrap().is_empty());
    // 开始收音时是客户端（现在前台是游戏）：经插件方法
    let (rig, _) = window_rig(fg(LOL), vec![farm_client()], callback.clone());
    rig.screen.windows.lock().unwrap().push(ForegroundInfo {
        window: TargetWindow(43),
        process: Some(CLIENT.into()),
        own_process: false,
    });
    let mut request = ask("gg", Caller::Player);
    request.restore = Some(RestoreFocus {
        window: TargetWindow(43),
        settle: Duration::ZERO,
    });
    assert_eq!(rig.chat.send(request).unwrap().route, SendRoute::Client);
    assert!(rig.events().is_empty(), "没切窗口、没按键");
    assert_eq!(callback.calls.lock().unwrap().len(), 1);
    // Kotone 自己的窗口
    let own = Some(ForegroundInfo {
        window: TargetWindow(1),
        process: Some(CLIENT.into()),
        own_process: true,
    });
    let (rig, _) = window_rig(own, vec![farm_client()], callback.clone());
    let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert!(matches!(err, ChatFailure::OwnWindow), "{err:?}");
    assert_eq!(callback.calls.lock().unwrap().len(), 1);
    // 只打进聊天框
    let (rig, _) = window_rig(fg(CLIENT), vec![farm_client()], callback.clone());
    let mut request = ask("gg", Caller::companion());
    request.send = false;
    let err = rig.chat.send(request).unwrap_err();
    assert_eq!(err.code(), "noDraftHere");
    assert_eq!(callback.calls.lock().unwrap().len(), 1);
}

/// 插件方法失败只回执，不退回按键；插件桥没登记了（插件撤了方法）就不归它；玩家给英雄联盟选了按键数据时不经它。到点收回的
/// 和以前的客户端发法一样说可能已经发出去了（`clientNoReply`，第 4 步 8c 评审）。
#[test]
fn a_window_method_failure_is_final_and_the_player_s_choice_still_counts() {
    let callback = callback_replying(Err(MethodFailure::TimedOut));
    let (rig, methods) = window_rig(fg(CLIENT), vec![farm_client()], callback.clone());
    let err = rig
        .chat
        .send(ask("gg", Caller::tool_service()))
        .unwrap_err();
    assert_eq!(err.code(), "clientNoReply");
    assert!(rig.events().is_empty(), "失败了也不退回按键");
    assert_eq!(callback.calls.lock().unwrap().len(), 1);
    // 玩家给英雄联盟选了按键数据：选人阶段也照按键（和以前的客户端发法一样），不回调
    rig.choose("lol", LOL_KEYS);
    let _ = rig.chat.send(ask("gg", Caller::Player));
    assert_eq!(callback.calls.lock().unwrap().len(), 1);
    // 方法撤了：不归插件
    methods.lock().unwrap().clear();
    let (rig, _) = window_rig(fg(CLIENT), Vec::new(), callback.clone());
    let _ = rig.chat.send(ask("gg", Caller::Player));
    assert_eq!(callback.calls.lock().unwrap().len(), 1);
}

/// 旧的 `[[send_to_game]]`（英雄联盟 8d 才换）先并存：两个都认同一个窗口时，先登记的老发法挑中（不回调插件桥）。
#[test]
fn the_old_client_provider_still_works_beside_window_methods() {
    let callback = callback_replying(client_sent());
    let (rig, client) = client_rig(fg(CLIENT));
    let rig = live_methods(rig, Arc::new(Mutex::new(vec![farm_client()])));
    let rig = Rig {
        chat: rig.chat.with_method_callback(callback.clone()),
        ..rig
    };
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.route, SendRoute::Client);
    assert_eq!(out.plugin.as_deref(), Some("lol"));
    assert_eq!(asked(&client), 1);
    assert!(callback.calls.lock().unwrap().is_empty());
}

// ---------- 第 4 步 8c 评审：窗口方法的回执和以前的客户端发法一样 ----------

/// 插件说没发成、写了以前客户端发法的原因种类（`structuredContent.code`）：照它回 `stopped.code`，话是插件给的；不认的种类照旧
/// 是插件方法失败。不退回按键。
#[test]
fn window_method_failures_carry_the_old_client_codes() {
    for code in [
        StopCode::NoChatHere,
        StopCode::NoSuchChannel,
        StopCode::ClientUnavailable,
        StopCode::ClientRejected,
        StopCode::ClientNoReply,
        StopCode::TimeUp,
        StopCode::Cancelled,
    ] {
        let message = format!("插件说：{}", code.as_str());
        let callback = callback_replying(Err(MethodFailure::Refused {
            code: code.as_str().into(),
            message: message.clone(),
        }));
        let (rig, _) = window_rig(fg(CLIENT), vec![farm_client()], callback.clone());
        let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
        assert!(
            matches!(&err, ChatFailure::Provider(stop) if *stop == ChatStop::new(code, message.clone())),
            "{err:?}"
        );
        assert_eq!(err.code(), code.as_str());
        assert_eq!(err.to_string(), message);
        assert!(rig.events().is_empty(), "不退回按键");
        assert_eq!(callback.calls.lock().unwrap().len(), 1);
    }
    let callback = callback_replying(Err(MethodFailure::Refused {
        code: "somethingNew".into(),
        message: "不认的原因".into(),
    }));
    let (rig, _) = window_rig(fg(CLIENT), vec![farm_client()], callback);
    let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert_eq!(err.code(), "methodFailed");
    assert_eq!(err.to_string(), "不认的原因");
    // 没登记窗口的工具方法照旧（不认 `code`，回插件方法失败）
    let tool =
        Method::plugin_tool(method::GAME_CHAT_SEND, "farm", "farm.send_chat").for_games(&["lol"]);
    let callback = callback_replying(Err(MethodFailure::Refused {
        code: "noChatHere".into(),
        message: "不在聊天里".into(),
    }));
    let (rig, _) = window_rig(fg(LOL), vec![tool], callback);
    let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert_eq!(err.code(), "methodFailed");
}

/// 到点、被“停下”收回的窗口方法：插件可能已经交给客户端了，回执说可能已经发出去了、别再发（`clientNoReply`）；调用方自己取消的
/// 照旧是“已取消”。别的失败（排不上锁）照旧。
#[test]
fn a_revoked_window_method_may_have_sent_already() {
    for failure in [MethodFailure::TimedOut, MethodFailure::Stopped] {
        let callback = callback_replying(Err(failure.clone()));
        let (rig, _) = window_rig(fg(CLIENT), vec![farm_client()], callback);
        let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
        assert_eq!(err.code(), "clientNoReply", "{failure:?}");
        assert!(err.to_string().contains("可能已经发出去了"), "{err}");
        assert!(err.to_string().contains("别再发一遍"), "{err}");
    }
    let busy = MethodFailure::Busy(InputBusy {
        holder: None,
        waited_ms: 5000,
    });
    let callback = callback_replying(Err(busy));
    let (rig, _) = window_rig(fg(CLIENT), vec![farm_client()], callback);
    let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert_eq!(err.code(), "busy");
}

/// 交给窗口方法的参数里多了 `deadlineMs`（离截止还有多少毫秒，只加字段）；插件说停在半路（`stopped`）、一行都没发成照以前的
/// 规矩回。
#[test]
fn window_methods_get_the_deadline_and_report_partial_sends() {
    let callback = callback_replying(client_sent());
    let (rig, _) = window_rig(fg(CLIENT), vec![farm_client()], callback.clone());
    let mut request = ask("gg", Caller::companion());
    request.deadline = Some(Instant::now() + Duration::from_millis(4000));
    rig.chat.send(request).unwrap();
    {
        let calls = callback.calls.lock().unwrap();
        let left = calls[0].args["deadlineMs"]
            .as_u64()
            .expect("带着 deadlineMs");
        assert!((3000..=4000).contains(&left), "{left}");
    }
    // 停在半路：第一行发了，第二行客户端没收
    *callback.reply.lock().unwrap() = Ok(method::MethodReply {
        text: "发了一行".into(),
        structured: Some(json!({
            "sentLines": 1,
            "channelName": "选英雄的聊天",
            "stopped": {"code": "clientRejected", "message": "客户端没收下第二行"},
        })),
    });
    let out = rig
        .chat
        .send(ask("第一行\n第二行", Caller::companion()))
        .unwrap();
    assert!(!out.sent);
    assert_eq!(out.sent_lines, 1);
    assert!(
        matches!(&out.stopped, Some(ChatFailure::Provider(stop))
            if *stop == ChatStop::new(StopCode::ClientRejected, "客户端没收下第二行")),
        "{:?}",
        out.stopped
    );
    // 一行都没发成：不算发了
    *callback.reply.lock().unwrap() = Ok(method::MethodReply {
        text: String::new(),
        structured: Some(json!({"sentLines": 0})),
    });
    let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert_eq!(err.code(), "clientRejected");
}

/// 开关关着、但玩家给英雄联盟选了别的发法（按键数据）：和以前 `[[send_to_game]]` 的 `off()` 一样不归它，照玩家选的发（替玩家
/// 发言的也不回“开关关着”）。
#[test]
fn a_switched_off_window_method_steps_aside_for_the_player_s_choice() {
    let callback = callback_replying(client_sent());
    let mut off = farm_client();
    off.off = Some("农场插件的“读客户端”关着".into());
    let (rig, _) = window_rig(fg(CLIENT), vec![off], callback.clone());
    rig.choose("lol", LOL_KEYS);
    let out = rig.chat.send(ask("gg", Caller::companion()));
    assert!(
        !matches!(out, Err(ChatFailure::ProviderOff { .. })),
        "{out:?}"
    );
    assert!(callback.calls.lock().unwrap().is_empty(), "关着的不回调");
    // 玩家选的就是它（关着）：照旧回“开关关着”
    rig.choose("lol", "farm/farm.client_send");
    let err = rig.chat.send(ask("gg", Caller::companion())).unwrap_err();
    assert_eq!(err.code(), "providerOff");
}

/// 几个方法登记了同一个窗口：先挑开着的（关着的排在前面也不挡）；方法给几个游戏时挑正开着的那个。
#[test]
fn the_window_goes_to_a_working_method_of_the_running_game() {
    let callback = callback_replying(client_sent());
    let mut off = Method::plugin_tool(method::GAME_CHAT_SEND, "barn", "barn.client_send")
        .for_games(&["lol"])
        .in_scene(Scene::ChampSelect)
        .in_windows(&[CLIENT]);
    off.off = Some("谷仓插件关着".into());
    let (rig, _) = window_rig(fg(CLIENT), vec![off, farm_client()], callback.clone());
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.plugin.as_deref(), Some("farm"));
    assert_eq!(callback.calls.lock().unwrap().len(), 1);
    // 给 Dota 2 和英雄联盟的方法：开着的是英雄联盟（不是清单里排第一的 Dota 2）
    let both = Method::plugin_tool(method::GAME_CHAT_SEND, "farm", "farm.client_send")
        .for_games(&["dota2", "lol"])
        .in_scene(Scene::ChampSelect)
        .in_windows(&[CLIENT]);
    let callback = callback_replying(client_sent());
    let (rig, _) = window_rig(fg(CLIENT), vec![both], callback.clone());
    let out = rig.chat.send(ask("gg", Caller::companion())).unwrap();
    assert_eq!(out.game, "lol");
    assert_eq!(
        callback.calls.lock().unwrap()[0].game.as_deref(),
        Some("lol")
    );
}
