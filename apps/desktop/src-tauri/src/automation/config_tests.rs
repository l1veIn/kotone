//! ADR 073 第 3 期的验收（Rust 这一半；设置页的“查找设置”在 `e2e/config-search.spec.ts`；放在自动化这一块：地基不碰脚本引擎）：插件的设置、插件带的自动化的参数进了
//! 配置目录，`config.search` / `config.set` / `config.diff` / `config.revert` 覆盖它们，存走各自原来的路。
//!
//! 和桌面端用的是同一套拼法（[`config_cmd::catalog_of`]、[`config_cmd::snapshot_of`]）和同一条存法（插件的设置 [`config_cmd::save_plugin_settings`]
//! = 插件页「设置」表单那一条 `PluginHost::save_settings`；自动化的参数 = 「自动化」页那一条 `AutomationLibrary::set_instance`）；
//! 地基的设置存进一份设置仓库（桌面端是设置页的保存事务，要整个应用，这里不起）。插件宿主是真的（`hello` 进程内装上、起来），
//! 凭据库是假的（内存里，不碰真实的 Keyring）。
//!
//! `plugin.lol.*` 是真的英雄联盟（第 4 步 8d-2b 搬上插件桥：0.2 清单只有一项设置“三选一时看画面”，`plugin.lol.watch_augments`；
//! 在宿主里装上、不启动，它的设置照清单进目录，存走同一条路）。**替身，写明**：英雄联盟没有文字设置、没有 `secret`，这两种由
//! `hello` 的设置代替（`plugin.hello.*`）。`automation.lol.*` 是真的：第 4 步 8b-1 起英雄联盟自带“出装提醒”（`enemy-item`，以前的
//! 推送“出成装了”，`scope`、`whose`、`delivery` 三个参数，默认照以前的推送：每件成装、双方都报），照启动时那样读进来（8d-2b 以前从
//! 旧插件表读，8d-2b 起从插件桥的宿主读；8b-1 以前这里挂的是
//! ADR 067 原文那条替身，默认只报关键装备、只报对面；换成真的以后，测试里改成“非默认值”的那几处跟着换成另一个值，改的意思不变）。
//! 只剩一条 11 个参数的替身（`lol.many`，英雄联盟没有那么多参数的自动化），触发是本体自己的通用事件 `game.match_started`（本体
//! 源码里不写插件登记的事件名，边界测试 `kotone-plugin-api/tests/event_boundaries.rs`；这些测试只查、改、撤销参数，从不触发它）。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use kotone_core::bus::Bus;
use kotone_core::catalog::{Author, Caller};
use kotone_core::config::history::History;
use kotone_core::config::ops::{self, RevertTarget, SetChange, Store};
use kotone_core::config::registry::Registry;
use kotone_core::output::recent::report;
use kotone_core::output::{OutputKind, OutputStatus, SharedOutputs};
use kotone_core::settings::{Settings, SettingsRepository};
use kotone_plugin::host::settings::{SettingsChange, StoredSettings};
use kotone_plugin::host::{HostConfig, Launch, PluginHost, Services, Status};
use kotone_plugin::Manifest;
use kotone_script::bundled::PluginBundle;
use kotone_script::library::AutomationLibrary;
use serde_json::{json, Map, Value};

use crate::automation::bundled::tests::{events, hello_dir};
use crate::foundation::config_cmd;

const TONE: &str = "plugin.hello.tone";
const GREETING: &str = "plugin.hello.greeting";
const TOKEN: &str = "plugin.hello.token";
/// 英雄联盟真的那一项设置（8d-2b 起，0.2 清单的 `[settings.fields]`）。
const WATCH: &str = "plugin.lol.watch_augments";
const ENEMY_ITEM: &str = "lol.enemy-item";
const SCOPE: &str = "automation.lol.enemy-item.scope";
const WHOSE: &str = "automation.lol.enemy-item.whose";
const MERGE: &str = "kotone.output.speech.merge_window_ms";
const SECRET: &str = "s3cret-口令-7373";

/// 一个有 11 个参数的替身（比 `config.set` 一次 10 项的上限多一个）：`automation.set_params` 以前一次改几个都行，薄封装对外不变。
fn many_params_file() -> String {
    let mut text = String::from(
        r#"--[[kotone
id = "many"
name = "很多参数"
description = "替身：十一个开关。"
on = { event = ["game.match_started"], game = "lol" }
default_enabled = false
"#,
    );
    for i in 1..=11 {
        text.push_str(&format!(
            r#"[[params]]
id = "p{i:02}"
type = "enum"
label = "开关 {i}"
description = "替身的第 {i} 个开关"
options = ["a", "b"]
default = "a"
"#
        ));
    }
    text.push_str("]]\nreturn\n");
    text
}

/// 外壳那样给插件宿主的服务：插件的设置存进设置仓库（`plugins.<id>.settings`），凭据在内存里。
struct Shell {
    repo: SettingsRepository,
    secrets: Mutex<BTreeMap<String, String>>,
}

impl Services for Shell {
    fn secret_get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.secrets.lock().unwrap().get(key).cloned())
    }

    fn secret_set(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        let mut secrets = self.secrets.lock().unwrap();
        match value {
            Some(value) => secrets.insert(key.to_string(), value.to_string()),
            None => secrets.remove(key),
        };
        Ok(())
    }

    fn plugin_settings(&self, plugin: &str) -> StoredSettings {
        self.repo
            .snapshot()
            .plugins
            .get(plugin)
            .map(|p| StoredSettings {
                version: p.settings_version,
                values: p.settings.clone(),
            })
            .unwrap_or_default()
    }

    fn save_plugin_settings(&self, plugin: &str, stored: &StoredSettings) -> Result<(), String> {
        self.repo
            .update(|next| {
                let entry = next.plugins.entry(plugin.to_string()).or_default();
                entry.settings = stored.values.clone();
                entry.settings_version = stored.version;
                Ok(())
            })
            .map(|_| ())
    }
}

/// 一台“桌面端”：设置仓库、跑着 hello 的插件宿主、装着 hello 和英雄联盟（加替身）带的自动化的自动化库、变更历史。
struct Rig {
    home: tempfile::TempDir,
    shell: Arc<Shell>,
    host: PluginHost,
    library: AutomationLibrary,
    many: bool,
}

impl Rig {
    fn new() -> Self {
        Self::with_many(false)
    }

    /// `many`：英雄联盟旁边再挂一条 11 个参数的替身（`lol.many`，[`many_params_file`]）。
    fn with_many(many: bool) -> Self {
        let home = tempfile::tempdir().unwrap();
        let shell = Arc::new(Shell {
            repo: SettingsRepository::new_at(
                Arc::new(RwLock::new(Settings::default())),
                home.path().join("config.json"),
            ),
            secrets: Mutex::default(),
        });
        let host = PluginHost::with_runtime(
            HostConfig::new(home.path(), "0.2.0-test"),
            shell.clone(),
            Arc::new(Bus::default()),
            tauri::async_runtime::handle().inner().clone(),
        );
        let manifest =
            Manifest::from_toml(&std::fs::read_to_string(hello_dir().join("plugin.toml")).unwrap())
                .unwrap();
        host.add(manifest, Launch::in_process(hello::server))
            .unwrap();
        host.set_folder("hello", hello_dir());
        tauri::async_runtime::block_on(async {
            let _games = host.start(Vec::new).await;
        });
        let start = Instant::now();
        while host.status("hello").unwrap().status != Status::Running {
            assert!(start.elapsed() < Duration::from_secs(30), "hello 起不来");
            std::thread::sleep(Duration::from_millis(20));
        }
        // 真的英雄联盟（8d-2b 起走插件桥）：清单和自带的自动化照启动时那样装上；起来以后才加，不启动（不碰真的客户端）
        let (lol, launch) = crate::plugins::host::builtin::launches()
            .into_iter()
            .find(|(m, _)| m.id == kotone_plugin_lol::ID)
            .unwrap();
        host.add(lol, launch).unwrap();
        for (id, files) in crate::plugins::host::builtin::automations() {
            if id == kotone_plugin_lol::ID {
                host.embed_automations(&id, files).unwrap();
            }
        }
        let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
        let rig = Self {
            home,
            shell,
            host,
            library,
            many,
        };
        rig.sync();
        rig
    }

    /// 插件带的自动化交给自动化库（外壳的 `refresh_bundles`）：hello 的 + 英雄联盟的（有“出装提醒”；8d-2b 起都在宿主里）
    /// +（`many` 时）11 个参数的替身。
    fn sync(&self) {
        let settings = self.shell.repo.snapshot();
        let events = events(&self.host, &settings);
        let mut bundles = crate::automation::bundled::bundles_with(
            &self.host,
            &settings,
            &events,
            &kotone_core::permissions::Table::default(),
        );
        let lol: &mut PluginBundle = bundles.iter_mut().find(|b| b.plugin == "lol").unwrap();
        // 第 4 步 8b-2：卡片那五条推送也成了自带的自动化（ADR 068“推送怎么拆”），八条变十三条；8b-3：四条一键喊话也是，十七条
        assert_eq!(
            lol.automations.len(),
            17,
            "英雄联盟现在带的十七条都读进来了"
        );
        let enemy_item = lol
            .automations
            .iter()
            .find(|a| a.id == "enemy-item")
            .expect("真的“出装提醒”");
        let ids: Vec<&str> = enemy_item.params.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            ids,
            [
                "automation.lol.enemy-item.scope",
                "automation.lol.enemy-item.whose",
                "automation.lol.enemy-item.delivery"
            ]
        );
        if self.many {
            lol.automations.push(
                kotone_script::bundled::parse("lol", "many", &many_params_file(), false).unwrap(),
            );
        }
        self.library.set_bundles(bundles).unwrap();
    }

    /// 这一刻的整份目录（桌面端 `config_cmd::catalog` 的拼法）。
    fn catalog(&self) -> Registry {
        config_cmd::catalog_of(Some(&self.host), self.library.config_entries())
    }

    fn history(&self) -> History {
        History::at(self.home.path().join("config-history.jsonl"))
            .with_registry(Arc::new(self.catalog()))
    }

    fn plugin_values(&self) -> Map<String, Value> {
        self.shell
            .repo
            .snapshot()
            .plugins
            .get("hello")
            .map(|p| p.settings.clone())
            .unwrap_or_default()
    }

    /// 实例下一次跑拿到的参数（热更新：库里现在的样子，运行时按它补缺省值）。
    fn args_of(&self, id: &str) -> Map<String, Value> {
        let automation = self.library.get(id).unwrap();
        kotone_script::library::validate_args(&automation.params, &Map::new()).unwrap()
    }

    /// 等 hello 把收到的“设置改了”记进状态，读到的语气是 `tone`。
    fn plugin_saw_tone(&self, tone: &str) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let seen = self
                .host
                .state_of("hello")
                .and_then(|s| s.get("settings").cloned());
            if seen.as_ref().is_some_and(|s| s["tone"] == tone) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn shutdown(self) {
        tauri::async_runtime::block_on(self.host.shutdown());
    }
}

/// 桌面端的存法（`config_cmd::Desktop`）换成这一台：地基的进设置仓库，插件的设置、自动化的参数走同样的两条路。
impl Store for Rig {
    fn settings(&self) -> Value {
        config_cmd::snapshot_of(
            &self.shell.repo.snapshot(),
            Some(&self.host),
            self.library.changed_params(),
        )
    }

    fn preview(&self, patch: &Value) -> Result<Value, String> {
        self.shell.repo.preview(patch)
    }

    fn apply(&self, patch: &Value, expect: &[(String, Value)]) -> Result<Value, String> {
        self.shell.repo.apply(patch, expect)
    }

    fn apply_plugin(&self, plugin: &str, values: &Map<String, Value>) -> Result<(), String> {
        config_cmd::save_plugin_settings(&self.host, plugin, values)
    }

    fn restore_plugin(&self, plugin: &str, values: &Map<String, Value>) -> Result<(), String> {
        config_cmd::restore_plugin_settings(&self.host, plugin, values)
    }

    fn apply_params(&self, automation: &str, params: &Map<String, Value>) -> Result<(), String> {
        self.library
            .set_instance(automation, None, Some(params))
            .map(|_| ())
    }
}

fn keys(fields: &[Value]) -> Vec<&str> {
    fields.iter().map(|f| f["key"].as_str().unwrap()).collect()
}

/// ADR 073“怎么验收”端到端完整版：最近 5 分钟 5 条 `lol.enemy-item` 提醒 → `output.recent` 5 条带来源 → `config.search` 同时
/// 命中 `kotone.output.speech.*`、`plugin.<id>.*`（hello 代替英雄联盟）、`automation.lol.*` → `config.set` 改两项（插件的一项、
/// 自动化的一项）→ 插件收到 `settings_changed`、实例下一次跑就用新的参数 → `config.diff` 只显示这两项 → `config.revert` 以后完全
/// 恢复（插件的设置、实例的参数都不再存，插件又收到一次）。
#[test]
fn pushes_too_often_end_to_end_with_plugins_and_automations() {
    let rig = Rig::new();
    let before = rig.settings();
    let registry = rig.catalog();
    let history = rig.history();

    // 1. 最近 5 分钟 enemy-item 说了 5 句
    let enemy_item = Caller::automation(ENEMY_ITEM, Author::Plugin { id: "lol".into() });
    let outputs = SharedOutputs::default();
    let now = Instant::now();
    for i in 0..5 {
        outputs.record(
            now,
            OutputKind::Say,
            enemy_item.clone(),
            &format!("对面出了第 {} 件成装", i + 1),
            OutputStatus::Delivered,
        );
    }
    let recent = report(&outputs, now, Some(5), Some("automation:lol.enemy-item"));
    let rows = recent["outputs"].as_array().unwrap();
    assert_eq!(rows.len(), 5, "{recent}");
    assert!(rows
        .iter()
        .all(|r| r["from"] == "automation:lol.enemy-item"));

    // 2. 一次查同时命中三个命名空间（“语气”是给 hello 的设置的词：它代替英雄联盟的设置）
    let settings = rig.settings();
    let found = ops::search(&registry, &settings, "合并 推送 装备 语气", None, false);
    let hit = keys(&found.fields);
    assert!(hit.contains(&MERGE), "{hit:?}");
    assert!(hit.contains(&TONE), "{hit:?}");
    assert!(hit.contains(&SCOPE), "{hit:?}");
    let scope = found.fields.iter().find(|f| f["key"] == SCOPE).unwrap();
    assert_eq!(scope["value"], "every");
    assert_eq!(scope["settable"], true);
    assert_eq!(scope["page"], "自动化 → 英雄联盟 → 出装提醒");
    let tone = found.fields.iter().find(|f| f["key"] == TONE).unwrap();
    assert_eq!(tone["page"], "插件 → 你好 → 设置");
    // 真的英雄联盟的那一项（8d-2b 起）
    let watch = ops::search(&registry, &settings, "三选一 看画面", None, false);
    let watch = watch.fields.iter().find(|f| f["key"] == WATCH).unwrap();
    assert_eq!(watch["value"], true);
    assert_eq!(watch["settable"], true);
    assert_eq!(watch["page"], "插件 → 英雄联盟 → 设置");
    assert_eq!(
        ops::search(&registry, &settings, "", Some("automation.lol"), false).total,
        13,
        "英雄联盟带的参数：对面大招好了 3 个、出装提醒 3 个、资源刷新提醒 1 个、对面倒了一片 1 个；8b-2 起加上加载时双方战绩、这局总结、         选英雄时强度和出装的“告诉她”，今日胜负的“几局以上才放”，海斗三选一的“说选第几个”各 1 个"
    );

    // 3. 改两项
    let her = Caller::companion();
    let changed = ops::set(
        &registry,
        &rig,
        &history,
        &her,
        &[
            SetChange {
                key: TONE.into(),
                value: json!("正式"),
            },
            SetChange {
                key: WHOSE.into(),
                value: json!("enemy"),
            },
        ],
        "玩家说只报对面的出装",
    )
    .unwrap();
    let id = changed.change_id.clone().unwrap();
    assert!(changed.summary.contains("语气"), "{}", changed.summary);
    // 存在各自原来的地方：插件的设置在 plugins.hello.settings，参数在自动化库
    assert_eq!(rig.plugin_values()["tone"], "正式");
    assert_eq!(rig.library.changed_params()[ENEMY_ITEM]["whose"], "enemy");
    // 插件收到 settings_changed、读到新值；实例下一次跑就用新的参数
    assert!(rig.plugin_saw_tone("正式"), "hello 没收到设置改了");
    assert_eq!(rig.args_of(ENEMY_ITEM)["whose"], "enemy");
    assert_eq!(rig.args_of(ENEMY_ITEM)["scope"], "every");

    // 4. 偏离默认的只有这两项，带上次谁改的、为什么
    let diffed = ops::diff(&registry, &rig.settings(), &history, None);
    let fields = diffed["fields"].as_array().unwrap();
    assert_eq!(keys(fields), [TONE, WHOSE]);
    assert!(fields
        .iter()
        .all(|f| f["lastChange"]["reason"] == "玩家说只报对面的出装"));

    // 5. 撤销以后完全恢复
    ops::revert(
        &registry,
        &rig,
        &history,
        &Caller::Player,
        &RevertTarget::Change(id),
        None,
    )
    .unwrap();
    // 整份和改之前一样（宿主第一次存 hello 的设置时记下的格式版本 `settingsVersion` 是插件页那条路本来就有的，不是这次改的值）
    let mut after = rig.settings();
    assert_eq!(after["plugins"], json!({"hello": {"settingsVersion": 2}}));
    after["plugins"] = before["plugins"].clone();
    assert_eq!(after, before);
    assert!(rig.plugin_values().is_empty(), "{:?}", rig.plugin_values());
    assert!(rig.library.changed_params().is_empty());
    assert!(rig.plugin_saw_tone("随意"), "撤销以后 hello 没收到");
    assert_eq!(rig.args_of(ENEMY_ITEM)["whose"], "all");
    assert!(
        ops::diff(&registry, &rig.settings(), &history, None)["fields"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(history.read().len(), 4);
    rig.shutdown();
}

/// 插件的 `secret`（hello 的口令，存在假的凭据库里）：查、偏离、变更历史、回执（改别的项的结果）里都只有 `***`、没有明文；不能经
/// `config.set` / `config.revert` 改。
#[test]
fn plugin_secrets_stay_out_of_the_catalog_tools() {
    let rig = Rig::new();
    tauri::async_runtime::block_on(rig.host.save_settings(
        "hello",
        SettingsChange {
            values: Map::new(),
            secrets: BTreeMap::from([("token".to_string(), Some(SECRET.to_string()))]),
        },
    ))
    .unwrap();
    let registry = rig.catalog();
    let history = rig.history();
    let settings = rig.settings();
    let found = ops::search(&registry, &settings, "口令", None, false);
    let token = found.fields.iter().find(|f| f["key"] == TOKEN).unwrap();
    assert_eq!(token["value"], "***");
    assert_eq!(token["modified"], true);
    assert_eq!(token["settable"], false);
    let her = Caller::companion();
    let refused = ops::set(
        &registry,
        &rig,
        &history,
        &her,
        &[SetChange {
            key: TOKEN.into(),
            value: json!("偷偷换掉"),
        }],
        "试试",
    )
    .unwrap_err();
    assert!(refused.contains("秘密"), "{refused}");
    let refused = ops::revert(
        &registry,
        &rig,
        &history,
        &her,
        &RevertTarget::Keys(vec![TOKEN.into()]),
        None,
    )
    .unwrap_err();
    assert!(refused.contains("秘密"), "{refused}");
    assert_eq!(
        rig.shell
            .secrets
            .lock()
            .unwrap()
            .get("plugin:hello:token")
            .map(String::as_str),
        Some(SECRET),
        "凭据没动"
    );
    // 改别的（招呼语）：回执、历史、偏离里都没有明文
    let outcome = ops::set(
        &registry,
        &rig,
        &history,
        &her,
        &[SetChange {
            key: GREETING.into(),
            value: json!("嗨"),
        }],
        "玩家想换个招呼",
    )
    .unwrap();
    let diffed = ops::diff(&registry, &rig.settings(), &history, None);
    let everything = format!(
        "{} {} {} {}",
        serde_json::to_string(&found).unwrap(),
        diffed,
        serde_json::to_string(&outcome).unwrap(),
        std::fs::read_to_string(history.path()).unwrap(),
    );
    assert!(!everything.contains(SECRET), "{everything}");
    assert!(keys(diffed["fields"].as_array().unwrap()).contains(&TOKEN));
    // 历史照目录判：招呼语是普通设置，记了值（撤销要用）
    let last = history.read().pop().unwrap();
    assert_eq!(last.key, GREETING);
    assert!(!last.secret);
    rig.shutdown();
}

/// 目录跟着插件和实例变：卸载插件以后它的设置、它带的自动化的参数都查不到了；`kotone.plugins.*` 里只有开关类，插件的设置只经
/// `plugin.<id>.*` 出现（存了插件的设置也不算 `kotone.plugins.*` 改过）。
#[test]
fn the_catalog_follows_plugins_and_instances() {
    let rig = Rig::new();
    let with = rig.catalog();
    assert!(with.get(TONE).is_some());
    assert!(with.get(WATCH).is_some());
    assert!(with.get("automation.hello.greet-aloud.how").is_some());
    // 存了插件的设置：只有 plugin.hello.tone 算改过
    config_cmd::save_plugin_settings(
        &rig.host,
        "hello",
        json!({"tone": "正式"}).as_object().unwrap(),
    )
    .unwrap();
    let modified = ops::search(&with, &rig.settings(), "", None, true);
    assert_eq!(keys(&modified.fields), [TONE]);
    // 卸载 hello（自动化库里它的实例去掉；宿主里去掉）
    tauri::async_runtime::block_on(rig.host.remove("hello"));
    rig.library.remove_plugin("hello", false).unwrap();
    let after = rig.catalog();
    assert!(after.get(TONE).is_none());
    assert!(after.get("automation.hello.greet-aloud.how").is_none());
    assert!(after.get(SCOPE).is_some(), "别的插件的还在");
    assert!(after.get(WATCH).is_some(), "别的插件的还在");
    rig.shutdown();
}

/// `automation.set_params` 是 `config.set` 的薄封装：`{id, params}` 换成 `automation.<id>.<参数>` 那几项，话和以前一样（不是插件带的、
/// 没装上的、没有的参数、放不进的值），null = 插件的默认值；改了以后和 `config.set` 一样记一次变更历史、能撤销。
#[test]
fn set_params_is_config_set_on_automation_keys() {
    let rig = Rig::new();
    let registry = rig.catalog();
    let history = rig.history();
    let params = |v: Value| v.as_object().cloned().unwrap();
    let changes = super::params_changes(
        &registry,
        &rig.library,
        ENEMY_ITEM,
        &params(json!({"whose": "enemy", "scope": null})),
    )
    .unwrap();
    let got: BTreeMap<&str, &Value> = changes.iter().map(|c| (c.key.as_str(), &c.value)).collect();
    assert_eq!(
        got,
        BTreeMap::from([(SCOPE, &json!("every")), (WHOSE, &json!("enemy"))])
    );
    let outcome = ops::set(
        &registry,
        &rig,
        &history,
        &Caller::companion(),
        &changes,
        "automation.set_params",
    )
    .unwrap();
    // 默认值的那项本来就是默认：没动
    assert_eq!(outcome.unchanged, [SCOPE]);
    assert_eq!(rig.args_of(ENEMY_ITEM)["whose"], "enemy");
    assert_eq!(history.read().len(), 1);
    // 和以前一样的话
    let error = |id: &str, v: Value| {
        super::params_changes(&registry, &rig.library, id, &params(v)).unwrap_err()
    };
    assert_eq!(
        error(ENEMY_ITEM, json!({"colour": "red"})),
        "「出装提醒」没有名为 colour 的参数"
    );
    // 以前的 set_params 直接交给 set_instance：同样的输入，话一字不差
    let before = |id: &str, v: Value| {
        rig.library
            .set_instance(id, None, Some(&params(v)))
            .unwrap_err()
    };
    for (id, v) in [
        (ENEMY_ITEM, json!({"colour": "red"})),
        (ENEMY_ITEM, json!({"whose": "nobody"})),
        (ENEMY_ITEM, json!({"whose": 3})),
        ("lol.nothing", json!({})),
    ] {
        assert_eq!(error(id, v.clone()), before(id, v), "{id}");
    }
    assert!(error("lol.nothing", json!({})).contains("找不到插件带的自动化"));
    rig.shutdown();
}

/// 审查第 2 条：`automation.set_params` 薄封装（[`super::set_params_with`]，桌面端那条 `set_params` 就是它加放回执）对外的整条结果
/// 和以前（直接交给自动化库的 `set_instance`）一样：两台一样的“桌面端”，同样的输入一条一条喂，一台走以前那条路、一台走薄封装，
/// 每一步比回的话（成功 / 失败的原话）和实例之后拿到的参数。包括：null = 默认值、什么都没给、都已经是这个值、没有的参数、放不进
/// 的值、不是插件带的、一次改 11 个（不套 `config.set` 一次 10 项的上限）、自动化库存不进去（话一字不差，不加“一项都没改：”）。
/// 薄封装改了的那几次和 `config.set` 一样记变更历史（能撤销），没改的不记。
#[test]
fn set_params_answers_exactly_like_before() {
    let old = Rig::with_many(true);
    let new = Rig::with_many(true);
    let history = new.history();
    let params = |v: Value| v.as_object().cloned().unwrap();
    let many_b: Value = (1..=11)
        .map(|i| (format!("p{i:02}"), json!("b")))
        .collect::<Map<_, _>>()
        .into();
    assert_eq!(many_b.as_object().unwrap().len(), ops::SET_MAX + 1);
    let steps: Vec<(&str, Value)> = vec![
        (ENEMY_ITEM, json!({"whose": "enemy", "scope": null})),
        (ENEMY_ITEM, json!({})),
        (ENEMY_ITEM, json!({"whose": "enemy"})),
        (ENEMY_ITEM, json!({"colour": "red"})),
        (ENEMY_ITEM, json!({"whose": "nobody"})),
        (ENEMY_ITEM, json!({"whose": 3})),
        ("lol.nothing", json!({})),
        ("lol.many", many_b.clone()),
        ("lol.many", json!({"p03": null, "p11": "a"})),
    ];
    let result = |rig: &Rig,
                  id: &str,
                  got: Result<(), String>|
     -> Result<Map<String, Value>, String> { got.map(|()| rig.args_of(id)) };
    let through_old = |id: &str, p: &Map<String, Value>| {
        result(
            &old,
            id,
            old.library.set_instance(id, None, Some(p)).map(drop),
        )
    };
    let through_new = |id: &str, p: &Map<String, Value>| {
        let registry = new.catalog();
        let touched = super::set_params_with(
            &registry,
            &new,
            &history,
            &new.library,
            &Caller::companion(),
            id,
            p,
            &|q| new.library.set_instance(id, None, Some(q)).map(drop),
        );
        result(&new, id, touched.map(drop))
    };
    for (id, v) in &steps {
        let p = params(v.clone());
        let was = through_old(id, &p);
        let now = through_new(id, &p);
        assert_eq!(now, was, "{id} {v}");
    }
    // 真的改了的三次记进了变更历史（null 那项本来就是默认、什么都没给、都已经是这个值的不记）
    let changes: Vec<String> = history
        .read()
        .iter()
        .map(|c| c.change_id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(changes.len(), 3, "{changes:?}");
    assert_eq!(history.read().len(), 1 + 11 + 2);
    // 自动化库存不进去：两边的话一字不差
    for rig in [&old, &new] {
        std::fs::create_dir(rig.home.path().join("automations.tmp")).unwrap();
    }
    let p = params(json!({"whose": "all"}));
    let was = through_old(ENEMY_ITEM, &p);
    let now = through_new(ENEMY_ITEM, &p);
    assert!(was.as_ref().unwrap_err().contains("自动化"), "{was:?}");
    assert_eq!(now, was);
    assert!(!now.unwrap_err().contains(ops::NOTHING_CHANGED));
    assert_eq!(
        history.read().len(),
        1 + 11 + 2,
        "存不进去：刚记的那次拿掉了"
    );
    old.shutdown();
    new.shutdown();
}

/// `config.set` 改插件的设置、自动化的参数，权限和 `automation.set_params` 的结论一样（ADR 073 第 3 期，最保守）：她那一行的几种设置下
/// （默认、只读、`automation.set_params` 设成先问、设成禁止）两条路的结论相同；只改地基的不受影响；程序里两条路都不能改（`automation.set_params`
/// 程序里调不了，`config.set` 改到这些由处理函数拒）；外部 Agent 在工具服务里同样顺带判（`kotone-core` 的
/// `config_set_on_plugins_and_automations_decides_like_set_params`）。
#[test]
fn config_set_and_set_params_agree_on_permissions() {
    use kotone_agent::permissions::{Decide, Decision, Mode, Policy, Rule};
    use kotone_core::catalog::host::{TOOL_AUTOMATION_SET_PARAMS, TOOL_CONFIG_SET};
    let settings = Settings::default();
    let catalog = crate::foundation::catalog::catalog();
    let her = crate::companion::agent::her_catalog(
        &settings,
        catalog,
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&settings),
    );
    let set_params = her.get(TOOL_AUTOMATION_SET_PARAMS).unwrap();
    let config_set = her.get(TOOL_CONFIG_SET).unwrap();
    let word = |d: Decision| match d {
        Decision::Allow => "allow",
        Decision::Ask { .. } => "ask",
        Decision::Deny { .. } => "deny",
    };
    let policies = [
        Policy::default(),
        Policy {
            mode: Mode::ReadOnly,
            ..Policy::default()
        },
        Policy {
            rules: BTreeMap::from([(TOOL_AUTOMATION_SET_PARAMS.to_string(), Rule::Ask)]),
            ..Policy::default()
        },
        Policy {
            rules: BTreeMap::from([(TOOL_AUTOMATION_SET_PARAMS.to_string(), Rule::Deny)]),
            ..Policy::default()
        },
    ];
    let on = |key: &str| json!({"changes": [{"key": key, "value": "all"}], "reason": "x"});
    let direct: Vec<&str> = policies
        .iter()
        .map(|p| {
            word(p.decide(
                set_params,
                &json!({"id": ENEMY_ITEM, "params": {"whose": "all"}}),
            ))
        })
        .collect();
    for key in [WHOSE, TONE] {
        let via_config: Vec<&str> = policies
            .iter()
            .map(|p| word(p.decide(config_set, &on(key))))
            .collect();
        assert_eq!(via_config, direct, "{key}");
    }
    assert_eq!(direct, ["allow", "deny", "ask", "deny"]);
    let revert = her
        .get(kotone_core::catalog::host::TOOL_CONFIG_REVERT)
        .unwrap();
    assert_eq!(
        word(policies[3].decide(revert, &json!({"keys": [WHOSE]}))),
        "deny"
    );
    // 只改地基的：automation.set_params 设成禁止不影响
    assert_eq!(word(policies[3].decide(config_set, &on(MERGE))), "allow");
    // 「这段对话都允许」分开记：kotone-agent 的 `config_set_on_plugins_also_asks_like_set_params_and_grants_apart`
    // 程序里：automation.set_params 调不了；config.set 改这些由处理函数拒，改地基的照旧
    let program = Caller::automation("a-1", Author::Player);
    let refused = config_cmd::params_permitted(TOOL_CONFIG_SET, &program, &[WHOSE.to_string()]);
    assert!(refused.is_err());
    assert!(config_cmd::params_permitted(TOOL_CONFIG_SET, &program, &[MERGE.to_string()]).is_ok());
    // 玩家自己（回执上的「撤销」）不拦
    assert!(config_cmd::params_permitted(
        kotone_core::catalog::host::TOOL_CONFIG_REVERT,
        &Caller::Player,
        &[WHOSE.to_string()]
    )
    .is_ok());
}
