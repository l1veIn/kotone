use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use super::storage::*;
use super::*;

/// 测试程序拿不到玩家真实的 `~/.kotone`：没设 `KOTONE_HOME` 时是这个测试进程自己的临时目录。
#[test]
fn test_binary_never_resolves_the_real_kotone_home() {
    let home = test_process_home().expect("cargo 的测试程序应被认出来");
    assert!(
        home.ends_with(Path::new("kotone-test-home").join(std::process::id().to_string())),
        "{}",
        home.display()
    );
    let real = dirs::home_dir().unwrap().join(".kotone");
    assert_ne!(home, &real);
    if !matches!(std::env::var_os(HOME_ENV), Some(v) if !v.is_empty()) {
        assert_eq!(kotone_dir(), *home);
        assert_eq!(isolated_home().as_ref(), Some(home));
        assert_eq!(config_path(), home.join("config.json"));
    }
}

/// 只认 cargo 的测试程序（新旧两种布局、doctest）；`pnpm dev` 和真机脚本跑的
/// `target/debug/kotone.exe`、安装版、example 都照旧用 `~/.kotone`。
#[test]
fn test_binary_tmp_only_matches_cargo_test_binaries() {
    let temp = Path::new("/tmp-root");
    let tmp = |exe: &str| test_binary_tmp(Path::new(exe), temp);
    let target_tmp = Some(PathBuf::from("/r/target/tmp"));
    assert_eq!(
        tmp("/r/target/debug/deps/orchestrator-0123456789abcdef.exe"),
        target_tmp
    );
    assert_eq!(
        tmp("/r/target/debug/build/kotone-core/0123456789abcdef/out/kotone_core-0123456789abcdef.exe"),
        target_tmp
    );
    assert_eq!(
        tmp("/r/target/x86_64-pc-windows-msvc/release/deps/history-fedcba9876543210"),
        Some(PathBuf::from("/r/target/x86_64-pc-windows-msvc/tmp"))
    );
    assert_eq!(
        tmp("/tmp-root/rustdoctestAbC123/rust_out.exe"),
        Some(temp.to_path_buf())
    );
    for not_test in [
        "/r/target/debug/kotone.exe",
        "/r/target/debug/kotone-cli.exe",
        "/r/target/release/kotone.exe",
        "/r/target/debug/examples/stdio_server.exe",
        "/r/target/debug/deps/kotone-cli.exe",
        "/r/target/debug/deps/kotone-0123456789abcdeg.exe",
        "/r/target/debug/build/kotone-core/0123456789abcdef/out/kotone_core-fedcba9876543210.exe",
        "/r/target/debug/other/kotone-core/0123456789abcdef/out/kotone_core-0123456789abcdef.exe",
        "/Program Files/Kotone/kotone.exe",
        "/Users/A/AppData/Local/Kotone/kotone-0123456789abcdef.exe",
    ] {
        assert_eq!(tmp(not_test), None, "{not_test}");
    }
}

/// 放歌和左侧栏是新字段（ADR 034）：旧配置没有它们时用默认；旧的 `agent.musicSite` 读到就丢掉；
/// 不认识的音质按默认；“设置”不能隐藏、重复的去掉。
#[test]
fn sidebar_is_a_new_section_and_music_site_is_dropped() {
    // 旧配置：有 agent.musicSite，没有 ui.sidebar
    let mut json = serde_json::to_value(Settings::default()).unwrap();
    json["agent"]["musicSite"] = serde_json::json!("qq");
    json["ui"].as_object_mut().unwrap().remove("sidebar");
    let old: Settings = serde_json::from_value(json).unwrap();
    assert_eq!(old.ui.sidebar, SidebarConfig::default());
    assert!(!serde_json::to_string(&old).unwrap().contains("musicSite"));
    let mut sidebar = SidebarConfig {
        order: vec![
            "plugin:music".into(),
            "plugin:music".into(),
            " ".into(),
            "assistant".into(),
        ],
        hidden: vec!["advanced".into(), "general".into()],
    };
    sidebar.normalize();
    assert_eq!(sidebar.order, vec!["plugin:music", "assistant"]);
    assert_eq!(sidebar.hidden, vec!["general"]);
}

/// 放歌搬进插件（ADR 038 第 4 步）：旧的 `music` 段搬进 `plugins.music.settings`，左侧栏的 `music`
/// 换成 `plugin:music`；新字段已经有了的不覆盖。
/// ADR 058 第 2 期（ADR 072 的对照表）：她的 `speak` 并进了 `say`，玩家给 `speak` 设的权限规则跟到 `say` 上。
#[test]
fn permission_rules_for_renamed_tools_follow_the_new_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"agent":{"permissions":{"rules":{"speak":"deny","web.search":"ask"}}}}"#,
    )
    .unwrap();
    let rules = load_from(&path).agent.permissions.rules;
    assert_eq!(rules.get("say"), Some(&crate::agent::Rule::Deny));
    assert!(!rules.contains_key("speak"));
    assert_eq!(rules.get("web.search"), Some(&crate::agent::Rule::Ask));
}

/// ADR 069 第 4 期审查 3：老配置里的“当前游戏配置”读的时候丢掉，但还没记过最近在玩的游戏时照它记一次；记过了不盖，
/// “通用”不算游戏。
#[test]
fn the_old_active_game_becomes_the_last_played_one_once() {
    use crate::known_games::{last_played_in, remember_played_in};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, r#"{"activeProfileId":"generic"}"#).unwrap();
    let _ = load_from(&path);
    assert_eq!(last_played_in(dir.path()), None, "通用不是游戏");
    std::fs::write(&path, r#"{"activeProfileId":"minesim"}"#).unwrap();
    let _ = load_from(&path);
    assert_eq!(last_played_in(dir.path()).as_deref(), Some("minesim"));
    remember_played_in(dir.path(), "farmsim");
    let _ = load_from(&path);
    assert_eq!(
        last_played_in(dir.path()).as_deref(),
        Some("farmsim"),
        "记过了不盖"
    );
}

/// 事务里崩了一次（锁中毒）：以后照样能读、能存（第 4 步 10b 审查）。
#[test]
fn a_panic_inside_a_settings_transaction_does_not_break_later_saves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let current = Arc::new(RwLock::new(Settings::default()));
    let repo = SettingsRepository::new_at(current.clone(), path.clone());
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = repo.update(|_| panic!("升级的一步崩了"));
    }));
    assert!(crashed.is_err());
    // 读设置的锁也中毒一次（写的时候崩了）
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = current.write().unwrap();
        panic!("写的时候崩了");
    }));
    assert!(poisoned.is_err() && current.is_poisoned());
    let saved = repo
        .update(|next| {
            next.language = "en".into();
            Ok(())
        })
        .unwrap();
    assert_eq!(saved.language, "en");
    assert_eq!(repo.snapshot().language, "en");
    assert_eq!(load_from(&path).language, "en");
}

#[test]
fn peeking_at_elevation_reads_the_two_fields_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let listing = |dir: &Path| {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    };
    // 没有配置：照默认，不写出默认配置
    assert_eq!(peek_elevation(&path), (true, 0));
    assert!(listing(dir.path()).is_empty());
    // rc.17 的配置带着旧的“当前游戏配置”：读到两项，不记 last-game.json，原文不动
    let old = r#"{"runAsAdminOnStart": false, "adminPromptRevision": 2, "activeProfileId": "lol"}"#;
    std::fs::write(&path, old).unwrap();
    assert_eq!(peek_elevation(&path), (false, 2));
    assert_eq!(listing(dir.path()), ["config.json"]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
    // 合法 JSON 但配置项不合法（load 会改名 .corrupt、写默认配置）：照读两项，不改名、不写
    let bad = r#"{"runAsAdminOnStart": true, "adminPromptRevision": 1, "automationStopHotkey": 5, "activeProfileId": "lol"}"#;
    std::fs::write(&path, bad).unwrap();
    assert_eq!(peek_elevation(&path), (true, 1));
    assert_eq!(listing(dir.path()), ["config.json"]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
    // 对照：同一份交给 load 会写盘
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("config.json"), bad).unwrap();
    let _ = load_from(&other.path().join("config.json"));
    assert_ne!(listing(other.path()), ["config.json"], "load 会写盘");
    // 读不懂的 JSON：照默认，不动
    std::fs::write(&path, "{坏的").unwrap();
    assert_eq!(peek_elevation(&path), (true, 0));
    assert_eq!(listing(dir.path()), ["config.json"]);
}

#[test]
fn admin_prompt_revision_is_a_new_field_and_old_answers_are_kept() {
    // ADR 044 D1：旧配置没有 adminPromptRevision = 0（还没用新说法问过）；写过的 runAsAdminOnStart 照原样读，
    // 没写的按新默认（开）；两个旧的“不再提示”照原样留着（只加不改，原则 19）
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"runAsAdminOnStart":false,"adminPromptDismissed":true,"autoAdminPromptDismissed":true}"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert!(!s.run_as_admin_on_start);
    assert_eq!(s.admin_prompt_revision, 0);
    assert!(s.admin_prompt_dismissed && s.auto_admin_prompt_dismissed);
    std::fs::write(&path, r#"{"language":"zh"}"#).unwrap();
    let s = load_from(&path);
    assert!(s.run_as_admin_on_start, "没写的按新默认");
    assert_eq!(s.admin_prompt_revision, 0);
    // 记下问过：写回去、读回来
    let mut answered = s.clone();
    answered.admin_prompt_revision = 1;
    answered.run_as_admin_on_start = false;
    let json = serde_json::to_value(&answered).unwrap();
    assert_eq!(json["adminPromptRevision"], 1);
    assert_eq!(json["runAsAdminOnStart"], false);
    let back: Settings = serde_json::from_value(json).unwrap();
    assert_eq!(back.admin_prompt_revision, 1);
    assert!(!back.run_as_admin_on_start);
}

#[test]
fn old_music_settings_and_sidebar_move_into_the_music_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"music":{"quality":"lossless","volume":12},"ui":{"sidebar":{"order":["music","assistant"],"hidden":["music"]}}}"#,
    )
    .unwrap();
    let s = load_from(&path);
    let settings = &s.plugins["music"].settings;
    assert_eq!(settings["quality"], "lossless");
    assert_eq!(settings["volume"], 12);
    assert!(s.plugin_enabled("music", true), "开关没写：按清单默认");
    assert_eq!(s.ui.sidebar.order, vec!["plugin:music", "assistant"]);
    assert_eq!(s.ui.sidebar.hidden, vec!["plugin:music"]);
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.contains(r#""music":{"quality""#), "{text}");

    std::fs::write(
        &path,
        r#"{"music":{"volume":12},"plugins":{"music":{"settings":{"volume":40}}}}"#,
    )
    .unwrap();
    assert_eq!(load_from(&path).plugins["music"].settings["volume"], 40);

    // 没有旧字段：不写空段
    assert!(!serde_json::to_string(&Settings::default())
        .unwrap()
        .contains(r#""music""#));
}

/// 插件（ADR 038）：旧的 `lol.enabled` 读进来时搬到 `plugins.lol.sources.client`，之后不再写 `lol`；
/// 已经有新字段的不被旧字段覆盖；没写的开关按清单默认。
#[test]
fn old_voice_chat_is_parked_for_the_game_voice_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"voiceChat":{"enabled":true,"includeMic":false,"micGain":150,"previousDefaultMic":"{0.0.1}"}}"#,
    )
    .unwrap();
    let s = load_from(&path);
    // 原样挪进插件的设置（换成插件的开关和设置、断言见 plugins/game-voice/src/upgrade.rs 的同名测试）
    let parked = &s.plugins["game-voice"].settings[RETIRED_GAME_VOICE];
    assert_eq!(
        parked,
        &serde_json::json!({"enabled":true,"includeMic":false,"micGain":150,"previousDefaultMic":"{0.0.1}"})
    );
    assert_eq!(s.plugins["game-voice"].enabled, None, "开关由插件的升级给");
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.starts_with(r#"{"voiceChat""#), "{text}");
    // 存了再读：还在插件那里，不回顶层、不挪两遍
    save_to(&path, &s).unwrap();
    let again = load_from(&path);
    assert_eq!(
        &again.plugins["game-voice"].settings[RETIRED_GAME_VOICE],
        parked
    );
    assert!(read_raw(&path).get("voiceChat").is_none());

    // 新字段已经有了：旧字段不覆盖（插件的开关、rc 存的设置原样留着；插件升级时也不让旧段盖掉它们）
    std::fs::write(
        &path,
        r#"{"voiceChat":{"enabled":true,"micGain":150},"plugins":{"game-voice":{"enabled":false,"settings":{"micGain":80}}}}"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert!(!s.plugin_enabled("game-voice", true));
    assert_eq!(s.plugins["game-voice"].settings["micGain"], 80);

    // 没有旧字段：不写空段
    let fresh = Settings::default();
    assert!(!serde_json::to_string(&fresh)
        .unwrap()
        .contains("game-voice"));
}

#[test]
fn old_lol_switch_moves_into_the_lol_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, r#"{"lol":{"enabled":false}}"#).unwrap();
    let s = load_from(&path);
    assert!(!s.plugin_source_enabled("lol", "client", true));
    assert!(s.plugin_source_enabled("lol", "stats", true));
    assert!(s.plugin_enabled("lol", true));
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.contains("\"lol\":{\"enabled\""), "{text}");
    assert!(
        text.contains(r#""plugins":{"lol":{"sources":{"client":false}}}"#),
        "{text}"
    );

    // 新字段已经有了：旧字段不覆盖
    std::fs::write(
        &path,
        r#"{"lol":{"enabled":false},"plugins":{"lol":{"sources":{"client":true},"settings":{"x":1}}}}"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert!(s.plugin_source_enabled("lol", "client", false));
    assert_eq!(s.plugins["lol"].settings["x"], 1);

    // 旧版里开着（默认）：也搬过去，等于默认
    std::fs::write(&path, r#"{"lol":{"enabled":true}}"#).unwrap();
    assert!(load_from(&path).plugin_source_enabled("lol", "client", false));

    // 没有旧字段、没有新字段：按清单默认，不写空段
    let fresh = Settings::default();
    assert!(fresh.plugins.is_empty());
    assert!(fresh.plugin_enabled("music", true));
    assert!(!fresh.plugin_enabled("music", false));
    assert!(serde_json::to_string(&fresh)
        .unwrap()
        .contains(r#""plugins":{}"#));
}

/// 插件的“风险和许可”弹窗看过第几版（ADR 043 D8）：新字段，旧配置读进来是 0（没看过）、不写出去；
/// 记过的写回去、读回来；别的字段照旧。
#[test]
fn plugin_risk_seen_is_a_new_field() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"plugins":{"lol":{"sources":{"control":true},"pushes":{"opening":false}}}}"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert_eq!(s.plugins["lol"].risk_seen, 0);
    assert!(s.plugin_source_enabled("lol", "control", false));
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.contains("riskSeen"), "{text}");

    let mut seen = s.clone();
    seen.plugins.get_mut("lol").unwrap().risk_seen = 1;
    let json = serde_json::to_value(&seen).unwrap();
    assert_eq!(json["plugins"]["lol"]["riskSeen"], 1);
    assert_eq!(json["plugins"]["lol"]["pushes"]["opening"], false);
    let back: Settings = serde_json::from_value(json).unwrap();
    assert_eq!(back.plugins["lol"].risk_seen, 1);
    // 以前的推送开关照样读回来（只给升级读）
    assert_eq!(back.plugins["lol"].pushes.get("opening"), Some(&false));
}

/// 浏览器插件是新字段（ADR 031）：旧配置没有它时为空；写进去的能原样读回；只写了路径的条目默认启用。
#[test]
fn browser_extensions_are_a_new_optional_section() {
    let old: Settings = serde_json::from_value(serde_json::json!({
        "hotkey": {"key": "F8", "mode": "hold"},
        "audioDeviceId": "",
        "sttEngine": "",
        "engineOptions": {},
        "autoSend": true,
        "activeProfileId": null,
        "language": "zh",
        "evalRecording": false,
        "runAsAdminOnStart": false
    }))
    .unwrap();
    assert!(old.browser.extensions.is_empty() && old.browser.pending_uninstall.is_empty());
    let mut s = Settings::default();
    s.browser.extensions.push(BrowserExtensionConfig {
        id: "abc".into(),
        path: r"C:\ext\adblock".into(),
        name: "去广告".into(),
        enabled: false,
        installed_id: Some("edge-id".into()),
    });
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json["browser"]["extensions"][0]["installedId"], "edge-id");
    let back: Settings = serde_json::from_value(json).unwrap();
    assert_eq!(back.browser, s.browser);
    let minimal: BrowserExtensionConfig =
        serde_json::from_value(serde_json::json!({"path": "C:/ext"})).unwrap();
    assert!(minimal.enabled && minimal.installed_id.is_none());
}

/// 内置浏览器的开关（设置 → 浏览器，ADR 038）是新字段：默认开；旧配置没有 `browser` 段、或者段里只有扩展
/// （0.2.0-rc 写的）都按开着读，扩展原样留着；关掉写成 `browser.enabled = false`，能读回。
#[test]
fn browser_switch_is_a_new_field_that_defaults_to_on() {
    assert!(Settings::default().browser.enabled);
    assert_eq!(
        serde_json::to_value(Settings::default()).unwrap()["browser"]["enabled"],
        true
    );
    let base = serde_json::json!({
        "hotkey": {"key": "F8", "mode": "hold"},
        "audioDeviceId": "",
        "sttEngine": "",
        "engineOptions": {},
        "autoSend": true,
        "activeProfileId": null,
        "language": "zh",
        "evalRecording": false,
        "runAsAdminOnStart": false
    });
    let old: Settings = serde_json::from_value(base.clone()).unwrap();
    assert!(old.browser.enabled);
    let mut rc = base.clone();
    rc["browser"] =
        serde_json::json!({"extensions": [{"path": "C:/ext/adblock", "name": "去广告"}]});
    let rc: Settings = serde_json::from_value(rc).unwrap();
    assert!(rc.browser.enabled);
    assert_eq!(rc.browser.extensions[0].name, "去广告");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut off = base;
    off["browser"] = serde_json::json!({"enabled": false});
    std::fs::write(&path, off.to_string()).unwrap();
    let loaded = load_from(&path);
    assert!(!loaded.browser.enabled);
    assert!(loaded.browser.extensions.is_empty());
    let json = serde_json::to_value(&loaded).unwrap();
    assert_eq!(json["browser"]["enabled"], false);
}

const OLD_QWEN: &str = r#"{"id":"old","displayName":"千问","provider":"dashscope","baseUrl":"https://dashscope.aliyuncs.com/compatible-mode/v1","model":"qwen-plus"}"#;

#[test]
fn old_profiles_keep_their_voice_input_settings_but_not_the_reminder_key_or_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let original: serde_json::Value = serde_json::from_str(&format!(
        r#"{{
            "hotkey": {{"key": "F8", "mode": "hold"}},
            "audioDeviceId": "Test microphone",
            "assistant": {{"hotkey": "F9", "interactionMode": "dictation", "connectionId": "old",
                          "speechEngine": "kokoro", "defaultDelivery": ["danmaku"]}},
            "connections": [{OLD_QWEN}],
            "ui": {{"firstRunCompleted": false, "autoStart": true}},
            "lowerSpeakerVolumeWhileListening": true
        }}"#
    ))
    .unwrap();
    std::fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();
    let old = load_from(&path);
    assert!(!old.ui.first_run_completed);
    assert!(old.ui.auto_start);
    assert_eq!(old.audio_device_id, "Test microphone");
    // 旧提醒助手的键和连接不留给她（ADR 052）；连接本身还在「API 连接」里
    assert_eq!(old.assistant.hotkey, "");
    assert_eq!(old.assistant.connection_id, "");
    assert_eq!(old.call_hotkey(), "");
    assert_eq!(old.companion_connection_id(), "");
    assert_eq!(old.connections.len(), 1);
    assert_eq!(old.connections[0].id, "old");
    assert_eq!(
        old.assistant.speech_engine,
        crate::assistant::SpeechEngine::Kokoro
    );
    // 回答方式挪到了 output.defaultDelivery（ADR 061 第 5 期）：旧位置的值迁过来
    assert_eq!(
        old.output.default_delivery,
        vec![crate::output::DeliveryKind::Danmaku]
    );
    assert!(old.lower_speaker_volume_while_listening);
    // 读取不改文件
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap(),
        original
    );
    // 说话键（语音输入删了，程序不读）保存下来了，留给 ADR 072 搬
    let saved_path = dir.path().join("saved.json");
    save_to(&saved_path, &old).unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&saved_path).unwrap()).unwrap();
    assert_eq!(
        saved["plugins"]["voice-input"]["settings"]["hotkey"],
        serde_json::json!({"key": "F8", "mode": "hold"})
    );
    // 老用户模式删了（ADR 056 第 3 期）：不再写 ui.legacyUpgrade
    assert!(saved["ui"].get("legacyUpgrade").is_none());
}

#[test]
fn dismissed_profiles_lose_the_reminder_key_and_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"ui":{{"legacyUpgrade":"dismissed","startPage":"voiceInput"}},
                "assistant":{{"hotkey":"F9","connectionId":"old"}},"connections":[{OLD_QWEN}]}}"#
        ),
    )
    .unwrap();
    let dismissed = load_from_with_diagnostic(&path);
    assert!(dismissed.warning.is_none(), "老用户模式的字段照常能读");
    let dismissed = dismissed.settings;
    assert_eq!(dismissed.assistant.hotkey, "");
    assert_eq!(dismissed.assistant.connection_id, "");
    assert_eq!(dismissed.call_hotkey(), "");
    assert_eq!(dismissed.connections[0].id, "old");
    // 存一次再读：旧连接还是不是她的；老用户模式的两个字段不再写回（ADR 056 第 3 期）
    save_to(&path, &dismissed).unwrap();
    let disk: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(disk["ui"].get("legacyUpgrade").is_none());
    assert!(disk["ui"].get("startPage").is_none());
    let again = load_from(&path);
    assert_eq!(again.assistant.connection_id, "");
}

#[test]
fn opted_in_profiles_move_her_connection_and_call_key_into_assistant() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"ui":{{"legacyUpgrade":"optedIn"}},"connections":[{OLD_QWEN}],
                "assistant":{{"hotkey":"F9","connectionId":"old","interactionMode":"dictation",
                             "companionBindings":{{"hotkey":"Ctrl+Backquote","connectionId":"game"}}}}}}"#
        ),
    )
    .unwrap();
    let opted_in = load_from(&path);
    assert_eq!(opted_in.assistant.hotkey, "Ctrl+Backquote");
    assert_eq!(opted_in.assistant.connection_id, "game");
    assert_eq!(opted_in.call_hotkey(), "Ctrl+Backquote");
    assert_eq!(opted_in.companion_connection_id(), "game");
    assert_eq!(opted_in.connections[0].id, "old");
    save_to(&path, &opted_in).unwrap();
    let disk: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(disk["ui"].get("legacyUpgrade").is_none());
    assert_eq!(disk["assistant"]["hotkey"], "Ctrl+Backquote");
    assert_eq!(disk["assistant"]["connectionId"], "game");
    assert!(disk["assistant"].get("companionBindings").is_none());
    assert_eq!(load_from(&path).companion_connection_id(), "game");
}

#[test]
fn opted_in_without_bindings_never_hands_her_the_reminder_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        br#"{"ui":{"legacyUpgrade":"optedIn"},"assistant":{"hotkey":"F9","connectionId":"old"}}"#,
    )
    .unwrap();
    let opted_in = load_from(&path);
    assert_eq!(opted_in.assistant.hotkey, "");
    assert_eq!(opted_in.assistant.connection_id, "");
}

#[test]
fn going_back_to_voice_input_clears_her_bindings_too() {
    // 启用过她、又选回“继续使用语音输入法”（老用户模式，已删）：companionBindings 一样去掉，再启用时重新设
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        br#"{"ui":{"legacyUpgrade":"dismissed"},"assistant":{"hotkey":"F9","connectionId":"old",
            "companionBindings":{"hotkey":"Ctrl+Backquote","connectionId":"game"}}}"#,
    )
    .unwrap();
    let dismissed = load_from(&path);
    assert_eq!(dismissed.assistant.hotkey, "");
    assert_eq!(dismissed.assistant.connection_id, "");
    assert_eq!(dismissed.call_hotkey(), "");
    save_to(&path, &dismissed).unwrap();
    let disk: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(disk["assistant"].get("companionBindings").is_none());
}

#[test]
fn old_user_mode_values_written_by_an_older_build_still_read() {
    // 设置接口传进来的旧值（不经过读文件的迁移）也照常能读；老用户模式删了（ADR 056 第 3 期），不再写回
    for raw in [
        r#"{"legacyUpgrade":"optedIn"}"#,
        r#"{"legacyUpgrade":"pending","startPage":"voiceInput","firstRunCompleted":true}"#,
        r#"{"legacyUpgrade":"dismissed","startPage":"somethingNew"}"#,
    ] {
        let ui: UiConfig = serde_json::from_str(raw).unwrap();
        let written = serde_json::to_value(&ui).unwrap();
        assert!(written.get("legacyUpgrade").is_none(), "{raw}");
        assert!(written.get("startPage").is_none(), "{raw}");
    }
    let ui: UiConfig =
        serde_json::from_str(r#"{"legacyUpgrade":"pending","firstRunCompleted":true}"#).unwrap();
    assert!(ui.first_run_completed);
}

#[test]
fn turning_follow_up_off_also_turns_calls_off() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    for (raw, expected) in [
        (r#"{"assistant":{"followUpSeconds":0}}"#, 0),
        (r#"{"assistant":{"followUpSeconds":8}}"#, 30),
        (r#"{"assistant":{"voiceId":"v"}}"#, 30),
        (
            r#"{"assistant":{"followUpSeconds":0,"callIdleSeconds":45}}"#,
            45,
        ),
    ] {
        std::fs::write(&path, raw).unwrap();
        assert_eq!(
            load_from(&path).assistant.call_idle_seconds,
            expected,
            "{raw}"
        );
    }
}

#[test]
fn the_old_default_call_key_moves_to_ctrl_backquote_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    // rc1 的默认 `：改成 Ctrl+`（英雄联盟的“只攻击英雄”键不再被吞）。
    std::fs::write(
        &path,
        br#"{"ui":{"firstRunCompleted":true,"legacyUpgrade":"notNeeded"},"assistant":{"hotkey":"Backquote","callHotkeyDefaulted":true}}"#,
    )
    .unwrap();
    let migrated = load_from(&path);
    assert_eq!(migrated.assistant.hotkey, "Ctrl+Backquote");
    assert_eq!(
        migrated.assistant.call_hotkey_revision,
        crate::assistant::CALL_HOTKEY_REVISION
    );
    // 之后玩家自己设回 `：不再改。
    let mut back = migrated.clone();
    back.assistant.hotkey = "Backquote".into();
    save_to(&path, &back).unwrap();
    assert_eq!(load_from(&path).assistant.hotkey, "Backquote");
    // 自己设过别的键：不动。
    std::fs::write(
        &path,
        br#"{"assistant":{"hotkey":"F9","callHotkeyDefaulted":true}}"#,
    )
    .unwrap();
    assert_eq!(load_from(&path).assistant.hotkey, "F9");
    // 0.1.x 升级用户：启用她以后的呼叫键（以前在 companionBindings）搬过来以后照样改。
    std::fs::write(
        &path,
        br#"{"ui":{"legacyUpgrade":"optedIn"},"assistant":{"hotkey":"F9","companionBindings":{"hotkey":"Backquote","connectionId":"game"}}}"#,
    )
    .unwrap();
    let upgraded = load_from(&path);
    assert_eq!(upgraded.assistant.hotkey, "Ctrl+Backquote");
    assert_eq!(upgraded.call_hotkey(), "Ctrl+Backquote");
    // 全新安装直接是新默认。
    let fresh = load_from(&dir.path().join("fresh.json"));
    assert_eq!(fresh.call_hotkey(), "Ctrl+Backquote");
}

#[test]
fn fresh_profiles_and_previously_opted_in_preview_profiles_keep_new_behavior() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let fresh = load_from(&path);
    assert_eq!(
        fresh.assistant.hotkey,
        crate::assistant::DEFAULT_CALL_HOTKEY
    );
    assert_eq!(
        load_from(&path).assistant.hotkey,
        crate::assistant::DEFAULT_CALL_HOTKEY
    );

    std::fs::write(
        &path,
        br#"{"ui":{"firstRunCompleted":true},"assistant":{"hotkey":"","callHotkeyDefaulted":true}}"#,
    )
    .unwrap();
    let preview = load_from(&path);
    assert!(preview.ui.first_run_completed);
    assert!(preview.assistant.hotkey.is_empty());

    std::fs::write(
        &path,
        br#"{"toolService":{"enabled":true},"ui":{"firstRunCompleted":true}}"#,
    )
    .unwrap();
    let isolated_preview = load_from(&path);
    assert!(isolated_preview.tool_service.enabled);

    std::fs::write(&path, br#"{"assistant":{"hotkey":"F9"}}"#).unwrap();
    let old = load_from(&path);
    assert_eq!(old.assistant.hotkey, "", "旧提醒键不留给她（ADR 052）");
}

#[test]
fn default_values_match_doc() {
    let s = Settings::default();
    assert_eq!(
        s.assistant.interaction_mode,
        crate::assistant::AssistantInteractionMode::PushToTalk
    );
    assert_eq!(
        s.assistant.speech_engine,
        crate::assistant::SpeechEngine::System
    );
    assert_eq!(s.hotkey_backend, HotkeyBackend::Auto);
    assert_eq!(s.audio_device_id, "default");
    assert!(!s.lower_speaker_volume_while_listening);
    assert_eq!(s.stt_engine, "sherpa-streaming");
    assert!(s.active_model_id.is_empty());
    assert!(s.model_configs.is_empty());
    assert_eq!(s.language, "zh");
    assert!(!s.eval_recording);
    assert_eq!(s.vad_silence_ms, 700);
    assert_eq!(s.vad.threshold, 0.5);
    assert_eq!(s.vad.min_speech_ms, 50);
    assert_eq!(s.vad.min_silence_ms, 50);
    assert_eq!(s.hotwords_score, 3.5);
    assert!(s.engine_options["sherpa-streaming"]["provider"] == "cpu");
    assert_eq!(s.session_options("sherpa-streaming")["provider"], "cpu");
    assert_eq!(
        s.session_options("sherpa-onnx-x-asr-zh-en")["provider"],
        "cpu"
    );
    // ADR 044 D1：默认以管理员身份运行，但还没问过（第一次先说明再弹 UAC）
    assert!(s.run_as_admin_on_start);
    assert_eq!(s.admin_prompt_revision, 0);
    // 新装的表里正好呼叫键、停下热键两条（ADR 040 D4；说话跟着语音输入删掉了，ADR 056）
    assert_eq!(s.hotkeys.bindings.len(), 2);
    assert!(!s.admin_prompt_dismissed);
    assert!(!s.auto_admin_prompt_dismissed);
    // 识别记录、文字处理的设置在语音输入插件里（ADR 070 第 1 期；默认的“保留最近 1000 条、只开屏蔽词”由插件的清单锁着，
    // `kotone_plugin_voice_input::settings` 的测试）：本体的设置里没有这两项
    let defaults = serde_json::to_value(&s).unwrap();
    assert!(defaults.get("history").is_none());
    assert!(!s.ui.first_run_completed);
    assert!(!s.ui.auto_start);
    assert!(
        s.models.dir.is_empty(),
        "默认模型目录为空 = ~/.kotone/models"
    );
    assert_eq!(s.download.source, DownloadSource::Auto);
    assert_eq!(s.download.gh_proxy, "https://ghfast.top/");
    assert!(s.diagnostics.recording);
    assert!(defaults.get("postProcessing").is_none());
    assert!(!s.tool_service.enabled, "工具服务必须默认关闭");
}

/// ADR 074 审查：手改 config.json 把避让区写坏了，读的时候只丢那几块、记日志，整份配置不恢复默认。
#[test]
fn broken_avoid_zones_do_not_reset_the_whole_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"toolService":{"enabled":true},"output":{"danmaku":{"fontSize":40},"overlay":{
            "avoidZones":[{"id":"top","space":"screen","rect":[0.0,0.0,1.0,0.05]},{"id":"bad","space":"screen","rect":[1.0,0.0,0.0,1.0]}],
            "gameAvoidZones":{"lol":"坏"}}}}"#,
    )
    .unwrap();
    let loaded = load_from_with_diagnostic(&path);
    assert!(loaded.warning.is_none(), "{:?}", loaded.warning);
    assert!(loaded.settings.tool_service.enabled, "别的设置还在");
    assert_eq!(loaded.settings.output.danmaku.font_size, 40);
    let overlay = &loaded.settings.output.overlay;
    assert_eq!(overlay.avoid_zones.len(), 1);
    assert_eq!(overlay.avoid_zones[0].id, "top");
    assert!(overlay.game_avoid_zones.is_empty());
    std::fs::write(
        &path,
        r#"{"toolService":{"enabled":true},"output":{"overlay":"坏"}}"#,
    )
    .unwrap();
    let loaded = load_from_with_diagnostic(&path);
    assert!(loaded.warning.is_none());
    assert!(loaded.settings.tool_service.enabled);
    assert!(loaded.settings.output.overlay.is_empty());
}

#[test]
fn tool_service_setting_defaults_off_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    // 旧配置缺 toolService 段：合并默认值 = 关闭
    std::fs::write(&path, r#"{"language":"zh"}"#).unwrap();
    let loaded = load_from_with_diagnostic(&path);
    assert!(loaded.warning.is_none());
    assert!(!loaded.settings.tool_service.enabled);

    std::fs::write(&path, r#"{"toolService":{"enabled":true}}"#).unwrap();
    assert!(load_from(&path).tool_service.enabled);

    let mut settings = Settings::default();
    settings.tool_service.enabled = true;
    save_to(&path, &settings).unwrap();
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(raw["toolService"]["enabled"], serde_json::json!(true));
    assert!(load_from(&path).tool_service.enabled);

    // 类型错误不被静默当成开启
    let bad: Result<Settings, _> = serde_json::from_value({
        let mut merged = serde_json::to_value(Settings::default()).unwrap();
        merge_json(
            &mut merged,
            &serde_json::json!({"toolService":{"enabled":"yes"}}),
        );
        merged
    });
    assert!(bad.is_err());

    // 在线 OCR 连接默认未配置，配置后 round-trip
    assert!(Settings::default()
        .tool_service
        .ocr
        .deepseek_connection_id
        .is_none());
    std::fs::write(
        &path,
        r#"{"toolService":{"enabled":true,"ocr":{"deepseekConnectionId":"ds"}}}"#,
    )
    .unwrap();
    assert_eq!(
        load_from(&path)
            .tool_service
            .ocr
            .deepseek_connection_id
            .as_deref(),
        Some("ds")
    );
}

/// 以前是 `load_seeds_default_blocklist_pipeline_from_legacy_empty`（读的时候把很老的单条空流程换成默认的屏蔽词流程）：
/// 文字处理搬进语音输入插件以后（ADR 070 第 1 期）本体不认它，原样挪进 `plugins.voice-input.settings`，插件升级时恢复默认
/// （空的单条流程本来就算默认，不记“变了什么”：`kotone_plugin_voice_input::upgrade` 的测试）。
#[test]
fn load_parks_legacy_empty_post_processing_for_the_voice_input_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"postProcessing":{"enabled":false,"pipeline":{"id":"default","steps":[]}}}"#,
    )
    .unwrap();
    let settings = load_from(&path);
    assert_eq!(
        settings.plugins["voice-input"].settings["postProcessing"],
        serde_json::json!({"enabled": false, "pipeline": {"id": "default", "steps": []}})
    );
    let value = serde_json::to_value(&settings).unwrap();
    assert!(value.get("postProcessing").is_none(), "顶层不再有");
}

/// 以前是 `load_wraps_legacy_custom_pipeline`（很老的单条自定义流程包成可切换的一条）：同上，原样挪给语音输入插件（插件
/// 升级时恢复默认、记一笔“变了什么”）。
#[test]
fn load_parks_legacy_custom_pipeline_for_the_voice_input_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{
          "postProcessing":{
            "enabled":true,
            "pipeline":{
              "id":"mine",
              "steps":[{"id":"s1","processorId":"mock.append-exclamation","enabled":true}]
            }
          }
        }"#,
    )
    .unwrap();
    let settings = load_from(&path);
    let parked = &settings.plugins["voice-input"].settings["postProcessing"];
    assert_eq!(parked["enabled"], true);
    assert_eq!(parked["pipeline"]["id"], "mine");
    assert_eq!(
        parked["pipeline"]["steps"][0]["processorId"],
        "mock.append-exclamation"
    );
}

#[test]
fn roundtrip_serialize() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let s = Settings {
        automation_stop_hotkey: "Alt+V".into(),
        hotkey_backend: HotkeyBackend::Llhook,
        lower_speaker_volume_while_listening: true,
        stt_engine: "mock-stream".into(),
        ..Settings::default()
    };
    save_to(&path, &s).unwrap();

    let loaded = load_from(&path);
    assert_eq!(loaded.automation_stop_hotkey, "Alt+V");
    assert_eq!(loaded.hotkey_backend, HotkeyBackend::Llhook);
    assert!(loaded.lower_speaker_volume_while_listening);
    assert_eq!(loaded.stt_engine, "mock-stream");
}

#[test]
fn session_options_merge_family_and_io_keys() {
    let mut s = Settings {
        engine_options: serde_json::json!({
            "sherpa-onnx-sensevoice": { "threads": 2 },
            "sherpa-offline": { "model": "sense-voice-zh-en-ja-ko-yue-2024-07-17" }
        }),
        active_model_id: "sense-voice-zh-en-ja-ko-yue-2024-07-17".into(),
        ..Settings::default()
    };
    s.model_configs.insert(
        "sense-voice-zh-en-ja-ko-yue-2024-07-17".into(),
        serde_json::json!({ "language": "yue" }),
    );
    let opts = s.session_options("sherpa-onnx-sensevoice");
    assert_eq!(opts["threads"], 2);
    assert_eq!(opts["language"], "yue");
    assert_eq!(opts["model"], "sense-voice-zh-en-ja-ko-yue-2024-07-17");
    let via_io = s.session_options("sherpa-offline");
    assert_eq!(via_io["language"], "yue");
    assert_eq!(via_io["model"], "sense-voice-zh-en-ja-ko-yue-2024-07-17");
}

#[test]
fn session_options_do_not_mix_legacy_offline_families() {
    let s = Settings {
        active_model_id: String::new(),
        engine_options: serde_json::json!({
            "sherpa-onnx-sensevoice": {
                "model": "sense-voice-zh-en-ja-ko-yue-2024-07-17",
                "language": "yue"
            }
        }),
        ..Settings::default()
    };

    let sensevoice = s.session_options("sherpa-onnx-sensevoice");
    assert_eq!(
        sensevoice["model"],
        "sense-voice-zh-en-ja-ko-yue-2024-07-17"
    );
    assert_eq!(sensevoice["language"], "yue");
}

#[test]
fn load_rewrites_legacy_online_asr_engine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{ "sttEngine": "online-asr", "activeModelId": "iflytek-asr" }"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert_eq!(s.stt_engine, "iflytek-asr");

    std::fs::write(
        &path,
        r#"{ "sttEngine": "online-asr", "engineOptions": { "online-asr": { "model": "volcano-asr" } } }"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert_eq!(s.stt_engine, "volcano-asr");
}

#[test]
fn load_rewrites_legacy_sherpa_family_engine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{
            "sttEngine": "sherpa-onnx-x-asr-zh-en",
            "engineOptions": {
                "sherpa-onnx-x-asr-zh-en": { "provider": "cpu", "model": "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05" }
            }
        }"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert_eq!(s.stt_engine, "sherpa-streaming");
    assert_eq!(
        s.active_model_id,
        "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05"
    );
    assert_eq!(s.engine_options["sherpa-streaming"]["provider"], "cpu");

    std::fs::write(&path, r#"{ "sttEngine": "sherpa-onnx-sensevoice" }"#).unwrap();
    let s = load_from(&path);
    assert_eq!(s.stt_engine, "sherpa-offline");
}

#[test]
fn first_run_creates_default_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    assert!(!path.exists());
    let s = load_from(&path);
    assert_eq!(s.automation_stop_hotkey, "Ctrl+Shift+F12");
    assert!(path.exists(), "首次运行应落盘默认配置");
}

#[test]
fn missing_fields_merged_with_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    // 老版本配置只写了部分字段
    std::fs::write(
        &path,
        r#"{ "automationStopHotkey": "F9", "language": "en" }"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert_eq!(s.automation_stop_hotkey, "F9");
    assert_eq!(
        s.hotkey_backend,
        HotkeyBackend::Auto,
        "缺失字段用默认值合并"
    );
    assert_eq!(s.language, "en");
    assert_eq!(s.stt_engine, "sherpa-streaming");
    assert!(!s.eval_recording);
    assert!(!s.lower_speaker_volume_while_listening);
    assert_eq!(
        s.download.source,
        DownloadSource::Auto,
        "老配置缺 download 段合并默认"
    );
    assert_eq!(s.download.gh_proxy, "https://ghfast.top/");
    assert!(!s.ui.first_run_completed, "老配置缺 ui 段合并默认 = 未完成");
    assert_eq!(s.vad.threshold, 0.5, "老配置缺 vad 段合并默认");
    assert_eq!(s.vad.min_speech_ms, 50);
    assert_eq!(s.vad.min_silence_ms, 50);
    assert_eq!(s.hotwords_score, 3.5, "老配置缺 hotwordsScore 合并默认");
    assert!(
        s.sound_feedback.record.enabled && s.sound_feedback.send.enabled,
        "老配置缺 soundFeedback 段合并默认 = 两者开启"
    );
    assert_eq!(s.sound_feedback.record.volume, 60);
    assert_eq!(s.sound_feedback.send.volume, 60);
    assert_eq!(s.sound_feedback.record.sound_id, "rise", "录制音默认上扬");
    assert_eq!(s.sound_feedback.send.sound_id, "fall", "发送音默认下沉");
}

#[test]
fn speaker_volume_setting_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let settings = Settings {
        lower_speaker_volume_while_listening: true,
        ..Settings::default()
    };
    save_to(&path, &settings).unwrap();

    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["lowerSpeakerVolumeWhileListening"], true);
    assert!(load_from(&path).lower_speaker_volume_while_listening);
}

#[test]
fn sound_feedback_partial_patch_preserves_siblings() {
    // 音效卡片只 patch 单项的某个键：其余键与另一项全部保留
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{ "soundFeedback": { "record": { "enabled": false, "soundId": "chirp-up" }, "send": { "volume": 40 } } }"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert!(!s.sound_feedback.record.enabled);
    assert_eq!(s.sound_feedback.record.sound_id, "chirp-up");
    assert_eq!(s.sound_feedback.record.volume, 60);
    assert_eq!(s.sound_feedback.send.volume, 40);
    assert_eq!(s.sound_feedback.send.sound_id, "fall");
    assert!(s.sound_feedback.send.enabled);

    let mut merged = serde_json::to_value(&s).unwrap();
    merge_json(
        &mut merged,
        &serde_json::json!({ "soundFeedback": { "record": { "volume": 25 } } }),
    );
    let patched: Settings = serde_json::from_value(merged).unwrap();
    assert!(
        !patched.sound_feedback.record.enabled,
        "未 patch 的 enabled 保留"
    );
    assert_eq!(patched.sound_feedback.record.sound_id, "chirp-up");
    assert_eq!(patched.sound_feedback.record.volume, 25);
    assert_eq!(patched.sound_feedback.send.volume, 40, "另一项不受影响");
}

#[test]
fn vad_partial_patch_preserves_siblings() {
    // 高级页滑块只 patch vad 段里的单个键：merge_json 嵌套合并应保留兄弟键
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    // 手写一段含 vad 段的 JSON，模拟用户已改过阈值
    std::fs::write(
        &path,
        r#"{ "vad": { "threshold": 0.7 }, "hotwordsScore": 6 }"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert_eq!(s.vad.threshold, 0.7);
    assert_eq!(s.vad.min_speech_ms, 50, "兄弟键保留默认");
    assert_eq!(s.vad.min_silence_ms, 50);
    assert_eq!(s.hotwords_score, 6.0);

    // 模拟前端 patch 只带一个子键：vad.threshold 覆盖，其余不动
    let mut merged = serde_json::to_value(&s).unwrap();
    merge_json(
        &mut merged,
        &serde_json::json!({ "vad": { "minSpeechMs": 120 } }),
    );
    let patched: Settings = serde_json::from_value(merged).unwrap();
    assert_eq!(patched.vad.threshold, 0.7, "未 patch 的键保留");
    assert_eq!(patched.vad.min_speech_ms, 120);
    assert_eq!(patched.vad.min_silence_ms, 50);
}

#[test]
fn download_config_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut s = Settings::default();
    s.download.source = DownloadSource::Mirror;
    s.download.gh_proxy = "https://gh-proxy.example.com/".into();
    save_to(&path, &s).unwrap();
    let loaded = load_from(&path);
    assert_eq!(loaded.download.source, DownloadSource::Mirror);
    assert_eq!(loaded.download.gh_proxy, "https://gh-proxy.example.com/");
    // 序列化键名 camelCase：ghProxy / source 小写枚举
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.contains("\"ghProxy\""));
    assert!(raw.contains("\"mirror\""));
}

#[test]
fn download_source_rejects_unknown_value() {
    // 非法枚举值整体回退默认（serde 反序列化失败 → unwrap_or_default）
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{ "download": { "source": "fastest", "ghProxy": "https://x/" } }"#,
    )
    .unwrap();
    let s = load_from(&path);
    assert_eq!(s.download.source, DownloadSource::Auto);
    assert_eq!(s.download.gh_proxy, "https://ghfast.top/");
}

#[test]
fn ui_first_run_completed_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut s = Settings::default();
    s.ui.first_run_completed = true;
    save_to(&path, &s).unwrap();
    let loaded = load_from(&path);
    assert!(loaded.ui.first_run_completed);
}

#[test]
fn old_start_page_values_still_read_and_are_dropped() {
    // ui.startPage 只有“打开时显示语音输入”一个取值有用，跟老用户模式一起删了（ADR 056 第 3 期）：
    // 旧配置里的值（含以后的、不认识的）照常读进来，不当成坏配置，保存时不再写
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    for raw in [
        br#"{"agent":{},"toolService":{},"ui":{"firstRunCompleted":true,"startPage":"voiceInput"}}"#.as_slice(),
        br#"{"agent":{},"toolService":{},"ui":{"firstRunCompleted":true,"startPage":"somethingNew"}}"#.as_slice(),
    ] {
        std::fs::write(&path, raw).unwrap();
        let loaded = load_from_with_diagnostic(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.settings.ui.first_run_completed);
        save_to(&path, &loaded.settings).unwrap();
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(disk["ui"].get("startPage").is_none());
        assert_eq!(disk["ui"]["firstRunCompleted"], true);
    }

    // 0.1.x 配置里没有这个字段
    std::fs::write(
        &path,
        br#"{"hotkey":{"key":"F8","mode":"hold"},"ui":{"firstRunCompleted":true,"autoStart":true}}"#,
    )
    .unwrap();
    let old = load_from_with_diagnostic(&path);
    assert!(old.warning.is_none());
    assert!(old.settings.ui.auto_start);
}

#[test]
fn auto_start_and_models_dir_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut s = Settings::default();
    s.ui.auto_start = true;
    s.models.dir = "D:\\kotone-models".into();
    save_to(&path, &s).unwrap();
    let loaded = load_from(&path);
    assert!(loaded.ui.auto_start);
    assert_eq!(loaded.models.dir, "D:\\kotone-models");
}

#[test]
fn corrupt_file_falls_back_to_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, "not json {{{").unwrap();
    let loaded = load_from_with_diagnostic(&path);
    assert_eq!(loaded.settings.automation_stop_hotkey, "Ctrl+Shift+F12");
    assert!(loaded.warning.is_some());
    let backup = path.with_extension("json.corrupt");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "not json {{{");
    assert!(path.exists(), "恢复后应写入一份新的默认配置");
}

#[test]
fn corrupt_backup_never_overwrites_an_existing_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(path.with_extension("json.corrupt"), "older broken config").unwrap();
    std::fs::write(&path, "new broken config").unwrap();

    let loaded = load_from_with_diagnostic(&path);
    assert!(loaded.warning.is_some());
    assert_eq!(
        std::fs::read_to_string(path.with_extension("json.corrupt")).unwrap(),
        "older broken config"
    );
    assert_eq!(
        std::fs::read_to_string(path.with_extension("json.corrupt.1")).unwrap(),
        "new broken config"
    );
}

#[test]
fn unreadable_config_is_preserved_before_default_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("original"), "keep me").unwrap();

    let loaded = load_from_with_diagnostic(&path);

    assert!(loaded.warning.is_some());
    assert!(path.is_file(), "恢复后的 config.json 应为默认配置文件");
    assert_eq!(
        std::fs::read_to_string(path.with_extension("json.corrupt").join("original")).unwrap(),
        "keep me"
    );
}

#[test]
fn repository_does_not_publish_or_persist_failed_external_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let old = Settings::default();
    save_to(&path, &old).unwrap();
    let shared = Arc::new(RwLock::new(old.clone()));
    let repository = SettingsRepository::new_at(shared.clone(), path.clone());

    let error = repository
        .update_with(
            |next| {
                next.automation_stop_hotkey = "Alt+V".into();
                Ok(())
            },
            |_, _| Err::<(), _>("模拟热键注册冲突".into()),
            |_, _| Ok(()),
        )
        .unwrap_err();

    assert!(error.contains("模拟热键注册冲突"));
    assert_eq!(
        shared.read().unwrap().automation_stop_hotkey,
        "Ctrl+Shift+F12"
    );
    assert_eq!(load_from(&path).automation_stop_hotkey, "Ctrl+Shift+F12");
}

#[test]
fn repository_merges_each_serial_update_from_latest_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let old = Settings::default();
    save_to(&path, &old).unwrap();
    let shared = Arc::new(RwLock::new(old));
    let repository = SettingsRepository::new_at(shared.clone(), path.clone());

    repository
        .update(|next| {
            next.language = "en".into();
            Ok(())
        })
        .unwrap();
    repository
        .update(|next| {
            next.audio_device_id = "mic-2".into();
            Ok(())
        })
        .unwrap();

    let memory = shared.read().unwrap().clone();
    let disk = load_from(&path);
    assert_eq!(memory.language, "en");
    assert_eq!(memory.audio_device_id, "mic-2");
    assert_eq!(disk.language, memory.language);
    assert_eq!(disk.audio_device_id, memory.audio_device_id);
}

#[test]
fn repository_does_not_publish_when_config_save_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::create_dir(&path).unwrap(); // rename(tmp, directory) 必然失败
    let shared = Arc::new(RwLock::new(Settings::default()));
    let repository = SettingsRepository::new_at(shared.clone(), path);

    let result = repository.update(|next| {
        next.language = "en".into();
        Ok(())
    });

    assert!(result.is_err());
    assert_eq!(shared.read().unwrap().language, "zh");
}

#[test]
fn repository_serializes_concurrent_mutations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let initial = Settings::default();
    save_to(&path, &initial).unwrap();
    let shared = Arc::new(RwLock::new(initial));
    let repository = Arc::new(SettingsRepository::new_at(shared.clone(), path.clone()));
    let mut workers = Vec::new();
    for _ in 0..16 {
        let repository = repository.clone();
        workers.push(std::thread::spawn(move || {
            repository.update(|next| {
                next.admin_prompt_revision += 1;
                Ok(())
            })
        }));
    }
    for worker in workers {
        worker.join().unwrap().unwrap();
    }

    assert_eq!(shared.read().unwrap().admin_prompt_revision, 16);
    assert_eq!(load_from(&path).admin_prompt_revision, 16);
}

/// 语音输入搬进插件（ADR 038 第 5 步）：旧配置的顶层字段读得进来，保存时写进 `plugins.voice-input.settings`，再读回来一样；
/// 插件自己的开关和别的设置不动。ADR 070 第 1 期以后文字处理和识别记录是语音输入插件自己的设置：本体不再读它们，0.1.x
/// 顶层的原样挪进插件的设置（带着走，插件升级时换成它自己的字段），再存、再读都在那里。
#[test]
fn voice_input_settings_are_read_old_and_written_new() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let post = serde_json::json!({"enabled": false, "activePipelineId": "blocklist", "pipelines": [
        {"id": "blocklist", "displayName": "我的屏蔽词", "steps": []}
    ]});
    std::fs::write(
        &path,
        serde_json::json!({
            "history": {"mode": "off"},
            "postProcessing": post,
            "plugins": {"voice-input": {"enabled": true, "settings": {"note": "插件自己的"}}}
        })
        .to_string(),
    )
    .unwrap();
    let old = load_from(&path);
    let parked = &old.plugins["voice-input"].settings;
    assert_eq!(parked["history"], serde_json::json!({"mode": "off"}));
    assert_eq!(parked["postProcessing"], post);

    save_to(&path, &old).unwrap();
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for key in ["history", "postProcessing"] {
        assert!(file.get(key).is_none(), "{key} 不再写在顶层");
        assert!(
            file["plugins"]["voice-input"]["settings"]
                .get(key)
                .is_some(),
            "{key} 写进插件"
        );
    }
    assert_eq!(file["plugins"]["voice-input"]["enabled"], true);
    assert_eq!(
        file["plugins"]["voice-input"]["settings"]["note"],
        "插件自己的"
    );

    let again = load_from(&path);
    assert_eq!(
        again.plugins["voice-input"].settings["postProcessing"]["pipelines"][0]["displayName"],
        "我的屏蔽词"
    );
    assert_eq!(
        again.plugins["voice-input"].settings["history"]["mode"],
        "off"
    );
}

/// 新旧两处都有（装回过旧版本又升级）：新位置为准。
#[test]
fn voice_input_settings_in_the_new_place_win() {
    let mut user = serde_json::json!({
        "history": {"mode": "capped"},
        "plugins": {"voice-input": {"settings": {"history": {"mode": "off"}}}}
    });
    park_retired_voice_input_json(&mut user);
    assert!(user.get("history").is_none());
    assert_eq!(
        user["plugins"]["voice-input"]["settings"],
        serde_json::json!({"history": {"mode": "off"}})
    );
}

#[test]
fn save_to_serializes_the_shared_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = Arc::new(dir.path().join("config.json"));
    let barrier = Arc::new(std::sync::Barrier::new(17));
    let mut workers = Vec::new();
    for index in 0..16 {
        let path = path.clone();
        let barrier = barrier.clone();
        workers.push(std::thread::spawn(move || {
            let settings = Settings {
                language: format!("lang-{index}"),
                ..Settings::default()
            };
            barrier.wait();
            save_to(&path, &settings)
        }));
    }
    barrier.wait();
    for worker in workers {
        worker.join().unwrap().unwrap();
    }

    let loaded = load_from(&path);
    assert!(loaded.language.starts_with("lang-"));
    assert!(!path.with_extension("json.tmp").exists());
}

#[test]
fn legacy_config_without_connections_defaults_to_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "{}").unwrap();
    let settings = load_from(&path);
    assert!(settings.connections.is_empty());
}

#[test]
fn settings_connection_resolver_reads_public_fields_only() {
    use crate::connection::{Connection, ConnectionKind, ConnectionResolver};

    let mut settings = Settings::default();
    settings.connections.push(Connection {
        id: "dashscope-main".into(),
        display_name: "通义".into(),
        kind: ConnectionKind::Remote,
        provider: "dashscope".into(),
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
        model: "qwen-turbo".into(),
    });
    let resolver = SettingsConnectionResolver::new(Arc::new(RwLock::new(settings)));
    let resolved = resolver.resolve("dashscope-main").unwrap();
    assert_eq!(resolved.model, "qwen-turbo");
    assert!(resolved.api_key.is_none());
    assert!(resolver
        .resolve("missing")
        .unwrap_err()
        .contains("未找到连接"));
}

/// 以前的 `save_to`：整份写（ADR 073 以前的完整文件就是这个样子；文字处理和识别记录那时寄存在语音输入插件的设置下，
/// `post_processing` 是那一段）。
fn write_old_full_file(path: &Path, settings: &Settings, post_processing: serde_json::Value) {
    let mut value = serde_json::to_value(settings).unwrap();
    value["plugins"]["voice-input"]["settings"] = serde_json::json!({
        "postProcessing": post_processing,
        "history": {"mode": "capped", "maxRecords": 1000, "includeAudio": false, "dir": ""}
    });
    std::fs::write(path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
}

fn read_raw(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// ADR 073 只存非默认：旧的完整文件照常读；再写出去只剩覆写（和默认一样的不写，读配置时的迁移要看的几项照写）；
/// 再读回来值一样。
/// 手改 `config.json` 把说话队列的四项写出范围（太大、太小、负数、小数、`u8` 装不下的数）：读的时候夹回范围，别的项照样
/// 读进来（不把整份当坏的恢复默认），之后存设置照常过得了校验。
#[test]
fn out_of_range_speech_parameters_are_clamped_on_load() {
    use crate::output::settings::SpeechSettings;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"vadSilenceMs": 1234, "output": {"speech": {"interruptMinUrgency": 9, "mergeWindowMs": 99999, "mergeMaxItems": 0, "queueMaxLen": -3}}}"#,
    )
    .unwrap();
    let loaded = load_from_with_diagnostic(&path);
    assert!(loaded.warning.is_none(), "{:?}", loaded.warning);
    let loaded = loaded.settings;
    assert_eq!(loaded.vad_silence_ms, 1234);
    assert_eq!(
        loaded.output.speech,
        SpeechSettings {
            interrupt_min_urgency: 3,
            merge_window_ms: 3000,
            merge_max_items: 1,
            queue_max_len: 2,
        }
    );
    assert_eq!(loaded.output.validate(), Ok(()));
    // u8 装不下的数、小数
    std::fs::write(
        &path,
        r#"{"vadSilenceMs": 1234, "output": {"speech": {"interruptMinUrgency": 300, "mergeWindowMs": 450.6}}}"#,
    )
    .unwrap();
    let loaded = load_from_with_diagnostic(&path);
    assert!(loaded.warning.is_none(), "{:?}", loaded.warning);
    let loaded = loaded.settings;
    assert_eq!(loaded.vad_silence_ms, 1234);
    assert_eq!(loaded.output.speech.interrupt_min_urgency, 3);
    assert_eq!(loaded.output.speech.merge_window_ms, 451);
    // 之后存别的设置照常能存（存的时候校验整份输出设置）
    let repository = SettingsRepository::new_at(Arc::new(RwLock::new(loaded)), path.clone());
    let (_, next, ()) = repository
        .update_with(
            |next| {
                next.vad_silence_ms = 900;
                next.output.validate()
            },
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(next.vad_silence_ms, 900);
    assert_eq!(load_from(&path).output.speech, next.output.speech);
    // 范围里的不动，不是数的照旧由读配置的校验管
    let mut json =
        serde_json::json!({"output": {"speech": {"mergeWindowMs": 300, "queueMaxLen": "8"}}});
    assert!(crate::output::settings::clamp_speech_json(&mut json).is_empty());
    assert_eq!(json["output"]["speech"]["queueMaxLen"], "8");
}

#[test]
fn old_full_file_reads_then_writes_only_overrides_and_reads_back_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut settings = Settings {
        hotkey_backend: HotkeyBackend::Llhook,
        ..Settings::default()
    };
    settings.output.danmaku.font_size = 40;
    settings.output.speech.merge_window_ms = 800;
    settings.tool_service.enabled = true;
    settings.plugins.entry("lol".into()).or_default().enabled = Some(false);
    let post = serde_json::json!({"enabled": false, "activePipelineId": "blocklist", "pipelines": [
        {"id": "blocklist", "displayName": "屏蔽词", "steps": [{"id": "blocklist-1",
            "processorId": "builtin.blocklist-filter", "enabled": true, "config": {}, "timeoutMs": 5000,
            "onError": "required"}]}
    ]});
    write_old_full_file(&path, &settings, post.clone());
    let old = read_raw(&path);
    assert!(old.get("vadSilenceMs").is_some(), "旧文件是整份的");

    let loaded = load_from(&path);
    assert_eq!(loaded.hotkey_backend, HotkeyBackend::Llhook);
    assert_eq!(loaded.output.danmaku.font_size, 40);
    assert_eq!(loaded.output.speech.merge_window_ms, 800);
    save_to(&path, &loaded).unwrap();
    let written = read_raw(&path);
    // 只剩覆写
    for absent in [
        "vadSilenceMs",
        "language",
        "audioDeviceId",
        "sttEngine",
        "ui",
        "vad",
        "download",
    ] {
        assert!(
            written.get(absent).is_none(),
            "{absent} 和默认一样，不该写：{written}"
        );
    }
    assert_eq!(written["hotkeyBackend"], "llhook");
    assert_eq!(
        written["output"],
        serde_json::json!({"danmaku": {"fontSize": 40}, "speech": {"mergeWindowMs": 800}})
    );
    assert_eq!(written["toolService"], serde_json::json!({"enabled": true}));
    assert_eq!(written["plugins"]["lol"]["enabled"], false);
    // 读配置时的迁移看的几项照写（和默认一样也写）
    for pinned in crate::config::overrides::PINNED {
        let found = pinned
            .split('.')
            .try_fold(&written, |node, part| node.get(part));
        assert!(found.is_some(), "{pinned} 要一直写：{written}");
    }
    // 以前的文字处理、识别记录：本体不读，原样带着（在语音输入插件的设置下，插件升级时换成它自己的字段）
    assert_eq!(
        written["plugins"]["voice-input"]["settings"]["postProcessing"],
        post
    );
    assert_eq!(
        written["plugins"]["voice-input"]["settings"]["history"]["mode"],
        "capped"
    );
    // 只存覆写的文件小得多（原样带着的语音输入那两段两边一样长，不算：ADR 070 第 1 期以前它们是本体的设置，旧文件里是默认值、
    // 新文件不写；现在本体不认它们，两边都原样留着）
    let carried = |file: &serde_json::Value| {
        let block = serde_json::to_string_pretty(&file["plugins"]["voice-input"]).unwrap();
        serde_json::to_string_pretty(file).unwrap().len() - block.len()
    };
    assert_eq!(
        old["plugins"]["voice-input"]["settings"],
        written["plugins"]["voice-input"]["settings"]
    );
    assert!(
        carried(&written) * 3 < carried(&old),
        "只存覆写的文件小得多"
    );

    // 再读回来值一样
    let again = load_from(&path);
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::to_value(&loaded).unwrap()
    );
    // 再存一次、再读：稳定
    save_to(&path, &again).unwrap();
    assert_eq!(read_raw(&path), written);
}

/// 新装的默认配置只写那几项要一直写的；读回来就是默认。
#[test]
fn a_default_config_is_tiny_and_reads_back_as_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let first = load_from(&path);
    let written = read_raw(&path);
    let mut keys: Vec<&String> = written.as_object().unwrap().keys().collect();
    keys.sort();
    // 新装直接是 0.2 起的配置（ADR 072，第 4 步 10b：`configVersion` 一直写）
    assert_eq!(
        keys,
        [
            "assistant",
            "automationStopHotkey",
            "configVersion",
            "hotkeys"
        ],
        "{written}"
    );
    assert_eq!(written["configVersion"], crate::upgrade::CONFIG_VERSION);
    let again = load_from(&path);
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::to_value(&first).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::to_value(Settings::default()).unwrap()
    );
}

/// 0.1.x 那种很老的配置（没有呼叫键的迁移标记、没有热键表、没有 callMode）：读进来迁好，只存覆写以后再读一样——迁移看
/// “有没有这一项”的几处不会因为不写默认值而再迁一次。
#[test]
fn migrated_old_configs_survive_only_overrides() {
    for old in [
        serde_json::json!({"hotkey": "F2", "assistant": {"hotkey": "`", "followUpSeconds": 0}}),
        serde_json::json!({"ui": {"legacyUpgrade": "optedIn"}, "assistant": {"companionBindings": {"hotkey": "F9", "connectionId": "ds"}}}),
        serde_json::json!({"agent": {"progressSpeech": false}, "assistant": {"hotkey": "`", "callHotkeyRevision": 1}}),
        serde_json::json!({"postProcessing": {"enabled": true, "pipeline": {"steps": [{"kind": "blocklist"}]}}}),
        serde_json::json!({"music": {"volume": 40}, "voiceChat": {"enabled": true}, "lol": {"enabled": false}}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, old.to_string()).unwrap();
        let loaded = load_from(&path);
        save_to(&path, &loaded).unwrap();
        let again = load_from(&path);
        let same = |s: &Settings| comparable(serde_json::to_value(s).unwrap());
        assert_eq!(same(&again), same(&loaded), "{old}");
        assert!(
            read_raw(&path).get("vadSilenceMs").is_none(),
            "只存覆写：{old}"
        );
        save_to(&path, &again).unwrap();
        assert_eq!(same(&load_from(&path)), same(&loaded), "{old}");
    }
}

/// 兜底：只存覆写的那份读回来会不一样（读配置时有迁移看“有没有这一项”、又没列进 `PINNED` 的）就整份照旧写。这里用
/// 一个不钉 `assistant.callIdleSeconds` 的去默认来演：把“接着听”关了（`followUpSeconds: 0`）、通话超时还是缺省 30 秒时，
/// 不写 `callIdleSeconds` 读回来会被迁成 0（不通话）。
#[test]
fn overrides_that_would_read_back_differently_fall_back_to_the_whole_file() {
    let mut settings = Settings::default();
    settings.assistant.follow_up_seconds = 0;
    assert_eq!(settings.assistant.call_idle_seconds, 30);
    let without_pin = |full: &serde_json::Value, default: &serde_json::Value| {
        let mut pruned = crate::config::overrides::prune(full, default);
        pruned["assistant"]
            .as_object_mut()
            .unwrap()
            .remove("callIdleSeconds");
        pruned
    };
    let written = file_json_with(&settings, without_pin).unwrap();
    assert_eq!(written["assistant"]["callIdleSeconds"], 30, "整份写");
    assert!(written.get("vadSilenceMs").is_some(), "整份写");
    let back = settings_from_file_json(written).unwrap();
    assert_eq!(back.assistant.call_idle_seconds, 30);
    // 照常（钉着）只写覆写，读回来一样
    let written = file_json(&settings).unwrap();
    assert!(written.get("vadSilenceMs").is_none());
    assert_eq!(written["assistant"]["callIdleSeconds"], 30);
    assert_eq!(
        settings_from_file_json(written)
            .unwrap()
            .assistant
            .call_idle_seconds,
        30
    );
}
