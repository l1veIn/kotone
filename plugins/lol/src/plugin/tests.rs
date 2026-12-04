//! 插件桥那一份（第 4 步 8d-2a）：0.2 清单合规、和插件里的几张表对得上；经假宿主（`kotone_plugin::testing`）装上，工具、页面、
//! 素材、方法回调、设置迁移、事件的样子和顺序、下载识别模型都照插件桥的规矩走。
//!
//! 不连真的客户端、局内接口、网上的统计：找进程用假的（[`FakeProcesses`]，进程号 4242、读不到命令行），要连客户端的测试当作已经
//! 连上了本机的假客户端（[`serve`]，走真 HTTP）；数据开关只开“读客户端数据”和“在客户端里发聊天”，统计、OP.GG 关着。日志不接到桥上
//! （全局只有一份，和别的测试抢）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kotone_plugin::bridge::Dirs;
use kotone_plugin::manifest::{ActivationMode, Audience, Effect};
use kotone_plugin::testing::{Fake, FakeHost};
use kotone_plugin::{Activation, Entry};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::client::Lcu;
use crate::tools::*;

const PID: u32 = 4242;
const TOKEN: &str = "tok";
const LOBBY_ID: &str = "4a2b9d7e@lol-lobby.tj100.pvp.net";
/// 1×1 的 PNG。
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

/// 假的这台电脑：英雄联盟客户端开着时进程号是 [`PID`]，命令行读不到（不会照它去连真的客户端）。
struct FakeProcesses {
    running: Arc<AtomicBool>,
}

impl Processes for FakeProcesses {
    fn ids(&self, exe: &str) -> Vec<u32> {
        if exe == crate::client::CLIENT_PROCESS && self.running.load(Ordering::SeqCst) {
            vec![PID]
        } else {
            Vec::new()
        }
    }
    fn command_line(&self, _pid: u32) -> Option<String> {
        None
    }
}

/// 数据开关：只开读客户端数据、操作客户端、在客户端里发聊天（`chat` 测试里能关）。
fn switch(chat: Arc<AtomicBool>) -> Switch {
    Arc::new(move |source: &str| match source {
        crate::SOURCE_CHAT => chat.load(Ordering::SeqCst),
        crate::SOURCE_CLIENT | crate::SOURCE_CONTROL => true,
        _ => false,
    })
}

fn temp_dirs(name: &str) -> Dirs {
    let root =
        std::env::temp_dir().join(format!("kotone-lol-bridge-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = |sub: &str| root.join(sub).to_string_lossy().to_string();
    Dirs {
        data: dir("data"),
        cache: dir("cache"),
        logs: dir("logs"),
    }
}

/// 装上的插件：假宿主、插件本身（测试里能当作已经连上了客户端）、插件桥那边的那一份。
struct Running {
    fake: FakeHost,
    plugin: Arc<LolPlugin>,
    bridged: Arc<Bridged>,
    chat: Arc<AtomicBool>,
    /// 英雄联盟客户端开没开（假的这台电脑）。
    client_running: Arc<AtomicBool>,
    /// 状态表手动走拍时的那一头（[`Setup::manual_ticks`]）。
    ticks: Option<crate::testing::StateTicks>,
}

/// 装插件前可以改的：数据开关（默认 [`switch`]）、客户端开没开（默认开着）、装之前就当作连上了的假客户端、取素材等多久。
struct Setup {
    switch: Option<Switch>,
    running: bool,
    connected: Option<Lcu>,
    asset_wait: Duration,
    /// 局内接口连这个（本机的假接口）；None = 照常（测试里不连）。
    live: Option<crate::client::Live>,
    /// 状态表手动走拍（不按真的 1 秒）。
    manual_ticks: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            switch: None,
            running: true,
            connected: None,
            asset_wait: ASSET_WAIT,
            live: None,
            manual_ticks: false,
        }
    }
}

impl Running {
    async fn start(fake: Fake) -> Self {
        Self::start_with(fake, Setup::default()).await
    }

    async fn start_with(fake: Fake, setup: Setup) -> Self {
        let plugin = Arc::new(match setup.live {
            Some(live) => LolPlugin::with_live(live),
            None => LolPlugin::new(),
        });
        if let Some(lcu) = setup.connected {
            crate::watcher::connect_for_test(&plugin, PID, lcu);
        }
        let ticks = setup.manual_ticks.then(|| plugin.manual_state_ticks());
        let chat = Arc::new(AtomicBool::new(true));
        let client_running = Arc::new(AtomicBool::new(setup.running));
        let (server, bridged) = wired_parts(
            plugin.clone(),
            Wiring {
                switch: setup.switch.unwrap_or_else(|| switch(chat.clone())),
                processes: Arc::new(FakeProcesses {
                    running: client_running.clone(),
                }),
                log_to_bridge: false,
                asset_wait: setup.asset_wait,
            },
        );
        let fake = FakeHost::start_with(server, fake).await.unwrap();
        Self {
            fake,
            plugin,
            bridged,
            chat,
            client_running,
            ticks,
        }
    }

    /// 插件桥那边的宿主（`on_start` 建好的）。
    async fn host(&self) -> Arc<BridgeHost> {
        for _ in 0..200 {
            if let Some(host) = self.bridged.ready_host() {
                return host;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("on_start 没跑");
    }
}

fn builtin(name: &str) -> Fake {
    Fake {
        builtin: true,
        dirs: Some(temp_dirs(name)),
        ..Fake::default()
    }
}

// ---------------------------------------------------------------- 假的本机客户端（照 chat/tests.rs）

/// (方法, 路径, 请求体)
type Seen = Arc<std::sync::Mutex<Vec<(String, String, String)>>>;

/// 本机的假客户端：在房间里（Lobby），聊天发得出去（`hang` 时 3 秒以后才回）；`.png` 的路径回一张图。
async fn serve(hang: bool) -> (Lcu, Seen) {
    serve_with(FakeClient {
        hang,
        ..FakeClient::default()
    })
    .await
}

/// 假客户端的样子。
#[derive(Clone, Copy)]
struct FakeClient {
    /// 现在的阶段（`Lobby`、`ReadyCheck` 在等确认对局）。
    phase: &'static str,
    /// 发聊天 3 秒以后才回。
    hang: bool,
    /// 图片过这么久才回。
    png_delay: Duration,
    /// 每个请求都过这么久才回（慢的客户端；第 4 步 8d-2b 量选人阶段聊天在 3 秒里发不发得完）。
    delay: Duration,
}

impl Default for FakeClient {
    fn default() -> Self {
        Self {
            phase: "Lobby",
            hang: false,
            png_delay: Duration::ZERO,
            delay: Duration::ZERO,
        }
    }
}

async fn serve_with(client: FakeClient) -> (Lcu, Seen) {
    use base64::Engine;
    let hang = client.hang;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Seen::default();
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    let Ok(n) = socket.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let length: usize = head
                    .lines()
                    .find_map(|l| {
                        l.split_once(':')
                            .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    })
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                while buf.len() < head_end + length {
                    match socket.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let mut words = head.split_whitespace();
                let method = words.next().unwrap_or("").to_string();
                let path = words.next().unwrap_or("").to_string();
                let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                tokio::time::sleep(client.delay).await;
                log.lock()
                    .unwrap()
                    .push((method.clone(), path.clone(), body));
                let (status, mime, data): (u16, &str, Vec<u8>) =
                    match (method.as_str(), path.as_str()) {
                        ("GET", "/lol-gameflow/v1/gameflow-phase") => (
                            200,
                            "application/json",
                            json!(client.phase).to_string().into_bytes(),
                        ),
                        ("GET", "/lol-matchmaking/v1/ready-check") => (
                            200,
                            "application/json",
                            json!({"state": "InProgress", "playerResponse": "None"})
                                .to_string()
                                .into_bytes(),
                        ),
                        ("POST", "/lol-matchmaking/v1/ready-check/accept") => {
                            (204, "application/json", Vec::new())
                        }
                        ("GET", "/lol-lobby/v2/lobby") => (
                            200,
                            "application/json",
                            json!({"gameConfig": {"isCustom": false}})
                                .to_string()
                                .into_bytes(),
                        ),
                        ("GET", "/lol-chat/v1/conversations") => (
                            200,
                            "application/json",
                            json!([{"id": LOBBY_ID, "type": "customGame"}])
                                .to_string()
                                .into_bytes(),
                        ),
                        ("POST", p) if p.ends_with("/messages") => {
                            if hang {
                                tokio::time::sleep(Duration::from_secs(3)).await;
                            }
                            (200, "application/json", b"{\"id\":\"1\"}".to_vec())
                        }
                        ("GET", p) if p.ends_with(".png") => {
                            tokio::time::sleep(client.png_delay).await;
                            (
                                200,
                                "image/png",
                                base64::engine::general_purpose::STANDARD
                                    .decode(PNG)
                                    .unwrap(),
                            )
                        }
                        _ => (404, "application/json", b"{}".to_vec()),
                    };
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&data).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (
        Lcu::with_base(&format!("http://127.0.0.1:{port}"), TOKEN),
        seen,
    )
}

fn posts(seen: &Seen) -> Vec<(String, String)> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(m, _, _)| m == "POST")
        .map(|(_, p, b)| (p.clone(), b.clone()))
        .collect()
}

// ---------------------------------------------------------------- 清单

/// 0.2 清单没有错误；工具给谁、动不动东西和 [`crate::tools`] 的几张表、旧清单对得上；开局那件事、方法、热键、页面和卡片、
/// 素材、设置、声明都在。
#[test]
fn the_manifest_is_valid_and_matches_the_tables() {
    let m = manifest();
    let problems: Vec<_> = m
        .validate(&kotone_plugin::Rules { builtin: true })
        .into_iter()
        .filter(|p| p.is_error())
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(m.id, crate::ID);
    assert_eq!(m.activation, Some(Activation::Mode(ActivationMode::Always)));
    // 工具：以前的 16 个（同样的顺序）加上新的三个
    let names: Vec<&str> = m.tools.iter().map(|t| t.name.as_str()).collect();
    let mut expected: Vec<&str> = OLD_TOOLS.to_vec();
    expected.extend([TOOL_CHAT_SEND, TOOL_CONTROL_GET, TOOL_CONTROL_SET]);
    assert_eq!(names, expected);
    let everyone = [
        Audience::Companion,
        Audience::Automation,
        Audience::External,
        Audience::Page,
    ];
    for tool in &m.tools {
        let name = tool.name.as_str();
        let visible = match name {
            TOOL_CHAT_SEND => &[][..],
            TOOL_SHOUT => &[Audience::Companion, Audience::External][..],
            TOOL_SHOUT_TEXT => &[
                Audience::Companion,
                Audience::Automation,
                Audience::External,
            ][..],
            n if BACKGROUND_ONLY.contains(&n) => &[Audience::Page][..],
            _ => &everyone[..],
        };
        assert_eq!(tool.visible_to, visible, "{name} 给谁");
        let effect = match name {
            TOOL_CLIENT | TOOL_IMPORT => Effect::Game,
            TOOL_SHOUT | TOOL_CHAT_SEND => Effect::External,
            TOOL_AUGMENT_OCR | TOOL_CONTROL_SET => Effect::Local,
            _ => Effect::Read,
        };
        assert_eq!(tool.effect, effect, "{name} 动什么");
        if let Some(card) = &tool.result_card {
            assert!(m.cards.iter().any(|c| &c.uri == card), "{name}：{card}");
        }
        assert!(
            tool.title.as_ref().is_some_and(|t| !t.is_empty()),
            "{name} 没有标题"
        );
    }
    let card = |tool: &str| m.tool(tool).unwrap().result_card.clone();
    for (tool, uri) in [
        (TOOL_SCOUT, "ui://lol/cards/match"),
        (TOOL_PLAYER, "ui://lol/cards/player"),
        (TOOL_GAME, "ui://lol/cards/game"),
        (TOOL_CHAMPION, "ui://lol/cards/champion"),
        (TOOL_TIER, "ui://lol/cards/tier"),
        (TOOL_AUGMENT_OCR, "ui://lol/cards/augment-ocr"),
    ] {
        assert_eq!(card(tool).as_deref(), Some(uri), "{tool}");
    }
    // 不可信（带别人写的东西：玩家名、对局里的字）照旧插件表
    for name in UNTRUSTED_TOOLS {
        assert!(m.tool(name).is_some(), "{name}");
    }
    // 事件：和旧清单同样的几种、同样的名字（8d-2b 旧清单删了，名字照旧清单抄在这里）；开局那件是 lol.loading
    let events: Vec<&str> = m.events.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        events,
        [
            "lol.first_blood",
            "lol.dragon_kill",
            "lol.herald_kill",
            "lol.baron_kill",
            "lol.turret_killed",
            "lol.inhib_killed",
            "lol.ace",
            "lol.multikill",
            "lol.death",
            "lol.my_death",
            "lol.my_respawn",
            "lol.level",
            "lol.item",
            "lol.spell_ready",
            "lol.objective_soon",
            "lol.enemies_down",
            "lol.loading",
            "lol.scouted",
            "lol.game_end",
            "lol.lobby",
            "lol.champ_select",
            "lol.augment_offer",
        ]
    );
    let starts: Vec<&str> = m
        .events
        .iter()
        .filter(|e| e.starts_match)
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(starts, ["lol.loading"]);
    // 选人阶段经客户端发聊天（8c 的窗口方法）
    assert_eq!(m.methods.len(), 1);
    let method = &m.methods[0];
    assert_eq!(method.name, "lol.chat_client");
    assert_eq!(method.entry, Entry::GameChatSend);
    assert_eq!(method.games, ["lol"]);
    assert_eq!(method.tool.as_deref(), Some(TOOL_CHAT_SEND));
    assert_eq!(method.windows, [crate::client::CLIENT_PROCESS]);
    assert_eq!(method.needs, [crate::SOURCE_CLIENT, crate::SOURCE_CHAT]);
    // 数据开关、许可和出处和旧清单一样（8d-2b 旧清单删了：顺序、默认开关照旧清单抄在这里；字一个不差由
    // `tests::messages_match_the_manifest` 对着没改过的 app/messages/zh-CN.json 锁着）
    let sources: Vec<(&str, bool)> = m
        .sources
        .iter()
        .map(|s| (s.id.as_str(), s.enabled_by_default))
        .collect();
    assert_eq!(
        sources,
        [
            ("client", true),
            ("stats", true),
            ("opgg", true),
            ("control", false),
            ("chat", true),
        ]
    );
    let notices: Vec<&str> = m.notices.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(notices, ["aramhex-data", "opgg", "images", "riot"]);
    // 页面、卡片都在打包里；素材经桥给
    for uri in m.ui_uris() {
        assert!(crate::app::bridge_page(uri).is_some(), "{uri}");
    }
    assert!(m.ui.as_ref().is_some_and(|ui| ui.assets));
    // 设置第 1 版只有“三选一时看画面”
    let settings = m.settings.as_ref().unwrap();
    assert_eq!(settings.version, crate::upgrade::SETTINGS_VERSION);
    let fields: Vec<&str> = settings.fields.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(fields, [crate::upgrade::WATCH_AUGMENTS]);
    // 旧地址都换到了清单里有的地址
    for (old, new) in crate::OLD_PAGES {
        assert!(
            crate::app::APP_PAGES.contains(old) || *old == crate::pages::PAGE_SETTINGS,
            "{old}"
        );
        assert!(m.ui_uris().contains(new), "{new}");
    }
}

/// 插件包（清单、自带的自动化、技能、文案）照 `kotone plugin validate` 的规矩没有不合格的（照 CS2）。
#[test]
fn the_bundle_is_valid() {
    use kotone_plugin::bundle::{validate_path, Level};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let report = validate_path(dir, &kotone_plugin::Rules { builtin: true }).unwrap();
    let lines: Vec<String> = report
        .sections
        .iter()
        .flat_map(|s| &s.lines)
        .filter(|l| l.level != Level::Ok)
        .map(|l| format!("{:?} {}", l.level, l.text))
        .collect();
    let fails: Vec<&String> = lines.iter().filter(|l| l.starts_with("Fail")).collect();
    assert!(fails.is_empty(), "{lines:#?}");
}

/// 清单写的档位就是照副作用标记（[`crate::tools::SIDE_EFFECTS`]）算出来的：插件用到的几种标记的档位照 Kotone 的标记表
/// （`kotone_core::catalog::effect_of`，插件 8d-2b 起不依赖本体，抄在这里；外壳的内置插件表逐个用真表再查一遍）；只读的没有标记，
/// 别的都有。旧插件表里有的工具，档位和旧插件表算出来的一样（8d-2b 旧那一层删了，以前的档位抄在这里），只有下载识别模型补了
/// `downloads-model`（只读 → 动本机）。
#[test]
fn every_effect_follows_its_side_effects() {
    const TIER: &[(&str, Effect)] = &[
        ("controls-game-client", Effect::Game),
        ("input", Effect::External),
        ("downloads-model", Effect::Local),
        ("speaks-to-teammates", Effect::External),
        ("writes-settings", Effect::Local),
    ];
    let before = |name: &str| match name {
        TOOL_CLIENT | TOOL_IMPORT => Some(Effect::Game),
        TOOL_SHOUT => Some(Effect::External),
        TOOL_AUGMENT_OCR => Some(Effect::Read),
        name if crate::tools::OLD_TOOLS.contains(&name) => Some(Effect::Read),
        _ => None,
    };
    for tool in &manifest().tools {
        let marks = side_effects(&tool.name);
        let tier = marks
            .iter()
            .map(|mark| {
                TIER.iter()
                    .find(|(known, _)| known == mark)
                    .unwrap_or_else(|| panic!("{} 的标记 {mark} 不在表里", tool.name))
                    .1
            })
            .max()
            .unwrap_or(Effect::Read);
        assert_eq!(tier, tool.effect, "{}：标记 {marks:?}", tool.name);
        assert_eq!(
            marks.is_empty(),
            tool.effect == Effect::Read,
            "{} 只读的不标、别的要标",
            tool.name
        );
        if let Some(before) = before(&tool.name) {
            let expected = if tool.name == TOOL_AUGMENT_OCR {
                Effect::Local
            } else {
                before
            };
            assert_eq!(tool.effect, expected, "{} 玩家看到的档位", tool.name);
        }
    }
}

/// 给她的说明（以前清单的 `[agent]`）搬进了技能，三段原样（“聊天框在左下角”那段一个字不改）。8d-2b 旧清单删了，以前的
/// `overview` 和 `rule` 原文抄在这里（旧清单 `src/legacy/plugin-0.1.toml`，标签 `docs-before-reset` 以后的历史里有）。
#[test]
fn the_skill_keeps_the_old_rule() {
    const OVERVIEW: &str = "英雄联盟里查这局玩家的战绩、查任何人的战绩、记对面交的召唤师技能，查英雄的强度、克制、出装和海斗海克斯";
    const RULE: &[&str] = &[
        "- 英雄联盟（读本机的客户端和局内接口，马上返回）：这局的样子、“谁没闪”“对面谁没带闪”用 lol.match；玩家说“对面阿狸闪了”就用 lol.spell 记下（不用问），简短应一声几点好；“查战绩”“对面谁是突破口”用 lol.scout，它只给事实（最近的胜负、连胜连败、这个英雄几局、谁开黑），谁是突破口由你按这些数据判断；挑一两个最值得说的用信息的口吻说（“对面辅助最近五连败、劫最近没玩过”），不下命令，隐藏战绩的提一句，隐藏了身份的人查不到、不用猜是谁；“我最近怎么样”“查一下对面亚索 / 某某#1234 的战绩”用 lol.player；“亚索克制谁”“刀妹出什么”“海斗里这个英雄拿什么海克斯”用 lol.champion，“现在什么英雄强”用 lol.tier，说的时候带一句出处（“掌盟的数据”“OP.GG 的全球数据”）。玩家说“帮我接受对局”“帮我选 / 禁 亚索”“先亮一下亚索”才用 lol.client（操作客户端，玩家没说就不用）。",
        "聊天框在左下角。[队伍] / [Team] / 韩服 [팀] 前缀是队友，[全部] / [All] / 韩服 [전체] 是所有人（包括敌方）；名字后的英雄名在括号里。系统消息（击杀、龙、男爵）没有玩家名前缀。帮忙打字时默认发到队伍频道。",
        "玩家说了“发出去 / 发聊天框”才用 game_chat.send 发（选英雄、房间里也是它：客户端在前台时经客户端的聊天接口发，只有队伍频道）：技能发 lol.spell 返回的 chat 那句，战绩一条一行；“把对面闪现 / 战绩 / 开黑发出去”用 lol.shout（一次调用、措辞固定、不发玩家名）。",
    ];
    let (name, text) = crate::SKILLS[0];
    assert_eq!(name, "lol");
    for line in RULE {
        assert!(text.contains(line), "技能里少了：{line}");
    }
    assert!(text.contains("\n聊天框在左下角。[队伍] / [Team] / 韩服 [팀] 前缀是队友"));
    let description = text
        .lines()
        .find_map(|l| l.strip_prefix("description: "))
        .unwrap();
    assert!(description.contains(OVERVIEW));
}

/// 技能里“自带的自动化”一条一条写着实际的名字（照 CS2），“设置”写着能调的设置、怎么查、太吵时怎么办。
#[test]
fn the_skill_lists_the_bundled_automations_and_settings() {
    let (_, text) = crate::SKILLS[0];
    assert_eq!(crate::AUTOMATIONS.len(), 17);
    for (file, source) in crate::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(source).unwrap();
        assert!(
            text.contains(&format!("“{}”", header.name)),
            "{file}：技能里没写“{}”",
            header.name
        );
    }
    for field in &manifest().settings.as_ref().unwrap().fields {
        assert!(text.contains(&format!("`{}`", field.id)), "{}", field.id);
    }
    for needed in [
        "- **自带的自动化**",
        "- **设置**",
        "`config.search`",
        "`config.set`",
        "不要另抄一份自动化",
    ] {
        assert!(text.contains(needed), "{needed}");
    }
}

/// 清单、自带的自动化里给玩家看的字都有英文（照 CS2）；英文里没有用不到的。
#[test]
fn every_player_facing_text_has_an_english_translation() {
    let en: Map<String, Value> = serde_json::from_str(crate::MESSAGES[0].1).unwrap();
    let m = manifest();
    let mut wanted: Vec<String> = vec![m.name.clone(), m.description.clone()];
    wanted.extend(m.pages.iter().map(|p| p.title.clone()));
    for card in &m.cards {
        wanted.push(card.title.clone());
        wanted.push(card.description.clone());
    }
    wanted.extend(m.tools.iter().filter_map(|t| t.title.clone()));
    wanted.extend(m.events.iter().map(|e| e.label.clone()));
    for source in &m.sources {
        wanted.push(source.name.clone());
        wanted.push(source.description.clone());
        wanted.push(source.risk.clone());
    }
    for notice in &m.notices {
        wanted.push(notice.title.clone());
        wanted.push(notice.body.clone());
    }
    for field in &m.settings.as_ref().unwrap().fields {
        wanted.push(field.label.clone());
        wanted.push(field.description.clone());
    }
    // 设置里去某一页的入口（`[[settings.pages]]`，第 4 步 8e：操作客户端）
    for page in &m.settings.as_ref().unwrap().pages {
        wanted.push(page.label.clone());
        wanted.push(page.description.clone());
    }
    for resource in &m.resources {
        wanted.extend(resource.label.clone());
        wanted.push(resource.description.clone());
    }
    for (file, text) in crate::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(!header.name.is_empty(), "{file}");
        wanted.push(header.name.clone());
        wanted.push(header.description.clone());
        for param in &header.params {
            wanted.push(param.label.clone());
            wanted.push(param.description.clone());
        }
    }
    wanted.retain(|w| !w.is_empty());
    for text in &wanted {
        assert!(
            en.get(text)
                .and_then(Value::as_str)
                .is_some_and(|t| !t.is_empty()),
            "没有英文：{text}"
        );
    }
    for key in en.keys() {
        assert!(wanted.contains(key), "英文里多了用不到的：{key}");
    }
}

/// 8b 冻结的事件（对局中的、卡片那五条的）逐条过 0.2 清单里这件事的 JSON Schema。
#[test]
fn the_frozen_events_fit_the_schemas() {
    let m = manifest();
    let mut checked = 0;
    for fixture in [
        include_str!("../../tests/fixtures/068-events-8b.json"),
        include_str!("../../tests/fixtures/068-events-8b2.json"),
    ] {
        let frozen: Value = serde_json::from_str(fixture).unwrap();
        for event in frozen["events"].as_array().unwrap() {
            let kind = event["kind"].as_str().unwrap();
            let declared = m
                .events
                .iter()
                .find(|e| e.name == kind)
                .unwrap_or_else(|| panic!("{kind} 没登记"));
            kotone_plugin::json_schema::validate(&declared.schema, &event["data"])
                .unwrap_or_else(|e| panic!("{kind}（{}）：{e}", event["case"]));
            checked += 1;
        }
    }
    assert_eq!(checked, 565 + 26);
}

// ---------------------------------------------------------------- 装在假宿主上

/// 工具都列出来了；页面、卡片照地址插了标记、带 CommunityDragon 的 CSP；插件说没成的给 isError，给她的字照旧。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tools_pages_and_cards_over_the_bridge() {
    let running = Running::start(builtin("pages")).await;
    let fake = &running.fake;
    let listed: Vec<String> = fake
        .tools()
        .await
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    let declared: Vec<String> = manifest().tools.iter().map(|t| t.name.clone()).collect();
    assert_eq!(listed, declared);
    for uri in manifest().ui_uris() {
        let resource = fake.read_resource(uri).await.unwrap();
        let page = crate::app::bundle_page(uri).unwrap();
        assert!(
            resource
                .text
                .contains(&format!("<meta name=\"kotone:page\" content=\"{page}\">")),
            "{uri}"
        );
        assert_eq!(
            resource
                .meta
                .as_ref()
                .and_then(|m| m.pointer("/ui/csp/resourceDomains/0")),
            Some(&json!(crate::app::CDRAGON)),
            "{uri}"
        );
    }
    // 不在对局里：一键喊话要喊的几行没成（isError），原因照旧
    let result = fake
        .call_tool(TOOL_SHOUT_TEXT, json!({"what": "records", "side": "enemy"}))
        .await
        .unwrap();
    assert!(result.is_error);
    assert_eq!(result.text, "现在不在英雄联盟的对局里：这次没发");
    // 数据开关“用网上的统计”关着：结构化结果原样，给她的字是它的 JSON（和以前宿主给她的一样）
    let result = fake
        .call_tool(TOOL_TIER, json!({"mode": "rift", "lane": "中"}))
        .await
        .unwrap();
    assert!(!result.is_error, "{}", result.text);
    let text: Value = serde_json::from_str(&result.text).unwrap();
    assert!(text.is_object(), "{}", result.text);
    assert!(fake.refused().is_empty(), "{:?}", fake.refused());
}

/// 选人阶段、房间里经客户端发聊天（方法 `lol.chat_client` → `lol.chat_send`）：发出去的回 sentLines、频道；期限不够回 timeUp；
/// 数据开关关着回 noChatHere，都没发。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chat_method_sends_through_the_client() {
    let running = Running::start(builtin("chat")).await;
    let (lcu, seen) = serve(false).await;
    crate::watcher::connect_for_test(&running.plugin, PID, lcu);
    let sent = running
        .fake
        .call_method(
            "lol.chat_client",
            json!({"text": "亚索 5/0/2\n劫 0/4/1", "channel": "team", "send": true, "deadlineMs": 2500}),
        )
        .await
        .unwrap();
    assert!(!sent.is_error, "{}", sent.text);
    let structured = sent.structured.unwrap();
    assert_eq!(structured["sentLines"], 2, "{structured}");
    assert_eq!(structured["channel"], "team");
    assert!(structured["channelName"]
        .as_str()
        .is_some_and(|n| !n.is_empty()));
    assert!(structured.get("stopped").is_none());
    let posts = posts(&seen);
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(
        posts[0].0,
        format!("/lol-chat/v1/conversations/{LOBBY_ID}/messages")
    );
    assert_eq!(
        serde_json::from_str::<Value>(&posts[0].1).unwrap(),
        json!({"body": "亚索 5/0/2\n劫 0/4/1", "type": "chat"})
    );
    // 期限不够：没开始发
    let late = running
        .fake
        .call_method("lol.chat_client", json!({"text": "gg", "deadlineMs": 50}))
        .await
        .unwrap();
    let late = late.structured.unwrap();
    assert_eq!(late["sentLines"], 0);
    assert_eq!(late["stopped"]["code"], "timeUp");
    // “在客户端里发聊天”关着
    running.chat.store(false, Ordering::SeqCst);
    let off = running
        .fake
        .call_method("lol.chat_client", json!({"text": "gg"}))
        .await
        .unwrap();
    let off = off.structured.unwrap();
    assert_eq!(off["sentLines"], 0);
    assert_eq!(off["stopped"]["code"], "noChatHere");
    assert!(off["stopped"]["message"]
        .as_str()
        .unwrap()
        .contains("在客户端里发聊天"));
    assert_eq!(posts_len(&seen), 1, "后两次都没发");
}

fn posts_len(seen: &Seen) -> usize {
    posts(seen).len()
}

/// 第 4 步 8d-2b：选人阶段“喊战绩”（一边五个人、一人一行）经方法 `lol.chat_client` 发。入口给的期限是 3 秒（8c 的 `deadlineMs`），
/// 而且 `game_chat.send` 这个入口整段拿着输入锁，宿主到 3 秒就收回（ADR 065 的硬上限，回“插件方法超时”）——以前旧插件表的发法
/// 给 8 秒，现在写多大的 `deadlineMs` 都只有 3 秒。五行一次发（一个请求），整个过程是三次读（阶段、房间、会话）和一次发：
/// 本机客户端（这里假的不等）几十毫秒发完；每个请求要 0.5 秒的慢客户端（一共约 2 秒）3 秒里也发得完；每个请求要 0.9 秒的
/// （一共约 3.6 秒，以前 8 秒里发得完）现在发不完：插件到期限停下回 timeUp、没发，或者宿主先到 3 秒收回（不重发）；每个请求要
/// 2 秒的第一次读就到了读的上限，回 clientUnavailable、没发（8d-2b 审查加的点）。量出来的时间写进报告（`--nocapture` 看得到）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn champ_select_records_fit_in_three_seconds() {
    let records = [
        "亚索 黄金 II 近 20 局 12 胜 8 负 KDA 3.1",
        "劫 白银 I 近 20 局 9 胜 11 负 KDA 2.4",
        "阿狸 铂金 IV 近 20 局 11 胜 9 负 KDA 3.6",
        "盲僧 黄金 I 近 20 局 10 胜 10 负 KDA 2.9 三连胜",
        "锤石 白银 II 近 20 局 8 胜 12 负 KDA 2.2 两连败",
    ];
    let mut measured = Vec::new();
    // （每个请求等多久，deadlineMs，发得完没有，没发完时插件说的原因）
    for (delay_ms, deadline_ms, sent, stopped) in [
        (0, 3000, true, ""),
        (500, 3000, true, ""),
        (900, 3000, false, "timeUp"),
        (900, 8000, false, "timeUp"),
        // 8d-2b 审查加的一个点：每个请求 2 秒的（很慢的客户端）：第一次读就到了读的上限（2 秒），说客户端没回话、没发
        (2000, 3000, false, "clientUnavailable"),
    ] {
        let running = Running::start(builtin(&format!("chat-time-{delay_ms}-{deadline_ms}"))).await;
        let (lcu, seen) = serve_with(FakeClient {
            delay: Duration::from_millis(delay_ms),
            ..FakeClient::default()
        })
        .await;
        crate::watcher::connect_for_test(&running.plugin, PID, lcu);
        let started = std::time::Instant::now();
        let result = running
            .fake
            .call_method(
                "lol.chat_client",
                json!({"lines": records, "text": records.join("
"), "channel": "team", "send": true, "deadlineMs": deadline_ms}),
            )
            .await;
        let took = started.elapsed();
        let outcome = match &result {
            Ok(r) => format!("sentLines {}", r.structured.as_ref().unwrap()["sentLines"]),
            Err(e) => e.clone(),
        };
        measured.push(format!(
            "每个请求 {delay_ms} 毫秒、deadlineMs {deadline_ms}：{} 毫秒，{outcome}",
            took.as_millis()
        ));
        if sent {
            let result = result.unwrap().structured.unwrap();
            assert_eq!(result["sentLines"], 5, "{delay_ms}/{deadline_ms}：{result}");
            assert!(took < Duration::from_millis(3000), "{took:?}");
            let posts = posts(&seen);
            assert_eq!(posts.len(), 1, "五行一次发：{posts:?}");
            assert_eq!(
                serde_json::from_str::<Value>(&posts[0].1).unwrap()["body"],
                records.join(
                    "
"
                )
            );
        } else {
            match result {
                Ok(r) => {
                    let r = r.structured.unwrap();
                    assert_eq!(r["sentLines"], 0, "{r}");
                    assert_eq!(r["stopped"]["code"], stopped, "{r}");
                }
                Err(e) => assert_eq!(e, kotone_plugin::testing::TIMED_OUT),
            }
            assert!(
                took < Duration::from_millis(3600),
                "到 3 秒就停（写了 8 秒也一样）：{took:?}"
            );
        }
    }
    eprintln!(
        "选人阶段喊战绩（五行）：
{}",
        measured.join(
            "
"
        )
    );
}

/// 客户端迟迟不回：到期限就停（可能已经发出去了，不重发），回 sentLines 0 和停在哪。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chat_method_stops_at_the_deadline() {
    let running = Running::start(builtin("chat-hang")).await;
    let (lcu, seen) = serve(true).await;
    crate::watcher::connect_for_test(&running.plugin, PID, lcu);
    let started = std::time::Instant::now();
    let result = running
        .fake
        .call_method(
            "lol.chat_client",
            json!({"text": "gg", "lines": ["gg"], "deadlineMs": 1200}),
        )
        .await
        .unwrap();
    assert!(!result.is_error, "{}", result.text);
    let result = result.structured.unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(2500),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(result["sentLines"], 0, "{result}");
    assert!(result["stopped"]["code"].is_string(), "{result}");
    assert_eq!(posts_len(&seen), 1);
}

/// 页面素材经桥给：本机客户端有的图（素材层先问客户端），类型照扩展名、内容查过。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn assets_come_through_the_bridge() {
    use base64::Engine;
    let running = Running::start(builtin("assets")).await;
    let (lcu, _seen) = serve(false).await;
    crate::watcher::connect_for_test(&running.plugin, PID, lcu);
    let asset = running
        .fake
        .read_asset("lol-game-data/assets/v1/champion-icons/1.png")
        .await
        .unwrap();
    assert_eq!(asset.mime_type, "image/png");
    assert_eq!(
        asset.bytes,
        base64::engine::general_purpose::STANDARD
            .decode(PNG)
            .unwrap()
    );
}

/// 旧插件表存的设置（第 0 版）：宿主不从第 0 版迁（`kotone_plugin::host::settings`，没存过和旧插件表存的分不开），外壳 8d-2b
/// 启动时照 [`crate::upgrade::upgrade`] 迁成第 1 版、把偏好写进数据目录（这里照它做一遍）；插件桥上的插件读到的和以前一样
/// （camelCase 的那一份）；改设置、换数据来源、改操作客户端的偏好都记到对的地方。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_settings_migrate_and_land_in_the_right_places() {
    let dirs = temp_dirs("settings");
    let data = PathBuf::from(&dirs.data);
    let mut old = json!({
        "watchAugments": false,
        "sourceFor": {"rift": "qq101"},
        "augmentOcrDeclined": true,
        "autoAccept": true,
        "acceptDelaySeconds": 30,
        "pick": {"enabled": true, "champions": [157], "lockIn": false, "delaySeconds": 5}
    });
    // 外壳启动时（8d-2b）
    let mut version = 0;
    crate::upgrade::upgrade(&data, &mut version, old.as_object_mut().unwrap()).unwrap();
    let running = Running::start(Fake {
        builtin: true,
        dirs: Some(dirs),
        settings: old.as_object().unwrap().clone(),
        settings_version: version,
        ..Fake::default()
    })
    .await;
    let fake = &running.fake;
    let (stored, version) = fake.stored_settings();
    assert_eq!(version, 1);
    assert_eq!(Value::Object(stored), json!({"watch_augments": false}));
    assert_eq!(
        Value::Object(crate::upgrade::read_object(&data.join(PREFS_FILE))),
        json!({"sourceFor": {"rift": "qq101"}, "augment_ocr_declined": true})
    );
    let host = running.host().await;
    let seen = host.settings();
    assert_eq!(seen["watchAugments"], false);
    assert_eq!(seen["sourceFor"], json!({"rift": "qq101"}));
    assert_eq!(seen["augmentOcrDeclined"], true);
    assert_eq!(seen["autoAccept"], true);
    // 操作客户端的偏好：读的时候照规矩限秒数
    let control = fake.call_tool(TOOL_CONTROL_GET, json!({})).await.unwrap();
    let control = control.structured.unwrap();
    assert_eq!(control["autoAccept"], true);
    assert_eq!(control["acceptDelaySeconds"], 8);
    assert_eq!(control["pick"]["champions"], json!([157]));
    // 8d-3：页面照两个数据开关显示（这里“操作客户端”“读客户端数据”都开着）；开关不存进 control.json
    assert_eq!(
        (&control["controlOn"], &control["clientOn"]),
        (&json!(true), &json!(true))
    );
    let set = fake
        .call_tool(
            TOOL_CONTROL_SET,
            json!({"ban": {"enabled": true, "champions": [238], "lockIn": true, "delaySeconds": 99}}),
        )
        .await
        .unwrap();
    assert!(!set.is_error, "{}", set.text);
    let set = set.structured.unwrap();
    assert_eq!(set["ban"]["delaySeconds"], 20);
    assert_eq!(set["pick"]["champions"], json!([157]), "没写的照旧");
    assert_eq!(
        Value::Object(crate::upgrade::read_object(&data.join(CONTROL_FILE)))["ban"]["champions"],
        json!([238])
    );
    let bad = fake.call_tool(TOOL_CONTROL_SET, json!({"bogus": 1})).await;
    assert!(bad.map_or(true, |r| r.is_error), "不认得的偏好");
    // 页面上换数据来源：记进 prefs.json
    let source = fake
        .call_tool(TOOL_SOURCE, json!({"kind": "rift", "source": "opgg"}))
        .await
        .unwrap();
    let said: Value = serde_json::from_str(&source.text).unwrap();
    assert_eq!(said["status"], "ok", "{}", source.text);
    assert_eq!(
        Value::Object(crate::upgrade::read_object(&data.join(PREFS_FILE)))["sourceFor"],
        json!({"rift": "opgg"})
    );
    // “三选一时看画面”只由玩家在 Kotone 里改（插件代码不写它）；不认得的也不写
    assert!(host
        .update_settings(json!({"watchAugments": true}))
        .is_err());
    assert!(host.update_settings(json!({"bogus": 1})).is_err());
    assert_eq!(fake.stored_settings().0["watch_augments"], false);
    // 玩家在 Kotone 里改：插件收到通知重新读
    let mut values = Map::new();
    values.insert("watch_augments".into(), json!(true));
    fake.set_settings(values, Default::default()).await;
    for _ in 0..100 {
        if host.settings()["watchAugments"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(host.settings()["watchAugments"], true);
}

/// 事件按报的先后一件一件发，带游戏、游戏时间，不带对局 id，数据原样（用 8b 冻结的那一份；一秒最多 20 件，取前 20 件）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_keep_their_order_and_shape() {
    let running = Running::start(builtin("events")).await;
    let host = running.host().await;
    let mut frozen: Vec<Value> = Vec::new();
    for fixture in [
        include_str!("../../tests/fixtures/068-events-8b.json"),
        include_str!("../../tests/fixtures/068-events-8b2.json"),
    ] {
        let value: Value = serde_json::from_str(fixture).unwrap();
        frozen.extend(value["events"].as_array().unwrap().iter().take(10).cloned());
    }
    for event in &frozen {
        let kind = event["kind"].as_str().unwrap();
        host.game_event(
            "lol",
            kind,
            crate::SOURCE_CLIENT,
            event["data"].as_object().unwrap().clone(),
            event["at"].as_f64(),
        );
    }
    for _ in 0..200 {
        if running.fake.events().len() >= frozen.len() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let emitted = running.fake.events();
    assert!(
        running.fake.refused().is_empty(),
        "{:?}",
        running.fake.refused()
    );
    assert_eq!(emitted.len(), frozen.len());
    for (got, want) in emitted.iter().zip(&frozen) {
        assert_eq!(got.event, want["kind"].as_str().unwrap());
        assert_eq!(got.data, want["data"]);
        assert_eq!(got.game.as_deref(), Some("lol"));
        assert_eq!(got.match_id, None);
        assert_eq!(got.game_time, want["at"].as_f64());
    }
}

/// 下载本地文字识别模型（8c 的交接）：别的模型在下载、Kotone 不让、没下成都说清楚；下好了本地识别就能用了。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloading_the_ocr_model_says_why_it_failed() {
    let busy = Running::start(Fake {
        model_download_busy: true,
        ..builtin("ocr-busy")
    })
    .await;
    let err = busy.host().await.download_local_ocr().await.unwrap_err();
    assert!(err.contains("别的模型正在下载"), "{err}");
    let denied = Running::start(Fake {
        read_denied: Some("权限表里关了".into()),
        ..builtin("ocr-denied")
    })
    .await;
    let err = denied.host().await.download_local_ocr().await.unwrap_err();
    assert!(
        err.starts_with("Kotone 不让下载") && err.contains("权限表里关了"),
        "{err}"
    );
    let failed = Running::start(builtin("ocr-failed")).await;
    let err = failed.host().await.download_local_ocr().await.unwrap_err();
    assert!(err.contains("假宿主不下载文字识别模型"), "{err}");
    let ok = Running::start(Fake {
        local_ocr_download: Ok(()),
        ..builtin("ocr-ok")
    })
    .await;
    let host = ok.host().await;
    host.download_local_ocr().await.unwrap();
    assert!(
        matches!(host.local_ocr(), LocalOcr::Ready { .. }),
        "{:?}",
        host.local_ocr()
    );
    assert_eq!(ok.fake.ocr_downloads(), 1);
}

/// 一键喊话经发话入口发：一行都没发出去的算没成（原因照回执），发出去了的原样交回。
#[test]
fn chat_receipts_turn_into_results() {
    assert_eq!(
        receipt_result(json!({"ok": false, "sentLines": 0, "reason": "游戏不在前台"})),
        Err("游戏不在前台".to_string())
    );
    assert_eq!(
        receipt_result(json!({"ok": false})),
        Err("没发出去".to_string())
    );
    let partly = json!({"ok": false, "sentLines": 1, "lines": 2, "reason": "第二行没发"});
    assert_eq!(receipt_result(partly.clone()), Ok(partly));
    let sent = json!({"ok": true, "sentLines": 2, "lines": 2});
    assert_eq!(receipt_result(sent.clone()), Ok(sent));
}

/// 等到 `done` 成立（最多 `within`）。
async fn wait_until(within: Duration, done: impl Fn() -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < within {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    done()
}

fn png_gets(seen: &Seen, path: &str) -> usize {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(m, p, _)| m == "GET" && p.ends_with(path))
        .count()
}

/// 取图慢过等的时限：这一次先回没有，后台接着取完、写进缓存；之后再要时从缓存拿（不再问客户端）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_asset_lands_in_the_cache() {
    use base64::Engine;
    let (lcu, seen) = serve_with(FakeClient {
        png_delay: Duration::from_millis(800),
        ..FakeClient::default()
    })
    .await;
    let running = Running::start_with(
        builtin("slow-asset"),
        Setup {
            connected: Some(lcu),
            asset_wait: Duration::from_millis(150),
            ..Setup::default()
        },
    )
    .await;
    let path = "lol-game-data/assets/v1/champion-icons/2.png";
    assert!(
        running.fake.read_asset(path).await.is_err(),
        "等不及先回没有"
    );
    assert!(
        wait_until(Duration::from_secs(5), || png_gets(&seen, "/2.png") == 1).await,
        "后台接着取"
    );
    let mut asset = None;
    for _ in 0..50 {
        if let Ok(got) = running.fake.read_asset(path).await {
            asset = Some(got);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let asset = asset.expect("取完以后从缓存拿得到");
    assert_eq!(
        asset.bytes,
        base64::engine::general_purpose::STANDARD
            .decode(PNG)
            .unwrap()
    );
    assert_eq!(png_gets(&seen, "/2.png"), 1, "从缓存拿，不再问客户端");
}

/// 改一次偏好（在自己的线程里）。
type Change = Box<dyn FnOnce(&BridgeHost) + Send>;

/// prefs.json / control.json：同时改的几次谁的都不丢；一开始就解析不了的文件改名成 .bad 留着，之后写新的也不覆盖它。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preference_files_keep_every_change_and_never_overwrite_a_broken_one() {
    let fake = builtin("files");
    let data = PathBuf::from(&fake.dirs.as_ref().unwrap().data);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join(CONTROL_FILE), "{broken").unwrap();
    let running = Running::start(fake).await;
    let host = running.host().await;
    assert_eq!(
        std::fs::read_to_string(data.join("control.json.bad")).unwrap(),
        "{broken"
    );
    assert_eq!(host.control_prefs()["autoAccept"], false, "坏文件当没有");
    for round in 0..5 {
        let mut threads = Vec::new();
        let changes: Vec<Change> = vec![
            Box::new(|h| {
                h.set_control_prefs(&json!({"autoAccept": true})).unwrap();
            }),
            Box::new(move |h| {
                h.set_control_prefs(&json!({"acceptDelaySeconds": round}))
                    .unwrap();
            }),
            Box::new(|h| {
                h.set_control_prefs(&json!({"pick": {"enabled": true, "champions": [157], "lockIn": false, "delaySeconds": 3}}))
                    .unwrap();
            }),
            Box::new(|h| {
                h.update_settings(json!({"sourceFor": {"rift": "opgg"}}))
                    .unwrap()
            }),
            Box::new(|h| {
                h.update_settings(json!({"augmentOcrDeclined": true}))
                    .unwrap()
            }),
            Box::new(|h| {
                h.update_settings(json!({"ban": {"enabled": true, "champions": [238], "lockIn": true, "delaySeconds": 0}})).unwrap()
            }),
        ];
        for change in changes {
            let host = host.clone();
            threads.push(std::thread::spawn(move || change(&host)));
        }
        for thread in threads {
            thread.join().unwrap();
        }
        let control = crate::upgrade::read_object(&data.join(CONTROL_FILE));
        assert_eq!(control["autoAccept"], true, "第 {round} 轮");
        assert_eq!(control["acceptDelaySeconds"], round);
        assert_eq!(control["pick"]["champions"], json!([157]));
        assert_eq!(control["ban"]["champions"], json!([238]));
        let prefs = crate::upgrade::read_object(&data.join(PREFS_FILE));
        assert_eq!(
            Value::Object(prefs),
            json!({"sourceFor": {"rift": "opgg"}, "augment_ocr_declined": true})
        );
        assert_eq!(host.settings()["sourceFor"], json!({"rift": "opgg"}));
        assert_eq!(host.control_prefs()["acceptDelaySeconds"], round);
        // 下一轮从头来
        for file in [CONTROL_FILE, PREFS_FILE] {
            std::fs::remove_file(data.join(file)).unwrap();
        }
    }
    assert_eq!(
        std::fs::read_to_string(data.join("control.json.bad")).unwrap(),
        "{broken",
        "坏文件一直留着"
    );
    let leftovers: Vec<String> = std::fs::read_dir(&data)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

/// 数据开关照清单的默认值时“操作客户端”关着：偏好里写了自动接受，后台照样不接受对局；开关开着时才接受（同一个假客户端）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_control_is_off_by_default() {
    let defaults = default_switch();
    assert!(!defaults(crate::SOURCE_CONTROL), "操作客户端默认关");
    assert!(defaults(crate::SOURCE_CLIENT) && defaults(crate::SOURCE_CHAT));
    for control_on in [false, true] {
        let (lcu, seen) = serve_with(FakeClient {
            phase: "ReadyCheck",
            ..FakeClient::default()
        })
        .await;
        let fake = builtin(if control_on {
            "control-on"
        } else {
            "control-off"
        });
        let data = PathBuf::from(&fake.dirs.as_ref().unwrap().data);
        let mut prefs = Map::new();
        prefs.insert("autoAccept".into(), json!(true));
        prefs.insert("acceptDelaySeconds".into(), json!(0));
        crate::upgrade::write_object(&data.join(CONTROL_FILE), &prefs).unwrap();
        // 照默认值，只是不连网上的统计（测试不连网）
        let defaults = default_switch();
        let switch: Switch = Arc::new(move |source: &str| match source {
            crate::SOURCE_STATS | crate::SOURCE_OPGG => false,
            crate::SOURCE_CONTROL => control_on,
            other => defaults(other),
        });
        let running = Running::start_with(
            fake,
            Setup {
                switch: Some(switch),
                connected: Some(lcu),
                ..Setup::default()
            },
        )
        .await;
        // 页面（8d-3 的 ui://lol/control）照 lol.control_get 里的开关显示关着
        let got = running
            .fake
            .call_tool(TOOL_CONTROL_GET, json!({}))
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(got["controlOn"], control_on);
        assert_eq!(got["autoAccept"], true);
        let accepted = || {
            posts(&seen)
                .iter()
                .any(|(p, _)| p == "/lol-matchmaking/v1/ready-check/accept")
        };
        let phase_read = || {
            seen.lock()
                .unwrap()
                .iter()
                .any(|(_, p, _)| p == "/lol-gameflow/v1/gameflow-phase")
        };
        assert!(
            wait_until(Duration::from_secs(5), phase_read).await,
            "后台在看客户端"
        );
        if control_on {
            assert!(
                wait_until(Duration::from_secs(5), accepted).await,
                "开着时接受"
            );
        } else {
            tokio::time::sleep(Duration::from_millis(800)).await;
            assert!(!accepted(), "默认关着：不接受");
        }
    }
}

/// 读不到客户端时报“读客户端数据”不可用、带原因：客户端没开、读不到连接信息；读到了报回可用。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_source_says_why_it_is_unavailable() {
    let status = |running: &Running| running.fake.sources().get(crate::SOURCE_CLIENT).cloned();
    let unavailable = |reason: &str| Some((false, Some(reason.to_string())));
    // 客户端没开；开了、连上了以后（下一轮）报回可用
    let closed = Running::start_with(
        builtin("source-closed"),
        Setup {
            running: false,
            ..Setup::default()
        },
    )
    .await;
    let want = unavailable(crate::watcher::CLIENT_NOT_RUNNING);
    assert!(
        wait_until(Duration::from_secs(3), || status(&closed) == want).await,
        "{:?}",
        status(&closed)
    );
    let (lcu, _seen) = serve(false).await;
    crate::watcher::connect_for_test(&closed.plugin, PID, lcu);
    closed.client_running.store(true, Ordering::SeqCst);
    assert!(
        wait_until(Duration::from_secs(8), || status(&closed)
            == Some((true, None)))
        .await,
        "{:?}",
        status(&closed)
    );
    // 开着，读不到命令行里的连接信息
    let no_auth = Running::start(builtin("source-no-auth")).await;
    let want = unavailable(crate::watcher::CLIENT_NO_AUTH);
    assert!(
        wait_until(Duration::from_secs(3), || status(&no_auth) == want).await,
        "{:?}",
        status(&no_auth)
    );
    // 连着的本机接口不回话
    let dead = Lcu::with_base("http://127.0.0.1:9", TOKEN);
    let unreachable = Running::start_with(
        builtin("source-unreachable"),
        Setup {
            connected: Some(dead),
            ..Setup::default()
        },
    )
    .await;
    assert!(
        wait_until(Duration::from_secs(8), || status(&unreachable)
            .and_then(|(ok, reason)| (!ok).then_some(reason?))
            .is_some_and(|r| r.starts_with(crate::watcher::CLIENT_NO_REPLY)))
        .await,
        "{:?}",
        status(&unreachable)
    );
}

/// 状态表经插件桥（ADR 075，第 4 步 8d-3）：对局中每秒整块写一份 `lol`（宿主照清单 `[state]` 的 Schema 收下）；客户端关了，
/// 插件先报“读客户端数据”不可用、宿主清空，之后不再写（不在清空以后写回旧的）。本机的假客户端和假局内接口。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_state_table_goes_through_the_bridge_and_is_cleared_with_the_client() {
    let client = crate::testing::serve(Arc::new(|path: &str| {
        (path == crate::client::http::paths::PHASE).then(|| json!("InProgress"))
    }))
    .await;
    let live = crate::testing::serve(Arc::new(|path: &str| {
        (path == "/liveclientdata/allgamedata").then(|| {
            let mut raw = crate::client::live::tests::sample_json();
            raw["activePlayer"]["currentGold"] = json!(3050.5);
            raw
        })
    }))
    .await;
    let running = Running::start_with(
        builtin("state-table"),
        Setup {
            connected: Some(Lcu::with_base(&client, TOKEN)),
            live: Some(crate::client::Live::with_base(&live).unwrap()),
            ..Setup::default()
        },
    )
    .await;
    let state = || running.fake.state();
    assert!(
        wait_until(Duration::from_secs(5), || state()
            .is_some_and(|s| s["phase"] == "in_match"))
        .await,
        "{:?}",
        state()
    );
    let written = state().unwrap();
    assert_eq!(written["me"]["gold"], 3050);
    assert_eq!(written["game_time"], 754);
    // 客户端关了：报不可用、宿主清空；之后不再写
    running.client_running.store(false, Ordering::SeqCst);
    assert!(
        wait_until(Duration::from_secs(5), || running
            .fake
            .sources()
            .get(crate::SOURCE_CLIENT)
            .is_some_and(|(ok, _)| !ok))
        .await
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(state(), None, "清空以后没有写回旧的");
}

/// 第 4 步 8d-3 审查（b）：读不到阶段（连着两轮）报不可用、宿主清空；重连以后阶段一直读不到、原因和上次一样（插件桥“变了才报”
/// 不再报，宿主不再清空）——状态表也一直是空的：这次连接没读到过阶段就不写（以前刚连上就写一份 `{"phase":"menu"}`，一直留着）。
/// 本机的假客户端、假局内接口；状态表手动走拍。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconnect_whose_phase_never_reads_leaves_the_table_empty() {
    let fail = Arc::new(AtomicBool::new(false));
    let failing = fail.clone();
    let client = crate::testing::serve(Arc::new(move |path: &str| {
        (path == crate::client::http::paths::PHASE && !failing.load(Ordering::SeqCst))
            .then(|| json!("InProgress"))
    }))
    .await;
    // 局内接口和客户端一起断（对局中局内接口还通的不报不可用，审查 5）
    let gone = fail.clone();
    let live = crate::testing::serve(Arc::new(move |path: &str| {
        (path == "/liveclientdata/allgamedata" && !gone.load(Ordering::SeqCst))
            .then(crate::client::live::tests::sample_json)
    }))
    .await;
    let running = Running::start_with(
        builtin("state-reconnect"),
        Setup {
            connected: Some(Lcu::with_base(&client, TOKEN)),
            live: Some(crate::client::Live::with_base(&live).unwrap()),
            manual_ticks: true,
            ..Setup::default()
        },
    )
    .await;
    let ticks = running.ticks.as_ref().unwrap();
    let state = || running.fake.state();
    let status = || running.fake.sources().get(crate::SOURCE_CLIENT).cloned();
    // 对局中写一份
    assert!(
        wait_until(Duration::from_secs(5), || {
            ticks.tick();
            state().is_some_and(|s| s["phase"] == "in_match")
        })
        .await,
        "{:?}",
        state()
    );
    // 阶段读不到了，局内接口也不通
    fail.store(true, Ordering::SeqCst);
    assert!(
        wait_until(Duration::from_secs(10), || status()
            .is_some_and(|(ok, _)| !ok))
        .await,
        "{:?}",
        status()
    );
    let (_, reason) = status().unwrap();
    assert!(state().is_none(), "报了不可用，宿主清空：{:?}", state());

    // 重连（和 `ensure_client` 一样从头记），阶段一直读不到、原因一样
    crate::watcher::connect_for_test(&running.plugin, PID, Lcu::with_base(&client, TOKEN));
    for _ in 0..3 {
        ticks.tick();
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(state().is_none(), "没读到阶段不写：{:?}", state());
    // 连着两轮读不到：又报一次同样的“不可用”，插件桥“变了才报”不发，宿主不清空——表照样是空的
    assert!(
        wait_until(Duration::from_secs(10), || crate::watcher::phase_failures(
            &running.plugin
        ) >= 2)
        .await
    );
    assert_eq!(status(), Some((false, reason)), "原因一样");
    ticks.tick();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(state().is_none(), "表一直是空的：{:?}", state());
}
