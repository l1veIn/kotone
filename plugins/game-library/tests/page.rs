//! 「游戏库」页（ADR 069 第 4 期，MCP App）：页面经桥调的工具（列游戏、存一个游戏、删 / 恢复、图标、控制台通道、导入文件的
//! 内容），页面本身的文字都有英文、送页面时嵌进去。全部用临时目录和假电脑，不碰真的 `~/.kotone`、不起游戏。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kotone_plugin::bridge::Dirs;
use kotone_plugin::testing::{Fake, FakeHost};
use kotone_plugin_game_library::find::InstalledGame;
use kotone_plugin_game_library::library::Library;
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

fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(4, 4)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn game<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["games"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == id)
        .unwrap_or_else(|| panic!("列表里没有 {id}"))
}

/// 页面的列表：游戏库里的游戏（带发聊天的按键、热词、两个兼容标记）、没对上游戏时那一份、现在在玩什么。
#[tokio::test]
async fn the_page_lists_the_library_with_chat_keys_and_hotwords() {
    let root = tempfile::tempdir().unwrap();
    let system = Arc::new(FakeSystem::default());
    let host = host_in(&system, root.path()).await;
    let list = call(&host, "games", json!({})).await;
    let ids: Vec<&str> = list["games"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["lol", "dota2", "cs2", "genshin", "zzz"]);
    let lol = game(&list, "lol");
    assert_eq!(lol["processNames"], json!(["League of Legends.exe"]));
    assert_eq!(lol["builtin"], true);
    assert_eq!(lol["needsElevatedInput"], true);
    assert_eq!(lol["exclusiveFullscreen"], true);
    assert_eq!(lol["chat"]["channels"][1]["open"], "Shift+Enter");
    assert!(!lol["hotwords"].as_array().unwrap().is_empty());
    assert_eq!(game(&list, "cs2")["chat"]["open"], "U");
    assert_eq!(list["default"]["chat"]["open"], "Enter");
    assert_eq!(list["default"]["hotwords"], json!([]));
    assert_eq!(list["running"], json!([]));
    assert_eq!(list["foreground"], Value::Null);
    host.close().await;
}

/// 页面上的“保存”：名字、进程名、启动路径、图标、两个兼容标记、聊天键、热词一次存；按键不对、进程名是别的游戏的整个拒掉
/// （什么都不写）；没对上游戏时那一份只存按键和热词。
#[tokio::test]
async fn saving_a_game_from_the_page() {
    let root = tempfile::tempdir().unwrap();
    let system = Arc::new(FakeSystem::default());
    let host = host_in(&system, root.path()).await;
    let keys = json!({"open": "Ctrl+Shift+Enter", "send": "Enter", "pre_open_ms": 80, "pre_paste_ms": 20, "pre_send_ms": 100, "paste": true});
    let out = call(
        &host,
        "save",
        json!({
            "game": "genshin", "name": "原神（国服）", "processNames": [" YuanShen.exe ", ""], "launchPath": " D:/Genshin/launcher.exe ",
            "needsElevatedInput": false, "exclusiveFullscreen": true,
            "icon": {"extension": "PNG", "data": base64(&png())},
            "chat": keys, "hotwords": ["元素爆发", "元素爆发", " 深渊 "],
        }),
    )
    .await;
    let saved = &out["saved"];
    assert_eq!(saved["name"], "原神（国服）");
    assert_eq!(saved["processNames"], json!(["YuanShen.exe"]));
    assert_eq!(saved["launchPath"], "D:/Genshin/launcher.exe");
    assert_eq!(saved["needsElevatedInput"], false);
    assert_eq!(saved["chat"], keys);
    assert_eq!(saved["hotwords"], json!(["元素爆发", "深渊"]));
    let library = Library::open(root.path().join("data"));
    let genshin = library.get("genshin").unwrap();
    assert!(!genshin.needs_elevated_input && genshin.exclusive_fullscreen);
    assert_eq!(library.icon("genshin"), Some(png()));
    let icon = call(&host, "icon", json!({"game": "genshin"})).await;
    assert!(icon["dataUrl"]
        .as_str()
        .unwrap()
        .starts_with("data:image/png;base64,iVBOR"));

    // 只改一个标记：别的照旧；改回自带的样子就不再记着
    call(
        &host,
        "save",
        json!({"game": "genshin", "needsElevatedInput": true}),
    )
    .await;
    let genshin = Library::open(root.path().join("data"))
        .get("genshin")
        .unwrap();
    assert!(genshin.needs_elevated_input);
    assert_eq!(genshin.name, "原神（国服）");
    // 去掉图标
    call(&host, "save", json!({"game": "genshin", "icon": null})).await;
    assert_eq!(
        call(&host, "icon", json!({"game": "genshin"})).await["dataUrl"],
        Value::Null
    );

    // 不对的整个拒掉，什么都不写
    let before = call(&host, "games", json!({})).await;
    let bad_key = fails(
        &host,
        "save",
        json!({"game": "genshin", "name": "改了", "chat": {"open": "Enter", "send": "Enter", "pre_open_ms": 2500}}),
    )
    .await;
    assert!(bad_key.contains("2000"), "{bad_key}");
    let taken = fails(
        &host,
        "save",
        json!({"game": "genshin", "name": "改了", "processNames": ["cs2.exe"]}),
    )
    .await;
    assert!(
        taken.contains("cs2.exe") && taken.contains("cs2"),
        "{taken}"
    );
    let bad_icon = fails(
        &host,
        "save",
        json!({"game": "genshin", "icon": {"extension": "png", "data": base64(b"not a png")}}),
    )
    .await;
    assert!(!bad_icon.is_empty());
    assert_eq!(call(&host, "games", json!({})).await, before);
    let missing = fails(&host, "save", json!({"game": "nope", "name": "x"})).await;
    assert!(missing.contains("nope"), "{missing}");

    // 没对上游戏时那一份
    let any = call(
        &host,
        "save",
        json!({"game": "*", "chat": {"open": "T", "send": "Enter"}, "hotwords": ["打野"]}),
    )
    .await;
    assert_eq!(any["saved"]["chat"]["open"], "T");
    let list = call(&host, "games", json!({})).await;
    assert_eq!(list["default"]["chat"]["open"], "T");
    assert_eq!(list["default"]["hotwords"], json!(["打野"]));
    host.close().await;
}

/// 聊天区（ADR 069 第 4 期审查 7）：页面上的“重置”是存的时候给 `chatRegion: null`，记着的聊天区清掉；不给的存照留；
/// 页面不能设聊天区（给别的值整个拒掉）。
#[tokio::test]
async fn the_page_can_forget_a_games_chat_region() {
    let root = tempfile::tempdir().unwrap();
    let system = Arc::new(FakeSystem::default());
    let host = host_in(&system, root.path()).await;
    let region = json!({"x": 0.0, "y": 0.5, "width": 0.4, "height": 0.3});
    let file =
        json!({"kotoneGame": 1, "id": "cs2", "name": "Counter-Strike 2", "chatRegion": region});
    call(
        &host,
        "import",
        json!({"data": base64(file.to_string().as_bytes())}),
    )
    .await;
    let list = call(&host, "games", json!({})).await;
    assert_eq!(game(&list, "cs2")["chatRegion"], region);
    // 不给 chatRegion 的存（改热词）：照留
    call(
        &host,
        "save",
        json!({"game": "cs2", "hotwords": ["烟雾弹"]}),
    )
    .await;
    let list = call(&host, "games", json!({})).await;
    assert_eq!(game(&list, "cs2")["chatRegion"], region);
    // 给别的值：拒掉，什么都不写
    let refused = fails(
        &host,
        "save",
        json!({"game": "cs2", "chatRegion": {"x": 0, "y": 0, "width": 1, "height": 1}}),
    )
    .await;
    assert!(refused.contains("chatRegion"), "{refused}");
    assert_eq!(
        game(&call(&host, "games", json!({})).await, "cs2")["chatRegion"],
        region
    );
    // 重置
    let saved = call(&host, "save", json!({"game": "cs2", "chatRegion": null})).await;
    assert!(saved["saved"].get("chatRegion").is_none(), "{saved}");
    let list = call(&host, "games", json!({})).await;
    assert!(game(&list, "cs2").get("chatRegion").is_none());
    assert_eq!(
        game(&list, "cs2")["hotwords"],
        json!(["烟雾弹"]),
        "热词照留"
    );
    host.close().await;
}

/// 删：玩家自己加的删掉，自带的恢复原样（名字、进程名、标记、按键、热词）。
#[tokio::test]
async fn removing_deletes_own_games_and_resets_built_in_ones() {
    let root = tempfile::tempdir().unwrap();
    let system = Arc::new(FakeSystem::default());
    let host = host_in(&system, root.path()).await;
    let pristine = call(&host, "games", json!({})).await;
    call(
        &host,
        "save",
        json!({"game": "cs2", "name": "反恐精英 2", "exclusiveFullscreen": false, "hotwords": ["烟雾弹"]}),
    )
    .await;
    assert_eq!(
        call(&host, "remove", json!({"game": "cs2"})).await,
        json!({"result": "reset"})
    );
    assert_eq!(call(&host, "games", json!({})).await, pristine);

    // 导入一个自己的游戏（页面交来的文件内容），再删掉
    let file = json!({"kotoneGame": 1, "id": "mine", "name": "我的游戏", "processNames": ["Mine.exe"], "launchPath": ""});
    let imported = call(
        &host,
        "import",
        json!({"data": base64(file.to_string().as_bytes())}),
    )
    .await;
    assert_eq!(imported["imported"]["id"], "mine");
    assert!(call(&host, "games", json!({})).await["games"]
        .as_array()
        .unwrap()
        .iter()
        .any(|g| g["id"] == "mine"));
    assert_eq!(
        call(&host, "remove", json!({"game": "mine"})).await,
        json!({"result": "deleted"})
    );
    assert_eq!(call(&host, "games", json!({})).await, pristine);
    let gone = fails(&host, "remove", json!({"game": "mine"})).await;
    assert!(gone.contains("mine"), "{gone}");
    host.close().await;
}

/// 导入：给文件路径或文件内容，只能给一个；内容不是 base64、不是导出的游戏都说清楚。
#[tokio::test]
async fn import_takes_a_path_or_the_file_content() {
    let root = tempfile::tempdir().unwrap();
    let system = Arc::new(FakeSystem::default());
    let host = host_in(&system, root.path()).await;
    let neither = fails(&host, "import", json!({})).await;
    assert!(
        neither.contains("path") && neither.contains("data"),
        "{neither}"
    );
    let both = fails(&host, "import", json!({"path": "x.json", "data": "e30="})).await;
    assert!(both.contains("给一个"), "{both}");
    let garbage = fails(&host, "import", json!({"data": "不是 base64"})).await;
    assert!(garbage.contains("base64"), "{garbage}");
    let not_a_game = fails(
        &host,
        "import",
        json!({"data": base64(br#"{"name": "x"}"#)}),
    )
    .await;
    assert!(not_a_game.contains("kotoneGame"), "{not_a_game}");
    // 导入用过的临时文件不留下
    let leftovers: Vec<_> = std::fs::read_dir(root.path().join("data"))
        .map(|dir| {
            dir.filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().starts_with("import-"))
                .collect()
        })
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    host.close().await;
}

/// 控制台通道（只给按键数据里有 `console` 的游戏，Steam 版）：看状态、打开（autoexec.cfg 加那一行、先备份到游戏库数据目录、
/// 建 kotone_say.cfg）、关掉（两处都删）；游戏开着、没装 Steam 版时不改。
#[tokio::test]
async fn the_console_channel_switch() {
    let root = tempfile::tempdir().unwrap();
    let install = root.path().join("steam").join("dota 2 beta");
    let cfg = install.join("game").join("dota").join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(cfg.join("autoexec.cfg"), "fps_max 240\n").unwrap();
    let system = Arc::new(FakeSystem::default());
    *system.now_ms.lock().unwrap() = Some(1_796_263_445_000);
    let host = host_in(&system, root.path()).await;

    // 按键数据里没有控制台通道的游戏
    let status = call(&host, "console", json!({"game": "dota2"})).await;
    assert_eq!(status["supported"], false);
    let unsupported = fails(&host, "console", json!({"game": "dota2", "enabled": true})).await;
    assert!(unsupported.contains("控制台"), "{unsupported}");

    let keys = json!({"open": "Enter", "send": "Enter", "pre_open_ms": 20, "pre_paste_ms": 20, "pre_send_ms": 100,
        "channels": [{"id": "team", "label": "队伍", "default": true, "console": "say_team"}, {"id": "all", "label": "所有人", "open": "Shift+Enter", "console": "say"}],
        "console": {"cfg_dir": "game/dota/cfg", "trigger_key": "F23"}});
    call(&host, "save", json!({"game": "dota2", "chat": keys})).await;
    // 没装 Steam 版：看得到，改不了
    let status = call(&host, "console", json!({"game": "dota2"})).await;
    assert_eq!(status["supported"], true);
    assert_eq!(status["installDir"], Value::Null);
    let no_steam = fails(&host, "console", json!({"game": "dota2", "enabled": true})).await;
    assert!(no_steam.contains("Steam"), "{no_steam}");

    system.installed.lock().unwrap().push(InstalledGame {
        id: "steam:570".into(),
        name: "Dota 2".into(),
        source: "steam".into(),
        install_dir: install.to_string_lossy().into_owned(),
        launch: Some("steam://rungameid/570".into()),
        process_names: vec!["dota2.exe".into()],
        needs_admin: false,
    });
    let status = call(&host, "console", json!({"game": "dota2"})).await;
    assert_eq!(status["enabled"], false);
    assert_eq!(status["triggerKey"], "F23");
    assert_eq!(status["cfgDir"], cfg.to_string_lossy().as_ref());

    let on = call(&host, "console", json!({"game": "dota2", "enabled": true})).await;
    assert_eq!(on["enabled"], true);
    // 写入时间是本地时间带时区（和以前本体写的一样）
    let written = kotone_plugin_game_library::console::stamp(1_796_263_445_000);
    assert_eq!(on["writtenAt"], written.as_str());
    let autoexec = std::fs::read_to_string(cfg.join("autoexec.cfg")).unwrap();
    assert!(autoexec.starts_with("fps_max 240\n"), "{autoexec}");
    assert!(
        autoexec.contains(&format!(
            "bind \"F23\" \"exec kotone_say\" // Kotone {written}"
        )),
        "{autoexec}"
    );
    assert!(cfg.join("kotone_say.cfg").is_file());
    let backups = root.path().join("data").join("backups");
    let backed_up: Vec<_> = walk(&backups);
    assert_eq!(backed_up.len(), 1, "{backed_up:?}");
    assert_eq!(
        std::fs::read_to_string(&backed_up[0]).unwrap(),
        "fps_max 240\n"
    );

    // 游戏开着：不改
    system.set(&["dota2.exe"], None);
    let running = fails(&host, "console", json!({"game": "dota2", "enabled": false})).await;
    assert!(running.contains("正在运行"), "{running}");
    assert!(cfg.join("kotone_say.cfg").is_file());
    system.set(&[], None);

    let off = call(&host, "console", json!({"game": "dota2", "enabled": false})).await;
    assert_eq!(off["enabled"], false);
    assert_eq!(
        std::fs::read_to_string(cfg.join("autoexec.cfg")).unwrap(),
        "fps_max 240\n"
    );
    assert!(!cfg.join("kotone_say.cfg").exists());
    host.close().await;
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// 页面里给玩家看的每句话（`t("…")`、`N("…")`）、清单里给玩家看的名字、说明、标题，以及按键数据里的频道名都有英文；
/// 英文里没有用不到的条目。
#[test]
fn every_player_facing_text_has_an_english_translation() {
    let en: serde_json::Map<String, Value> =
        serde_json::from_str(include_str!("../messages/en.json")).unwrap();
    let mut wanted: Vec<String> = Vec::new();
    let app = kotone_plugin_game_library::APP;
    for marker in ["t(\"", "N(\""] {
        for (at, _) in app.match_indices(marker) {
            let before = app[..at].chars().last();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let rest = &app[at + marker.len() - 1..];
            let literal: String = serde_json::Deserializer::from_str(rest)
                .into_iter::<String>()
                .next()
                .unwrap()
                .unwrap();
            wanted.push(literal);
        }
    }
    assert!(wanted.len() > 100, "页面里认出的字太少：{}", wanted.len());
    let manifest =
        kotone_plugin::Manifest::from_toml(kotone_plugin_game_library::MANIFEST).unwrap();
    wanted.push(manifest.name.clone());
    wanted.push(manifest.description.clone());
    wanted.extend(manifest.tools.iter().filter_map(|t| t.title.clone()));
    wanted.extend(manifest.events.iter().map(|e| e.label.clone()));
    wanted.extend(manifest.pages.iter().map(|p| p.title.clone()));
    // 自带的自动化（对局复盘）在「自动化」页、插件页上的名字、说明、参数（ADR 069 第 4 期审查）
    for (file, text) in kotone_plugin_game_library::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(!header.name.is_empty(), "{file}");
        wanted.push(header.name.clone());
        wanted.push(header.description.clone());
        for param in &header.params {
            wanted.push(param.label.clone());
            wanted.extend(param.options.iter().cloned());
            if !param.description.is_empty() {
                wanted.push(param.description.clone());
            }
        }
    }
    wanted.retain(|w| !w.is_empty());
    let chat: Value = serde_json::from_str(include_str!("../data/chat.json")).unwrap();
    for keys in chat.as_object().unwrap().values() {
        for channel in keys["channels"].as_array().into_iter().flatten() {
            wanted.push(channel["label"].as_str().unwrap().to_string());
        }
    }
    let missing: Vec<&String> = wanted.iter().filter(|w| !en.contains_key(*w)).collect();
    assert!(missing.is_empty(), "没有英文：{missing:?}");
    let unused: Vec<&String> = en.keys().filter(|k| !wanted.contains(k)).collect();
    assert!(unused.is_empty(), "用不到的英文：{unused:?}");
}

/// 送页面的 HTML：翻译嵌进 `MESSAGES`（`</` 写成 `<\/`，翻译里有也关不掉 `<script>`），页面的其他部分一字不改。
#[test]
fn the_page_carries_its_translations() {
    let html = kotone_plugin_game_library::app_html();
    let slot = kotone_plugin_game_library::MESSAGES_SLOT;
    assert_eq!(kotone_plugin_game_library::APP.matches(slot).count(), 1);
    assert!(!html.contains(slot));
    let start = html.find("var MESSAGES = ").unwrap() + "var MESSAGES = ".len();
    let end = start + html[start..].find(";\n").unwrap();
    let embedded: Value = serde_json::from_str(&html[start..end]).unwrap();
    assert_eq!(embedded["en"]["游戏库"], "Game library");
    assert_eq!(embedded["en"]["保存"], "Save");
    assert!(!html[start..end].contains("</"));
    let (before, after) = kotone_plugin_game_library::APP.split_once(slot).unwrap();
    assert!(html.starts_with(before) && html.ends_with(after));
}
