//! ADR 072 整体验收（第 4 步第 10 期）：拿 0.1.13 / rc.17 的数据（`tests/fixtures/config-*.json`、`tests/fixtures/profiles-0.1.13/`
//! 和测试里摆好的 `automations.json`、`profiles/`）在隔离的 `KOTONE_HOME`（临时目录）里照 `lib.rs` 启动的顺序把整条升级链走一遍：
//!
//! 1. 读配置 → `kotone_core::upgrade::upgrade_on_start` + [`crate::startup::upgrade_settings`]；
//! 2. 游戏库从旧的游戏配置搬（`plugins::game_library::library::init`：`import_old_profiles`、`import_old_chat`）；
//! 3. 她的游戏记忆（`companion::game_notes::upgrade`）；
//! 4. 自动化库打开（旧函数名改写）→ 以前内置的处理一次（`retire_builtins`）→ 改了名的事件（`rename_retired_events`）；
//! 5. 插件桥的宿主：带的自动化记成实例 → 内置插件登记的钩子（语音输入搬键、英雄联盟搬喊话键，`plugins::host::builtin::after_instances`）；
//! 6. 热键只剩两种（`foundation::hotkey_bind::upgrade_on_start`）。
//!
//! **哪些和启动共用代码、哪些是测试自己排的**：
//! - 和启动是同一个函数的只有第 1 步：`lib.rs` 的 setup 和这里都调 [`crate::startup::upgrade_settings`]（凭据库换成内存里的）。
//! - 第 2–6 步是测试照 `lib.rs` 的先后自己排的：每一步调的是启动时那个函数里面真正干活的那一层（`Library::import_old_*`、
//!   `game_notes::import_old_notes`、`kotone_script::upgrade::retire_builtin` / `retire_notes`、`automation::upgrade_library`、
//!   `bundled::refresh_keyed`、`voice_input::move_old_hotkeys_in`、`lol::move_shout_hotkeys_in`、`kotone_script::upgrade::two_kinds_of_hotkeys`），
//!   启动时外面那一层要 `AppHandle` 的事（记日志、写 `upgrade-notes.json`、语音输入搬过来键的附带自动化记成确认过、重新登记热键、
//!   给新实例绑默认键、自动化库没收的热键换回原来的）不在这里。
//! - **真实启动时第 5、6 步是并发的**：`plugins::host::init` 起宿主以后，插件实例的刷新（连同钩子）由
//!   `automation::bundled::refresh_soon` 放到单独的线程里跑，`lib.rs` 不等它、接着就调 `hotkey_bind::upgrade_on_start`；这里只走
//!   其中一种先后（先刷新实例、跑完钩子，再跑第 6 步），另一种先后没有覆盖到。下一期把这几步抽进 `startup::`，让 `lib.rs` 和
//!   这里共用同一份代码。
//!
//! 不起窗口、不登记热键、不碰玩家的目录和凭据库，不发任何输入：游戏聊天、识别都是假的（语音输入的 [`vt::TalkHost`]、
//! 英雄联盟一键喊话测试的 [`shout::ShoutHost`]）。
//!
//! **ADR 072 写了、这条链里还没有的**（第 10 期报告里列着，没改实现）：`configVersion` / `upgrade::to_0_2`、升级前的备份
//! `backup-before-0.2/`、“0.2.0 变了什么”那一页、“其余 config 字段恢复默认”、`assistant.route = agent` 丢掉。所以“备份文件夹里有
//! 升级前的文件”这一条没有测试；“再启动一次不会再跑升级”查的是每一步自己记着的“搬过了”（没有统一的版本号）。

use std::path::Path;
use std::sync::{Arc, RwLock};

use kotone_ai::secrets::MemorySecretStore;
use kotone_core::connection::SecretStore;
use kotone_core::hotkey_custom::CustomState;
use kotone_core::listen_once::{Heard, Until};
use kotone_core::permissions::Table;
use kotone_core::settings::{Settings, SettingsRepository};
use kotone_plugin::host::PluginHost;
use kotone_plugin_game_library::library::Library;
use kotone_script::library::AutomationLibrary;
use kotone_script::Outcome;
use serde_json::{json, Value};

use super::bundled::DefaultKey;
use super::lol_shout_tests as shout;
use super::voice_input_tests as vt;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

/// 启动一次以后的样子。
struct Booted {
    repo: SettingsRepository,
    library: AutomationLibrary,
    host: Arc<PluginHost>,
    games: Library,
    /// 这一次给“0.2.0 变了什么”的几笔（启动时各步记进 `upgrade-notes.json` 的，按先后）。
    notes: Vec<String>,
    /// 新建的实例还要绑的新装默认键（`bundled::bind_default_keys`）。
    default_keys: Vec<DefaultKey>,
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

    fn close(self) {
        tauri::async_runtime::block_on(self.host.shutdown());
    }
}

/// 照 `lib.rs` 的顺序启动一次（见模块说明）。`secrets`：凭据库（内存里的，几次启动用同一个）。
fn boot(home: &Path, secrets: &dyn SecretStore) -> Booted {
    // 1. 读配置、设置升级（改了只存一次）
    let path = home.join("config.json");
    let loaded = kotone_core::settings::load_from_with_diagnostic(&path);
    assert_eq!(loaded.warning, None, "夹具读得懂");
    let mut settings = loaded.settings;
    let mut notes = kotone_core::upgrade::upgrade_on_start(&path, &mut settings, |s| {
        crate::startup::upgrade_settings(s, home, secrets)
    })
    .unwrap();
    let repo = SettingsRepository::new_at(Arc::new(RwLock::new(settings)), path);
    // 2. 游戏库（数据目录照宿主的规矩：`<home>/plugins/<id>/data`）
    let profiles = home.join("profiles");
    let games = Library::open(
        home.join("plugins")
            .join(kotone_plugin_game_library::ID)
            .join("data"),
    );
    notes.extend(
        games
            .import_old_profiles(&profiles)
            .unwrap()
            .unwrap_or_default(),
    );
    notes.extend(
        games
            .import_old_chat(&profiles)
            .unwrap()
            .unwrap_or_default(),
    );
    // 3. 她的游戏记忆（启动时以前自带的说明给的是 None，和 `game_notes::upgrade` 一样）
    notes.extend(crate::companion::game_notes::import_old_notes(
        &profiles,
        &home.join("agent").join("workspace"),
        |_| None,
    ));
    // 4. 自动化库
    let library = AutomationLibrary::open(home.join("automations.json")).unwrap();
    notes.extend(retire_builtins(&library, &repo.snapshot()));
    notes.extend(super::upgrade_library(
        &library,
        &repo.snapshot().hotkeys.bindings,
    ));
    // 5. 插件桥的宿主：实例、钩子
    let host = Arc::new(vt::host(home));
    let (_, keys) = super::bundled::refresh_keyed(
        Some(host.as_ref()),
        &library,
        &|| repo.snapshot(),
        &|s: &Settings| super::bundled::tests::events(&host, s),
        &|| {},
    )
    .unwrap();
    let conflict = |before: &Settings, after: &Settings| {
        crate::foundation::hotkey_table_cmd::new_conflict(before, after, &[])
    };
    let voice =
        crate::plugins::voice_input::move_old_hotkeys_in(&repo, &library, &conflict, &|| {});
    notes.extend(voice.notes);
    let shouts = crate::plugins::lol::move_shout_hotkeys_in(&repo, &library, &Table::default());
    notes.extend(shouts.notes);
    let default_keys = super::bundled::except(keys, &voice.no_default);
    // 6. 热键只剩两种
    notes.extend(two_kinds_of_hotkeys(&repo, &library));
    // 搬完的热键表过得了设置页保存的那道检查
    repo.snapshot().hotkeys.validate_custom().unwrap();
    Booted {
        repo,
        library,
        host,
        games,
        notes,
        default_keys,
    }
}

/// `automation::retire_builtins` 那一段（宿主还没起来：从内置插件表编进来的清单读）。
fn retire_builtins(library: &AutomationLibrary, settings: &Settings) -> Vec<String> {
    let bundles = super::bundled::builtin_bridge_bundles(settings);
    let on_a_hotkey = |id: &str| super::bound_to_a_hotkey(settings, id);
    let plugins: Vec<&str> = bundles.iter().map(|b| b.plugin.as_str()).collect();
    let context = kotone_script::upgrade::RetireContext {
        bundles: &bundles,
        plugins: &plugins,
        on_a_hotkey: &on_a_hotkey,
    };
    library
        .retire_builtins(&|id, before| kotone_script::upgrade::retire_builtin(id, before, &context))
        .unwrap()
        .map(|done| kotone_script::upgrade::retire_notes(&done, &bundles))
        .unwrap_or_default()
}

/// `foundation::hotkey_bind::upgrade_on_start` 那一段（`automation::hotkeys_to_automations` 先存自动化，再存热键表）。
fn two_kinds_of_hotkeys(repo: &SettingsRepository, library: &AutomationLibrary) -> Vec<String> {
    let settings = repo.snapshot();
    let catalog = crate::foundation::hotkey_bind::catalog(&settings);
    let program =
        |tool: &str| crate::foundation::hotkey_bind::program_kind(&settings, &catalog, tool);
    let Some(up) = kotone_script::upgrade::two_kinds_of_hotkeys(
        &settings.hotkeys,
        &program,
        &|id| library.get(id).is_some(),
        1,
    ) else {
        return Vec::new();
    };
    library.adopt_upgraded(up.automations).unwrap();
    repo.update(|next| {
        next.hotkeys.bindings = up.bindings.clone();
        next.sync_hotkey_mirrors();
        Ok(())
    })
    .unwrap();
    up.notes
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

/// 再启动一次：不再记、不再改任何东西（配置、自动化库、游戏库、她的记忆、插件数据都和上一次启动完一样），新装默认键不再绑。
/// `known`：已知的、第 10 期报告里列着没修的那一处（`config.json` 里的 JSON 指针 → 再启动以后多出来的值）：照现在的样子锁住
/// （修好以后这里会失败，改成 None）。
fn restart_changes_nothing(home: &Path, secrets: &dyn SecretStore, known: Option<(&str, Value)>) {
    let before = snapshot(home);
    let again = boot(home, secrets);
    assert!(again.notes.is_empty(), "再启动又记了：{:#?}", again.notes);
    assert!(again.default_keys.is_empty(), "{:?}", again.default_keys);
    again.close();
    let mut after = snapshot(home);
    if let Some((pointer, value)) = known {
        let (_, bytes) = after
            .iter_mut()
            .find(|(name, _)| name == "config.json")
            .unwrap();
        let mut config: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(
            config.pointer(pointer),
            Some(&value),
            "已知的那一处（{pointer}）"
        );
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        config
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        let (_, old) = before
            .iter()
            .find(|(name, _)| name == "config.json")
            .unwrap();
        let old: Value = serde_json::from_slice(old).unwrap();
        assert_eq!(config, old, "config.json 除了已知的那一处不变");
        *bytes = before
            .iter()
            .find(|(name, _)| name == "config.json")
            .unwrap()
            .1
            .clone();
    }
    let names = |files: &[(String, Vec<u8>)]| files.iter().map(|f| f.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&after), names(&before), "再启动多出 / 少了文件");
    for ((name, old), (_, new)) in before.iter().zip(&after) {
        assert!(
            old == new,
            "再启动改了 {name}：
{}
→
{}",
            String::from_utf8_lossy(old),
            String::from_utf8_lossy(new)
        );
    }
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
    let program = Arc::new(vt::TalkHost::new(
        booted.host.clone(),
        &talk,
        vec![Heard::said(said, 1500)],
    ));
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
    let booted = boot(home.path(), &secrets);
    let settings = booted.settings();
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
    // 0.1.13 启动时自己写出的游戏配置（英雄联盟、通用，没改过）：游戏库那一步跑过了（记着“搬过了”），没改过的不记、不多出游戏，
    // 英雄联盟的聊天键照游戏库自带的；没有陪玩说明，她的游戏记忆不多东西
    assert_eq!(
        booted
            .games
            .import_old_profiles(&home.path().join("profiles"))
            .unwrap(),
        None,
        "搬过了"
    );
    assert_eq!(
        booted
            .games
            .import_old_chat(&home.path().join("profiles"))
            .unwrap(),
        None,
        "搬过了"
    );
    assert_eq!(
        booted.notes.len(),
        2,
        "只有说话键、频道切换两笔：{:#?}",
        booted.notes
    );
    let lol = booted.games.chat(kotone_plugin_lol::ID).unwrap();
    assert_eq!(
        lol.keys,
        kotone_plugin_game_library::chat::builtin_keys(kotone_plugin_lol::ID).unwrap()
    );
    assert!(!home
        .path()
        .join("agent")
        .join("workspace")
        .join("memory")
        .join("games")
        .exists());
    // 按住 CapsLock 说一句：没有 Key，只过屏蔽词，发进游戏聊天（假的），识别记录记“发了”
    let program = hold_and_say(
        &booted,
        talk[0].get("args").cloned().unwrap_or(json!({})),
        "傻逼别送了",
    );
    assert_eq!(program.did()[0], vt::Did::Listen(Until::Release, true));
    assert_eq!(program.chats(), ["**别送了"]);
    assert_eq!(program.records()[0]["outcome"], "sent");
    booted.close();
    // 已知没修（第 10 期报告）：0.1.13 的配置里没有英雄联盟那一项，第一次启动搬喊话键时建了 `plugins.lol`（记“看过了”）却没写
    // `settingsVersion`，第二次启动“英雄联盟搬上插件桥”那一步把它当第 0 版再迁一次，写上 1（不记“变了什么”，设置内容不变）
    restart_changes_nothing(
        home.path(),
        &secrets,
        Some((
            &format!("/plugins/{}/settingsVersion", kotone_plugin_lol::ID),
            json!(kotone_plugin_lol::upgrade::SETTINGS_VERSION),
        )),
    );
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
/// 自己加的游戏。英雄联盟那份旧游戏配置里自带的陪玩说明（第 10 期报告的 bug）这里换成了玩家写的，修的那一期再加一份原样的。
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
    let booted = boot(home.path(), &secrets);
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
    // 英雄联盟的聊天键：“所有人”频道的 Shift+Y（游戏库代管，见上）
    let lol = booted.games.chat(kotone_plugin_lol::ID).unwrap();
    assert_eq!(lol.keys.channels[1].open.as_deref(), Some("Shift+Y"));
    // 自己加的游戏进了游戏库，聊天键、热词跟着
    assert_eq!(booted.games.get("p1").unwrap().name, "星穹铁道");
    assert_eq!(booted.games.chat("p1").unwrap().hotwords, ["开拓者"]);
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
    booted.close();
    restart_changes_nothing(home.path(), &secrets, None);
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
    let secrets = MemorySecretStore::default();
    let booted = boot(home.path(), &secrets);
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
            kotone_plugin_genshin::ID,
            kotone_plugin_genshin::upgrade::PUSH_OFF_NOTES,
        ),
        (
            kotone_plugin_cs2::ID,
            kotone_plugin_cs2::upgrade::PUSH_OFF_NOTES,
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
    for note in expected.iter().copied().chain([auto_cards.as_str()]) {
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
    booted.close();
    restart_changes_nothing(home.path(), &secrets, None);
}
