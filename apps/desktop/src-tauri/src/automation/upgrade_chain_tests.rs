//! ADR 072 整体验收（第 4 步第 10 期）：拿 0.1.13 / rc.17 的数据（`tests/fixtures/config-*.json`、`tests/fixtures/profiles-0.1.13/`
//! 和测试里摆好的 `automations.json`、`profiles/`）在隔离的 `KOTONE_HOME`（临时目录）里把整条升级链走一遍。
//!
//! **和启动是同一份代码**（第 10b 期）：每一步调的都是 `lib.rs` 的 setup 调的那个 `startup::upgrade::*` 函数（参数换成临时目录里的
//! `KOTONE_HOME`、设置仓库、自动化库、插件桥的宿主、权限表；凭据库换成内存里的），先后和 `lib.rs` 一样：
//!
//! 1. `backup`（读配置以前）、`config`：0.2 以前的先备份，再跑设置的迁移、写 `configVersion: 2`；
//! 2. `game_library`：游戏库从旧的游戏配置搬；
//! 3. `companion_notes`：写给她的游戏说明进她的记忆（以前自带的不搬）；
//! 4. `permissions`：权限表第一次导入（真的表，写在临时目录里）；
//! 5. `automations`：以前内置的自动化、改了名的事件；
//! 6. `instances`：插件带的自动化记成实例、内置插件的钩子（语音输入搬键、英雄联盟搬喊话键，权限表、往游戏里按的键都是真的），
//!    `bind_default_keys` 给新实例绑默认键（和设置页保存同一个冲突查法）；
//! 7. `hotkeys`：热键只剩两种。
//!
//! 链从提权判断（`startup::elevation_prefs`，`auto_elevate_before_tauri_init` 读的那一下，只读不写）开始，最后是她的角色卡
//! （`startup::upgrade::roles`，`companion::roles::migrate` 调的同一个）。
//!
//! **还没和启动共用的几处**（要 `AppHandle`、或者启动时从进程里的登记表取，测试换成了等价的）：
//! - 第 6 步的事件目录：启动时是 `foundation::bus::event_catalog`（进程里登记的插件事件），这里是 `bundled::tests::events`（照这个
//!   宿主里的清单拼的同一份）；
//! - 往游戏里按的键：启动时 `hotkey_table_cmd::game_chat_keys` 从方法登记表取，这里 `game_chat_keys_from` 从游戏库的数据退路取；
//! - 给新实例绑默认键：启动时 `bundled::bind_default_keys` 走 `settings_cmd::update_settings_from_backend`（同一个冲突查法、同一个
//!   `startup::upgrade::default_key_binding`，另外通知界面、重新登记热键），这里走 `startup::upgrade::bind_default_keys`；
//! - 钩子存了设置以后的 `voice_input::register_again`（重新登记“听”和热键）、发给界面的事件：要 `AppHandle`，这里没有。
//!
//! 第 6、7 步启动时先后是定的（第 6 步在 setup 里同步跑完）；之后插件状态变了在另一个线程里再跑第 6 步，可能碰上第 7 步——
//! [`Order::HotkeysFirst`] 把两步反过来再走一遍，结果一样。
//!
//! 不起窗口、不登记热键、不碰玩家的目录和凭据库，不发任何输入：游戏聊天、识别都是假的（语音输入的 [`vt::TalkHost`]、
//! 英雄联盟一键喊话测试的 [`shout::ShoutHost`]）。

use std::path::Path;
use std::sync::{Arc, RwLock};

use kotone_ai::secrets::MemorySecretStore;
use kotone_core::connection::SecretStore;
use kotone_core::hotkey_custom::CustomState;
use kotone_core::known_games::KnownGame;
use kotone_core::listen_once::{Heard, Until};
use kotone_core::permissions::Table;
use kotone_core::settings::{Settings, SettingsRepository};
use kotone_core::upgrade::notes::{Kind, Note, Said};
use kotone_plugin::host::PluginHost;
use kotone_plugin_game_library::library::Library;
use kotone_script::library::AutomationLibrary;
use kotone_script::Outcome;
use serde_json::{json, Value};

use super::bundled::DefaultKey;
use super::lol_shout_tests as shout;
use super::voice_input_tests as vt;
use crate::startup::upgrade as startup;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

/// 启动一次以后的样子。
struct Booted {
    home: std::path::PathBuf,
    repo: SettingsRepository,
    library: AutomationLibrary,
    host: Arc<PluginHost>,
    games: Library,
    /// 认得的游戏（游戏库里的）。
    known: Vec<KnownGame>,
    /// 这一次给“0.2.0 变了什么”的几笔（各步交回的，按先后；同时记进了 `upgrade-notes.json`）。
    notes: Vec<String>,
    /// 新建的实例要绑的新装默认键（已经照 `bind_default_keys` 绑了）。
    default_keys: Vec<DefaultKey>,
    /// 第 1 步的备份。
    backup: Option<kotone_core::upgrade::backup::Backup>,
}

impl Booted {
    fn settings(&self) -> Settings {
        self.repo.snapshot()
    }

    fn bindings(&self) -> Vec<Value> {
        self.settings()
            .hotkeys
            .bindings
            .into_iter()
            .map(|b| b.0)
            .collect()
    }

    /// 这一刻的权限表（`KOTONE_HOME` 里的那一份）。
    fn table(&self) -> Table {
        kotone_core::permissions::store::load_in(&self.home, None, &self.known).into_table()
    }

    fn close(self) {
        tauri::async_runtime::block_on(self.host.shutdown());
    }
}

/// 第 6、7 步谁先（见模块说明）。
#[derive(Clone, Copy, PartialEq)]
enum Order {
    /// 启动时的先后。
    InstancesFirst,
    /// 反过来（启动以后另一个线程重新交插件带的自动化，碰上第 7 步）。
    HotkeysFirst,
}

/// 照 `lib.rs` 的顺序启动一次（见模块说明）。`secrets`：凭据库（内存里的，几次启动用同一个）。
fn boot(home: &Path, secrets: &dyn SecretStore) -> Booted {
    boot_in(home, secrets, Order::InstancesFirst)
}

fn boot_in(home: &Path, secrets: &dyn SecretStore, order: Order) -> Booted {
    // 0. 提权判断（`auto_elevate_before_tauri_init`，在 Tauri 起来以前、备份以前）：只读原文里的两项，不写盘
    let _ = crate::startup::elevation_prefs(&home.join("config.json"));
    // 1. 备份（读配置以前）、读配置、设置升级（改了只存一次）
    let backup = startup::backup(home);
    let path = home.join("config.json");
    let loaded = kotone_core::settings::load_from_with_diagnostic(&path);
    assert_eq!(loaded.warning, None, "夹具读得懂");
    let mut settings = loaded.settings;
    let (said, backup) = startup::config(home, &mut settings, backup, secrets);
    let mut notes = texts(said);
    // 2. 游戏库（数据目录照宿主的规矩：`<home>/plugins/<id>/data`）与语音输入旧方案迁移（阶段 3B）
    let (games, moved) = startup::game_library(home);
    notes.extend(texts(moved));
    let _ = startup::voice_input_profiles(home);
    // 3. 她的游戏记忆
    notes.extend(texts(startup::companion_notes(home)));
    // 4. 权限表
    let known: Vec<KnownGame> = games
        .games()
        .into_iter()
        .map(crate::plugins::game_library::library::known)
        .collect();
    startup::permissions(home, &settings, &known).expect("权限表导入");
    let repo = SettingsRepository::new_at(Arc::new(RwLock::new(settings)), path);
    // 5. 自动化库
    let library = AutomationLibrary::open(home.join("automations.json")).unwrap();
    notes.extend(texts(startup::automations(
        home,
        &library,
        &repo.snapshot(),
    )));
    // 6、7. 插件桥的宿主：实例、钩子、默认键；热键只剩两种
    let host = Arc::new(vt::host(home));
    let voice_profiles =
        kotone_plugin_voice_input::profiles::list_in(&startup::voice_input_dir(home));
    let game_keys =
        crate::foundation::hotkey_table_cmd::game_chat_keys_from_profiles(&voice_profiles, None);
    assert!(!game_keys.is_empty(), "往游戏里按的键是真的");
    let table = || kotone_core::permissions::store::load_in(home, None, &known).into_table();
    let in_process = |plugin: &str| host.transport(plugin) == Some("in_process");
    let context = startup::HookContext {
        home,
        repo: &repo,
        library: &library,
        table: &table,
        game_keys: &game_keys,
        games: &known,
        in_process: &in_process,
    };
    let conflict = |before: &Settings, after: &Settings| {
        crate::foundation::hotkey_table_cmd::new_conflict(before, after, &game_keys)
    };
    let hotkeys = || notes_of(startup::hotkeys(home, &repo, &library));
    let instances = || {
        let done = startup::instances(
            &context,
            Some(host.as_ref()),
            &|| repo.snapshot(),
            &|s: &Settings| super::bundled::tests::events(&host, s),
        )
        .unwrap();
        startup::bind_default_keys(&repo, &done.default_keys, &conflict);
        (texts(done.notes()), done.default_keys)
    };
    let default_keys = if order == Order::InstancesFirst {
        let (hooked, keys) = instances();
        notes.extend(hooked);
        notes.extend(hotkeys());
        keys
    } else {
        notes.extend(hotkeys());
        let (hooked, keys) = instances();
        notes.extend(hooked);
        keys
    };
    // 8. 她原来的名字和头像记进角色卡（`companion::roles::migrate`）
    startup::roles(
        home,
        &kotone_agent::workspace::Workspace::new(home.join("agent").join("workspace")),
        &repo.snapshot(),
    );
    // 搬完的热键表过得了设置页保存的那道检查
    repo.snapshot().hotkeys.validate_custom().unwrap();
    Booted {
        home: home.to_path_buf(),
        repo,
        library,
        host,
        games,
        known,
        notes,
        default_keys,
        backup,
    }
}

fn notes_of((notes, _): (Vec<Said>, Option<Settings>)) -> Vec<String> {
    texts(notes)
}

/// 各步交回的几笔的原文（哪一类另看 `upgrade-notes.json`，[`recorded_as`]）。
fn texts(notes: Vec<Said>) -> Vec<String> {
    notes.into_iter().map(|n| n.what).collect()
}

fn fixture(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()).unwrap()
}

/// 把夹具目录 `from` 原样（逐字节）拷成 `to`。
fn place_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            place_dir(&path, &to.join(entry.file_name()));
        } else {
            std::fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

fn write_json(path: &Path, value: &Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

/// 升级完的数据（配置、自动化库、游戏库、她的记忆、插件数据……）：再启动一次前后比。
fn snapshot(home: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .to_string();
                out.push((name, std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(home, home, &mut out);
    out
}

/// 再启动一次：不再记、不再改任何东西（`KOTONE_HOME` 里每个文件逐字节和上一次启动完一样：配置、自动化库、游戏库、她的记忆、
/// 权限表、插件数据、备份、`upgrade-notes.json`），不再备份，新装默认键不再绑。
fn restart_changes_nothing(home: &Path, secrets: &dyn SecretStore) {
    let before = snapshot(home);
    let again = boot(home, secrets);
    assert!(again.notes.is_empty(), "再启动又记了：{:#?}", again.notes);
    assert!(again.default_keys.is_empty(), "{:?}", again.default_keys);
    assert_eq!(again.backup, None, "不再备份");
    again.close();
    let after = snapshot(home);
    let names = |files: &[(String, Vec<u8>)]| files.iter().map(|f| f.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&after), names(&before), "再启动多出 / 少了文件");
    for ((name, old), (_, new)) in before.iter().zip(&after) {
        assert!(
            old == new,
            "再启动改了 {name}：\n{}\n→\n{}",
            String::from_utf8_lossy(old),
            String::from_utf8_lossy(new)
        );
    }
}

/// 第 1 步的备份：做了（第一次升级），升级前的 `config.json`、`automations.json`、`profiles/` 和备份里的逐字节一样（`before` 是
/// 升级前 [`snapshot`] 的），备份里没有升级以后才有的东西；“变了什么”里记了一笔备份，带备份路径。
fn backed_up(booted: &Booted, before: &[(String, Vec<u8>)]) {
    let dir = booted.home.join(kotone_core::upgrade::backup::DIR);
    assert!(
        matches!(&booted.backup, Some(kotone_core::upgrade::backup::Backup::Made { path, .. }) if *path == dir),
        "{:?}",
        booted.backup
    );
    let backup = snapshot(&dir);
    let wanted: Vec<&(String, Vec<u8>)> = before
        .iter()
        .filter(|(name, _)| {
            name == "config.json"
                || name == "automations.json"
                || name.starts_with(&format!("profiles{}", std::path::MAIN_SEPARATOR))
        })
        .collect();
    assert!(wanted.iter().any(|(name, _)| name == "config.json"));
    // 备份里是升级前的 KOTONE_HOME（这几个夹具里没有模型和缓存），逐字节
    let names = |files: &[(String, Vec<u8>)]| files.iter().map(|f| f.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&backup), names(before), "备份里的文件");
    for ((name, kept), (_, old)) in backup.iter().zip(before) {
        assert!(
            kept == old,
            "备份里的 {name} 和升级前不一样：
{}
→
{}",
            String::from_utf8_lossy(old),
            String::from_utf8_lossy(kept)
        );
    }
    for file in wanted {
        assert!(backup.contains(file), "备份里没有 {}", file.0);
    }
    // 提权判断、读配置写出来的东西不在备份里（旧的“当前游戏配置”读配置时记进 `last-game.json`）
    assert!(
        !dir.join(kotone_core::known_games::LAST_PLAYED_FILE)
            .exists(),
        "备份里不该有读配置时才写出来的 last-game.json"
    );
    let recorded = kotone_core::upgrade::notes::read(&booted.home);
    let note = recorded
        .iter()
        .find(|n| n.kind == Some(Kind::Backup))
        .expect("记了一笔备份");
    assert_eq!(note.path.as_deref(), Some(dir.to_string_lossy().as_ref()));
}

/// `upgrade-notes.json` 里记的就是这一次各步交回的几笔（第一笔是备份），每一笔都有哪一类、哪一步；`kinds`：这几句（片段）该是哪一类。
fn recorded_as(booted: &Booted, kinds: &[(&str, Kind)]) -> Vec<Note> {
    let recorded = kotone_core::upgrade::notes::read(&booted.home);
    let said: Vec<&str> = recorded
        .iter()
        .filter(|n| n.kind != Some(Kind::Backup))
        .map(|n| n.what.as_str())
        .collect();
    assert_eq!(said, booted.notes, "记进文件的和各步交回的一样，先后也一样");
    for note in &recorded {
        assert!(note.kind.is_some() && note.step.is_some(), "{note:?}");
        assert!(
            note.error.is_none() && note.kind != Some(Kind::Error),
            "没有出错：{note:?}"
        );
    }
    for (part, kind) in kinds {
        let found: Vec<&Note> = recorded.iter().filter(|n| n.what.contains(part)).collect();
        assert!(!found.is_empty(), "没有“{part}”：{recorded:#?}");
        for note in found {
            assert_eq!(note.kind.as_ref(), Some(kind), "{}", note.what);
        }
    }
    recorded
}

/// 每一笔只记一次（同一次启动里没有重复的）。
fn each_once(notes: &[String]) {
    for note in notes {
        assert_eq!(
            notes.iter().filter(|n| *n == note).count(),
            1,
            "记了不止一次：{note}\n{notes:#?}"
        );
    }
}

/// 按住这个键（热键上带的 `args` 盖在实例的参数上，和 `run_saved_on` 一样）说一句 `said`。
fn hold_and_say(booted: &Booted, binding_args: Value, said: &str) -> Arc<vt::TalkHost> {
    let talk = booted.library.get(vt::TALK).unwrap();
    let args =
        kotone_script::library::validate_args(&talk.params, binding_args.as_object().unwrap())
            .unwrap();
    let rules = super::ToolRules::of(booted.settings())
        .for_plugin(kotone_plugin_voice_input::ID, booted.table());
    let program = Arc::new(
        vt::TalkHost::new(booted.host.clone(), &talk, vec![Heard::said(said, 1500)])
            .with_rules(rules),
    );
    assert_eq!(program.run(&talk, &args), Outcome::Finished);
    program
}

/// 072“怎么验收”第 2 条：0.1.13 只用语音输入的玩家（默认配置，没填 Key）升级完，CapsLock 照旧按住说话，说一句发进游戏聊天。
/// 走的是启动时整条升级链（不只语音输入那一段）；再启动一次什么都不改（第 5 条）。
///
/// 磁盘上还有 0.1.13 第一次启动时自己写出的游戏配置 `tests/fixtures/profiles-0.1.13/`：照 `v0.1.13` 的
/// `crates/kotone-core/src/profile.rs` 启动时写出的内置游戏配置——内置的英雄联盟、通用两份（`resources/profiles/*.json` 从 git 取出，按那时
/// 游戏配置结构体的字段顺序和 `skip_serializing_if` 用 `serde_json::to_string_pretty` 的样子写出），和物化的图标
/// `icons/lol-kotone.webp`（原样）。游戏库搬旧游戏配置那一步在链上跑到。
#[test]
fn a_0_1_13_voice_only_player_holds_capslock_and_talks_into_game_chat_after_the_whole_chain() {
    let home = tempfile::tempdir().unwrap();
    std::fs::copy(
        Path::new(FIXTURES).join("config-0.1.13-default.json"),
        home.path().join("config.json"),
    )
    .unwrap();
    place_dir(
        &Path::new(FIXTURES).join("profiles-0.1.13"),
        &home.path().join("profiles"),
    );
    let secrets = MemorySecretStore::default();
    let pristine = snapshot(home.path());
    let booted = boot(home.path(), &secrets);
    backed_up(&booted, &pristine);
    let settings = booted.settings();
    assert_eq!(
        settings.config_version,
        kotone_core::upgrade::CONFIG_VERSION
    );
    assert!(settings.connections.is_empty(), "没有 Key 也能用");
    let talk: Vec<Value> = booted
        .bindings()
        .into_iter()
        .filter(|b| b["automation"] == vt::TALK)
        .collect();
    assert_eq!(talk.len(), 1, "CapsLock 只绑一次：{talk:?}");
    assert_eq!(talk[0]["key"], "CapsLock");
    assert_eq!(talk[0]["press"], "hold");
    assert!(booted.default_keys.is_empty(), "{:?}", booted.default_keys);
    let notes = booted.notes.join("\n");
    assert!(notes.contains("说话键 CapsLock（按住说话）照旧"), "{notes}");
    each_once(&booted.notes);
    // 0.1.13 启动时自己写出的游戏配置（英雄联盟、通用，没改过）：游戏库和语音输入旧方案迁移都跑过了（记着“搬过了”），
    // 没改过的不记、不多出游戏，英雄联盟的聊天键照语音输入自带的；没有陪玩说明，她的游戏记忆不多东西
    assert_eq!(
        booted
            .games
            .import_old_profiles(&home.path().join("profiles"))
            .unwrap(),
        None,
        "搬过了"
    );
    assert_eq!(
        kotone_plugin_voice_input::profiles::import_old_profiles(
            &home.path().join("profiles"),
            &startup::voice_input_dir(home.path()),
        )
        .unwrap(),
        None,
        "搬过了"
    );
    // 阶段 3B：“切换频道”改为调用语音输入自己的 `voice-input.channel.next`（自带插件声明的自身工具默认就绪、
    // 不需要再在插件页额外确认），因此 0.1.13 只有说话键与频道切换两笔，且不再带“第一次按之前要去确认一次”的后半句
    assert_eq!(
        booted.notes.len(),
        2,
        "只有说话键、频道切换两笔：{:#?}",
        booted.notes
    );
    assert!(
        booted.notes.iter().all(|n| !n.contains("确认一次")),
        "{:#?}",
        booted.notes
    );
    assert!(
        booted.notes[1].ends_with("“切换频道”"),
        "{}",
        booted.notes[1]
    );
    recorded_as(
        &booted,
        &[
            ("说话键 CapsLock（按住说话）照旧", Kind::Carried),
            ("「频道切换热键」Shift+CapsLock 照旧", Kind::Carried),
        ],
    );
    let table = booted.table();
    let row = table
        .plugin_automations
        .get(kotone_plugin_voice_input::ID)
        .unwrap();
    assert!(row.builtin, "{row:?}");
    let lol = kotone_plugin_voice_input::profiles::list_in(&startup::voice_input_dir(home.path()))
        .into_iter()
        .find(|p| p.id == kotone_plugin_lol::ID)
        .unwrap();
    assert_eq!(
        lol,
        kotone_plugin_voice_input::profiles::builtin_profile(kotone_plugin_lol::ID).unwrap()
    );
    assert!(!home
        .path()
        .join("agent")
        .join("workspace")
        .join("memory")
        .join("games")
        .exists());
    // 按住 CapsLock 说一句（照升级后的设置和 KOTONE_HOME 里的权限表）：没有 Key，只过屏蔽词，发进游戏聊天（假的），识别记录记“发了”
    let program = hold_and_say(
        &booted,
        talk[0].get("args").cloned().unwrap_or(json!({})),
        "傻逼别送了",
    );
    assert_eq!(program.did()[0], vt::Did::Listen(Until::Release, true));
    assert_eq!(program.chats(), ["**别送了"]);
    assert_eq!(program.records()[0]["outcome"], "sent");
    // 0.1.13 的配置里没有英雄联盟那一项：第一次启动搬喊话键时建的 `plugins.lol` 带着插件现在的设置版本（第 10b 期修的：以前没写，
    // 第二次启动又迁一次、补写版本）
    let saved: Value =
        serde_json::from_slice(&std::fs::read(home.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(
        saved["plugins"][kotone_plugin_lol::ID]["settingsVersion"],
        kotone_plugin_lol::upgrade::SETTINGS_VERSION,
        "{}",
        saved["plugins"]
    );
    booted.close();
    restart_changes_nothing(home.path(), &secrets);
}

/// 以前本体装进玩家库里的（`kotone-script` 的冻结夹具）：没碰过的一条、英雄联盟的突破口（升级时搬到英雄联盟插件的实例）。
const OLD_UNTOUCHED: &str = "builtin-key-repeat";
const OLD_SCOUT: &str = "builtin-lol-scout-on-loading";

/// 以前本体装进玩家库里的一条（冻结的 0.2.0 以前的样子：`crates/kotone-script/tests/fixtures/builtin-automations-0.1.json`）。
fn shipped_builtin(id: &str) -> Value {
    let shipped: Vec<Value> = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../crates/kotone-script/tests/fixtures/builtin-automations-0.1.json"),
        )
        .unwrap(),
    )
    .unwrap();
    shipped.into_iter().find(|a| a["id"] == id).unwrap()
}

/// rc.17 什么都用的玩家：配置是 `config-0.2.0-rc.17-full.json`，上面加了一个连接（凭据库里有它的 Key）、改过的权限规则（两条）、
/// 热键表末尾三条（打开页面、调工具带参数、启停本地识别）。自动化库里一条自己写的、用旧函数名 `toast` 的自动化，和以前本体装的
/// 两条（没碰过的、玩家打开了的英雄联盟突破口）。旧的游戏配置里英雄联盟“所有人”频道的键改成了 Shift+Y、写过给她的说明，还有一个
/// 自己加的游戏。英雄联盟那份旧游戏配置里的陪玩说明换成了玩家写的（原样自带的那一份在
/// [`switched_off_pushes_in_an_rc_17_config_are_each_noted_once_word_for_word`] 里：不搬）。
fn place_rc17(home: &Path, secrets: &dyn SecretStore) {
    let mut config = fixture("config-0.2.0-rc.17-full.json");
    config["connections"] = json!([{
        "id": "conn-1", "displayName": "DeepSeek", "kind": "remote", "provider": "deepseek",
        "baseUrl": "https://api.deepseek.com/v1", "model": "deepseek-chat"
    }]);
    config["assistant"]["connectionId"] = json!("conn-1");
    // 改过的权限：她读游戏聊天（rc.17 的旧名字 `companion.read_chat`）设成禁止、搜网页设成每次问
    config["agent"]["permissions"]["rules"] =
        json!({"companion.read_chat": "deny", "web.search": "ask"});
    // 热键表末尾加三条 rc.17 的设置页存得下的：打开一个页面、调一个工具（带参数、热键上确认过）、启停本地识别（和它的镜像）
    let bindings = config["hotkeys"]["bindings"].as_array_mut().unwrap();
    bindings.push(json!({"key": "F10", "page": "ui://kotone/settings/permissions", "id": "p1", "label": "看权限"}));
    bindings.push(
        json!({"key": "F6", "tool": "settings.update", "args": {"patch": {"language": "en"}},
                         "id": "t1", "confirmed": ["writes-settings"]}),
    );
    bindings.push(json!({"key": "F11", "command": "kotone.speech-toggle"}));
    config["runtimeToggleHotkey"] = json!("F11");
    write_json(&home.join("config.json"), &config);
    secrets.set("conn-1", "sk-test").unwrap();
    // 自动化库：自己写的一条（旧函数名 `toast`），以前本体装的两条（冻结的 0.2.0 以前的样子，`kotone-script` 的夹具）——
    // 连按一个键没碰过；英雄联盟进加载界面播报突破口玩家打开了
    let builtin = shipped_builtin;
    let mut scout = builtin(OLD_SCOUT);
    scout["on"]["enabled"] = json!(true);
    write_json(
        &home.join("automations.json"),
        &json!({
            "version": 1, "nextId": 2, "builtin": [OLD_UNTOUCHED, OLD_SCOUT],
            "automations": [{
                "id": "auto-1", "name": "买眼提醒", "description": "", "params": [],
                "action": {"kind": "program", "source": "toast('该买眼了')"},
                "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1
            }, builtin(OLD_UNTOUCHED), scout]
        }),
    );
    // 英雄联盟的旧游戏配置：rc.17 启动时写在磁盘上的那份（以前本体自带的，原样拷在游戏库的测试夹具里），玩家改过两处
    let old_lol = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../plugins/game-library/tests/fixtures/old-profiles")
        .join(format!("{}.json", kotone_plugin_lol::ID));
    let mut lol: Value = serde_json::from_str(&std::fs::read_to_string(old_lol).unwrap()).unwrap();
    lol["channels"][1]["openChatKey"] = json!("Shift+Y");
    lol["companionNotes"] = json!("对面打野爱反野，记得提醒我");
    write_json(
        &home
            .join("profiles")
            .join(format!("{}.json", kotone_plugin_lol::ID)),
        &lol,
    );
    write_json(
        &home.join("profiles").join("p1.json"),
        &json!({"id": "p1", "displayName": "星穹铁道", "processNames": ["StarRail.exe"],
                "openChatKey": "Enter", "sendKey": "Enter", "hotwords": ["开拓者"]}),
    );
}

/// 072“怎么验收”第 3 条（rc.17）：走完整条启动链以后，呼叫键（方式、键）、快捷指令、停下热键照旧；自己写的那条用了 `toast` 的
/// 自动化源码已经是 `danmaku`（标“已按新名字改写”）、跑得起来（弹幕出来）；英雄联盟的聊天键搬过来了。另外逐条查搬迁表的
/// “Key”（连接、凭据库里的 Key 不动）、热键的去向（喊话键、语音输入的四个键、打开页面 / 调工具的热键、启停本地识别的键，看
/// `bindings`）、“本体自带的 9 条”（没碰过的删掉、开着的突破口搬到插件实例）、改过的权限（现在照搬）、“自己加的游戏”、
/// “写给她的游戏说明”几行，结果照现在的实现锁住。再启动一次什么都不改（第 5 条）。
///
/// **和 ADR 对不上（第 10 期报告里有）**：072 写“英雄联盟的聊天键在英雄联盟插件的设置里”，现在有专门插件的游戏的聊天键仍由
/// 游戏库代管（第 4 步 1c 起，插件标准还没有“玩家可改的按键数据放插件设置”），所以这里查的是游戏库里英雄联盟的那一份。
#[test]
fn an_rc_17_player_keeps_the_call_key_and_runs_an_old_toast_automation_after_the_whole_chain() {
    let home = tempfile::tempdir().unwrap();
    let secrets = MemorySecretStore::default();
    place_rc17(home.path(), &secrets);
    let before = fixture("config-0.2.0-rc.17-full.json");
    let pristine = snapshot(home.path());
    let booted = boot(home.path(), &secrets);
    backed_up(&booted, &pristine);
    let bindings = booted.bindings();
    // 呼叫键、快捷指令、停下热键：和 rc.17 存的一模一样
    for old in before["hotkeys"]["bindings"].as_array().unwrap() {
        if matches!(old["command"].as_str(), Some("kotone.call" | "kotone.stop")) {
            assert!(bindings.contains(old), "{old} 不见了：{bindings:#?}");
        }
    }
    // 别的热键的去向：逐条看 bindings（不只看说明）
    let bound = |key: &str| -> Value {
        let found: Vec<&Value> = bindings.iter().filter(|b| b["key"] == key).collect();
        assert_eq!(found.len(), 1, "{key}：{bindings:#?}");
        let mut b = found[0].clone();
        assert!(
            b.as_object_mut()
                .unwrap()
                .remove("id")
                .is_some_and(|id| id.is_string()),
            "{key} 有 id"
        );
        b
    };
    assert_eq!(
        bound("F7"),
        json!({"key": "F7", "automation": format!("{}.shout-enemy-flash", kotone_plugin_lol::ID),
               "press": "tap", "when": format!("game:{}", kotone_plugin_lol::ID)})
    );
    assert_eq!(
        bound("Shift+CapsLock"),
        json!({"key": "Shift+CapsLock", "automation": "voice-input.channel-next", "press": "tap"})
    );
    assert_eq!(
        bound("Alt+R"),
        json!({"key": "Alt+R", "automation": "voice-input.resend-last", "press": "tap"})
    );
    assert_eq!(
        bound("Alt+P"),
        json!({"key": "Alt+P", "automation": "voice-input.toggle-processing", "press": "tap"})
    );
    // 打开页面、调工具的热键：各生成一条玩家写的 `hotkey-<条目 id>`，热键指向它（键、名字照旧）；热键上的确认不继承。现在的
    // 样子：调 `settings.update` 的那条要在「自动化」页重新允许、允许之前按了不跑；打开页面的 `ui.open` 不用问，能直接按
    assert_eq!(
        bound("F10"),
        json!({"key": "F10", "label": "看权限", "automation": "hotkey-p1"})
    );
    assert_eq!(bound("F6"), json!({"key": "F6", "automation": "hotkey-t1"}));
    let rules = super::ToolRules::of(booted.settings());
    let page = booted.library.get("hotkey-p1").unwrap();
    assert_eq!(
        page.action.source(),
        r#"tool("ui.open", {page = "ui://kotone/settings/permissions"})"#
    );
    assert_eq!(page.name, "热键：看权限");
    assert!(page.confirmed.is_empty());
    assert_eq!(
        super::hotkeys::automation_state_in(&rules, &page),
        CustomState::Ready
    );
    let tool = booted.library.get("hotkey-t1").unwrap();
    assert_eq!(
        tool.action.source(),
        r#"tool("settings.update", {patch = {language = "en"}})"#
    );
    assert!(tool.confirmed.is_empty(), "热键上的确认不继承");
    assert!(
        matches!(
            super::hotkeys::automation_state_in(&rules, &tool),
            CustomState::NeedsAllow(_)
        ),
        "要在「自动化」页重新允许"
    );
    // 启停本地识别的键丢掉（连镜像）
    assert!(bindings
        .iter()
        .all(|b| b["command"] != "kotone.speech-toggle" && b["key"] != "F11"));
    // 以前本体装的：没碰过的那条删掉；开着的突破口搬到英雄联盟插件的实例（开着），原条目去掉
    assert!(booted.library.get(OLD_UNTOUCHED).is_none());
    assert!(booted.library.get(OLD_SCOUT).is_none());
    let scout = booted
        .library
        .get(&format!("{}.scout-on-loading", kotone_plugin_lol::ID))
        .unwrap();
    assert!(scout.instance.unwrap().enabled, "玩家打开的照开");
    let settings = booted.settings();
    // 改过的权限：现在照搬（ADR 072 写的是恢复默认，见报告），改了名的工具跟到新名字上
    assert_eq!(
        serde_json::to_value(&settings.agent.permissions).unwrap()["rules"],
        json!({"game_chat.read": "deny", "web.search": "ask"})
    );
    assert_eq!(settings.call_hotkey(), "Ctrl+Backquote");
    // 自己写的自动化：源码改成新名字、标了，跑起来是弹幕
    let mine = booted.library.get("auto-1").unwrap();
    assert_eq!(mine.action.source(), "danmaku('该买眼了')");
    assert_eq!(mine.renamed_in.as_deref(), Some("0.2.0"));
    let did = shout::ShoutHost::new(&mine, Err("不调工具".into())).press(&mine);
    assert_eq!(did, [shout::Did::Danmaku("该买眼了".into())]);
    // 英雄联盟的聊天键：“所有人”频道的 Shift+Y（阶段 3B 起归语音输入方案）
    let voice_profiles =
        kotone_plugin_voice_input::profiles::list_in(&startup::voice_input_dir(home.path()));
    let lol = voice_profiles
        .iter()
        .find(|p| p.id == kotone_plugin_lol::ID)
        .unwrap();
    assert_eq!(lol.channels[1].open_key.as_deref(), Some("Shift+Y"));
    // 自己加的游戏进了游戏库，聊天键、热词迁入语音输入方案
    assert_eq!(booted.games.get("p1").unwrap().name, "星穹铁道");
    let p1 = voice_profiles.iter().find(|p| p.id == "p1").unwrap();
    assert_eq!(p1.hotwords, ["开拓者"]);
    // 写给她的说明进了她的游戏记忆
    let memory =
        kotone_agent::workspace::Workspace::new(home.path().join("agent").join("workspace"))
            .read_file(&format!("games/{}", kotone_plugin_lol::ID))
            .unwrap();
    assert!(memory.contains("- 对面打野爱反野，记得提醒我"), "{memory}");
    // Key：连接、凭据库都不动
    assert_eq!(settings.connections.len(), 1);
    assert_eq!(settings.connections[0].id, "conn-1");
    assert_eq!(settings.assistant.connection_id, "conn-1");
    assert_eq!(secrets.get("conn-1").unwrap().as_deref(), Some("sk-test"));
    // “变了什么”：每一笔只记一次，搬了的几样都在
    each_once(&booted.notes);
    let notes = booted.notes.join("\n");
    for expected in [
        "说话键 CapsLock（自动）、F9（说一句就走）照旧",
        "键 F7 照旧能按",
        "你自己加的游戏「星穹铁道」搬进了游戏库",
        "的陪玩说明搬进了她的游戏记忆",
        "「英雄联盟进加载界面播报突破口」现在是「英雄联盟」插件带的自动化（开着）",
        "“启动 / 停止本地语音识别”的热键（F11）去掉了",
        "热键：看权限",
        "自动化「热键：调用 settings.update」调用 settings.update 要先在「自动化」页点“允许”",
    ] {
        assert!(notes.contains(expected), "少了“{expected}”：{notes}");
    }
    let untouched = format!(
        "以前 Kotone 自带的自动化「{}」你没改过",
        shipped_builtin(OLD_UNTOUCHED)["name"].as_str().unwrap()
    );
    assert!(notes.contains(&untouched), "少了“{untouched}”：{notes}");
    // 每一笔记进 `upgrade-notes.json` 时分的类（给“变了什么”那一页）
    recorded_as(
        &booted,
        &[
            (
                "说话键 CapsLock（自动）、F9（说一句就走）照旧",
                Kind::Carried,
            ),
            ("键 F7 照旧能按", Kind::Carried),
            ("你自己加的游戏「星穹铁道」搬进了游戏库", Kind::Carried),
            ("的陪玩说明搬进了她的游戏记忆", Kind::Carried),
            ("现在是「英雄联盟」插件带的自动化（开着）", Kind::Carried),
            ("“启动 / 停止本地语音识别”的热键（F11）去掉了", Kind::Reset),
            (&untouched, Kind::Reset),
            ("要先在「自动化」页点“允许”", Kind::Changed),
        ],
    );
    // 语音输入搬过来键的附带自动化当成确认过：权限表（KOTONE_HOME 里的）语音输入那一行记着
    let table = booted.table();
    let row = table
        .plugin_automations
        .get(kotone_plugin_voice_input::ID)
        .expect("权限表里有语音输入那一行");
    assert!(row.builtin, "{row:?}");
    booted.close();
    restart_changes_nothing(home.path(), &secrets);
}

/// 第 10 期新夹具 `config-0.2.0-rc.17-pushes-off.json`：rc.17 全功能夹具上加了各插件的旧推送开关 `plugins.<id>.pushes`——游戏语音、
/// 网易云、原神、同传各一条（都关），CS2 五条（关三条、开两条），英雄联盟 11 条里放了 5 条（关三条、开两条）；只加了 `pushes`，
/// 插件开关没写（照各自的默认）；“自动卡片”总开关关了。其余和全功能夹具一样。照 `lib.rs` 的顺序走完
/// 整条启动链：“变了什么”里每条关过的推送、“自动卡片”各一笔，原文和各插件导出的说明一字不差，只记一次；开着的不记；旧开关
/// 存一次就没了；再启动一次不再记。
#[test]
fn switched_off_pushes_in_an_rc_17_config_are_each_noted_once_word_for_word() {
    let home = tempfile::tempdir().unwrap();
    std::fs::copy(
        Path::new(FIXTURES).join("config-0.2.0-rc.17-pushes-off.json"),
        home.path().join("config.json"),
    )
    .unwrap();
    let raw = fixture("config-0.2.0-rc.17-pushes-off.json");
    // rc.17 启动时写在磁盘上的自带英雄联盟游戏配置，原样（这个玩家没写过陪玩说明：自带的那一句不算他写的）
    let old_lol = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../plugins/game-library/tests/fixtures/old-profiles")
        .join(format!("{}.json", kotone_plugin_lol::ID));
    std::fs::create_dir_all(home.path().join("profiles")).unwrap();
    std::fs::copy(
        &old_lol,
        home.path()
            .join("profiles")
            .join(format!("{}.json", kotone_plugin_lol::ID)),
    )
    .unwrap();
    let shipped: Value = serde_json::from_str(&std::fs::read_to_string(&old_lol).unwrap()).unwrap();
    assert!(
        !shipped["companionNotes"].as_str().unwrap().is_empty(),
        "自带的说明在磁盘上"
    );
    let secrets = MemorySecretStore::default();
    let pristine = snapshot(home.path());
    let booted = boot(home.path(), &secrets);
    backed_up(&booted, &pristine);
    // 自带的说明不进她的记忆，“变了什么”也不记
    assert!(
        !home
            .path()
            .join("agent")
            .join("workspace")
            .join("memory")
            .join("games")
            .exists(),
        "她的记忆里什么都不多"
    );
    assert!(
        !booted.notes.iter().any(|n| n.contains("陪玩说明")),
        "{:#?}",
        booted.notes
    );
    // 各插件导出的说明：（插件 id，推送 id → 原文）
    let tables: [(&str, &[(&str, &str)]); 6] = [
        (
            kotone_plugin_game_voice::ID,
            kotone_plugin_game_voice::upgrade::PUSH_OFF_NOTES,
        ),
        (
            kotone_plugin_music::ID,
            kotone_plugin_music::upgrade::PUSH_OFF_NOTES,
        ),
        (
            crate::plugins::genshin::ID,
            crate::plugins::genshin::upgrade::PUSH_OFF_NOTES,
        ),
        (
            crate::plugins::cs2::ID,
            crate::plugins::cs2::upgrade::PUSH_OFF_NOTES,
        ),
        (
            kotone_plugin_interpreter::ID,
            kotone_plugin_interpreter::upgrade::PUSH_OFF_NOTES,
        ),
        (
            kotone_plugin_lol::ID,
            kotone_plugin_lol::upgrade::PUSH_OFF_NOTES,
        ),
    ];
    let mut expected: Vec<&str> = Vec::new();
    let mut not_expected: Vec<&str> = Vec::new();
    for (plugin, table) in tables {
        let pushes = raw["plugins"][plugin]["pushes"].as_object().unwrap();
        assert!(!pushes.is_empty(), "夹具里 {plugin} 有推送开关");
        let mut off = 0;
        for (push, on) in pushes {
            let note = table
                .iter()
                .find(|(id, _)| id == push)
                .unwrap_or_else(|| panic!("{plugin} 的说明里没有 {push}"))
                .1;
            if on == false {
                expected.push(note);
                off += 1;
            } else {
                not_expected.push(note);
            }
        }
        assert!(off > 0, "{plugin} 至少关了一条");
    }
    let auto_cards = kotone_core::upgrade::auto_cards_note(&raw)
        .unwrap()
        .unwrap();
    for note in expected.iter().copied().chain([auto_cards.what.as_str()]) {
        assert_eq!(
            booted.notes.iter().filter(|n| n.as_str() == note).count(),
            1,
            "这一笔要一字不差、只记一次：{note}\n{:#?}",
            booted.notes
        );
    }
    for note in not_expected {
        assert!(
            !booted.notes.iter().any(|n| n == note),
            "开着的不记：{note}"
        );
    }
    each_once(&booted.notes);
    // 旧开关存一次就没了
    let saved: Value =
        serde_json::from_slice(&std::fs::read(home.path().join("config.json")).unwrap()).unwrap();
    for (plugin, _) in tables {
        assert!(
            saved["plugins"][plugin].get("pushes").is_none(),
            "{plugin}：{}",
            saved["plugins"][plugin]
        );
    }
    assert!(
        saved["agent"]["autoCards"].get("enabled").is_none(),
        "{}",
        saved["agent"]
    );
    recorded_as(&booted, &[]);
    booted.close();
    restart_changes_nothing(home.path(), &secrets);
}

/// 新装（`KOTONE_HOME` 是空的）：整条链跑一遍什么都不搬——不备份、“变了什么”什么都不记（没有 `upgrade-notes.json`），配置写的是
/// `configVersion: 2`；语音输入的“语音输入”新装绑 CapsLock（按住）。再启动一次什么都不改。
#[test]
fn a_fresh_install_has_nothing_to_upgrade() {
    let home = tempfile::tempdir().unwrap();
    let secrets = MemorySecretStore::default();
    let booted = boot(home.path(), &secrets);
    assert_eq!(booted.backup, None);
    assert!(booted.notes.is_empty(), "{:#?}", booted.notes);
    assert!(!home.path().join(kotone_core::upgrade::backup::DIR).exists());
    assert!(!home.path().join(kotone_core::upgrade::notes::FILE).exists());
    let saved: Value =
        serde_json::from_slice(&std::fs::read(home.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(saved["configVersion"], kotone_core::upgrade::CONFIG_VERSION);
    let talk: Vec<Value> = booted
        .bindings()
        .into_iter()
        .filter(|b| b["automation"] == vt::TALK)
        .collect();
    assert_eq!(talk.len(), 1, "{talk:?}");
    assert_eq!(talk[0]["key"], "CapsLock");
    assert_eq!(talk[0]["press"], "hold");
    booted.close();
    restart_changes_nothing(home.path(), &secrets);
}

/// 第 6、7 步反过来（启动以后另一个线程重新交插件带的自动化，碰上热键升级）：rc.17 什么都用的玩家，结果和启动时的先后一样——
/// 热键表（除了新生成的 `id`）、自动化库里的几条、“变了什么”里的几笔（不论先后）都一样。再启动一次什么都不改。
#[test]
fn the_last_two_steps_end_the_same_in_either_order() {
    let normal = tempfile::tempdir().unwrap();
    let reversed = tempfile::tempdir().unwrap();
    let secrets = MemorySecretStore::default();
    place_rc17(normal.path(), &secrets);
    place_rc17(reversed.path(), &secrets);
    let a = boot_in(normal.path(), &secrets, Order::InstancesFirst);
    let b = boot_in(reversed.path(), &secrets, Order::HotkeysFirst);
    let keyed = |booted: &Booted| {
        let mut bindings: Vec<Value> = booted
            .bindings()
            .into_iter()
            .map(|mut b| {
                b.as_object_mut().unwrap().remove("id");
                b
            })
            .collect();
        bindings.sort_by_key(|b| b.to_string());
        bindings
    };
    assert_eq!(keyed(&a), keyed(&b));
    let automations = |booted: &Booted| {
        let mut all: Vec<(String, String, bool)> = booted
            .library
            .list()
            .into_iter()
            .map(|x| {
                let on = x.instance.as_ref().is_some_and(|i| i.enabled);
                (x.id.clone(), x.action.source().to_string(), on)
            })
            .collect();
        all.sort();
        all
    };
    assert_eq!(automations(&a), automations(&b));
    let sorted = |booted: &Booted| {
        let mut notes = booted.notes.clone();
        notes.sort();
        notes
    };
    assert_eq!(sorted(&a), sorted(&b));
    assert_eq!(a.default_keys, b.default_keys);
    a.close();
    b.close();
    restart_changes_nothing(reversed.path(), &secrets);
}

/// 一步出错（游戏库的数据目录那里是个文件，搬不进去）：记一笔出错（`upgrade-notes.json` 里 `kind: error`、哪一步、原因），其余各步照跑
/// （设置、热键、自动化都搬了），Kotone 照样起来。每次启动都会再试，同一句只记一次。一步崩了（panic）也一样：记一笔，不往外抛。
#[test]
fn a_failing_step_is_noted_and_the_rest_still_runs() {
    let home = tempfile::tempdir().unwrap();
    let secrets = MemorySecretStore::default();
    place_rc17(home.path(), &secrets);
    let data = startup::game_library_dir(home.path());
    std::fs::create_dir_all(data.parent().unwrap()).unwrap();
    std::fs::write(&data, "不是文件夹").unwrap();
    let booted = boot(home.path(), &secrets);
    let recorded = kotone_core::upgrade::notes::read(home.path());
    let errors: Vec<&Note> = recorded
        .iter()
        .filter(|n| n.kind == Some(Kind::Error))
        .collect();
    assert!(!errors.is_empty(), "{recorded:#?}");
    for error in &errors {
        assert_eq!(
            error.step.as_deref(),
            Some(kotone_core::upgrade::notes::STEP_GAME_LIBRARY)
        );
        assert!(error.error.as_deref().is_some_and(|e| !e.is_empty()));
        assert!(error.what.contains("下次启动再试"), "{}", error.what);
    }
    // 其余照跑：设置升级了、备份了、呼叫键照旧、F7 搬到了插件实例
    assert!(booted.backup.is_some());
    assert_eq!(
        booted.settings().config_version,
        kotone_core::upgrade::CONFIG_VERSION
    );
    assert_eq!(booted.settings().call_hotkey(), "Ctrl+Backquote");
    assert!(booted.bindings().iter().any(|b| b["key"] == "F7"
        && b["automation"] == format!("{}.shout-enemy-flash", kotone_plugin_lol::ID)));
    assert!(booted.library.get("hotkey-p1").is_some());
    booted.close();
    // 再启动：还是搬不进去，同一句不再记
    let again = boot(home.path(), &secrets);
    again.close();
    assert_eq!(kotone_core::upgrade::notes::read(home.path()), recorded);
    // 一步崩了
    assert_eq!(
        startup::guarded(home.path(), startup::STEP_PERMISSIONS, || -> u8 {
            panic!("权限表坏了")
        }),
        None
    );
    let last = kotone_core::upgrade::notes::read(home.path())
        .pop()
        .unwrap();
    assert_eq!(last.kind, Some(Kind::Error));
    assert_eq!(last.step.as_deref(), Some(startup::STEP_PERMISSIONS));
    assert_eq!(last.error.as_deref(), Some("权限表坏了"));
}

/// 第 4 步 10b 审查：“变了什么”的每一句在写它的地方就带着哪一类（`kind`），不再照说法猜（`kind_of` 只给以前写的、没有 `kind` 的
/// 旧条目补）。所有插件和本体的升级说明常量逐句对上它该有的那一类——走写它的那条路（插件的 `plan`、外壳的通用搬法），不是只看常量
/// 旁边写的那一类。以前猜错的三句：CS2 的“写入游戏的配置文件”照旧关着（照搬）、同传的“同传翻好一句”不会再有（变化：重做了，
/// 改用新事件）、热键“照旧能按；确认去掉了”（变化，`kotone_script` 的 `hotkey_upgrade_notes_carry_their_kind` 锁着）。
#[test]
fn every_upgrade_note_constant_carries_its_kind() {
    use kotone_plugin::upgrade_note::Kind as PluginKind;
    let from = crate::startup::upgrade::from_plugin;
    let mut checked: Vec<(Said, Kind)> = Vec::new();
    // 推送关过的那一笔（六个插件的 `PUSH_OFF_NOTES`）：外壳的通用搬法记，都是恢复默认（开关去掉了，成了自带的自动化、默认开）
    for table in [
        kotone_plugin_lol::upgrade::PUSH_OFF_NOTES,
        crate::plugins::cs2::upgrade::PUSH_OFF_NOTES,
        crate::plugins::genshin::upgrade::PUSH_OFF_NOTES,
        kotone_plugin_music::upgrade::PUSH_OFF_NOTES,
        kotone_plugin_interpreter::upgrade::PUSH_OFF_NOTES,
        kotone_plugin_game_voice::upgrade::PUSH_OFF_NOTES,
    ] {
        let mut pushes: std::collections::BTreeMap<String, bool> = table
            .iter()
            .map(|(id, _)| (id.to_string(), false))
            .collect();
        let dropped = crate::plugins::old_data::drop_old_pushes(&mut pushes, table);
        assert_eq!(dropped.notes.len(), table.len());
        for (said, (_, note)) in dropped.notes.into_iter().zip(table) {
            assert_eq!(said, *note);
            checked.push((said, Kind::Reset));
        }
    }
    // CS2：关过的“写入游戏的配置文件”照旧关着——照搬
    let mut version = 0;
    let mut stored = serde_json::Map::new();
    stored.insert(
        crate::plugins::cs2::upgrade::OLD_WRITE_CFG.into(),
        json!(false),
    );
    let plan = crate::plugins::cs2::upgrade::plan(&mut version, &mut stored);
    assert_eq!(
        plan.notes,
        [crate::plugins::cs2::upgrade::write_cfg_off_note()]
    );
    checked.extend(plan.notes.into_iter().map(|n| (from(n), Kind::Carried)));
    // 同传：“同传翻好一句”不会再有——变化（重做了，要每句做点什么改用“同传听到一句”）
    let gone = super::gone_event_notes(&[("每句提醒".into(), vec!["interpreter.line".into()])]);
    assert_eq!(gone.len(), 1);
    assert!(gone[0].contains(kotone_plugin_interpreter::upgrade::RETIRED_EVENT_NOTE));
    checked.extend(gone.into_iter().map(|n| (n, Kind::Changed)));
    // 游戏中心的事件不会再有——恢复默认（去掉了的）
    let gone = super::gone_event_notes(&[("开局".into(), vec!["game.phase".into()])]);
    checked.extend(gone.into_iter().map(|n| (n, Kind::Reset)));
    // 英雄联盟：操作客户端的设置照旧——照搬
    let mut stored = serde_json::Map::new();
    stored.insert(
        kotone_plugin_lol::upgrade::CONTROL_KEYS[0].into(),
        json!(true),
    );
    let plan = kotone_plugin_lol::upgrade::plan(0, &stored);
    assert_eq!(plan.notes, [kotone_plugin_lol::upgrade::CONTROL_KEPT_NOTE]);
    checked.extend(plan.notes.into_iter().map(|n| (from(n), Kind::Carried)));
    // 英雄联盟一键喊话搬键的几句
    {
        use kotone_plugin_lol::upgrade::shout_notes as s;
        assert_eq!(s::NO_AUTOMATION_INPUT_KIND, PluginKind::Changed);
        for (said, kind) in [
            (s::moved("对面闪现", "F1"), Kind::Carried),
            (
                kotone_plugin::upgrade_note::Said::new(
                    s::NO_AUTOMATION_INPUT_KIND,
                    s::NO_AUTOMATION_INPUT,
                ),
                Kind::Changed,
            ),
            (s::run_refused("automation.run", "每次问"), Kind::Changed),
            (s::turned_off("lol.shout", true, "“甲”"), Kind::Changed),
            (s::not_moved("热键表刚被改过"), Kind::Error),
        ] {
            checked.push((from(said), kind));
        }
    }
    // 语音输入搬记录、搬键的几句
    {
        use kotone_plugin_voice_input::upgrade::notes as v;
        assert_eq!(v::KEYS_CONFIRMED_KIND, PluginKind::Carried);
        for (said, kind) in [
            (v::records_copied(3, "D:/旧"), Kind::Carried),
            (v::records_not_copied("D:/旧", "拒绝访问"), Kind::Error),
            (
                kotone_plugin::upgrade_note::Said::new(v::KEYS_CONFIRMED_KIND, v::KEYS_CONFIRMED),
                Kind::Carried,
            ),
            (
                v::keys_need_confirming("不是 Kotone 自带的插件"),
                Kind::Changed,
            ),
            (v::field_dropped("F2", "label", &json!("太长")), Kind::Reset),
            (v::mode_kept("一直听", "按住说话"), Kind::Changed),
            (v::mode_not_written("录音笔", "没有这条"), Kind::Error),
            (
                v::key_refused("切换频道", "Shift+CapsLock", "冲突"),
                Kind::Error,
            ),
            (v::not_moved(v::CHANGED_ELSEWHERE), Kind::Error),
        ] {
            checked.push((from(said), kind));
        }
    }
    // 本体：对局复盘、自动卡片关过的——恢复默认；热键绑了删掉的工具——恢复默认（去掉了的）
    let raw = json!({"agent": {"matchRecap": false, "autoCards": {"enabled": false}}});
    checked.push((
        kotone_core::upgrade::match_recap_note(&raw)
            .unwrap()
            .unwrap(),
        Kind::Reset,
    ));
    checked.push((
        kotone_core::upgrade::auto_cards_note(&raw)
            .unwrap()
            .unwrap(),
        Kind::Reset,
    ));
    for said in
        kotone_core::upgrade::removed_tool_hotkey_notes(&[kotone_core::hotkey_bindings::Binding(
            json!({"key": "F5", "tool": "game.focus"}),
        )])
    {
        checked.push((said, Kind::Reset));
    }
    let mut choices = kotone_core::output::method::MethodChoices::new();
    choices.insert(
        "lol".into(),
        [(
            kotone_core::output::method::GAME_CHAT_SEND.to_string(),
            "keys".to_string(),
        )]
        .into(),
    );
    choices.insert(
        "cs2".into(),
        [(
            kotone_core::output::method::GAME_CHAT_SEND.to_string(),
            "console".to_string(),
        )]
        .into(),
    );
    let retired = kotone_core::output::method::retire_builtin_chat_methods(&mut choices, |g| {
        format!("game-library/keys:{g}")
    });
    assert_eq!(retired.len(), 2);
    for said in retired {
        let kind = if said.contains("控制台通道") {
            Kind::Reset
        } else {
            Kind::Changed
        };
        checked.push((said, kind));
    }
    // 记进 `upgrade-notes.json` 的就是写它的地方说的那一类（不再照说法猜）
    let home = tempfile::tempdir().unwrap();
    let saids: Vec<Said> = checked.iter().map(|(s, _)| s.clone()).collect();
    kotone_core::upgrade::notes::remember(home.path(), startup::STEP_SETTINGS, &saids);
    let recorded = kotone_core::upgrade::notes::read(home.path());
    assert_eq!(recorded.len(), checked.len());
    for (note, (said, kind)) in recorded.iter().zip(&checked) {
        assert_eq!(said.kind, *kind, "{}", said.what);
        assert_eq!(note.kind, Some(*kind), "{}", note.what);
    }
}

/// 第 4 步 10c：玩家自己写的自动化里用 `settings.update` 写旧路径（挪走的输出项、插件以前的推送开关）的，升级不改写程序，
/// 自动化那一步各记一笔“别的变化”，写明哪条、该改成什么；运行时照样被拒（同一个旧路径）。只记一次，写新路径的不记。
#[test]
fn automations_writing_old_setting_paths_are_noted_not_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("automations.json");
    let source = "tool('settings.update', {patch = {assistant = {danmakuFontSize = 24}, plugins = {lol = {pushes = {x = false}}}}})";
    write_json(
        &path,
        &json!({"version": 1, "nextId": 3, "automations": [
            {"id": "auto-1", "name": "调字号", "params": [],
             "action": {"kind": "program", "source": source},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1},
            {"id": "auto-2", "name": "新写法", "params": [],
             "action": {"kind": "program", "source": "tool('settings.update', {patch = {output = {danmaku = {fontSize = 24}}}})"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1}
        ]}),
    );
    let library = kotone_script::library::AutomationLibrary::open(path.clone()).unwrap();
    let notes = super::upgrade_library(&library, &[]);
    let stale: Vec<&Said> = notes
        .iter()
        .filter(|n| n.contains("0.2.0 不认了"))
        .collect();
    assert_eq!(stale.len(), 1, "{notes:?}");
    assert_eq!(stale[0].kind, Kind::Changed);
    assert!(stale[0].contains("自动化「调字号」"), "{}", stale[0]);
    assert!(
        stale[0].contains("assistant.danmakuFontSize 改成 output.danmaku.fontSize"),
        "{}",
        stale[0]
    );
    assert!(stale[0].contains("plugins.<插件>.pushes"), "{}", stale[0]);
    assert!(!notes.iter().any(|n| n.contains("新写法")), "{notes:?}");
    assert_eq!(
        library.get("auto-1").unwrap().action.source(),
        source,
        "程序不改写"
    );
    // 运行时照样拒的是同一个旧路径
    let patch = json!({"assistant": {"danmakuFontSize": 24}});
    assert!(kotone_core::upgrade::stale_setting_in_patch(&patch)
        .unwrap()
        .starts_with("assistant.danmakuFontSize"));
    drop(library);
    let again = kotone_script::library::AutomationLibrary::open(path).unwrap();
    assert!(super::upgrade_library(&again, &[]).is_empty(), "只记一次");
}
