//! 发到游戏聊天的方法、热词、读聊天的区域（ADR 069 第 2 期下半）：游戏库里的数据和以前本体自带的游戏配置一项一项对得上；玩家
//! 改的只记改了的；导出 / 导入带上它们；升级到 0.2.0 时从旧的游戏配置搬（ADR 072 搬迁表）；`channel.next`、`hotwords` 两个工具；
//! 状态表 `chat`（宿主照它登记 `game_chat.send` 的方法）。全部用临时目录，不碰真的 `~/.kotone`。

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_plugin::bridge::Dirs;
use kotone_plugin::manifest::KeySequence;
use kotone_plugin::testing::{Fake, FakeHost};
use kotone_plugin_game_library::chat::{self, Region, ANY};
use kotone_plugin_game_library::library::{Edit, Library};
use kotone_plugin_game_library::system::FakeSystem;
use serde_json::{json, Value};

/// 以前本体自带的游戏配置（`kotone-core` 的 `resources/profiles`，ADR 069 第 4 期随旧的游戏配置一起删了）：删以前原样拷进
/// `tests/fixtures/old-profiles/`，对拍和升级测试照它（老用户磁盘上的就是这个样子）。
fn old_builtin(id: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/old-profiles")
        .join(format!("{id}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn keys(open: &str) -> KeySequence {
    serde_json::from_value(json!({"open": open, "send": "Enter", "pre_open_ms": 20, "pre_paste_ms": 20, "pre_send_ms": 100}))
        .unwrap()
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| w.to_string()).collect()
}

/// 逐项对拍：游戏库里每个自带游戏（和“没对上游戏时”那一份）的聊天键、等待、粘贴、频道、控制台通道、热词、聊天区，和以前
/// 本体自带的游戏配置一样（发到游戏聊天、识别热词的行为不变）。
#[test]
fn library_data_matches_the_old_built_in_profiles_field_by_field() {
    let library = Library::builtin_only();
    for (old_id, id) in [
        ("lol", "lol"),
        ("dota2", "dota2"),
        ("cs2", "cs2"),
        ("genshin", "genshin"),
        ("zzz", "zzz"),
        ("generic", ANY),
    ] {
        let old = old_builtin(old_id);
        let now = library.chat(id).unwrap_or_else(|| panic!("{id}"));
        let k = &now.keys;
        let at = |field: &str| format!("{old_id}.{field}");
        assert_eq!(k.open, old["openChatKey"], "{}", at("openChatKey"));
        assert_eq!(k.send, old["sendKey"], "{}", at("sendKey"));
        assert_eq!(
            k.pre_open_ms,
            old["preOpenDelayMs"],
            "{}",
            at("preOpenDelayMs")
        );
        assert_eq!(
            k.pre_paste_ms,
            old["prePasteDelayMs"],
            "{}",
            at("prePasteDelayMs")
        );
        assert_eq!(
            k.pre_send_ms,
            old["preSendDelayMs"],
            "{}",
            at("preSendDelayMs")
        );
        assert_eq!(
            k.paste,
            old["preferClipboardPaste"].as_bool().unwrap_or(false),
            "{}",
            at("preferClipboardPaste")
        );
        assert_eq!(
            k.console.is_some(),
            old.get("consoleChat").is_some_and(|c| !c.is_null()),
            "{}",
            at("consoleChat")
        );
        let old_channels = old["channels"].as_array().cloned().unwrap_or_default();
        assert_eq!(k.channels.len(), old_channels.len(), "{}", at("channels"));
        for (new, old) in k.channels.iter().zip(&old_channels) {
            assert_eq!(new.id, old["id"], "{}", at("channels.id"));
            assert_eq!(
                new.label,
                old["displayName"],
                "{}",
                at("channels.displayName")
            );
            assert_eq!(
                new.open.as_deref(),
                old["openChatKey"].as_str(),
                "{}",
                at("channels.openChatKey")
            );
            assert_eq!(
                new.prefix.as_deref(),
                old["textPrefix"].as_str(),
                "{}",
                at("channels.textPrefix")
            );
            assert_eq!(
                new.default,
                old["default"].as_bool().unwrap_or(false),
                "{}",
                at("channels.default")
            );
            assert_eq!(
                new.console.as_deref(),
                old["consoleCommand"].as_str(),
                "{}",
                at("channels.consoleCommand")
            );
        }
        let old_words: Vec<String> = serde_json::from_value(old["hotwords"].clone()).unwrap();
        assert_eq!(now.hotwords, old_words, "{}", at("hotwords"));
        assert!(now.removed_builtin_hotwords.is_empty());
        assert_eq!(
            now.chat_region.is_some(),
            old.get("chatRegion").is_some_and(|r| !r.is_null()),
            "{}",
            at("chatRegion")
        );
        if id != ANY {
            let game = library.get(id).unwrap();
            assert_eq!(game.name, old["displayName"], "{}", at("displayName"));
            assert_eq!(
                json!(game.process_names),
                old["processNames"],
                "{}",
                at("processNames")
            );
        }
    }
    // 状态表里的 `chat`：五个自带游戏各一份，加上没对上游戏时那一份
    let methods = library.chat_methods();
    let ids: Vec<&str> = methods.keys().map(String::as_str).collect();
    assert_eq!(ids, ["*", "cs2", "dota2", "genshin", "lol", "zzz"]);
}

/// 玩家改的只记改了的：自带游戏上和自带的一样的按键不记，热词只记加了删了哪些；改名字、进程名这些不动聊天方法；恢复原样
/// 连聊天方法一起恢复。没设过按键的自己加的游戏用没对上游戏时那一份。
#[test]
fn the_player_s_changes_are_kept_apart_from_the_built_in_data() {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path());
    let lol = library.chat("lol").unwrap();
    let mut changed = lol.keys.clone();
    changed.pre_send_ms = 150;
    let mut hotwords = lol.hotwords.clone();
    let gone = hotwords.remove(0);
    hotwords.push("我的词".into());
    let region = Region {
        x: 0.0,
        y: 0.5,
        width: 0.4,
        height: 0.4,
    };
    library
        .save_chat("lol", &changed, &hotwords, Some(region))
        .unwrap();
    let now = library.chat("lol").unwrap();
    assert_eq!(now.keys.pre_send_ms, 150);
    assert_eq!(now.hotwords, hotwords);
    assert_eq!(now.removed_builtin_hotwords, std::slice::from_ref(&gone));
    assert_eq!(now.chat_region, Some(region));
    assert_eq!(library.get("lol").unwrap().chat_region, Some(region));
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(root.path().join("games.json")).unwrap())
            .unwrap();
    let entry = &file["games"][0];
    assert_eq!(entry["hotwordsAdded"], json!(["我的词"]));
    assert_eq!(entry["hotwordsRemoved"], json!([gone]));
    assert!(entry.get("chat").is_some());
    // 认游戏那几项改了，聊天方法留着
    library
        .save(
            &Edit {
                id: "lol".into(),
                name: "英雄联盟".into(),
                process_names: vec!["League of Legends.exe".into()],
                launch_path: "D:/lol.exe".into(),
                icon: Some("lol-kotone.webp".into()),
            },
            None,
        )
        .unwrap();
    assert_eq!(library.chat("lol").unwrap(), now);
    // 和自带的一样：不记
    library
        .save_chat("lol", &lol.keys, &lol.hotwords, Some(region))
        .unwrap();
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(root.path().join("games.json")).unwrap())
            .unwrap();
    assert!(
        file["games"][0].get("chat").is_none() && file["games"][0].get("hotwordsAdded").is_none()
    );
    // 恢复原样
    library.reset("lol").unwrap();
    assert_eq!(library.chat("lol").unwrap(), lol);
    // 按键不合规矩：不存
    let mut slow = lol.keys.clone();
    slow.pre_open_ms = 2500;
    assert!(library.save_chat("lol", &slow, &[], None).is_err());
    // 自己加的游戏没设过按键：用没对上游戏时那一份；设了就有自己的一份（状态表里也有）
    library
        .save(
            &Edit {
                id: "mine".into(),
                name: "我的游戏".into(),
                process_names: vec!["Mine.exe".into()],
                launch_path: String::new(),
                icon: None,
            },
            None,
        )
        .unwrap();
    assert_eq!(
        library.chat("mine").unwrap().keys,
        library.chat(ANY).unwrap().keys
    );
    assert!(!library.chat_methods().contains_key("mine"));
    library
        .save_chat("mine", &keys("T"), &words(&["我的词"]), None)
        .unwrap();
    assert_eq!(library.chat_methods()["mine"].open, "T");
    assert_eq!(library.hotwords("mine"), ["我的词"]);
    // 没对上游戏时那一份也能改
    library
        .save_chat(ANY, &keys("Y"), &words(&["通用的词"]), None)
        .unwrap();
    assert_eq!(library.chat_methods()[ANY].open, "Y");
    assert_eq!(library.hotwords(ANY), ["通用的词"]);
    assert!(library.save_chat("nope", &keys("T"), &[], None).is_err());
}

/// 导出带上聊天方法、热词、聊天区，导入照文件的；文件里的按键不合规矩整个不导入（认游戏那几项也不动）。
#[test]
fn export_and_import_carry_chat_and_hotwords() {
    let here = tempfile::tempdir().unwrap();
    let library = Library::open(here.path().join("data"));
    library
        .save(
            &Edit {
                id: "mine".into(),
                name: "我的游戏".into(),
                process_names: vec!["Mine.exe".into()],
                launch_path: String::new(),
                icon: None,
            },
            None,
        )
        .unwrap();
    let region = Region {
        x: 0.1,
        y: 0.6,
        width: 0.3,
        height: 0.3,
    };
    let mut data = keys("T");
    data.channels = serde_json::from_value(json!([
        {"id": "team", "label": "队伍", "default": true},
        {"id": "all", "label": "所有人", "open": "Y"}
    ]))
    .unwrap();
    library
        .save_chat("mine", &data, &words(&["大招", "闪现"]), Some(region))
        .unwrap();
    let exported = library.export("mine").unwrap();
    assert_eq!(exported["chat"]["open"], "T");
    assert_eq!(exported["chat"]["channels"][1]["open"], "Y");
    assert_eq!(exported["hotwords"], json!(["大招", "闪现"]));
    assert_eq!(exported["chatRegion"]["y"], 0.6);
    let file = here.path().join("mine.json");
    std::fs::write(&file, exported.to_string()).unwrap();

    let there = tempfile::tempdir().unwrap();
    let other = Library::open(there.path().join("data"));
    other.import_file(&file).unwrap();
    let chat = other.chat("mine").unwrap();
    assert_eq!(chat.keys, data);
    assert_eq!(chat.hotwords, ["大招", "闪现"]);
    assert_eq!(chat.chat_region, Some(region));
    assert_eq!(other.get("mine").unwrap().chat_region, Some(region));

    // 按键不合规矩：整个不导入
    let mut bad = exported.clone();
    bad["id"] = json!("bad");
    bad["processNames"] = json!(["Bad.exe"]);
    bad["chat"]["pre_open_ms"] = json!(9000);
    std::fs::write(&file, bad.to_string()).unwrap();
    let error = other.import_file(&file).unwrap_err();
    assert!(error.contains("chat"), "{error}");
    assert!(other.get("bad").is_none());
    // 第 1b 期导出的（没有 chat、hotwords）：聊天方法照游戏库原来的
    let mut plain = exported.clone();
    plain.as_object_mut().unwrap().remove("chat");
    plain.as_object_mut().unwrap().remove("hotwords");
    plain.as_object_mut().unwrap().remove("chatRegion");
    plain["name"] = json!("改了名");
    std::fs::write(&file, plain.to_string()).unwrap();
    other.import_file(&file).unwrap();
    assert_eq!(other.get("mine").unwrap().name, "改了名");
    assert_eq!(other.chat("mine").unwrap().keys, data);
}

fn write(dir: &Path, name: &str, value: Value) {
    std::fs::write(
        dir.join(name),
        serde_json::to_string_pretty(&value).unwrap(),
    )
    .unwrap();
}

/// 升级到 0.2.0（ADR 072 搬迁表“聊天键、频道、控制台、延时、粘贴、热词”那一行）：自带游戏玩家改过的、自己加的游戏的、“通用”
/// 的聊天键和热词搬进游戏库，只搬一次；没改的不记；旧的等待压进规矩并说一声；自带热词只记玩家加的和明说删掉的；删掉了的
/// 自带游戏不搬。旧文件不动。
#[test]
fn upgrading_moves_old_chat_keys_and_hotwords_once() {
    let home = tempfile::tempdir().unwrap();
    let profiles = home.path().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    // 英雄联盟：所有人频道换了键、加了一个词、删了一个自带的词；文件里缺的自带词（后来才有的）不算删
    let mut lol = old_builtin("lol");
    lol["channels"][1]["openChatKey"] = json!("Shift+Y");
    let base = chat::builtin_hotwords("lol");
    let mut file_words: Vec<String> = base[2..].to_vec();
    file_words.push("我的连招".into());
    lol["hotwords"] = json!(file_words);
    lol["removedBuiltinHotwords"] = json!([base[0].clone()]);
    write(&profiles, "lol.json", lol);
    // Dota 2：等待超了（旧的每个最多 5 秒）、开了控制台通道
    let mut dota = old_builtin("dota2");
    dota["preSendDelayMs"] = json!(4000);
    dota["consoleChat"] = json!({"cfgDir": "game/dota/cfg", "triggerKey": "F22"});
    dota["channels"][0]["consoleCommand"] = json!("say_team");
    write(&profiles, "dota2.json", dota);
    // 原神：没动（ensure_bundled_profiles 写出来的样子）
    write(&profiles, "genshin.json", old_builtin("genshin"));
    // CS2 删掉了
    write(&profiles, "cs2.json", old_builtin("cs2"));
    std::fs::write(profiles.join(".cs2-deleted"), []).unwrap();
    // 通用：开框键换成 T、加了热词
    let mut generic = old_builtin("generic");
    generic["openChatKey"] = json!("T");
    generic["hotwords"] = json!(["通用的词"]);
    write(&profiles, "generic.json", generic);
    // 自己加的游戏（认游戏那几项第 1b 期已经搬过）
    write(
        &profiles,
        "p1.json",
        json!({"id": "p1", "displayName": "星穹铁道", "processNames": ["StarRail.exe"],
            "openChatKey": "Enter", "sendKey": "Enter", "preOpenDelayMs": 30, "prePasteDelayMs": 30,
            "preSendDelayMs": 120, "preferClipboardPaste": true, "hotwords": ["开拓者"],
            "chatRegion": {"x": 0.0, "y": 0.5, "width": 0.4, "height": 0.4}}),
    );
    let library = Library::open(home.path().join("data"));
    library.import_old_profiles(&profiles).unwrap();
    let before: Vec<u8> = std::fs::read(profiles.join("lol.json")).unwrap();

    let notes = library.import_old_chat(&profiles).unwrap().unwrap();
    // 英雄联盟
    let lol = library.chat("lol").unwrap();
    assert_eq!(lol.keys.channels[1].open.as_deref(), Some("Shift+Y"));
    assert!(lol.hotwords.contains(&"我的连招".to_string()));
    assert!(!lol.hotwords.contains(&base[0]), "明说删掉的");
    assert!(lol.hotwords.contains(&base[1]), "文件里缺的自带词不算删");
    assert_eq!(lol.removed_builtin_hotwords, [base[0].clone()]);
    // Dota 2：压进规矩，控制台通道搬过来
    let dota = library.chat("dota2").unwrap();
    assert_eq!(dota.keys.pre_send_ms, 2000);
    assert!(dota.keys.pre_open_ms + dota.keys.pre_paste_ms + dota.keys.pre_send_ms < 3000);
    let console = dota.keys.console.clone().unwrap();
    assert_eq!(
        (console.cfg_dir.as_str(), console.trigger_key.as_str()),
        ("game/dota/cfg", "F22")
    );
    assert_eq!(dota.keys.channels[0].console.as_deref(), Some("say_team"));
    // 原神没动：不记；CS2 删掉了：不搬
    assert_eq!(
        library.chat("genshin").unwrap().keys,
        chat::builtin_keys("genshin").unwrap()
    );
    assert!(library.chat("cs2").is_none());
    // 通用 → 没对上游戏时那一份
    let any = library.chat(ANY).unwrap();
    assert_eq!(any.keys.open, "T");
    assert_eq!(any.hotwords, ["通用的词"]);
    // 自己加的游戏
    let p1 = library.chat("p1").unwrap();
    assert_eq!(
        (p1.keys.pre_open_ms, p1.keys.pre_send_ms, p1.keys.paste),
        (30, 120, true)
    );
    assert_eq!(p1.hotwords, ["开拓者"]);
    assert_eq!(p1.chat_region.map(|r| r.y), Some(0.5));
    assert_eq!(library.chat_methods()["p1"].pre_open_ms, 30);
    // 升级说明：每个搬了的一笔，压过的说一声
    assert_eq!(notes.len(), 4, "{notes:#?}");
    assert!(notes
        .iter()
        .any(|n| n.contains("League of Legends") && n.contains("热词")));
    assert!(notes
        .iter()
        .any(|n| n.contains("Dota 2") && n.contains("2000 毫秒")));
    assert!(notes.iter().any(|n| n.contains("通用")));
    assert!(notes.iter().any(|n| n.contains("星穹铁道")));
    // 只搬一次；旧文件不动
    assert_eq!(library.import_old_chat(&profiles).unwrap(), None);
    assert_eq!(std::fs::read(profiles.join("lol.json")).unwrap(), before);
    // 新装的：没有旧目录，没东西可搬
    let fresh = tempfile::tempdir().unwrap();
    let fresh_library = Library::open(fresh.path().join("data"));
    assert_eq!(
        fresh_library
            .import_old_chat(&fresh.path().join("profiles"))
            .unwrap(),
        Some(Vec::new())
    );
}

// ---------------------------------------------------------------- 工具、状态表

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

async fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "等不到：{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// `channel.next`：按声明的顺序循环（从默认的下一个开始），不给游戏是在前台的那个；只有一个频道的不切；切到的写进状态表
/// `channel`。`hotwords`：这个游戏生效的热词，`*` 是没对上游戏时的。状态表 `chat` 跟着玩家改的变。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_next_hotwords_and_the_chat_state() {
    let root = tempfile::tempdir().unwrap();
    let system = Arc::new(FakeSystem::default());
    system.set(&["explorer.exe", "dota2.exe"], Some("dota2.exe"));
    let host = host_in(&system, root.path()).await;
    wait_until("前台是 Dota 2", || {
        host.state().is_some_and(|s| s["foreground"] == "dota2")
    })
    .await;
    let out = call(&host, "channel.next", json!({})).await;
    assert_eq!(
        (
            out["game"].clone(),
            out["channel"].clone(),
            out["label"].clone()
        ),
        (json!("dota2"), json!("all"), json!("所有人"))
    );
    assert_eq!(host.state().unwrap()["channel"]["dota2"], "all");
    let out = call(&host, "channel.next", json!({"game": "dota2"})).await;
    assert_eq!(out["channel"], "team");
    let out = call(&host, "channel.next", json!({"game": "genshin"})).await;
    assert_eq!(out["switched"], false);
    let out = host
        .call_tool("game-library.channel.next", json!({"game": "nope"}))
        .await
        .unwrap();
    assert!(out.is_error);

    let lol = call(&host, "hotwords", json!({"game": "lol"})).await;
    assert_eq!(lol["words"], json!(chat::builtin_hotwords("lol")));
    assert_eq!(
        call(&host, "hotwords", json!({"game": "*"})).await["words"],
        json!([])
    );

    // 玩家改了没对上游戏时那一份：状态表 `chat` 下一轮跟着变
    assert_eq!(host.state().unwrap()["chat"]["*"]["open"], "Enter");
    Library::open(root.path().join("data"))
        .save_chat(ANY, &keys("T"), &[], None)
        .unwrap();
    wait_until("状态表里的按键跟着变", || {
        host.state().is_some_and(|s| s["chat"]["*"]["open"] == "T")
    })
    .await;
    host.close().await;
}
