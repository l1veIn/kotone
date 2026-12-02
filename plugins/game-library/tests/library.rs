//! 游戏库里的游戏（ADR 069 第 2 期）：玩家自己加的游戏能被认、能启动、能触发等游戏的插件；导出小 JSON、导入它和旧的
//! `.kprofile`；升级到 0.2.0 时从旧的游戏配置目录搬（ADR 072 搬迁表）。全部用临时目录，不碰真的 `~/.kotone`。

use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_plugin::bridge::Dirs;
use kotone_plugin::testing::{Desktop, Fake, FakeHost};
use kotone_plugin_game_library::library::{builtin_games, Edit, Icon, Library};
use kotone_plugin_game_library::system::FakeSystem;
use serde_json::{json, Value};

fn dirs(root: &Path) -> Dirs {
    let text = |sub: &str| root.join(sub).to_string_lossy().into_owned();
    Dirs {
        data: text("data"),
        cache: text("cache"),
        logs: text("logs"),
    }
}

async fn host_in(system: &Arc<FakeSystem>, root: &Path) -> FakeHost {
    FakeHost::start_with(
        kotone_plugin_game_library::server_with(system.clone(), Duration::from_millis(20)),
        Fake {
            builtin: true,
            dirs: Some(dirs(root)),
            ..Fake::default()
        },
    )
    .await
    .expect("游戏库装得上")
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

fn edit(id: &str, name: &str, processes: &[&str], launch: &str) -> Edit {
    Edit {
        id: id.into(),
        name: name.into(),
        process_names: processes.iter().map(|p| p.to_string()).collect(),
        launch_path: launch.into(),
        icon: None,
    }
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(width, height)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn kprofile(path: &Path, profile: &Value, icon: Option<(&str, &[u8])>) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("profile.json", opts).unwrap();
    zip.write_all(profile.to_string().as_bytes()).unwrap();
    if let Some((name, bytes)) = icon {
        zip.start_file(name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

/// 玩家自己加的游戏：看进程认得它（发带它 id 的 started / stopped，等它的插件照这个起停），状态表、`state` 里有它，
/// `launch` 照玩家填的启动路径打开（修掉 1a 记下的过渡期回归：游戏库以前只认自带的 5 个）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_game_the_player_added_is_recognized_and_launched() {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path().join("data"));
    library
        .save(
            &edit(
                "hsr",
                "崩坏：星穹铁道",
                &["StarRail.exe"],
                r#""D:\Games\StarRail\launcher.exe""#,
            ),
            None,
        )
        .unwrap();
    let system = Arc::new(FakeSystem::default());
    system.set(&["explorer.exe"], None);
    let host = host_in(&system, root.path()).await;
    wait_until("一开始整块写进状态表", || host.state().is_some()).await;
    system.set(&["explorer.exe", "StarRail.exe"], Some("StarRail.exe"));
    wait_until("开了、切到前台", || host.events().len() >= 2).await;
    let events = host.events();
    assert_eq!(events[0].event, "game-library.started");
    assert_eq!(events[0].game.as_deref(), Some("hsr"));
    assert_eq!(
        events[0].data,
        json!({"game": "hsr", "name": "崩坏：星穹铁道"})
    );
    wait_until("状态表里有它", || {
        host.state().is_some_and(|s| s["running"] == json!(["hsr"]))
    })
    .await;
    let now = call(&host, "state", json!({})).await;
    assert!(now["known"]
        .as_array()
        .unwrap()
        .iter()
        .any(|g| g["id"] == "hsr" && g["processNames"] == json!(["StarRail.exe"])));
    // 开着的不再开；关了以后照启动路径打开
    let out = call(&host, "launch", json!({"game": "hsr"})).await;
    assert_eq!(out["alreadyRunning"], true);
    system.set(&["explorer.exe"], None);
    wait_until("关了", || {
        host.events()
            .iter()
            .any(|e| e.event == "game-library.stopped" && e.game.as_deref() == Some("hsr"))
    })
    .await;
    let out = call(&host, "launch", json!({"game": "hsr"})).await;
    assert_eq!(
        out,
        json!({"launched": true, "alreadyRunning": false, "game": "崩坏：星穹铁道", "via": "launchPath"})
    );
    assert_eq!(
        host.desktop(),
        [Desktop::Open(r#""D:\Games\StarRail\launcher.exe""#.into())]
    );
    // 游戏库开着时玩家去掉了它：下一轮就不认了
    library.remove("hsr").unwrap();
    system.set(&["explorer.exe", "StarRail.exe"], None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        host.events()
            .iter()
            .filter(|e| e.event == "game-library.started")
            .count(),
        1,
        "去掉了的游戏不再报"
    );
    host.close().await;
}

/// 导出一个游戏的小 JSON（认游戏、启动、发聊天的方法、热词），在另一台电脑上导入：照文件里的 id。同一台电脑上再导入（同一个文件导两次）是改这个
/// 游戏，不另加一个（第 1b 期审查：多出一个同进程名的游戏，同一个进程会报两次“开了”）。
#[tokio::test]
async fn export_and_import_a_small_json() {
    let here = tempfile::tempdir().unwrap();
    Library::open(here.path().join("data"))
        .save(
            &edit("mine", "我的游戏", &["Mine.exe"], "D:/mine/mine.exe"),
            None,
        )
        .unwrap();
    let system = Arc::new(FakeSystem::default());
    let host = host_in(&system, here.path()).await;
    let exported = call(&host, "export", json!({"game": "mine"})).await;
    // 第 1c 期起带上发聊天的方法（没设过的是没对上游戏时那一份）和热词
    assert_eq!(
        exported,
        json!({"kotoneGame": 1, "id": "mine", "name": "我的游戏", "processNames": ["Mine.exe"], "launchPath": "D:/mine/mine.exe",
            "chat": {"open": "Enter", "send": "Enter", "pre_open_ms": 20, "pre_paste_ms": 20, "pre_send_ms": 100}, "hotwords": []})
    );
    // 自带的游戏也能导出（照玩家改过的样子）
    let lol = call(&host, "export", json!({"game": "lol"})).await;
    assert_eq!(lol["processNames"], json!(["League of Legends.exe"]));
    let file = here.path().join("mine.json");
    std::fs::write(&file, exported.to_string()).unwrap();
    // 同一台电脑上再导入两次：已经有这个游戏，改它
    for _ in 0..2 {
        let again = call(&host, "import", json!({"path": file.to_string_lossy()})).await;
        assert_eq!(again["imported"]["id"], "mine");
        assert_eq!(again["imported"]["processNames"], json!(["Mine.exe"]));
    }
    let library = Library::open(here.path().join("data"));
    assert_eq!(
        library
            .games()
            .iter()
            .filter(|g| g.matches("Mine.exe"))
            .count(),
        1,
        "不重复"
    );
    host.close().await;

    // 另一台电脑：照文件里的 id
    let there = tempfile::tempdir().unwrap();
    let host = host_in(&system, there.path()).await;
    let out = call(&host, "import", json!({"path": file.to_string_lossy()})).await;
    assert_eq!(out["imported"]["id"], "mine");
    assert_eq!(out["imported"]["launchPath"], "D:/mine/mine.exe");
    assert_eq!(out["imported"]["builtin"], false);
    let games = Library::open(there.path().join("data")).games();
    assert!(games.iter().any(|g| g.id == "mine" && g.name == "我的游戏"));
    // 不是导出的游戏
    let bad = there.path().join("bad.json");
    std::fs::write(&bad, r#"{"name": "x"}"#).unwrap();
    let out = host
        .call_tool(
            "game-library.import",
            json!({"path": bad.to_string_lossy()}),
        )
        .await
        .unwrap();
    assert!(
        out.is_error && out.text.contains("kotoneGame"),
        "{}",
        out.text
    );
    host.close().await;
}

/// 导出自带的游戏再导入：改这个自带游戏（文件里改了的启动路径照文件的），只有一个认 League of Legends.exe 的游戏；新游戏的进程名
/// 是别的游戏的拒掉；`generic` 不能当游戏；去掉了的自带游戏导回来就恢复。
#[test]
fn importing_a_game_the_library_has_updates_it() {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path().join("data"));
    let mut lol = library.export("lol").unwrap();
    lol["launchPath"] = json!("D:/lol/Client.exe");
    let file = root.path().join("lol.json");
    std::fs::write(&file, lol.to_string()).unwrap();
    let game = library.import_file(&file).unwrap();
    assert_eq!(game.id, "lol");
    assert!(game.builtin);
    assert_eq!(game.launch_path, "D:/lol/Client.exe");
    assert_eq!(
        game.icon.as_deref(),
        Some("lol-kotone.webp"),
        "图标照原来的"
    );
    library.import_file(&file).unwrap();
    let league: Vec<String> = library
        .games()
        .into_iter()
        .filter(|g| g.matches("League of Legends.exe"))
        .map(|g| g.id)
        .collect();
    assert_eq!(league, ["lol"], "只有一个认 League of Legends.exe 的游戏");

    // 别的 id、同一个进程名：拒掉
    let mut copy = lol.clone();
    copy["id"] = json!("my-lol");
    std::fs::write(&file, copy.to_string()).unwrap();
    let error = library.import_file(&file).unwrap_err();
    assert!(error.contains("League of Legends.exe"), "{error}");
    assert!(library.get("my-lol").is_none());
    // generic 留给通用设置
    let mut generic =
        json!({"kotoneGame": 1, "id": "generic", "name": "通用", "processNames": ["g.exe"]});
    std::fs::write(&file, generic.to_string()).unwrap();
    assert!(library.import_file(&file).unwrap_err().contains("generic"));
    // id 不合规的换一个新的
    generic["id"] = json!("不合规 id");
    std::fs::write(&file, generic.to_string()).unwrap();
    let added = library.import_file(&file).unwrap();
    assert!(added.id.starts_with("game-") && !added.builtin);

    // 去掉了的自带游戏导回来：恢复（照文件里的）
    let dota = library.export("dota2").unwrap();
    library.remove("dota2").unwrap();
    std::fs::write(&file, dota.to_string()).unwrap();
    let back = library.import_file(&file).unwrap();
    assert_eq!(back.id, "dota2");
    assert_eq!(back.icon.as_deref(), Some("dota2-kotone.webp"));
    assert_eq!(
        library
            .games()
            .iter()
            .filter(|g| g.matches("dota2.exe"))
            .count(),
        1
    );
}

/// 导入旧的 `.kprofile`：游戏库读名字、进程名、启动路径、图标，聊天键、热词这些忽略；图标验过、存在游戏库里。
#[tokio::test]
async fn import_an_old_kprofile() {
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("old.kprofile");
    let icon = png(4, 4);
    kprofile(
        &package,
        &json!({
            "id": "p20251101-0", "displayName": "老游戏", "processNames": ["Old.exe"],
            "windowTitlePatterns": [".*"], "openChatKey": "T", "sendKey": "Enter", "preOpenDelayMs": 20,
            "prePasteDelayMs": 20, "preSendDelayMs": 100, "preferClipboardPaste": false,
            "hotwords": ["大招"], "launchPath": "C:/old/old.exe", "icon": "whatever.png"
        }),
        Some(("icon.png", &icon)),
    );
    let system = Arc::new(FakeSystem::default());
    let host = host_in(&system, root.path()).await;
    let out = call(&host, "import", json!({"path": package.to_string_lossy()})).await;
    let game = &out["imported"];
    assert_eq!(game["id"], "p20251101-0");
    assert_eq!(game["name"], "老游戏");
    assert_eq!(game["processNames"], json!(["Old.exe"]));
    assert_eq!(game["launchPath"], "C:/old/old.exe");
    assert_eq!(game["icon"], "p20251101-0.png");
    assert!(game.get("hotwords").is_none() && game.get("openChatKey").is_none());
    let library = Library::open(root.path().join("data"));
    assert_eq!(library.icon("p20251101-0"), Some(icon));
    // 第 1c 期起旧包里的聊天键、热词也读进来
    let chat = library.chat("p20251101-0").unwrap();
    assert_eq!(
        (chat.keys.open.as_str(), chat.keys.send.as_str()),
        ("T", "Enter")
    );
    assert_eq!(chat.hotwords, ["大招"]);
    // 图标不是它说的格式：整个不导入
    let lying = root.path().join("lying.kprofile");
    kprofile(
        &lying,
        &json!({"displayName": "骗人的", "processNames": []}),
        Some(("icon.png", b"not a png")),
    );
    let out = host
        .call_tool(
            "game-library.import",
            json!({"path": lying.to_string_lossy()}),
        )
        .await
        .unwrap();
    assert!(out.is_error && out.text.contains("PNG"), "{}", out.text);
    assert!(!library.games().iter().any(|g| g.name == "骗人的"));
    host.close().await;
}

/// 自带的游戏：玩家只改了的几项记下来（没改的随插件升级）；去掉了不再认，恢复原样回来；玩家自己加的游戏删掉连图标一起删。
#[test]
fn built_in_games_keep_only_what_the_player_changed() {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path());
    let lol = builtin_games().into_iter().find(|g| g.id == "lol").unwrap();
    assert_eq!(
        library.icon("lol").map(|b| b.is_empty()),
        Some(false),
        "自带的图标"
    );
    library
        .save(
            &Edit {
                id: "lol".into(),
                name: lol.name.clone(),
                process_names: lol.process_names.clone(),
                launch_path: "C:/WeGame/wegame.exe".into(),
                icon: lol.icon.clone(),
            },
            None,
        )
        .unwrap();
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(root.path().join("games.json")).unwrap())
            .unwrap();
    assert_eq!(
        stored["games"],
        json!([{"id": "lol", "launchPath": "C:/WeGame/wegame.exe"}]),
        "只记改了的"
    );
    let now = library.get("lol").unwrap();
    assert_eq!(now.launch_path, "C:/WeGame/wegame.exe");
    assert_eq!(now.process_names, lol.process_names);
    assert!(now.builtin && now.needs_elevated_input && now.exclusive_fullscreen);
    library.remove("cs2").unwrap();
    assert!(library.get("cs2").is_none());
    library.reset("cs2").unwrap();
    assert!(library.get("cs2").is_some());
    library.reset("lol").unwrap();
    assert_eq!(library.get("lol").unwrap().launch_path, "");
    // 玩家自己加的，带图标
    let icon = png(2, 2);
    let added = library
        .save(
            &edit("mine", "我的", &["Mine.exe"], ""),
            Some(Icon {
                extension: "png",
                bytes: &icon,
            }),
        )
        .unwrap();
    assert_eq!(added.icon.as_deref(), Some("mine.png"));
    assert!(
        added.needs_elevated_input && added.exclusive_fullscreen,
        "标记缺省开着"
    );
    assert_eq!(library.icon("mine"), Some(icon));
    library.remove("mine").unwrap();
    assert!(library.get("mine").is_none());
    assert!(!root.path().join("icons").join("mine.png").exists());
    assert!(library.reset("mine").is_err());
}

/// ADR 072 搬迁表：升级到 0.2.0 第一次启动时从旧的游戏配置目录搬——自己加的游戏（认游戏、启动路径、图标）加进游戏库；自带游戏
/// 玩家改过的启动路径 / 进程名也搬；玩家删掉的自带游戏不再认；通用那一份不是游戏、不搬。只搬一次，旧文件不动。
#[test]
fn upgrading_moves_old_profiles_once() {
    let home = tempfile::tempdir().unwrap();
    let profiles = home.path().join("profiles");
    std::fs::create_dir_all(profiles.join("icons")).unwrap();
    let write = |name: &str, value: Value| {
        std::fs::write(
            profiles.join(name),
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap()
    };
    let old = |id: &str, name: &str, processes: &[&str], launch: &str, icon: Option<&str>| {
        let mut value = json!({
            "id": id, "displayName": name, "processNames": processes,
            "windowTitlePatterns": [], "openChatKey": "Enter", "sendKey": "Enter", "preOpenDelayMs": 20,
            "prePasteDelayMs": 20, "preSendDelayMs": 100, "preferClipboardPaste": false, "hotwords": []
        });
        if !launch.is_empty() {
            value["launchPath"] = json!(launch);
        }
        if let Some(icon) = icon {
            value["icon"] = json!(icon);
        }
        value
    };
    // 自带的：英雄联盟填了启动路径；CS2 加了一个进程名；原神没动；Dota 2 删掉了
    write(
        "lol.json",
        old(
            "lol",
            "League of Legends",
            &["League of Legends.exe"],
            "C:/WeGame/wegame.exe",
            Some("lol-kotone.webp"),
        ),
    );
    write(
        "cs2.json",
        old(
            "cs2",
            "Counter-Strike 2",
            &["cs2.exe", "cs2_beta.exe"],
            "",
            None,
        ),
    );
    write(
        "genshin.json",
        old(
            "genshin",
            "原神",
            &["YuanShen.exe", "GenshinImpact.exe"],
            "",
            None,
        ),
    );
    std::fs::write(profiles.join(".dota2-deleted"), []).unwrap();
    write("generic.json", old("generic", "通用", &[], "", None));
    // 自己加的：带图标的、不带的；坏文件跳过
    let icon = png(8, 8);
    std::fs::write(profiles.join("icons").join("p1.png"), &icon).unwrap();
    write(
        "p1.json",
        old(
            "p1",
            "星穹铁道",
            &["StarRail.exe"],
            "D:/hsr/launcher.exe",
            Some("p1.png"),
        ),
    );
    write(
        "p2.json",
        old("p2", "只能启动的", &[], "steam://rungameid/1", None),
    );
    std::fs::write(profiles.join("broken.json"), "{").unwrap();
    let before: Vec<_> = std::fs::read_dir(&profiles)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();

    let library = Library::open(home.path().join("plugins/game-library/data"));
    let notes = library
        .import_old_profiles(&profiles)
        .unwrap()
        .expect("第一次搬");
    let games = library.games();
    let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(
        ids,
        ["lol", "cs2", "genshin", "zzz", "p1", "p2"],
        "Dota 2 删掉了，通用不是游戏"
    );
    let get = |id: &str| games.iter().find(|g| g.id == id).unwrap();
    assert_eq!(get("lol").launch_path, "C:/WeGame/wegame.exe");
    assert_eq!(get("lol").icon.as_deref(), Some("lol-kotone.webp"));
    assert_eq!(get("cs2").process_names, ["cs2.exe", "cs2_beta.exe"]);
    assert_eq!(get("genshin"), &builtin_games()[3], "没动过的照自带的");
    let p1 = get("p1");
    assert_eq!(p1.name, "星穹铁道");
    assert_eq!(p1.process_names, ["StarRail.exe"]);
    assert_eq!(p1.launch_path, "D:/hsr/launcher.exe");
    assert!(!p1.builtin);
    assert_eq!(library.icon("p1"), Some(icon));
    assert_eq!(get("p2").launch_path, "steam://rungameid/1");
    let stored: Value = serde_json::from_str(
        &std::fs::read_to_string(home.path().join("plugins/game-library/data/games.json")).unwrap(),
    )
    .unwrap();
    assert!(
        stored["games"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["id"] != "genshin"),
        "没改过的自带游戏不记"
    );
    assert_eq!(notes.len(), 5, "{notes:?}");
    assert!(notes
        .iter()
        .any(|n| n.contains("Dota 2") && n.contains("不再认")));
    assert!(notes
        .iter()
        .any(|n| n.contains("League of Legends") && n.contains("启动路径")));
    assert!(notes
        .iter()
        .any(|n| n.contains("Counter-Strike 2") && n.contains("进程名")));
    assert!(notes.iter().any(|n| n.contains("星穹铁道")));
    assert!(notes.iter().any(|n| n.contains("只能启动的")));

    // 只搬一次：再跑什么都不做（玩家之后在游戏库里删掉的不会被搬回来）
    library.remove("p2").unwrap();
    assert_eq!(library.import_old_profiles(&profiles).unwrap(), None);
    assert!(library.get("p2").is_none());
    // 旧文件不动
    let after: Vec<_> = std::fs::read_dir(&profiles)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(before, after);
    assert!(std::fs::read_to_string(profiles.join("p1.json"))
        .unwrap()
        .contains("StarRail.exe"));
}

/// 新装的（没有旧的游戏配置目录）：没什么可搬，记下搬过了。
#[test]
fn a_fresh_install_has_nothing_to_move() {
    let home = tempfile::tempdir().unwrap();
    let library = Library::open(home.path().join("data"));
    assert_eq!(
        library
            .import_old_profiles(&home.path().join("profiles"))
            .unwrap(),
        Some(Vec::new())
    );
    assert_eq!(
        library
            .import_old_profiles(&home.path().join("profiles"))
            .unwrap(),
        None
    );
    assert_eq!(library.games(), builtin_games());
}

/// 升级时旧文件里的进程名带路径（旧的游戏配置收 `C:\Games\x.exe`，游戏库只收文件名）：整理成文件名搬进来，空的丢掉，
/// 不让整个自己加的游戏搬不进来（第 1b 期审查）。
#[test]
fn upgrading_tidies_old_process_names() {
    let home = tempfile::tempdir().unwrap();
    let profiles = home.path().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("p3.json"),
        json!({
            "id": "p3", "displayName": "  带路径的  ", "processNames": [r"C:\Games\x.exe", "  ", "D:/y/Y.EXE", "x.exe"],
            "launchPath": r"C:\Games\x.exe", "openChatKey": "Enter", "sendKey": "Enter", "hotwords": []
        })
        .to_string(),
    )
    .unwrap();
    let library = Library::open(home.path().join("data"));
    let notes = library.import_old_profiles(&profiles).unwrap().unwrap();
    let game = library.get("p3").expect("搬进来了");
    assert_eq!(game.name, "带路径的");
    assert_eq!(game.process_names, ["x.exe", "Y.EXE"]);
    assert_eq!(game.launch_path, r"C:\Games\x.exe");
    assert!(game.matches("X.exe"));
    assert_eq!(notes, ["你自己加的游戏「带路径的」搬进了游戏库"]);
}
