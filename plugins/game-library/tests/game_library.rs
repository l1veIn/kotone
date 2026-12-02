//! 游戏库在假宿主里（`kotone-plugin` 的 `testing` 特性，按 Kotone 自己带的内置插件装）配假电脑（假进程表、假窗口、假的已安装
//! 游戏）：不起真游戏、不碰真窗口、不读真注册表。

use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_plugin::testing::{Desktop, Fake, FakeHost};
use kotone_plugin_game_library::find::InstalledGame;
use kotone_plugin_game_library::system::{FakeSystem, Window};
use serde_json::{json, Value};

async fn host(system: &Arc<FakeSystem>) -> FakeHost {
    FakeHost::start_with(
        kotone_plugin_game_library::server_with(system.clone(), Duration::from_millis(20)),
        Fake {
            builtin: true,
            ..Fake::default()
        },
    )
    .await
    .expect("游戏库装得上")
}

/// 状态表里的样子：`known`（自带的游戏，内容 `watch` 的单元测试逐项写着）加上这几项。
fn with_known(mut state: Value) -> Option<Value> {
    state["known"] =
        serde_json::to_value(kotone_plugin_game_library::watch::known_games()).unwrap();
    // 每个游戏发聊天的按键数据（自带的，ADR 069 第 2 期下半）、选的频道（没切过）
    state["chat"] = serde_json::to_value(
        kotone_plugin_game_library::library::Library::builtin_only().chat_methods(),
    )
    .unwrap();
    state["channel"] = json!({});
    Some(state)
}

async fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "等不到：{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn call(host: &FakeHost, tool: &str, args: Value) -> Value {
    let out = host
        .call_tool(&format!("game-library.{tool}"), args)
        .await
        .unwrap();
    assert!(!out.is_error, "{tool}: {}", out.text);
    out.structured.unwrap()
}

async fn fails(host: &FakeHost, tool: &str, args: Value) -> String {
    let out = host
        .call_tool(&format!("game-library.{tool}"), args)
        .await
        .unwrap();
    assert!(out.is_error, "{tool} 应该没做成：{:?}", out.structured);
    out.text
}

fn game(
    id: &str,
    name: &str,
    source: &str,
    launch: Option<&str>,
    process: &[&str],
) -> InstalledGame {
    InstalledGame {
        id: id.into(),
        name: name.into(),
        source: source.into(),
        install_dir: format!(r"D:\Games\{name}"),
        launch: launch.map(str::to_string),
        process_names: process.iter().map(|p| p.to_string()).collect(),
        needs_admin: false,
    }
}

/// 看进程：游戏开了、切到前台、关了，各发一件带游戏 id 的事；状态表跟着 patch（没变化不写，不发心跳）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reports_games_starting_focusing_and_stopping() {
    let system = Arc::new(FakeSystem::default());
    system.set(&["explorer.exe"], Some("explorer.exe"));
    let host = host(&system).await;
    wait_until("一开始整块写进状态表", || host.state().is_some()).await;
    assert_eq!(
        host.state(),
        with_known(json!({"running": [], "startedAt": {}}))
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(host.events().is_empty(), "没游戏时不发事、不发心跳");

    *system.now_ms.lock().unwrap() = Some(1_000);
    system.set(
        &["explorer.exe", "League of Legends.exe"],
        Some("League of Legends.exe"),
    );
    wait_until("开了、切到前台", || host.events().len() >= 2).await;
    let events = host.events();
    assert_eq!(events[0].event, "game-library.started");
    assert_eq!(events[0].game.as_deref(), Some("lol"));
    assert_eq!(
        events[0].data,
        json!({"game": "lol", "name": "League of Legends"})
    );
    assert_eq!(events[1].event, "game-library.focused");
    assert_eq!(events[1].game.as_deref(), Some("lol"));
    wait_until("状态表跟上", || {
        host.state()
            == with_known(
                json!({"running": ["lol"], "foreground": "lol", "startedAt": {"lol": 1000}}),
            )
    })
    .await;
    let now = call(&host, "state", json!({})).await;
    assert_eq!(now["foreground"], "lol");
    assert_eq!(now["running"][0]["game"], "lol");
    assert_eq!(now["running"][0]["sinceMs"], 1000);
    assert_eq!(now["running"][0]["focused"], true);
    assert_eq!(now["recent"]["lol"][0]["event"], "started");

    *system.now_ms.lock().unwrap() = Some(91_000);
    system.set(&["explorer.exe"], Some("explorer.exe"));
    wait_until("切到后台、关了", || host.events().len() >= 4).await;
    let events = host.events();
    assert_eq!(events[2].event, "game-library.unfocused");
    assert_eq!(events[3].event, "game-library.stopped");
    assert_eq!(
        events[3].data,
        json!({"game": "lol", "name": "League of Legends", "playedSeconds": 90, "elapsedSeconds": 90, "startedAt": 1000})
    );
    wait_until("状态表清掉", || {
        host.state() == with_known(json!({"running": [], "startedAt": {}}))
    })
    .await;
    let recent = call(&host, "state", json!({"game": "lol"})).await;
    assert_eq!(recent["recent"]["lol"].as_array().unwrap().len(), 4);
    assert_eq!(host.events().len(), 4);
    assert!(host.logs().is_empty(), "{:?}", host.logs());
    host.close().await;
    // 和宿主断了：看进程的循环收手，不再看
    tokio::time::sleep(Duration::from_millis(100)).await;
    let polls = system.polls();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(system.polls(), polls, "停了以后不再看进程");
}

/// ADR 069 第 3 期（第 1a 期记下的坑）：游戏库重启时游戏已经开了半小时——再报一次 `started`，但开始时间问的是游戏进程真正开始
/// 的时间：状态表的 `startedAt`、关的时候 `stopped` 的 `startedAt` / `playedSeconds` 都是真的这一局，不从重启那一刻算（对局复盘
/// 照它判“一局够不够长”、读哪段时间的记录）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_library_still_reports_the_real_match_length() {
    let system = Arc::new(FakeSystem::default());
    // 游戏进程 1 000 毫秒时开的；游戏库到 1 801 000（第 30 分钟）才起来
    system
        .started
        .lock()
        .unwrap()
        .push(("cs2.exe".into(), 1_000));
    *system.now_ms.lock().unwrap() = Some(1_801_000);
    system.set(&["explorer.exe", "cs2.exe"], None);
    let host = host(&system).await;
    wait_until("又报一次开了", || !host.events().is_empty()).await;
    assert_eq!(host.events()[0].event, "game-library.started");
    wait_until("状态表是真的开始时间", || {
        host.state() == with_known(json!({"running": ["cs2"], "startedAt": {"cs2": 1000}}))
    })
    .await;
    *system.now_ms.lock().unwrap() = Some(1_861_000);
    system.set(&["explorer.exe"], None);
    wait_until("关了", || host.events().len() >= 2).await;
    let stopped = &host.events()[1];
    assert_eq!(stopped.event, "game-library.stopped");
    assert_eq!(
        stopped.data,
        json!({"game": "cs2", "name": "Counter-Strike 2", "playedSeconds": 1860, "elapsedSeconds": 1860, "startedAt": 1000})
    );
    host.close().await;
}

/// 先写状态表、再发事件：收到 started / stopped 的一方去读状态表，已经看得到这次变化。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_state_is_written_before_the_events() {
    let system = Arc::new(FakeSystem::default());
    system.set(&["explorer.exe"], None);
    let host = host(&system).await;
    wait_until("一开始整块写进状态表", || host.state().is_some()).await;
    *system.now_ms.lock().unwrap() = Some(5_000);
    system.set(&["explorer.exe", "cs2.exe"], None);
    wait_until("开了", || !host.events().is_empty()).await;
    system.set(&["explorer.exe"], None);
    wait_until("关了", || host.events().len() >= 2).await;
    let events = host.events();
    let states = host.states_at_events();
    assert_eq!(events[0].event, "game-library.started");
    assert_eq!(
        states[0],
        with_known(json!({"running": ["cs2"], "startedAt": {"cs2": 5000}})),
        "收到 started 时状态表已经带上这个游戏"
    );
    assert_eq!(events[1].event, "game-library.stopped");
    assert_eq!(
        states[1],
        with_known(json!({"running": [], "startedAt": {}})),
        "收到 stopped 时状态表已经拿掉这个游戏"
    );
    host.close().await;
}

/// find：假电脑上装了的游戏（战网的也在），带 query 只要名字对得上的。
#[tokio::test]
async fn find_lists_installed_games_including_battlenet() {
    let system = Arc::new(FakeSystem::default());
    *system.installed.lock().unwrap() = vec![
        game("steam:570", "Dota 2", "steam", Some("steam://rungameid/570"), &["dota2.exe"]),
        kotone_plugin_game_library::find::parse_blizzard_uninstall(
            "守望先锋",
            r#""C:\ProgramData\Battle.net\Agent\Blizzard Uninstaller.exe" --lang=zhCN --uid=prometheus"#,
            r"D:\Games\Overwatch",
            None,
        )
        .unwrap(),
    ];
    let host = host(&system).await;
    let all = call(&host, "find", json!({})).await;
    let ids: Vec<&str> = all["games"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["steam:570", "battlenet:prometheus"]);
    assert_eq!(all["games"][1]["source"], "battlenet");
    assert_eq!(all["games"][1]["launch"], "battlenet://Pro");
    assert_eq!(all["games"][1]["processNames"], json!(["Overwatch.exe"]));
    let some = call(&host, "find", json!({"query": "守望"})).await;
    assert_eq!(some["games"].as_array().unwrap().len(), 1);
    host.close().await;
}

/// launch：认得的游戏按进程名对上装了的那个、经桥打开（以玩家权限打开归地基）；开着的不再开；装了的 id 也行；不认得的说清楚。
#[tokio::test]
async fn launch_opens_through_the_host_and_skips_running_games() {
    let system = Arc::new(FakeSystem::default());
    *system.installed.lock().unwrap() = vec![
        game(
            "steam:570",
            "Dota 2",
            "steam",
            Some("steam://rungameid/570"),
            &["dota2.exe"],
        ),
        game(
            "battlenet:prometheus",
            "守望先锋",
            "battlenet",
            Some("battlenet://Pro"),
            &["Overwatch.exe"],
        ),
    ];
    let host = host(&system).await;
    let out = call(&host, "launch", json!({"game": "dota2"})).await;
    assert_eq!(
        out,
        json!({"launched": true, "alreadyRunning": false, "game": "Dota 2", "via": "steam"})
    );
    let out = call(&host, "launch", json!({"game": "battlenet:prometheus"})).await;
    assert_eq!(out["via"], "battlenet");
    assert_eq!(
        host.desktop(),
        [
            Desktop::Open("steam://rungameid/570".into()),
            Desktop::Open("battlenet://Pro".into())
        ]
    );
    system.set(&["dota2.exe"], None);
    let out = call(&host, "launch", json!({"game": "dota2"})).await;
    assert_eq!(out["alreadyRunning"], true);
    assert_eq!(host.desktop().len(), 2, "开着的不再开");
    let text = fails(&host, "launch", json!({"game": "lol"})).await;
    assert!(text.contains("没在这台电脑上找到"), "{text}");
    let text = fails(&host, "launch", json!({"game": "steam:1"})).await;
    assert!(text.contains("不认得") && text.contains("lol"), "{text}");
    host.close().await;
}

/// close 只请求关这个游戏的窗口（WM_CLOSE），focus 经桥切没最小化的那个；没开的说没在运行。
#[tokio::test]
async fn close_and_focus_act_on_the_game_windows() {
    let system = Arc::new(FakeSystem::default());
    *system.windows.lock().unwrap() = vec![
        Window {
            handle: 1,
            process: "League of Legends.exe".into(),
            title: "League of Legends (TM) Client".into(),
            minimized: true,
        },
        Window {
            handle: 2,
            process: "League of Legends.exe".into(),
            title: "League of Legends".into(),
            minimized: false,
        },
        Window {
            handle: 3,
            process: "chrome.exe".into(),
            title: "攻略".into(),
            minimized: false,
        },
    ];
    let host = host(&system).await;
    let out = call(&host, "focus", json!({"game": "lol"})).await;
    assert_eq!(out["focused"]["title"], "League of Legends");
    assert_eq!(host.desktop(), [Desktop::Focus(2)]);
    let out = call(&host, "close", json!({"game": "lol"})).await;
    assert_eq!(out["requested"], 2);
    let mut closed = system.closed.lock().unwrap().clone();
    closed.sort();
    assert_eq!(closed, [1, 2]);
    let text = fails(&host, "focus", json!({"game": "cs2"})).await;
    assert!(text.contains("没有在运行"), "{text}");
    let text = fails(&host, "close", json!({"game": "cs2"})).await;
    assert!(text.contains("没有在运行"), "{text}");
    host.close().await;
}

/// update：Steam 读 appmanifest，要更新才打开 Steam 的游戏页；别的启动器直接打开启动器；卸载列表里的说不知道怎么更新。
#[tokio::test]
async fn update_reads_steam_manifests_and_opens_launchers() {
    let system = Arc::new(FakeSystem::default());
    *system.installed.lock().unwrap() = vec![
        game(
            "steam:570",
            "Dota 2",
            "steam",
            Some("steam://rungameid/570"),
            &["dota2.exe"],
        ),
        game(
            "steam:730",
            "Counter-Strike 2",
            "steam",
            Some("steam://rungameid/730"),
            &["cs2.exe"],
        ),
        game(
            "riot:valorant.live",
            "无畏契约",
            "riot",
            Some(
                r#""C:\Riot Games\Riot Client\RiotClientServices.exe" --launch-product=valorant --launch-patchline=live"#,
            ),
            &["VALORANT.exe"],
        ),
        game(
            "battlenet:prometheus",
            "守望先锋",
            "battlenet",
            Some("battlenet://Pro"),
            &["Overwatch.exe"],
        ),
        game(
            "uninstall:x",
            "某游戏",
            "uninstall",
            Some(r#""D:\x\x.exe""#),
            &[],
        ),
    ];
    let acf = |flags: u32| {
        format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"1\"\n\t\"StateFlags\"\t\t\"{flags}\"\n}}\n")
    };
    *system.steam_manifests.lock().unwrap() = vec![("570".into(), acf(6)), ("730".into(), acf(4))];
    *system.battlenet_client.lock().unwrap() = Some(r"C:\B\Battle.net.exe".into());
    let host = host(&system).await;
    let out = call(&host, "update", json!({"game": "dota2"})).await;
    assert_eq!(
        out,
        json!({"game": "Dota 2", "needsUpdate": true, "state": "update_required", "opened": "steam"})
    );
    let out = call(&host, "update", json!({"game": "cs2"})).await;
    assert_eq!(out["needsUpdate"], false);
    assert_eq!(out["opened"], Value::Null);
    let out = call(&host, "update", json!({"game": "riot:valorant.live"})).await;
    assert_eq!(out["needsUpdate"], Value::Null);
    assert_eq!(out["opened"], "riot");
    call(&host, "update", json!({"game": "battlenet:prometheus"})).await;
    assert_eq!(
        host.desktop(),
        [
            Desktop::Open("steam://nav/games/details/570".into()),
            Desktop::Open(r#""C:\Riot Games\Riot Client\RiotClientServices.exe""#.into()),
            Desktop::Open(r#""C:\B\Battle.net.exe""#.into()),
        ]
    );
    let text = fails(&host, "update", json!({"game": "uninstall:x"})).await;
    assert!(text.contains("不知道怎么更新"), "{text}");
    host.close().await;
}

/// 清单按内置插件查没有任何问题（连提醒都没有：信号、状态表 Schema、工具说明都齐）；id 是内置插件的，第三方装不上
/// （打开程序、切前台只给内置插件的那条在 `kotone-plugin` 的 `tests/bridge.rs` 里测）。
#[test]
fn the_manifest_is_a_clean_built_in_one() {
    let manifest =
        kotone_plugin::Manifest::from_toml(kotone_plugin_game_library::MANIFEST).unwrap();
    let problems = manifest.validate(&kotone_plugin::Rules { builtin: true });
    assert!(problems.is_empty(), "{problems:?}");
    assert!(manifest
        .validate(&kotone_plugin::Rules { builtin: false })
        .iter()
        .any(|p| p.is_error()));
    let signals: Vec<_> = manifest
        .events
        .iter()
        .filter_map(|e| e.signal.map(|s| (e.name.as_str(), s.as_str())))
        .collect();
    assert_eq!(
        signals,
        [
            ("game-library.started", "game_started"),
            ("game-library.stopped", "game_stopped")
        ]
    );
}

/// 真的这台电脑（只读）：问得到一个进程是什么时候开始的——拿测试自己这个进程问（不碰别的程序）；对不上名字的问不到。
#[cfg(windows)]
#[test]
fn the_real_system_reads_when_a_process_started() {
    use kotone_plugin_game_library::system::{System, Windows};
    let me = std::env::current_exe()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let now = Windows.now_ms();
    let started = Windows
        .started_ms(&|p| p.eq_ignore_ascii_case(&me))
        .expect("读得到测试进程自己的开始时间");
    assert!(
        started <= now && now - started < 3_600_000,
        "{started} / {now}"
    );
    assert_eq!(Windows.started_ms(&|_| false), None);
}

/// 自带的自动化（ADR 069 第 3 期）：插件文件夹照 `plugin validate` 查没有 ✗（自动化那一段里有对局复盘）；编进 Kotone 的那份
/// （`AUTOMATIONS`，外壳交给宿主）和 `automations/` 里的文件一个不少、一字不差——加了文件忘了嵌进来这里就红。
#[test]
fn the_bundled_automations_are_valid_and_all_embedded() {
    use kotone_plugin::bundle::{validate_path, Level};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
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
    let mut embedded: Vec<(String, String)> = kotone_plugin_game_library::AUTOMATIONS
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    embedded.sort();
    assert_eq!(embedded, on_disk);
    assert_eq!(embedded[0].0, "match-recap.luau");
}
