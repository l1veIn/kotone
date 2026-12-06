//! 网易云音乐插件（第 4 步 4a）经假宿主调：登录凭据经桥读写（短名 `netease`，从没登录过的不写）、登录过期发事件（同一次过期一个
//! 编号、Kotone 重启以后还是它）、扫码登好了发 `music.logged_in`、她的 `music.player` 一次调用就出声并标“玩家开的”、她出声时压低、
//! “停下”和插件停了停歌、状态表、音量音质存进设置；清单、自带的自动化、卡片、技能、英文都对得上。网易云和播放器是假的（不连网、
//! 不出声），全部用临时目录。

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kotone_plugin::bridge::Dirs;
use kotone_plugin::testing::{Fake, FakeHost};
use kotone_plugin_music as music;
use music::app::Deck as _;
use music::testing::{track, Built, LOGIN};
use music::{Quality, Status};
use serde_json::{json, Map, Value};

fn dirs(root: &Path) -> Dirs {
    let text = |sub: &str| root.join(sub).to_string_lossy().into_owned();
    Dirs {
        data: text("data"),
        cache: text("cache"),
        logs: text("logs"),
    }
}

async fn host_with(built: &Built, valid: bool, root: &Path, fake: Fake) -> FakeHost {
    FakeHost::start_with(
        music::app::server_with(built.build(valid)),
        Fake {
            builtin: true,
            dirs: Some(dirs(root)),
            ..fake
        },
    )
    .await
    .expect("网易云音乐装得上")
}

fn logged_in_before() -> Fake {
    Fake {
        secrets: [("netease".to_string(), LOGIN.to_string())].into(),
        ..Fake::default()
    }
}

/// 等后台（一启动就查账号、写状态）做完。
async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "一直没有：{what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn call(host: &FakeHost, tool: &str, args: Value) -> Value {
    let out = host.call_tool(tool, args).await.unwrap();
    assert!(!out.is_error, "{tool}: {}", out.text);
    out.structured.unwrap()
}

fn state_field(host: &FakeHost, field: &str) -> Value {
    host.state()
        .and_then(|s| s.get(field).cloned())
        .unwrap_or(Value::Null)
}

/// ADR 072：升级以前存的登录凭据（外壳把短名 `netease` 接到以前的条目上）照样能用——插件经桥读到它就算登录了，不用重新登录；
/// 没改过的不往凭据库里写回去。
#[tokio::test]
async fn a_stored_login_is_read_through_the_bridge_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(&built, true, dir.path(), logged_in_before()).await;
    eventually("登录了", || {
        state_field(&host, "loggedIn") == json!(true)
    })
    .await;
    let state = call(&host, music::TOOL_STATE, json!({})).await;
    assert_eq!(state["account"]["nickname"], "琴音");
    assert_eq!(host.secrets()["netease"], LOGIN, "没改过：原样");
    assert!(host.events().is_empty(), "没过期：什么都不发");
}

/// 从没登录过：不往凭据库里写（只在内存里留设备号）；她要放歌时说要登录、不弹窗口、不发过期的事——发一次“要登录”
/// （`music.login_needed`，第 4 步 4b：聊天里那张带登录按钮的卡片，ADR 066），10 分钟以内再要不再发；登好了 `music.logged_in`
/// 带上那一回的编号（卡片原地变成“已登录”）。
#[tokio::test]
async fn never_logged_in_writes_nothing_and_asks_to_log_in() {
    let dir = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(&built, false, dir.path(), Fake::default()).await;
    let out = call(
        &host,
        music::TOOL_PLAYER,
        json!({"action": "play", "query": "晴天"}),
    )
    .await;
    assert_eq!(out["status"], "need_login");
    assert!(out["note"].as_str().unwrap().contains("还没登录"));
    assert!(out["note"].as_str().unwrap().contains("聊天里“要登录”卡片"));
    assert!(host.secrets().is_empty());
    // 4b 以前这里是“什么事都不发”（那时聊天页的登录横条直接看状态）；现在只发“要登录”这一件，不发过期的
    let [needed] = host.events().try_into().unwrap();
    assert_eq!(needed.event, music::EVENT_LOGIN_NEEDED);
    let at = needed.data["neededAt"].as_u64().unwrap();
    assert_eq!(needed.data, json!({"neededAt": at}));
    assert_eq!(built.deck().state().status, Status::Idle);
    assert!(host.player_started().is_empty());
    // 10 分钟以内她再要放歌（红心也要登录）：不再发，还是那一张
    let out = call(&host, music::TOOL_PLAYER, json!({"action": "like"})).await;
    assert_eq!(out["status"], "need_login");
    assert_eq!(host.events().len(), 1, "防抖：不再发");
    // 登好了：music.logged_in 带上那一回的编号
    call(&host, music::TOOL_LOGIN_START, json!({"method": "qr"})).await;
    eventually("登好了", || host.events().len() == 2).await;
    let done = host.events()[1].clone();
    assert_eq!(done.event, music::EVENT_LOGGED_IN);
    assert_eq!(done.data, json!({"nickname": "琴音", "neededAt": at}));
}

/// ADR 043 D11 → 068：以前登录过、网易云说没有账号：发一次 `music.login_expired`（编号记在数据目录里），她要放歌时说过期了；
/// Kotone 重启以后（凭据还是过期的）再发一次还是同一个编号；扫码登好了发 `music.logged_in`（带那一次的编号），凭据经桥存进去，
/// 编号删掉。
#[tokio::test]
async fn an_expired_login_is_one_event_per_expiry_and_logging_in_closes_it() {
    let dir = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(&built, false, dir.path(), logged_in_before()).await;
    eventually("过期的事", || !host.events().is_empty()).await;
    let first = host.events()[0].clone();
    assert_eq!(first.event, music::EVENT_LOGIN_EXPIRED);
    let at = first.data["expiredAt"].as_u64().unwrap();
    eventually("状态表", || {
        state_field(&host, "loginExpired") == json!(true)
    })
    .await;
    assert_eq!(state_field(&host, "loggedIn"), json!(false));

    let out = call(
        &host,
        music::TOOL_PLAYER,
        json!({"action": "play", "from": "daily"}),
    )
    .await;
    assert_eq!(out["status"], "need_login");
    assert!(out["note"].as_str().unwrap().contains("过期"));
    assert_eq!(host.events().len(), 1, "这一次启动里同一次过期只发一次");
    host.close().await;

    // Kotone 重启了，凭据还是过期的：同一个编号
    let built = Built::default();
    let host = host_with(&built, false, dir.path(), logged_in_before()).await;
    eventually("过期的事", || !host.events().is_empty()).await;
    assert_eq!(host.events()[0].data, json!({"expiredAt": at}));

    // 扫码登好了
    call(&host, music::TOOL_LOGIN_START, json!({"method": "qr"})).await;
    eventually("登好了", || host.events().len() == 2).await;
    let done = host.events()[1].clone();
    assert_eq!(done.event, music::EVENT_LOGGED_IN);
    assert_eq!(done.data, json!({"nickname": "琴音", "expiredAt": at}));
    eventually("凭据存进去", || {
        host.secrets().get("netease").map(String::as_str) == Some(LOGIN)
    })
    .await;
    eventually("状态表", || {
        state_field(&host, "loggedIn") == json!(true)
    })
    .await;
    assert_eq!(state_field(&host, "loginExpired"), json!(false));
    assert!(!dir.path().join("data").join(music::login::FILE).exists());
    host.close().await;
}

/// 她的 `music.player`：一次调用就出声（不交给后台），在这一次的结果里声明“玩家开的”（ADR 062：“停下”不停它；宿主照这一次调用的
/// 来历认，假宿主照单收），读状态的不声明；暂停经桥去掉标记；状态表里是核心实时态（带单位）；音量经 `settings.update` 存进设置。
#[tokio::test]
async fn her_play_sounds_at_once_and_is_marked_player_started() {
    let dir = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(&built, true, dir.path(), logged_in_before()).await;
    eventually("登录了", || {
        state_field(&host, "loggedIn") == json!(true)
    })
    .await;
    let result = host
        .call_tool(
            music::TOOL_PLAYER,
            json!({"action": "play", "query": "晴天"}),
        )
        .await
        .unwrap();
    // “玩家开的”在开始放的这一次的结果里声明（宿主照这一次调用的来历认）
    assert_eq!(result.player_started, vec![music::PLAYING]);
    let out = result.structured.unwrap();
    assert_eq!(out["status"], "playing");
    assert_eq!(out["playing"], "晴天 - 周杰伦");
    assert_eq!(built.deck().state().status, Status::Playing);
    assert_eq!(
        host.player_started(),
        [music::PLAYING.to_string()].into(),
        "玩家开的"
    );
    // 读状态（页面每秒一次）不声明
    let read = host.call_tool(music::TOOL_STATE, json!({})).await.unwrap();
    assert!(read.player_started.is_empty());
    eventually("状态表", || state_field(&host, "playing") == json!(true)).await;
    let state = host.state().unwrap();
    assert_eq!(state["status"], "playing");
    assert_eq!(state["track"], "晴天 - 周杰伦");
    assert_eq!(state["source"], "晴天");
    assert_eq!(state["mode"], "loop");
    assert_eq!(state["durationSec"], 269);
    assert_eq!(state["durationMs"], 269_000);
    assert_eq!(state["positionSec"], 0);
    assert_eq!(state["positionMs"], 0);

    call(&host, music::TOOL_PLAYER, json!({"action": "pause"})).await;
    assert!(host.player_started().is_empty(), "暂停：标记去掉");
    eventually("状态表", || {
        state_field(&host, "status") == json!("paused")
    })
    .await;

    call(
        &host,
        music::TOOL_PLAYER,
        json!({"action": "volume", "value": 30}),
    )
    .await;
    let (settings, _) = host.stored_settings();
    assert_eq!(settings["volume"], 30, "音量存进设置");
    eventually("状态表", || state_field(&host, "volume") == json!(30)).await;

    call(
        &host,
        music::TOOL_SET_QUALITY,
        json!({"quality": "lossless"}),
    )
    .await;
    assert_eq!(host.stored_settings().0["quality"], "lossless");
    assert_eq!(
        *built.deck().quality.lock().unwrap(),
        Some(Quality::Lossless)
    );
    host.close().await;
}

/// 她出声时音乐压低（读桥的“伙伴在不在出声”），说完恢复。
#[tokio::test]
async fn music_ducks_while_she_is_audible() {
    let dir = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(&built, true, dir.path(), logged_in_before()).await;
    call(
        &host,
        music::TOOL_PLAYER,
        json!({"action": "play", "query": "晴天"}),
    )
    .await;
    let deck = built.deck();
    assert!(!deck.ducked.load(Ordering::SeqCst));
    host.set_companion_audible(true);
    eventually("压低", || deck.ducked.load(Ordering::SeqCst)).await;
    host.set_companion_audible(false);
    eventually("恢复", || !deck.ducked.load(Ordering::SeqCst)).await;
    host.close().await;
}

/// “停下”通知到插件（宿主只把没标“玩家开的”的通知过来）：歌停掉；插件被停下（连接断了）也停掉。
#[tokio::test]
async fn stop_and_shutdown_stop_the_music() {
    let dir = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(&built, true, dir.path(), logged_in_before()).await;
    call(
        &host,
        music::TOOL_PLAY,
        json!({"tracks": [track("2", "晴天")], "index": 0}),
    )
    .await;
    let deck = built.deck();
    assert_eq!(deck.state().status, Status::Playing);
    host.stop("玩家按了停下").await;
    eventually("停了", || deck.state().status == Status::Idle).await;
    eventually("标记去掉", || host.player_started().is_empty()).await;

    call(&host, music::TOOL_CONTROL, json!({"action": "toggle"})).await;
    let stops = deck.stops.load(Ordering::SeqCst);
    host.close().await;
    eventually("插件停了，歌停掉", || {
        deck.stops.load(Ordering::SeqCst) > stops
    })
    .await;
}

/// 玩家在插件页改了设置：播放器跟着变。
#[tokio::test]
async fn changed_settings_reach_the_player() {
    let dir = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(
        &built,
        true,
        dir.path(),
        Fake {
            settings: json!({"volume": 12, "quality": "standard"})
                .as_object()
                .unwrap()
                .clone(),
            settings_version: 1,
            ..logged_in_before()
        },
    )
    .await;
    call(&host, music::TOOL_STATE, json!({})).await;
    let deck = built.deck();
    assert_eq!(deck.state().volume, 12);
    assert_eq!(*deck.quality.lock().unwrap(), Some(Quality::Standard));
    let mut change = Map::new();
    change.insert("volume".into(), json!(55));
    host.set_settings(change, Default::default()).await;
    eventually("音量跟着变", || deck.state().volume == 55).await;
    host.close().await;
}

/// 新增工具与队列控制：`music.mode`、`music.seek`、`music.lyrics`、以及 `music.control` 的队列播放/删除/清空。
#[tokio::test]
async fn mode_seek_lyrics_and_queue_tools_work_and_update_state() {
    let dir = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(&built, true, dir.path(), logged_in_before()).await;
    eventually("登录了", || {
        state_field(&host, "loggedIn") == json!(true)
    })
    .await;

    // 默认播放模式：loop；支持查询与切换全部 4 种模式
    let cur = call(&host, music::TOOL_MODE, json!({})).await;
    assert_eq!(cur, json!({"mode": "loop", "label": "列表循环"}));
    for (mode, label) in [
        ("single", "单曲循环"),
        ("shuffle", "随机播放"),
        ("order", "顺序播放"),
        ("loop", "列表循环"),
    ] {
        let switched = call(&host, music::TOOL_MODE, json!({"mode": mode})).await;
        assert_eq!(switched, json!({"mode": mode, "label": label}));
        eventually("状态表同步模式", || {
            state_field(&host, "mode") == json!(mode)
        })
        .await;
    }

    // 没在放歌时：seek 报错；lyrics 不传 id 报错，传 id 可查纯音乐
    assert!(
        host.call_tool(music::TOOL_SEEK, json!({"positionSeconds": 10}))
            .await
            .unwrap()
            .is_error
    );
    assert!(
        host.call_tool(music::TOOL_LYRICS, json!({}))
            .await
            .unwrap()
            .is_error
    );
    let inst = call(&host, music::TOOL_LYRICS, json!({"id": "ne:inst"})).await;
    assert_eq!(inst["instrumental"], true);
    assert_eq!(inst["synced"], false);

    // 放两首歌后测 seek（含秒/毫秒/钳位）与 lyrics（默认当前曲）
    call(
        &host,
        music::TOOL_PLAY,
        json!({"tracks": [track("2", "晴天"), track("3", "七里香")], "index": 0}),
    )
    .await;
    let sought = call(&host, music::TOOL_SEEK, json!({"positionSeconds": 45.5})).await;
    assert_eq!(sought["positionMs"], 45_500);
    assert_eq!(sought["durationMs"], 269_000);
    eventually("状态表同步进度", || {
        state_field(&host, "positionMs") == json!(45_500)
    })
    .await;

    let clamped = call(&host, music::TOOL_SEEK, json!({"positionMs": 999_999})).await;
    assert_eq!(clamped["positionMs"], 269_000);

    let lyr = call(&host, music::TOOL_LYRICS, json!({})).await;
    assert_eq!(lyr["songId"], "ne:2");
    assert_eq!(lyr["title"], "晴天");
    assert_eq!(lyr["synced"], true);
    assert_eq!(lyr["instrumental"], false);
    assert_eq!(lyr["lines"].as_array().unwrap().len(), 2);
    assert_eq!(
        lyr["lines"][0]["translation"],
        "Little yellow flower of the story"
    );

    // 队列：切歌、删歌、清空
    call(
        &host,
        music::TOOL_CONTROL,
        json!({"action": "queue_play", "value": 1}),
    )
    .await;
    let q = call(&host, music::TOOL_QUEUE, json!({})).await;
    assert_eq!(q["index"], 1);
    assert_eq!(q["tracks"].as_array().unwrap().len(), 2);

    call(
        &host,
        music::TOOL_CONTROL,
        json!({"action": "queue_remove", "value": 0}),
    )
    .await;
    let q = call(&host, music::TOOL_QUEUE, json!({})).await;
    assert_eq!(q["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(q["index"], 0);

    call(&host, music::TOOL_CONTROL, json!({"action": "queue_clear"})).await;
    let q = call(&host, music::TOOL_QUEUE, json!({})).await;
    assert!(q["tracks"].as_array().unwrap().is_empty());
    assert_eq!(built.deck().state().status, Status::Idle);

    host.close().await;
}

// ---------- 清单、自带的自动化、卡片、技能、英文 ----------

#[test]
fn the_manifest_is_valid_and_the_crate_only_depends_on_the_bridge() {
    use kotone_plugin::manifest::{Activation, ActivationMode, Audience};
    let manifest = kotone_plugin::Manifest::from_toml(music::MANIFEST).unwrap();
    let problems: Vec<_> = manifest
        .validate(&kotone_plugin::Rules { builtin: true })
        .into_iter()
        .filter(|p| p.is_error())
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    let cargo = include_str!("../Cargo.toml");
    for line in cargo
        .lines()
        .filter(|l| l.trim_start().starts_with("kotone"))
    {
        let name = line.trim_start().split(['.', ' ', '=']).next().unwrap();
        assert_eq!(name, "kotone-plugin", "{line}");
    }
    assert_eq!(manifest.id, music::ID);
    assert_eq!(
        manifest.activation,
        Some(Activation::Mode(ActivationMode::Always))
    );
    for public_tool in [
        music::TOOL_PLAYER,
        music::TOOL_MODE,
        music::TOOL_SEEK,
        music::TOOL_LYRICS,
    ] {
        let tool = manifest
            .tools
            .iter()
            .find(|t| t.name == public_tool)
            .unwrap_or_else(|| panic!("缺少工具 {public_tool}"));
        assert_eq!(
            tool.visible_to,
            [
                Audience::Companion,
                Audience::Automation,
                Audience::External,
                Audience::Page
            ],
            "{public_tool} 四出口均可见"
        );
    }
    let page_only: Vec<&str> = manifest
        .tools
        .iter()
        .filter(|t| t.visible_to == [Audience::Page])
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(
        page_only,
        [
            music::TOOL_STATE,
            music::TOOL_LOGIN_START,
            music::TOOL_LOGIN_CANCEL,
            music::TOOL_LOGOUT,
            music::TOOL_SEARCH,
            music::TOOL_HOME,
            music::TOOL_PLAYLIST,
            music::TOOL_PLAY,
            music::TOOL_CONTROL,
            music::TOOL_QUEUE,
            music::TOOL_SET_QUALITY
        ]
    );
    for event in [music::EVENT_LOGIN_EXPIRED, music::EVENT_LOGGED_IN] {
        assert!(!manifest.event(event).unwrap().external, "{event}");
    }
    assert!(manifest.state.is_some());
    let settings = manifest.settings.as_ref().unwrap();
    assert_eq!(settings.version, music::upgrade::SETTINGS_VERSION);
    assert_eq!(
        settings.login.as_ref().map(|l| l.tool.as_str()),
        Some(music::TOOL_LOGIN_START),
        "「重新登录」用插件自己的登录工具"
    );
    let fields: Vec<&str> = settings.fields.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(fields, [music::upgrade::QUALITY, music::upgrade::VOLUME]);
    assert!(settings.fields.iter().all(|f| !f.description.is_empty()));
    assert_eq!(music::OLD_TOOLS, [("music", music::TOOL_PLAYER)]);
    assert_eq!(music::LEGACY_SECRETS, [("netease", "music:netease")]);
}

/// 以前清单 `[agent]` 的那条规矩并进技能的一句说明（插件开着时她的上下文里就有）；工具名是新的。
#[test]
fn the_skill_carries_the_routing_rule_in_its_description() {
    let (name, text) = music::SKILLS[0];
    assert_eq!(name, "music");
    let description = text
        .lines()
        .find_map(|l| l.strip_prefix("description: "))
        .unwrap();
    for must in ["music.player", "马上做", "不交给后台", "need_login", "from"] {
        assert!(description.contains(must), "{must}");
    }
    assert!(!text.contains("用 music 马上做"), "旧工具名");
}

/// 原来那条 login 推送的卡片：自带的“登录过期提醒”（默认开）照 `music.login_expired` / `music.logged_in` 放，key 是这一次过期的
/// 编号——这里只看程序和清单对得上（真的跑程序、比卡片的回放测试在外壳：`apps/desktop/src-tauri/src/automation/music_tests.rs`）。
#[test]
fn the_bundled_automation_is_valid_and_embedded() {
    use kotone_plugin::bundle::{validate_path, Level};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let report = validate_path(dir, &kotone_plugin::Rules { builtin: true }).unwrap();
    let fails: Vec<String> = report
        .sections
        .iter()
        .flat_map(|s| &s.lines)
        .filter(|l| l.level == Level::Fail)
        .map(|l| l.text.clone())
        .collect();
    assert!(fails.is_empty(), "{fails:?}");
    let mut on_disk: Vec<(String, String)> = std::fs::read_dir(dir.join("automations"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "luau"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    on_disk.sort();
    let embedded: Vec<(String, String)> = music::AUTOMATIONS
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    assert_eq!(embedded, on_disk);
    let (_, text) = music::AUTOMATIONS[0];
    let header = kotone_plugin::bundle::parse_automation(text).unwrap();
    assert!(header.default_enabled, "和以前的推送一样默认开");
    assert!(text.contains(music::LOGIN_CARD));
    assert!(text.contains(music::EVENT_LOGIN_EXPIRED) && text.contains(music::EVENT_LOGGED_IN));
}

/// 清单、自带的自动化、音乐页、小播放条、卡片里给玩家看的字都有英文；英文里没有用不到的条目（第 4 步 4b：页面搬进插件，只有
/// `messages/en.json` 一份，中文原文就是键）。
#[test]
fn every_player_facing_text_has_an_english_translation() {
    let en: Map<String, Value> = serde_json::from_str(include_str!("../messages/en.json")).unwrap();
    let mut wanted: Vec<String> = Vec::new();
    for app in [music::HOME_APP, music::MINI_APP, music::LOGIN_APP] {
        let mut found = 0;
        for (at, _) in app.match_indices("t(\"") {
            let before = app[..at].chars().last();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let rest = &app[at + 2..];
            let literal: String = serde_json::Deserializer::from_str(rest)
                .into_iter::<String>()
                .next()
                .unwrap()
                .unwrap();
            wanted.push(literal);
            found += 1;
        }
        assert!(found >= 6, "页面里认出的字太少：{found}");
    }
    assert!(wanted.len() > 80, "页面里认出的字太少：{}", wanted.len());
    let manifest = kotone_plugin::Manifest::from_toml(music::MANIFEST).unwrap();
    wanted.push(manifest.name.clone());
    wanted.push(manifest.description.clone());
    wanted.extend(manifest.tools.iter().filter_map(|t| t.title.clone()));
    wanted.extend(manifest.events.iter().map(|e| e.label.clone()));
    wanted.extend(manifest.pages.iter().map(|p| p.title.clone()));
    for card in &manifest.cards {
        wanted.push(card.title.clone());
        wanted.push(card.description.clone());
    }
    for resource in &manifest.resources {
        wanted.push(resource.description.clone());
    }
    for notice in &manifest.notices {
        wanted.push(notice.title.clone());
        wanted.push(notice.body.clone());
    }
    for (file, text) in music::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(!header.name.is_empty(), "{file}");
        wanted.push(header.name.clone());
        wanted.push(header.description.clone());
        for param in &header.params {
            wanted.push(param.label.clone());
            wanted.push(param.description.clone());
        }
    }
    for field in &manifest.settings.unwrap().fields {
        wanted.push(field.label.clone());
        wanted.push(field.description.clone());
    }
    wanted.retain(|w| !w.is_empty());
    let missing: Vec<&String> = wanted.iter().filter(|w| !en.contains_key(*w)).collect();
    assert!(missing.is_empty(), "没有英文：{missing:?}");
    let unused: Vec<&String> = en.keys().filter(|k| !wanted.contains(k)).collect();
    assert!(unused.is_empty(), "用不到的英文：{unused:?}");
}

/// 送音乐页、小播放条、卡片的 HTML：翻译嵌进 `MESSAGES`，其余一字不改；音乐页是清单里的页面、小播放条是清单的 `[sidebar]`、卡片
/// 是清单里的卡片；旧地址（4b 以前外壳里的音乐页、4a 以前推送的登录卡片）指到它们；页面调的工具都给页面、都是这个插件的；
/// 卡片的“登录网易云音乐”调插件自己的登录工具，不调地基的入口；插件页的“重新登录”（`[settings.login]`）调同一个工具、打开音乐页。
#[test]
fn the_pages_carry_their_translations_and_use_the_plugin_tools() {
    for (app, key, english) in [
        (
            music::LOGIN_APP,
            "登录网易云音乐",
            "Log in to NetEase Cloud Music",
        ),
        (music::HOME_APP, "每日推荐", "Daily picks"),
        (music::MINI_APP, "下一首", "Next"),
    ] {
        let html = music::app_html(app);
        assert_eq!(app.matches(music::MESSAGES_SLOT).count(), 1);
        assert!(!html.contains(music::MESSAGES_SLOT));
        let start = html.find("var MESSAGES = ").unwrap() + "var MESSAGES = ".len();
        let end = start
            + html[start..]
                .find(";\n")
                .or_else(|| html[start..].find(";\r\n"))
                .unwrap();
        let embedded: Value = serde_json::from_str(&html[start..end]).unwrap();
        assert_eq!(embedded["en"][key], english);
        assert!(!html[start..end].contains("</"));
        let (before, after) = app.split_once(music::MESSAGES_SLOT).unwrap();
        assert!(html.starts_with(before) && html.ends_with(after));
    }
    let manifest = kotone_plugin::Manifest::from_toml(music::MANIFEST).unwrap();
    let cards: Vec<&str> = manifest.cards.iter().map(|c| c.uri.as_str()).collect();
    assert_eq!(cards, [music::LOGIN_CARD]);
    let pages: Vec<&str> = manifest.pages.iter().map(|p| p.uri.as_str()).collect();
    assert_eq!(pages, [music::HOME_PAGE]);
    assert_eq!(
        manifest.sidebar.as_ref().map(|s| s.uri.as_str()),
        Some(music::MINI_PAGE)
    );
    assert!(music::LOGIN_APP.contains(&format!("call(\"{}\"", music::TOOL_LOGIN_START)));
    // 以前推送的“登录过期”卡片、外壳里的音乐页照这张表显示成插件自己的
    assert_eq!(
        music::OLD_PAGES,
        [
            ("ui://kotone/music/login", music::LOGIN_CARD),
            ("ui://kotone/music/home", music::HOME_PAGE)
        ]
    );
    let page_tool = |tool: &str| {
        let declared = manifest
            .tools
            .iter()
            .find(|t| t.name == tool)
            .unwrap_or_else(|| panic!("{tool} 不是这个插件的工具"));
        assert!(
            declared
                .visible_to
                .contains(&kotone_plugin::manifest::Audience::Page),
            "{tool} 不给页面"
        );
    };
    for (app, tools) in [
        (
            music::HOME_APP,
            &[
                music::TOOL_MODE,
                music::TOOL_SEEK,
                music::TOOL_LYRICS,
                music::TOOL_STATE,
                music::TOOL_LOGIN_START,
                music::TOOL_LOGIN_CANCEL,
                music::TOOL_LOGOUT,
                music::TOOL_SEARCH,
                music::TOOL_HOME,
                music::TOOL_PLAYLIST,
                music::TOOL_PLAY,
                music::TOOL_CONTROL,
                music::TOOL_QUEUE,
                music::TOOL_SET_QUALITY,
            ][..],
        ),
        (
            music::MINI_APP,
            &[music::TOOL_STATE, music::TOOL_CONTROL][..],
        ),
        (
            music::LOGIN_APP,
            &[music::TOOL_STATE, music::TOOL_LOGIN_START][..],
        ),
    ] {
        for tool in tools {
            assert!(app.contains(&format!("call(\"{tool}\"")), "{tool}");
            page_tool(tool);
        }
        // 页面只调这个插件的工具：不调地基的入口、她的 music.player
        for (at, _) in app.match_indices("call(\"") {
            let name: String = serde_json::Deserializer::from_str(&app[at + 5..])
                .into_iter::<String>()
                .next()
                .unwrap()
                .unwrap();
            assert!(name.starts_with("music."), "{name}");
            assert_ne!(name, music::TOOL_PLAYER);
            page_tool(&name);
        }
    }
    let login = manifest.settings.as_ref().unwrap().login.as_ref().unwrap();
    assert_eq!(login.tool, music::TOOL_LOGIN_START);
    assert_eq!(login.page.as_deref(), Some(music::HOME_PAGE));
}

/// 音乐页、小播放条、卡片上的封面和头像是网易云图床上的图：资源的 `_meta.ui.csp.resourceDomains` 声明了图床（宿主照它拼页面的
/// `img-src`，以前外壳的页面靠主窗口的 CSP）；内容就是嵌了翻译的 HTML。
#[tokio::test]
async fn the_pages_declare_the_cover_image_domain() {
    let root = tempfile::tempdir().unwrap();
    let built = Built::default();
    let host = host_with(&built, true, root.path(), Fake::default()).await;
    for (uri, app) in [
        (music::HOME_PAGE, music::HOME_APP),
        (music::MINI_PAGE, music::MINI_APP),
        (music::LOGIN_CARD, music::LOGIN_APP),
    ] {
        let resource = host.read_resource(uri).await.unwrap();
        assert_eq!(
            resource.mime_type.as_deref(),
            Some(kotone_plugin::sdk::APP_MIME),
            "{uri}"
        );
        assert_eq!(resource.text, music::app_html(app), "{uri}");
        assert_eq!(
            resource.meta,
            Some(json!({"ui": {"csp": {"resourceDomains": ["https://*.music.126.net"]}}})),
            "{uri}"
        );
    }
    host.close().await;
}
