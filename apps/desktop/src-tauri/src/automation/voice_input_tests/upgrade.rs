//! 第 4 步 2c（ADR 070 第 3 期、ADR 072 搬迁表“说话键（含方式）和频道切换、重发、文字处理的键”那一行）的验收：拿 0.1.13、rc.17
//! 的配置（`tests/fixtures/config-*.json`）在隔离的目录里照启动的顺序升一次——读配置（本体把旧字段挪进插件设置）→ 语音输入的
//! 设置升级（2a）→ 装插件、记成实例 → 搬键 → 绑新装默认键——看键和方式跟到“语音输入”上、没有 Key 按住说一句照样发到游戏聊天、
//! 文字处理恢复默认、“变了什么”记着；再启动一次不再搬。
//!
//! 夹具是那个版本自己写出来的文件：从 tag `v0.1.13` / rc.17（`main`）取出 `crates/`，`Settings::default()` 上改玩家常改的几项，
//! 再用那个版本的 `settings::load_from` + `save_to` 走一遍（`examples/` 里一个小程序，没提交）：
//!
//! - `config-0.1.13-default.json`：0.1.13 默认配置（只过了首次引导、选了模型）——说话键 CapsLock、对讲机、频道切换 Shift+CapsLock；
//! - `config-0.1.13-voice-input.json`：0.1.13 改过语音输入的（说话键 F8 按住、重发 Alt+R、输入条一直显示卡片样式、自己的词表 +
//!   润色、记 500 条、静音 900ms）；
//! - `config-0.2.0-rc.17-full.json`：rc.17 的（两个说话键：CapsLock 自动只在游戏里、F9 说一句就走只在英雄联盟里；频道切换、重发、
//!   文字处理开关；呼叫键、快捷指令、停下热键；识别记录全留带录音；四个键、输入条、文字处理、识别记录在 `plugins.voice-input.settings`
//!   里，说话键和方式在顶层；第 4 步 8b-3 审查在热键表末尾加了一条英雄联盟一键喊话 F7（只在英雄联盟里，rc.17 的设置页存得下的
//!   样子，只加不改；它走启动链搬过去在 `automation::lol_shout_tests` 里查）。自己写的自动化、自己加的游戏、改过的权限留给第 4 步收尾。

use std::cell::Cell;
use std::sync::RwLock;

use kotone_core::settings::SettingsRepository;

use super::super::bundled::{self, DefaultKey};
use super::*;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

/// 启动一次以后的样子。
struct Started {
    repo: SettingsRepository,
    library: AutomationLibrary,
    host: Arc<PluginHost>,
    /// 给“0.2.0 变了什么”的几笔（语音输入的设置升级和搬键的）。
    notes: Vec<String>,
    /// 搬完以后还要绑的新装默认键。
    default_keys: Vec<DefaultKey>,
    /// 这次搬过来键的附带自动化。
    migrated: Vec<String>,
}

impl Started {
    fn settings(&self) -> Settings {
        self.repo.snapshot()
    }

    fn stored(&self) -> Map<String, Value> {
        self.settings().plugins[vi::ID].settings.clone()
    }

    /// 绑到语音输入那几条自动化上的键（去掉 id，看过都有）。
    fn voice_keys(&self) -> Vec<Value> {
        voice_keys(&self.settings())
    }

    fn mode(&self) -> Value {
        let talk = self.library.get(TALK).unwrap();
        super::super::automation_json(&talk, false)["instance"]["values"]["mode"].clone()
    }

    fn close(self) {
        tauri::async_runtime::block_on(self.host.shutdown());
    }
}

fn voice_keys(settings: &Settings) -> Vec<Value> {
    settings
        .hotkeys
        .bindings
        .iter()
        .filter(|b| {
            b.0.get("automation")
                .and_then(Value::as_str)
                .is_some_and(|a| a.starts_with("voice-input."))
        })
        .map(|b| {
            let mut b = b.0.clone();
            let object = b.as_object_mut().unwrap();
            assert!(
                object.remove("id").is_some_and(|id| id.is_string()),
                "搬过来的都有 id"
            );
            b
        })
        .collect()
}

/// 把夹具放成隔离目录里的配置文件（`<home>/config.json`）。
fn place(home: &Path, fixture: &str) {
    std::fs::copy(Path::new(FIXTURES).join(fixture), home.join("config.json")).unwrap();
}

fn read_fixture(fixture: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(Path::new(FIXTURES).join(fixture)).unwrap())
        .unwrap()
}

/// 读配置 + 语音输入的设置升级（2a），存下来。
fn load(home: &Path) -> (SettingsRepository, Vec<String>) {
    let path = home.join("config.json");
    let loaded = kotone_core::settings::load_from_with_diagnostic(&path);
    assert_eq!(loaded.warning, None, "夹具读得懂");
    let mut settings = loaded.settings;
    let (_, said) = crate::plugins::voice_input::upgrade(&mut settings, home);
    let notes = said.into_iter().map(String::from).collect();
    let repo = SettingsRepository::new_at(Arc::new(RwLock::new(settings)), path);
    // 启动时的升级改了就存（`kotone_core::upgrade::upgrade_on_start`）
    repo.update(|_| Ok(())).unwrap();
    (repo, notes)
}

/// 插件带的自动化记成实例（`automation_file`：自动化库的文件名），交回新建实例要绑的默认键。
fn instances(
    home: &Path,
    host: &PluginHost,
    repo: &SettingsRepository,
    automation_file: &str,
) -> (AutomationLibrary, Vec<DefaultKey>) {
    let library = AutomationLibrary::open(home.join(automation_file)).unwrap();
    let keys = bundled::refresh_keyed(
        Some(host),
        &library,
        &|| repo.snapshot(),
        &|s: &Settings| bundled::tests::events(host, s),
        &|| {},
    )
    .unwrap()
    .1;
    (library, keys)
}

/// 和外壳一样查冲突（没有在玩的游戏）。
fn conflict(before: &Settings, after: &Settings) -> Option<String> {
    crate::foundation::hotkey_table_cmd::new_conflict(before, after, &[])
}

/// 照 `lib.rs` 启动的顺序走一遍（不起窗口、不登记热键、不碰玩家的目录：都在 `home` 里）。
fn start(home: &Path) -> Started {
    let (repo, mut notes) = load(home);
    let host = Arc::new(host(home));
    let (library, keys) = instances(home, &host, &repo, "automations.json");
    let moved =
        crate::plugins::voice_input::move_old_hotkeys_in(&repo, &library, &conflict, &|| {});
    notes.extend(moved.notes.into_iter().map(String::from));
    // 搬完的热键表过得了设置页保存的那道检查（之后玩家存什么都不会因为它被拒）
    repo.snapshot().hotkeys.validate_custom().unwrap();
    Started {
        repo,
        library,
        host,
        notes,
        default_keys: bundled::except(keys, &moved.no_default),
        migrated: moved.migrated,
    }
}

/// 按住这个键说一句（热键带的 `args` 盖在实例的参数上，和 `run_saved_on` 一样），听到 `said`。
fn hold_and_say(started: &Started, binding_args: Value, said: &str) -> Arc<TalkHost> {
    let talk = started.library.get(TALK).unwrap();
    let args =
        kotone_script::library::validate_args(&talk.params, binding_args.as_object().unwrap())
            .unwrap();
    let program = Arc::new(TalkHost::new(
        started.host.clone(),
        &talk,
        vec![Heard::said(said, 1500)],
    ));
    assert_eq!(program.run(&talk, &args), Outcome::Finished);
    program
}

/// 搬完以后再启动一次：没有可搬的，不再记、不重复绑，方式照旧。
fn restart_changes_nothing(home: &Path, keys: usize, mode: &str) {
    let again = start(home);
    assert!(again.notes.is_empty(), "{:?}", again.notes);
    assert_eq!(again.voice_keys().len(), keys);
    assert!(again.default_keys.is_empty());
    assert!(again.migrated.is_empty());
    assert_eq!(again.mode(), mode);
    again.close();
}

/// 验收（0.1.13 默认配置，最常见的老玩家）：CapsLock 按住绑到“语音输入”（对讲机 → 按住说话）、Shift+CapsLock 按一下绑到“切换
/// 频道”，不再另绑新装的 CapsLock；不填 Key 按住说一句发得出去；文字处理本来就是默认的不记那一笔；再启动不再搬。
#[test]
fn a_default_0_1_13_config_keeps_capslock_and_shift_capslock() {
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.1.13-default.json");
    let started = start(home.path());
    assert_eq!(
        started.voice_keys(),
        [
            json!({"key": "CapsLock", "automation": TALK, "press": "hold"}),
            json!({"key": "Shift+CapsLock", "automation": "voice-input.channel-next", "press": "tap"}),
        ]
    );
    assert!(
        started.default_keys.is_empty(),
        "CapsLock 已经搬过来了：不再另绑，{:?}",
        started.default_keys
    );
    assert_eq!(started.mode(), "按住说话");
    assert_eq!(started.migrated, ["voice-input.channel-next"]);
    assert_eq!(started.settings().vad_silence_ms, 700);
    assert_eq!(
        started.stored(),
        *json!({vi::upgrade::NO_DEFAULT_MARK: [TALK]})
            .as_object()
            .unwrap(),
        "旧字段都去掉了，只记着“不绑新装默认键”"
    );
    let notes = started.notes.join("\n");
    assert!(!notes.contains("文字处理的设置恢复了默认"), "{notes}");
    assert!(!notes.contains("输入条"), "{notes}");
    assert!(notes.contains("说话键 CapsLock（按住说话）照旧"), "{notes}");
    assert!(
        notes.contains("「频道切换热键」Shift+CapsLock 照旧"),
        "{notes}"
    );
    let program = hold_and_say(&started, json!({}), "傻逼别送了");
    assert_eq!(program.did()[0], Did::Listen(Until::Release, true));
    assert_eq!(program.chats(), ["**别送了"]);
    assert_eq!(program.records()[0]["outcome"], "sent");
    started.close();
    restart_changes_nothing(home.path(), 2, "按住说话");
}

/// 验收（0.1.13 改过语音输入的）：说话键 F8 和方式（对讲机 → 按住说话）跟到“语音输入”上，最后只绑 F8（新装的 CapsLock 不绑）；
/// 频道切换（0.1.13 的缺省 Shift+CapsLock）、重发的键跟到附带的两条上；没有 Key 按住说一句照样过屏蔽词、发到游戏聊天；文字处理
/// （自己的词表、润色）恢复默认、输入条没了都记一笔；`vadSilenceMs`、记几条照旧。再启动一次不再搬。
#[test]
fn a_0_1_13_voice_input_config_keeps_its_talk_key_and_mode() {
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.1.13-voice-input.json");
    let started = start(home.path());
    assert_eq!(
        started.voice_keys(),
        [
            json!({"key": "F8", "automation": TALK, "press": "hold"}),
            json!({"key": "Shift+CapsLock", "automation": "voice-input.channel-next", "press": "tap"}),
            json!({"key": "Alt+R", "automation": "voice-input.resend-last", "press": "tap"}),
        ]
    );
    assert!(
        started.default_keys.is_empty(),
        "旧说话键不是 CapsLock：新装的 CapsLock 不再绑，{:?}",
        started.default_keys
    );
    assert_eq!(started.mode(), "按住说话");
    let settings = started.settings();
    assert_eq!(settings.vad_silence_ms, 900, "说一句就走的静音时长照旧");
    assert_eq!(
        started.stored(),
        *json!({"records_max": 500, vi::upgrade::NO_DEFAULT_MARK: [TALK]})
            .as_object()
            .unwrap(),
        "旧字段都去掉了，记几条照旧"
    );
    let notes = started.notes.join("\n");
    assert!(notes.contains("文字处理的设置恢复了默认"), "{notes}");
    assert!(notes.contains("说话键 F8（按住说话）照旧"), "{notes}");
    assert!(notes.contains("输入条没了"), "{notes}");
    assert!(
        notes.contains("「频道切换热键」Shift+CapsLock 照旧"),
        "{notes}"
    );
    assert!(notes.contains("「重发最近一条热键」Alt+R 照旧"), "{notes}");
    // 没有 Key（NoServices：没有模型）按住说一句：屏蔽词（自带词表，不是以前自己的）、不润色，发到游戏聊天
    let program = hold_and_say(&started, json!({}), "傻逼别送了");
    assert_eq!(program.did()[0], Did::Listen(Until::Release, true));
    assert_eq!(program.chats(), ["**别送了"]);
    assert_eq!(program.records()[0]["outcome"], "sent");
    started.close();
    restart_changes_nothing(home.path(), 3, "按住说话");
}

/// 验收（rc.17 什么都用）：热键表里的旧条目原地换成新的——说话键 CapsLock（那一条上写的“自动”，只在游戏里）和第二个说话键 F9
/// （说一句就走，只在英雄联盟里）都跟到“语音输入”上，第一个键的方式写进参数、第二个带 `args.mode`（全局的录音笔不算数）；
/// 频道切换、重发、文字处理开关跟到附带的三条上；呼叫键、快捷指令（带名字）、停下热键不动；CapsLock 不重复绑。文字处理、输入条
/// 本来就是默认的，不记那两笔；识别记录全留带录音照旧。F9 按住说一句照“说一句就走”听。再启动一次不再搬。
#[test]
fn an_rc_17_full_config_moves_its_bindings_in_place() {
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.2.0-rc.17-full.json");
    let started = start(home.path());
    let all: Vec<Value> = started
        .settings()
        .hotkeys
        .bindings
        .iter()
        .map(|b| b.0.clone())
        .collect();
    assert!(
        all.iter().all(|b| b
            .get("command")
            .and_then(Value::as_str)
            .is_none_or(|c| !c.starts_with("voice-input."))),
        "旧的 voice-input.* 命令条目都换掉了：{all:?}"
    );
    assert!(all.iter().any(|b| b["command"] == "kotone.call"
        && b["key"] == "Ctrl+Backquote"
        && b["mode"] == "hold"));
    assert!(all
        .iter()
        .any(|b| b["say"] == "看看小地图" && b["label"] == "看小地图"));
    assert!(all.iter().any(|b| b["command"] == "kotone.stop"));
    assert_eq!(
        started.voice_keys(),
        [
            json!({"key": "CapsLock", "automation": TALK, "press": "hold", "when": "game"}),
            json!({"key": "F9", "automation": TALK, "press": "hold", "when": "game:lol",
                   "args": {"mode": "说一句就走"}}),
            json!({"key": "Shift+CapsLock", "automation": "voice-input.channel-next", "press": "tap"}),
            json!({"key": "Alt+R", "automation": "voice-input.resend-last", "press": "tap"}),
            json!({"key": "Alt+P", "automation": "voice-input.toggle-processing", "press": "tap"}),
        ]
    );
    assert!(
        started.default_keys.is_empty(),
        "CapsLock 已经是旧的说话键：不重复绑"
    );
    assert_eq!(started.mode(), "自动");
    assert_eq!(
        started.migrated,
        [
            "voice-input.channel-next",
            "voice-input.resend-last",
            "voice-input.toggle-processing"
        ]
    );
    let settings = started.settings();
    assert_eq!(settings.vad_silence_ms, 1200);
    assert_eq!(
        started.stored(),
        *json!({"records": "全部保留", "records_audio": true, vi::upgrade::NO_DEFAULT_MARK: [TALK]})
            .as_object()
            .unwrap()
    );
    let notes = started.notes.join("\n");
    assert!(
        !notes.contains("文字处理的设置恢复了默认"),
        "本来就是默认：{notes}"
    );
    assert!(
        !notes.contains("输入条"),
        "输入条本来就是默认的样子：{notes}"
    );
    assert!(
        notes.contains("说话键 CapsLock（自动）、F9（说一句就走）照旧"),
        "{notes}"
    );
    assert!(notes.contains("开关文字处理"), "{notes}");
    // F9 的方式：说一句就走（等说完停顿，一直不开口不自己收起），没有 Key 照样发
    let program = hold_and_say(&started, json!({"mode": "说一句就走"}), "我去龙");
    assert_eq!(program.did()[0], Did::Listen(Until::Silence, true));
    assert_eq!(program.chats(), ["我去龙"]);
    started.close();
    restart_changes_nothing(home.path(), 5, "自动");
}

/// 新装（没有旧配置）：不搬、不记，“语音输入”照新装绑 CapsLock。
#[test]
fn a_fresh_install_still_binds_capslock() {
    let home = tempfile::tempdir().unwrap();
    let started = start(home.path());
    assert!(started.notes.is_empty(), "{:?}", started.notes);
    assert_eq!(
        started.default_keys,
        [(TALK.to_string(), "CapsLock".to_string(), "hold")]
    );
    started.close();
}

/// 旧说话键和别的热键冲突（这里是一条快捷指令占着 F8）：不绑、记一笔怎么办（和设置页保存同一个查法）；别的照搬。“语音输入”
/// 的方式玩家在新版里已经改过（这里是插件带的自动化先读进来、玩家改成录音笔，再轮到搬）：不改回去、记一笔。
#[test]
fn a_conflicting_old_key_and_a_mode_changed_in_the_new_version_are_left_alone() {
    let home = tempfile::tempdir().unwrap();
    let mut config = read_fixture("config-0.1.13-voice-input.json");
    config["hotkeys"] = json!({"bindings": [
        {"key": "F8", "command": "kotone.call", "say": "帮我看看小地图", "id": "q1"}
    ]});
    std::fs::write(home.path().join("config.json"), config.to_string()).unwrap();
    let (repo, _) = load(home.path());
    let plugins = Arc::new(host(home.path()));
    let (library, _) = instances(home.path(), &plugins, &repo, "automations.json");
    let mut mode = Map::new();
    mode.insert("mode".into(), json!("录音笔"));
    library.set_instance(TALK, None, Some(&mode)).unwrap();
    let moved =
        crate::plugins::voice_input::move_old_hotkeys_in(&repo, &library, &conflict, &|| {});
    let bindings: Vec<Value> = repo
        .snapshot()
        .hotkeys
        .bindings
        .iter()
        .map(|b| b.0.clone())
        .collect();
    assert!(
        bindings.iter().all(|b| b["automation"] != TALK),
        "F8 被快捷指令占着：不绑，{bindings:?}"
    );
    assert!(bindings
        .iter()
        .any(|b| b["say"] == "帮我看看小地图" && b["key"] == "F8"));
    assert!(bindings
        .iter()
        .any(|b| b["automation"] == "voice-input.channel-next"));
    assert_eq!(
        moved.no_default,
        [TALK],
        "也不绑 CapsLock：玩家照记的那一笔自己选"
    );
    let notes = moved.notes.join("\n");
    assert!(notes.contains("“语音输入”的键 F8 没绑上"), "{notes}");
    assert!(notes.contains("没换回以前的“按住说话”"), "{notes}");
    assert_eq!(
        super::super::automation_json(&library.get(TALK).unwrap(), false)["instance"]["values"]
            ["mode"],
        "录音笔"
    );
    tauri::async_runtime::block_on(plugins.shutdown());
}

/// 搬键的事务存不上（审查 3）：读完、存之前热键表被别处改了一次——当场再读再搬，那一笔改动留着；一直被改——这次不搬、记一笔
/// “没搬成”，不压新装的 CapsLock，旧字段留着，下次（没人打扰）照常搬完、那时新装的 CapsLock 算没碰过的换成旧说话键。
#[test]
fn a_failed_move_retries_then_leaves_capslock_and_moves_next_time() {
    let poke = |repo: &SettingsRepository, key: &str| {
        repo.update(|next| {
            let mut bindings = next.hotkeys.bindings.clone();
            bindings.push(kotone_core::hotkey_bindings::Binding(json!({
                "key": key, "command": "kotone.call", "say": format!("按了 {key}"), "id": format!("p-{key}")
            })));
            next.hotkeys.bindings = bindings;
            Ok(())
        })
        .unwrap();
    };
    // 被改了一次：再试一次就成
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.1.13-voice-input.json");
    let (repo, _) = load(home.path());
    let plugins = Arc::new(host(home.path()));
    let (library, _) = instances(home.path(), &plugins, &repo, "automations.json");
    let poked = Cell::new(0);
    let moved =
        crate::plugins::voice_input::move_old_hotkeys_in(&repo, &library, &conflict, &|| {
            if poked.get() == 0 {
                poke(&repo, "F6");
            }
            poked.set(poked.get() + 1);
        });
    assert_eq!(poked.get(), 2, "再读再试了一次");
    assert!(moved.saved.is_some());
    assert_eq!(moved.no_default, [TALK]);
    let settings = repo.snapshot();
    assert_eq!(voice_keys(&settings).len(), 3);
    assert!(settings
        .hotkeys
        .bindings
        .iter()
        .any(|b| b.0["say"] == "按了 F6"));
    tauri::async_runtime::block_on(plugins.shutdown());

    // 一直被改：不搬，记一笔，不压 CapsLock
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.1.13-voice-input.json");
    let (repo, _) = load(home.path());
    let plugins = Arc::new(host(home.path()));
    let (library, keys) = instances(home.path(), &plugins, &repo, "automations.json");
    let poked = Cell::new(0);
    let moved =
        crate::plugins::voice_input::move_old_hotkeys_in(&repo, &library, &conflict, &|| {
            poked.set(poked.get() + 1);
            poke(&repo, &format!("F{}", poked.get()));
        });
    assert!(moved.saved.is_none());
    assert!(
        moved.notes.len() == 1 && moved.notes[0].contains("这次没搬成"),
        "{:?}",
        moved.notes
    );
    assert!(moved.no_default.is_empty(), "没搬成：不压新装的 CapsLock");
    let left = bundled::except(keys, &moved.no_default);
    assert_eq!(left, [(TALK.to_string(), "CapsLock".to_string(), "hold")]);
    // 新装的 CapsLock 照 bind_default_keys 那样绑上
    repo.update(|next| {
        let mut bindings = next.hotkeys.bindings.clone();
        bindings.push(kotone_core::hotkey_bindings::Binding(json!({
            "key": "CapsLock", "automation": TALK, "press": "hold",
            "id": kotone_core::hotkey_custom::new_id(&next.hotkeys)
        })));
        next.hotkeys.bindings = bindings;
        Ok(())
    })
    .unwrap();
    let stored = &repo.snapshot().plugins[vi::ID].settings;
    assert!(stored.contains_key("hotkey"), "旧字段留着，下次再搬");
    // 下次：没人打扰，照常搬完，新装的 CapsLock 换成旧的 F8
    let moved =
        crate::plugins::voice_input::move_old_hotkeys_in(&repo, &library, &conflict, &|| {});
    assert!(moved.saved.is_some());
    let keys = voice_keys(&repo.snapshot());
    assert_eq!(
        keys.iter()
            .filter(|b| b["automation"] == TALK)
            .collect::<Vec<_>>(),
        [&json!({"key": "F8", "automation": TALK, "press": "hold"})]
    );
    tauri::async_runtime::block_on(plugins.shutdown());
}

/// 搬过来的条目过不了自己加的热键的规矩（这里是 rc 里说话键那一条的名字超过 40 字）：去掉带过来的名字再存，记一笔。
#[test]
fn a_field_the_rules_refuse_is_dropped_and_noted() {
    let home = tempfile::tempdir().unwrap();
    let mut config = read_fixture("config-0.2.0-rc.17-full.json");
    let long = "说".repeat(41);
    for binding in config["hotkeys"]["bindings"].as_array_mut().unwrap() {
        if binding["command"] == "voice-input.talk" && binding["key"] == "F9" {
            binding["label"] = json!(long);
        }
    }
    std::fs::write(home.path().join("config.json"), config.to_string()).unwrap();
    let started = start(home.path());
    let f9 = started
        .voice_keys()
        .into_iter()
        .find(|b| b["key"] == "F9")
        .expect("F9 搬过来了");
    assert!(f9.get("label").is_none(), "{f9}");
    assert!(
        started
            .notes
            .iter()
            .any(|n| n.contains("F9") && n.contains("名字") && n.contains("没带过来")),
        "{:?}",
        started.notes
    );
    started.close();
}

/// 不绑新装默认键记在插件设置里（审查 8）：搬完以后实例再新建一次（这里换一个自动化库，`refresh_keyed` 又交出 CapsLock），没有要
/// 搬的了也照记着的不绑。
#[test]
fn the_no_default_decision_is_kept_for_later_refreshes() {
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.1.13-voice-input.json");
    let started = start(home.path());
    let (library, keys) = instances(
        home.path(),
        &started.host,
        &started.repo,
        "automations-again.json",
    );
    assert_eq!(
        keys,
        [(TALK.to_string(), "CapsLock".to_string(), "hold")],
        "新的库里又是新建的实例"
    );
    let moved = crate::plugins::voice_input::move_old_hotkeys_in(
        &started.repo,
        &library,
        &conflict,
        &|| {},
    );
    assert!(moved.saved.is_none() && moved.notes.is_empty());
    assert!(bundled::except(keys, &moved.no_default).is_empty());
    started.close();
}

/// 升级搬过来键的附带自动化当成玩家确认过（审查 4）：要在插件页确认的工具（切换频道的 `game_chat.channel_next`、开关文字处理的
/// `config.set`）写进语音输入那一行，之后热键就绪；重发本来就不用确认。新装的（没搬过来）照旧要确认一次。
#[test]
fn migrated_companions_count_as_confirmed() {
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.2.0-rc.17-full.json");
    let started = start(home.path());
    let rules = ToolRules::of(started.repo.snapshot()).for_plugin(vi::ID, table());
    let tools = crate::plugins::voice_input::migrated_confirmations(
        &rules,
        &started.library,
        &started.migrated,
    );
    let names: Vec<&str> = tools.iter().map(|(t, _)| t.as_str()).collect();
    // 阶段 3B：channel-next 改为调用本插件的 voice-input.channel.next（自带插件声明的自身工具免额外确认），
    // 只有开关文字处理的 config.set 仍需写入确认。
    assert_eq!(names, ["config.set"]);
    let mut granted = table();
    let row = granted.plugin_automations.get_mut(vi::ID).unwrap();
    for (tool, side_effects) in &tools {
        row.tools.insert(tool.clone(), side_effects.clone());
    }
    let rules = ToolRules::of(started.repo.snapshot()).for_plugin(vi::ID, granted);
    for id in ["channel-next", "resend-last", "toggle-processing"] {
        let automation = started.library.get(&format!("{}.{id}", vi::ID)).unwrap();
        assert_eq!(
            super::super::hotkeys::automation_state_in(&rules, &automation),
            CustomState::Ready,
            "{id}"
        );
    }
    // 新装：没有搬过来的，什么都不确认
    let fresh = tempfile::tempdir().unwrap();
    let new = start(fresh.path());
    assert!(new.migrated.is_empty());
    assert!(crate::plugins::voice_input::migrated_confirmations(
        &ToolRules::of(Settings::default()).for_plugin(vi::ID, table()),
        &new.library,
        &new.migrated
    )
    .is_empty());
    new.close();
    started.close();
}

/// 第 4 步 10c 审查：搬过来的附带键记的那一笔，后半句“第一次按之前要去确认一次”什么时候去掉。`moved` 是 rc.17 搬过来的那几条附带
/// 自动化、一笔带着那半句的说明。
fn confirm_first_note(started: &Started) -> crate::plugins::voice_input::Moved {
    crate::plugins::voice_input::Moved {
        notes: vec![kotone_plugin::upgrade_note::Said::changed(format!(
            "热键「F8」搬到了“切换频道”{}",
            vi::upgrade::notes::CONFIRM_FIRST
        ))],
        migrated: started.migrated.clone(),
        ..Default::default()
    }
}

/// 已经允许过了（权限表语音输入那一行里有这几个工具）：不用再写，那半句去掉，也不记“替你确认过了”。
#[test]
fn already_allowed_companions_drop_the_confirm_first_half() {
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.2.0-rc.17-full.json");
    let started = start(home.path());
    assert!(!started.migrated.is_empty());
    let mut granted = table();
    let row = granted.plugin_automations.get_mut(vi::ID).unwrap();
    for (tool, side_effects) in crate::plugins::voice_input::migrated_confirmations(
        &ToolRules::of(started.repo.snapshot()).for_plugin(vi::ID, table()),
        &started.library,
        &started.migrated,
    ) {
        row.tools.insert(tool, side_effects);
    }
    let rules = ToolRules::of(started.repo.snapshot()).for_plugin(vi::ID, granted);
    let mut moved = confirm_first_note(&started);
    crate::plugins::voice_input::confirm_migrated(&rules, &started.library, &mut moved, &|_| {
        panic!("已经允许过了，不用再写")
    });
    assert_eq!(moved.notes.len(), 1, "{:?}", moved.notes);
    assert_eq!(moved.notes[0].what, "热键「F8」搬到了“切换频道”");
    started.close();
}

/// 权限表里语音输入那一行判附带自动化调的工具是“禁止”（切换频道的 `game_chat.channel_next`）：按了也不生效，不替玩家确认，那半句
/// 照留，不说“按了就生效”。插件带的自动化只照插件自己那一行判（不借她那一行的规则）；自带插件那一行对这几个工具给不出“禁止”，
/// 这里把那一行设成没点过“好”的样子（第一档关着，整行都是禁止）造出来。
#[test]
fn forbidden_companions_keep_the_confirm_first_half() {
    let home = tempfile::tempdir().unwrap();
    place(home.path(), "config-0.2.0-rc.17-full.json");
    let started = start(home.path());
    let mut forbid = table();
    let row = forbid.plugin_automations.get_mut(vi::ID).unwrap();
    row.builtin = false;
    row.accepted = false;
    let rules = ToolRules::of(started.repo.snapshot()).for_plugin(vi::ID, forbid);
    let automation = started
        .library
        .get(&format!("{}.channel-next", vi::ID))
        .unwrap();
    assert!(
        matches!(
            rules.state("voice-input.channel.next", Some(&automation.confirmed)),
            crate::automation::ToolState::Blocked(_)
        ),
        "前提：禁止了就是调不了"
    );
    let mut moved = confirm_first_note(&started);
    crate::plugins::voice_input::confirm_migrated(&rules, &started.library, &mut moved, &|_| {
        panic!("有调不了的，不替玩家确认")
    });
    assert_eq!(moved.notes.len(), 1, "{:?}", moved.notes);
    assert!(moved.notes[0]
        .what
        .ends_with(vi::upgrade::notes::CONFIRM_FIRST));
    started.close();
}

/// “变了什么”里每次启动都会再试的那几笔（例如没搬成的原因）同一句只记一次。
#[test]
fn the_same_upgrade_note_is_remembered_once() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("upgrade-notes.json");
    std::fs::write(&path, r#"[{"atMs": 1, "what": "记过的"}]"#).unwrap();
    let fresh = crate::foundation::hotkey_bind::new_upgrade_notes(
        &path,
        &["记过的".into(), "新的".into(), "新的".into()],
    );
    assert_eq!(fresh, ["新的"]);
}
