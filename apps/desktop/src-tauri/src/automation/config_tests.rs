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
//! 推送“出成装了”，范围、三种归属、提醒方式五个参数，默认照以前的推送：每件成装、双方都报），照启动时那样读进来（8d-2b 以前从
//! 旧插件表读，8d-2b 起从插件桥的宿主读；8b-1 以前这里挂的是
//! ADR 067 原文那条替身，默认只报关键装备、只报对面；换成真的以后，测试里改成“非默认值”的那几处跟着换成另一个值，改的意思不变）。
//! 只剩一条 11 个参数的替身（`lol.many`，英雄联盟没有那么多参数的自动化），触发是本体自己的通用事件 `game.match_started`（本体
//! 源码里不写插件登记的事件名，边界测试 `kotone-core/tests/event_boundaries.rs`；这些测试只查、改、撤销参数，从不触发它）。
//!
//! 第 4 步 8f：ADR 073“推送太吵了”那条端到端换成真的英雄联盟（[`item_alerts_too_noisy_end_to_end_with_the_real_lol`]）：事件是
//! 英雄联盟插件自己判断出来的（`test-support` 的 `replay`：录的那一把海斗、拼的一局峡谷，和插件主循环同一个 `Alerts::step`），
//! 它带的“出装提醒”“对面大招好了”是真的程序、真的脚本引擎跑（[`super::super::lol_tests`] 的假宿主），说的那句排真的说话队列、
//! 一行字、弹幕由测试照外壳 `cards::post_card` 的规则手记进最近的输出（测试拿不到 `AppHandle`）；她那几步（`output.recent` → `config.search` → `config.set`）照 073 那几期一样直接调同一份逻辑。
//! `hello` 不再代替英雄联盟：它只管英雄联盟没有的东西（文字设置、`secret`、跑着的插件收到“设置改了”）。`kotone-core` 的
//! `tests/config_tools.rs` 不带任何插件替身（`crates/` 不依赖插件），只测目录的通用逻辑。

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
const ALLIES: &str = "automation.lol.enemy-item.include_allies";
const ME: &str = "automation.lol.enemy-item.include_self";
const REMIND_SLOT: &str = "automation.lol.enemy-item.remind_slot";
const ENEMIES: &str = "automation.lol.enemy-item.include_enemies";
const ITEM_ALIASES: &str = "automation.lol.enemy-item.item_aliases";
const MERGE: &str = "kotone.output.speech.merge_window_ms";
/// “对面大招好了”那一条的开关（收尾小修 11c）。
const ULT_SWITCH: &str = "automation.lol.enemy-ult.enabled";
const ITEM_SWITCH: &str = "automation.lol.enemy-item.enabled";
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
        let mut settings = self.shell.repo.snapshot();
        // 英雄联盟 v0.2 起默认关；同步其自带自动化时显式视为开启，避免污染 repo 里的默认配置对比（config.diff）
        settings
            .plugins
            .entry(kotone_plugin_lol::ID.into())
            .or_default()
            .enabled = Some(true);
        let events = events(&self.host, &settings);
        let mut bundles = crate::automation::bundled::bundles_with(
            &self.host,
            &settings,
            &events,
            &kotone_core::permissions::Table::default(),
        );
        let lol: &mut PluginBundle = bundles.iter_mut().find(|b| b.plugin == "lol").unwrap();
        // 英雄联盟自带 18 条自动化（含手动触发“识别海斗海克斯”）
        assert_eq!(
            lol.automations.len(),
            18,
            "英雄联盟现在带的十八条都读进来了"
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
                ALLIES,
                ME,
                REMIND_SLOT,
                ENEMIES,
                "automation.lol.enemy-item.delivery",
                ITEM_ALIASES
            ]
        );
        if self.many {
            lol.automations.push(
                kotone_script::bundled::parse("lol", "many", &many_params_file(), false).unwrap(),
            );
        }
        self.library.set_bundles(bundles).unwrap();
        // 收尾小修 11f：和桌面端 `bundled::refresh` 一样，交完以后把开关交给插件宿主
        crate::automation::follow_switches(&self.host, &self.library);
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
        kotone_core::config::registry::with_switches(
            config_cmd::snapshot_of(
                &self.shell.repo.snapshot(),
                Some(&self.host),
                self.library.changed_params(),
            ),
            self.library.switches(),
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

    /// 「自动化」页那个开关同一条路（收尾小修 11c）。
    /// 收尾小修 11f：和桌面端一样，库改好以后把开关交给插件宿主（`automation::set_instance` → `switches_follow`）。
    fn apply_switch(&self, automation: &str, enabled: bool) -> Result<(), String> {
        self.library
            .set_instance(automation, Some(enabled), None)
            .map(|_| ())?;
        crate::automation::follow_switches(&self.host, &self.library);
        Ok(())
    }
}

fn keys(fields: &[Value]) -> Vec<&str> {
    fields.iter().map(|f| f["key"].as_str().unwrap()).collect()
}

/// ADR 073 第 3 期：同一次 `config.set` 改跑着的插件的一项设置（hello 的语气：英雄联盟没有文字设置，这里也不启动英雄联盟）和插件带的
/// 自动化的一项参数 → 插件收到 `settings_changed`、实例下一次跑就用新的参数 → `config.diff` 只显示这两项 → `config.revert` 以后
/// 完全恢复（插件的设置、实例的参数都不再存，插件又收到一次）。第 4 步 8f 以前这条兼做“推送太吵了”的端到端、hello 代替英雄联盟的
/// 设置；8f 起那条换成真的英雄联盟（[`item_alerts_too_noisy_end_to_end_with_the_real_lol`]），这里断言一条没改。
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

    // 2. 一次查同时命中三个命名空间（“语气”是给 hello 的设置的词）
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
    // 真的英雄联盟的那一项（8d-2b 起；海斗三选一改为默认手动触发，watch_augments 默认 false）
    let watch = ops::search(&registry, &settings, "三选一 看画面", None, false);
    let watch = watch.fields.iter().find(|f| f["key"] == WATCH).unwrap();
    assert_eq!(watch["value"], false);
    assert_eq!(watch["settable"], true);
    assert_eq!(watch["page"], "插件 → 英雄联盟 → 设置");
    // 每条自动化另有一项开关（英雄联盟带十八条：含手动触发“识别海斗海克斯”），参数 18 个
    let lol_entries: Vec<_> = registry
        .entries()
        .iter()
        .filter(|e| e.key().starts_with("automation.lol."))
        .collect();
    assert_eq!(lol_entries.iter().filter(|e| e.is_switch()).count(), 18);
    assert_eq!(
        ops::search(&registry, &settings, "", Some("automation.lol"), false).total,
        18 + 18,
        "开关 18 项，英雄联盟带的参数：对面大招好了 3 个、出装提醒 7 个、资源刷新提醒 1 个、对面倒了一片 1 个；加上加载时双方战绩、这局总结、选英雄时强度和出装的“告诉她”，今日胜负的“几局以上才放”，海斗三选一与识别海斗海克斯的“说选第几个”各 1 个"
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
                key: ALLIES.into(),
                value: json!(false),
            },
        ],
        "玩家说不报队友的出装",
    )
    .unwrap();
    let id = changed.change_id.clone().unwrap();
    assert!(changed.summary.contains("语气"), "{}", changed.summary);
    // 存在各自原来的地方：插件的设置在 plugins.hello.settings，参数在自动化库
    assert_eq!(rig.plugin_values()["tone"], "正式");
    assert_eq!(
        rig.library.changed_params()[ENEMY_ITEM]["include_allies"],
        false
    );
    // 插件收到 settings_changed、读到新值；实例下一次跑就用新的参数
    assert!(rig.plugin_saw_tone("正式"), "hello 没收到设置改了");
    assert_eq!(rig.args_of(ENEMY_ITEM)["include_allies"], false);
    assert_eq!(rig.args_of(ENEMY_ITEM)["scope"], "every");

    // 4. 偏离默认的只有这两项，带上次谁改的、为什么
    let diffed = ops::diff(&registry, &rig.settings(), &history, None);
    let fields = diffed["fields"].as_array().unwrap();
    assert_eq!(keys(fields), [TONE, ALLIES]);
    assert!(fields
        .iter()
        .all(|f| f["lastChange"]["reason"] == "玩家说不报队友的出装"));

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
    assert_eq!(rig.args_of(ENEMY_ITEM)["include_allies"], true);
    assert!(
        ops::diff(&registry, &rig.settings(), &history, None)["fields"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(history.read().len(), 4);
    rig.shutdown();
}

// ---------------------------------------------------------------- 第 4 步 8f：“推送太吵了”用真的英雄联盟

/// 英雄联盟插件自己判断出来的“有人出了关键装备 / 成装”“有人升级了”（`test-support` 的 `replay`：录的那一把海斗、拼的一局峡谷，
/// 每一份局内数据过一次插件主循环用的 `Alerts::step`），照插件桥交给总线的样子做成事件。事件名照插件 id 拼（本体源码不写插件
/// 登记的事件名）。
fn lol_events() -> Vec<kotone_core::bus::Event> {
    use super::super::lol_tests::LOL;
    use kotone_plugin_lol::replay;
    let wanted = [format!("{LOL}.item"), format!("{LOL}.level")];
    replay::recorded_mayhem()
        .into_iter()
        .chain(replay::rift_story())
        .flat_map(|frame| frame.events)
        .filter(|fact| wanted.iter().any(|w| w == fact.0))
        .map(|fact| {
            crate::plugins::plugins::game_event_of(LOL, LOL, fact.0, fact.1, Some(fact.2), 1)
        })
        .collect()
}

/// 一轮：英雄联盟带的 `automations` 那几条照实例现在的参数收 `events`（真的程序、真的脚本引擎，[`LolHost`]）；说的那句排一个真的
/// 说话队列（它自己记进最近的输出，和外壳一样）。一行字、弹幕不经外壳的投递（`cards::post_card`、`deliver`，要 `AppHandle`，测试
/// 拿不到），由这里照 `post_card` 的规则手记：没有页面、没有 key 的卡片记成一行字，有的记成卡片，摘要用卡片的 `summary`，都记
/// “发出去了”；弹幕记成弹幕。回最近的输出，和每条自动化每件事的输出（没触发的不列）。
///
/// [`LolHost`]: super::super::lol_tests::LolHost
fn play(
    rig: &Rig,
    automations: &[&str],
    events: &[kotone_core::bus::Event],
) -> (
    SharedOutputs,
    Vec<(String, usize, Vec<super::super::lol_tests::Out>)>,
) {
    use super::super::lol_tests::{instance, LolHost, Out, LOL};
    use crate::foundation::output::deliver::{automation_source, By};
    use crate::foundation::output::speech::fakes::PlayingSpeaker;
    use crate::foundation::output::speech::SpeechRuntime;
    use kotone_core::output::SpeechQueueConfig;
    use kotone_core::speech::{SpeechOutput, SpeechRequest};

    let outputs = SharedOutputs::default();
    // 一句一句等它念完（不同时排，不合并）：合并窗口设成 0，省得每句白等 300 毫秒（这条查的是参数，合并另有测试）
    let runtime = SpeechRuntime::with_outputs(
        SpeechQueueConfig {
            merge_window: Duration::ZERO,
            ..SpeechQueueConfig::default()
        },
        outputs.clone(),
    );
    let speaker = Arc::new(PlayingSpeaker::default());
    speaker.release();
    let mut runs = Vec::new();
    for name in automations {
        let auto = rig.library.get(&instance(name)).expect("记成了实例");
        // 关着的不跑（和触发那一路一样：实例关着、插件关着都不触发；收尾小修 11c 起 config.set 能关）
        if !switched_on(&auto) {
            continue;
        }
        let caller = Caller::automation(auto.id.clone(), Author::Plugin { id: LOL.into() });
        for (n, event) in events.iter().enumerate() {
            let Some(out) = LolHost::on(&auto, event) else {
                continue;
            };
            for o in &out {
                match o {
                    Out::Said(_, text, urgency, expires, fallback) => {
                        let say = kotone_script::Say {
                            text: text.clone(),
                            urgency: *urgency,
                            expires: Duration::from_secs(*expires),
                            fallback: *fallback,
                        };
                        let offer = By::say(caller.clone(), automation_source(&auto.name), &say)
                            .offer(text.clone(), true);
                        let speaker: Arc<dyn SpeechOutput> = speaker.clone();
                        let request = SpeechRequest {
                            text: text.clone(),
                            voice_id: None,
                            volume: 80,
                            rate: 0,
                        };
                        let said = tauri::async_runtime::block_on(runtime.say(
                            offer,
                            speaker,
                            request,
                            |_| {},
                        ));
                        assert_eq!(said.result, Ok(()), "{text}");
                    }
                    Out::Card(_, card) => outputs.record(
                        Instant::now(),
                        if card.ui.is_none() && card.key.is_none() {
                            OutputKind::Line
                        } else {
                            OutputKind::Card
                        },
                        caller.clone(),
                        &card.summary,
                        OutputStatus::Delivered,
                    ),
                    Out::Danmaku(_, text) => outputs.record(
                        Instant::now(),
                        OutputKind::Danmaku,
                        caller.clone(),
                        text,
                        OutputStatus::Delivered,
                    ),
                    Out::Asked(..) => panic!("{name} 不叫她"),
                }
            }
            runs.push((name.to_string(), n, out));
        }
    }
    (outputs, runs)
}

/// 插件带的自动化开着没有（「自动化」页那个开关，`InstanceView::enabled`）。
fn switched_on(automation: &kotone_script::library::Automation) -> bool {
    automation.instance.as_ref().is_some_and(|i| i.enabled)
}

/// 最近的输出里每个来源几条（`output.recent` 的 `bySource`）。
fn by_source(outputs: &SharedOutputs) -> BTreeMap<String, u64> {
    report(outputs, Instant::now(), Some(5), None)["bySource"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["from"].as_str().unwrap().to_string(),
                s["count"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// ADR 073“怎么验收”的端到端，第 4 步 8f 换成真的英雄联盟（ADR 068 英雄联盟那一期补上；`kotone-core` 那份不带插件替身）：
///
/// 1. 一局里英雄联盟插件报的出装、升级事件，它带的“出装提醒”“对面大招好了”照默认参数说了、显示了一堆；
/// 2. 玩家说“出装提醒太吵了” → 她查 `output.recent`：最近说话的是英雄联盟带的“出装提醒”（`automation:lol.enemy-item`），
///    还有“对面大招好了”；
/// 3. `config.search` 照来源查那条的参数（带 `description`），玩家的话也查得到；同一次查同时命中 `kotone.output.speech.*`、
///    `plugin.lol.*`（英雄联盟真的那一项设置）、`automation.lol.*`；
/// 4. `config.set` 改三项（只报关键装备、关掉队友和自己），回执写着是哪条（“把「出装提醒」的范围 「every」 → 「key」；……”）；
/// 5. 同样的事件再来一遍：出装提醒少说了（只剩对面的关键装备和重伤，一件一件和改之前一样），对面大招好了一条没少；
/// 6. `config.diff` 只有这三项、带原因；`config.revert` 以后再来一遍，和最开始一模一样。
#[test]
fn item_alerts_too_noisy_end_to_end_with_the_real_lol() {
    use super::super::lol_tests::{Out, ITEM, ULT};
    let rig = Rig::new();
    let registry = rig.catalog();
    let history = rig.history();
    let events = lol_events();
    let kind_of = |n: usize| events[n].data["kind"].as_str().unwrap_or("").to_string();
    let enemy = |n: usize| events[n].data["team"] == "enemy";

    // 1. 默认参数（每件成装、双方都报，这里模拟全局仅语音，另保留聊天记录）
    let (outputs, before) = play(&rig, &[ITEM, ULT], &events);
    let from_item = format!("automation:{}", ENEMY_ITEM);
    let from_ult = "automation:lol.enemy-ult".to_string();
    let counts = by_source(&outputs);
    let items_before = counts[&from_item];
    assert!(counts[&from_ult] > 0, "{counts:?}");
    assert!(
        items_before > counts[&from_ult],
        "出装提醒说得最多：{counts:?}"
    );
    let total: u64 = counts.values().sum();
    assert!(
        (total as usize) < kotone_core::output::recent::DEFAULT_CAPACITY,
        "最近的输出一条没被挤掉：{total}"
    );

    // 2. 她查最近 5 分钟：照来源筛出“出装提醒”的，说的、一行字都在，来源是英雄联盟带的那条
    let recent = report(&outputs, Instant::now(), Some(5), Some(&from_item));
    let rows = recent["outputs"].as_array().unwrap();
    assert_eq!(rows.len() as u64, items_before);
    assert!(rows.iter().all(|r| r["from"] == from_item.as_str()
        && r["caller"]["kind"] == "automation"
        && r["caller"]["author"] == json!({"kind": "plugin", "id": "lol"})));
    assert!(rows.iter().any(|r| r["kind"] == "say"), "{recent}");
    assert!(rows.iter().any(|r| r["kind"] == "line"), "{recent}");
    assert!(rows.iter().all(|r| r["status"] == "delivered"), "{recent}");

    // 3. 照来源查那条的参数：七个，都带说明、能改；玩家的话（“出装 提醒”）也查得到；一次查同时命中三个命名空间
    let settings = rig.settings();
    let own = ops::search(
        &registry,
        &settings,
        "",
        Some("automation.lol.enemy-item"),
        false,
    );
    // 收尾小修 11c：那条的开关也在它底下（排在参数后面），说明、能改、位置都一样
    assert_eq!(
        keys(&own.fields),
        [
            SCOPE,
            ALLIES,
            ME,
            REMIND_SLOT,
            ENEMIES,
            "automation.lol.enemy-item.delivery",
            ITEM_ALIASES,
            ITEM_SWITCH
        ]
    );
    for f in &own.fields {
        assert!(!f["description"].as_str().unwrap().trim().is_empty(), "{f}");
        assert_eq!(f["settable"], true, "{f}");
        assert_eq!(f["page"], "自动化 → 英雄联盟 → 出装提醒", "{f}");
    }
    let scope = own.fields.iter().find(|f| f["key"] == SCOPE).unwrap();
    assert_eq!(scope["value"], "every");
    assert!(scope["description"].as_str().unwrap().contains("关键装备"));
    let said = ops::search(&registry, &settings, "出装 提醒", None, false);
    let hit = keys(&said.fields);
    assert!(hit.contains(&SCOPE) && hit.contains(&ALLIES), "{hit:?}");
    let all = ops::search(&registry, &settings, "合并 装备 三选一", None, false);
    let hit = keys(&all.fields);
    for want in [MERGE, WATCH, SCOPE] {
        assert!(hit.contains(&want), "{want}: {hit:?}");
    }

    // 4. 改三项：只报关键装备、关掉队友和自己
    let her = Caller::companion();
    let reason = "玩家说出装提醒太吵了，只要对面的关键装备";
    let changed = ops::set(
        &registry,
        &rig,
        &history,
        &her,
        &[
            SetChange {
                key: SCOPE.into(),
                value: json!("key"),
            },
            SetChange {
                key: ALLIES.into(),
                value: json!(false),
            },
            SetChange {
                key: ME.into(),
                value: json!(false),
            },
        ],
        reason,
    )
    .unwrap();
    assert!(
        changed.summary.contains("出装提醒")
            && changed.summary.contains("范围")
            && changed.summary.contains("「key」"),
        "{}",
        changed.summary
    );
    assert_eq!(
        changed.summary,
        "把「出装提醒」的范围 「every」 → 「key」；把「出装提醒」的己方队友 开 → 关；把「出装提醒」的自己 开 → 关"
    );
    assert_eq!(changed.changed.len(), 3);
    let id = changed.change_id.clone().unwrap();

    // 5. 同样的事件再来一遍：出装提醒少说了，留下的正好是对面的关键装备、重伤（每件的输出和改之前一样）；对面大招好了没变
    let (outputs, after) = play(&rig, &[ITEM, ULT], &events);
    let counts = by_source(&outputs);
    let items_after = counts.get(&from_item).copied().unwrap_or(0);
    assert!(
        0 < items_after && items_after < items_before,
        "{items_after} / {items_before}"
    );
    let item_runs = |runs: &[(String, usize, Vec<Out>)]| -> Vec<(usize, Vec<Out>)> {
        runs.iter()
            .filter(|(name, _, out)| name == ITEM && !out.is_empty())
            .map(|(_, n, out)| (*n, out.clone()))
            .collect()
    };
    let kept: Vec<(usize, Vec<Out>)> = item_runs(&before)
        .into_iter()
        .filter(|(n, _)| enemy(*n) && kind_of(*n) != "completed")
        .collect();
    assert!(!kept.is_empty());
    assert_eq!(item_runs(&after), kept);
    let ult = |runs: &[(String, usize, Vec<Out>)]| -> Vec<(usize, Vec<Out>)> {
        runs.iter()
            .filter(|(name, _, _)| name == ULT)
            .map(|(_, n, out)| (*n, out.clone()))
            .collect()
    };
    assert_eq!(ult(&after), ult(&before), "对面大招好了没动");
    assert_eq!(
        counts[&from_ult],
        by_source(&play(&rig, &[ULT], &events).0)[&from_ult]
    );

    // 6. 偏离默认的只有这三项，带原因；撤销以后再来一遍和最开始一模一样
    let diffed = ops::diff(&registry, &rig.settings(), &history, None);
    let fields = diffed["fields"].as_array().unwrap();
    assert_eq!(keys(fields), [SCOPE, ALLIES, ME]);
    assert!(fields.iter().all(|f| f["lastChange"]["reason"] == reason));
    ops::revert(
        &registry,
        &rig,
        &history,
        &Caller::Player,
        &RevertTarget::Change(id),
        None,
    )
    .unwrap();
    assert!(rig.library.changed_params().is_empty());
    let (outputs, again) = play(&rig, &[ITEM, ULT], &events);
    assert_eq!(again, before);
    assert_eq!(by_source(&outputs)[&from_item], items_before);
    assert!(
        ops::diff(&registry, &rig.settings(), &history, None)["fields"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    rig.shutdown();
}

/// 第 4 步 8f 伙伴提示纪律：她的提示词（主会话、后台）和英雄联盟的技能说“太吵了怎么办”是同一个说法——优先 `config.set` 调插件
/// 带的那条的参数，不要另抄一份自动化；整条不要了请玩家在「自动化」页关，或者交给后台用 `automation.delete` 关（插件带的只会关掉、
/// 不会删）；玩家明确要复制一份改源码的照做，先提醒复制以后不再跟着插件更新、原来那条会关掉（`kotone-agent` 不依赖插件，两边对照
/// 放在这里）。技能里写的那条参数真的在目录里。
///
/// 8f 审查：以前两边都写“用 config.set 调那条的参数或关掉它”，做不到——目录里插件带的自动化只有参数、没有开关项
/// （`kotone_script::bundled::config_entries`），主会话也没有能关自动化的工具，只有后台的 `automation.delete`（插件带的只会关掉）；
/// 改成照实际能做的写，这里截的原文跟着换，另外查“玩家明确要复制照做”那半句（ADR 067“实例”：一改源码就复制成普通自动化，原实例关掉）。
///
/// 收尾小修 11c（玩家 2026-12-05 定的 #4）：目录里有了开关项，“整条不要了”改成先 `output.recent` 认准、再 `config.set` 把那条的
/// `enabled` 设成 false（带撤销）；三处一起换，这里截的原文跟着换，并查技能里举的那条开关真的在目录里。
#[test]
fn the_prompt_and_the_lol_skill_agree_on_tuning_by_params() {
    let prompt = kotone_agent::prompt::system_prompt(&kotone_agent::prompt::PromptContext {
        automations: &[],
        workspace: None,
        capabilities: "",
    });
    let child = kotone_agent::prompt::child_prompt("琴音", "调出装提醒", &[], false);
    let (_, skill) = kotone_plugin_lol::SKILLS[0];
    // 技能里工具名带反引号，提示词里不带：去掉再比
    let skill = skill.replace('`', "");
    // 同一句话的头和尾：“优先用 config.set 调（自带的）那条的参数，不要另抄一份自动化”
    let said = |text: &str| -> Option<String> {
        let at = text.find("优先用 config.set 调")?;
        Some(text[at..].chars().take(40).collect())
    };
    for (who, text) in [("主会话", &prompt), ("后台", &child), ("技能", &skill)] {
        let line = said(text).unwrap_or_else(|| panic!("{who}：没有“优先用 config.set 调”"));
        assert!(
            line.contains("那条的参数，不要另抄一份自动化"),
            "{who}：{line}"
        );
        for same in [
            // 整条不要了（11c）：先认准是哪条，再 config.set 关掉那条的开关，带撤销
            "玩家明确说整条都不要了：先用 output.recent 认准是哪条",
            ".enabled 设成 false 关掉（只是关掉、参数留着，回执带「撤销」",
            // 玩家明确要复制的照做，先提醒一句
            "玩家明确要复制一份、改源码的就照做，先提醒一句复制以后不再跟着插件更新、原来那条会关掉",
        ] {
            assert!(text.contains(same), "{who}：{same}");
        }
        assert!(!text.contains("的参数或关掉它"), "{who}");
        assert!(!text.contains("config.set 也关不了"), "{who}：11c 起关得了");
        assert!(!text.contains("`config.set` 关不了"), "{who}：11c 起关得了");
        assert!(text.contains("太吵"), "{who}");
    }
    // 技能里举的“出装提醒”那几个参数真的在目录里
    let rig = Rig::new();
    let registry = rig.catalog();
    for key in [
        SCOPE,
        ALLIES,
        ME,
        REMIND_SLOT,
        ENEMIES,
        "automation.lol.enemy-item.delivery",
        ITEM_ALIASES,
        WATCH,
        "automation.lol.enemy-item.enabled",
    ] {
        assert!(registry.get(key).is_some(), "{key}");
    }
    assert!(skill.contains("automation.lol.<自动化>.*") && skill.contains("plugin.lol.*"));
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
        &params(json!({"include_allies": false, "scope": null})),
    )
    .unwrap();
    let got: BTreeMap<&str, &Value> = changes.iter().map(|c| (c.key.as_str(), &c.value)).collect();
    assert_eq!(
        got,
        BTreeMap::from([(SCOPE, &json!("every")), (ALLIES, &json!(false))])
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
    assert_eq!(rig.args_of(ENEMY_ITEM)["include_allies"], false);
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
        (ENEMY_ITEM, json!({"include_allies": "nobody"})),
        (ENEMY_ITEM, json!({"include_allies": 3})),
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
        (ENEMY_ITEM, json!({"include_allies": false, "scope": null})),
        (ENEMY_ITEM, json!({})),
        (ENEMY_ITEM, json!({"include_allies": false})),
        (ENEMY_ITEM, json!({"colour": "red"})),
        (ENEMY_ITEM, json!({"include_allies": "nobody"})),
        (ENEMY_ITEM, json!({"include_allies": 3})),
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
    let p = params(json!({"include_allies": true}));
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
                &json!({"id": ENEMY_ITEM, "params": {"include_allies": true}}),
            ))
        })
        .collect();
    // 收尾小修 11c：开关（automation.<插件>.<自动化>.enabled）也照 automation.set_params 判
    for key in [ALLIES, TONE, ULT_SWITCH] {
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
        word(policies[3].decide(revert, &json!({"keys": [ALLIES]}))),
        "deny"
    );
    // 只改地基的：automation.set_params 设成禁止不影响
    assert_eq!(word(policies[3].decide(config_set, &on(MERGE))), "allow");
    // 「这段对话都允许」分开记：kotone-agent 的 `config_set_on_plugins_also_asks_like_set_params_and_grants_apart`
    // 程序里：automation.set_params 调不了；config.set 改这些由处理函数拒，改地基的照旧
    let program = Caller::automation("a-1", Author::Player);
    let no_switch = |_: &str| false;
    let refused =
        config_cmd::params_permitted(TOOL_CONFIG_SET, &program, &[ALLIES.to_string()], &no_switch);
    assert!(refused.is_err());
    assert!(config_cmd::params_permitted(
        TOOL_CONFIG_SET,
        &program,
        &[MERGE.to_string()],
        &no_switch
    )
    .is_ok());
    // 玩家自己（回执上的「撤销」）不拦
    assert!(config_cmd::params_permitted(
        kotone_core::catalog::host::TOOL_CONFIG_REVERT,
        &Caller::Player,
        &[ALLIES.to_string()],
        &no_switch
    )
    .is_ok());
}

// ---------------------------------------------------------------- 收尾小修 11c：config.set 能开关插件带的自动化

/// 玩家定的 #4 的端到端（真的英雄联盟、真的程序，和 8f 那条同一套）：一局里“对面大招好了”说了好几句 → 玩家说“别报大招了” →
/// 她查 `output.recent` 认准是“对面大招好了”（`automation:lol.enemy-ult`）→ `config.search` 用玩家的话查到那条的开关（名字就是
/// 那条自动化的名字）→ 权限照 `automation.set_params`（默认允许；设成禁止就拒）→ `config.set` 关掉，回执写“关掉了「对面大招好了」”
/// → 「自动化」页那条也是关着的（同一个开关）→ 同样的事件再来一遍，它一句不说、“出装提醒”一条没少 → `config.diff` 只有它 →
/// 玩家点「撤销」打开回来，回执写“打开了「对面大招好了」”，再来一遍和最开始一模一样。
#[test]
fn stop_the_ult_alerts_end_to_end_with_the_real_lol() {
    use super::super::lol_tests::{instance, ITEM, ULT};
    let rig = Rig::new();
    let registry = rig.catalog();
    let history = rig.history();
    let events = lol_events();
    let from_ult = "automation:lol.enemy-ult".to_string();
    let from_item = format!("automation:{ENEMY_ITEM}");

    let (outputs, before) = play(&rig, &[ITEM, ULT], &events);
    let counts = by_source(&outputs);
    assert!(counts[&from_ult] > 0, "{counts:?}");
    // 认准是哪条：最近的输出里大招那几句的来源
    let recent = report(&outputs, Instant::now(), Some(5), Some(&from_ult));
    let rows = recent["outputs"].as_array().unwrap();
    assert!(!rows.is_empty());
    assert_eq!(rows.len() as u64, counts[&from_ult]);
    assert!(
        rows.iter().all(|r| r["from"] == from_ult.as_str()),
        "{recent}"
    );

    // 查：玩家的话“大招”、来源那条的 id 都查得到开关
    let settings = rig.settings();
    let found = ops::search(&registry, &settings, "大招", Some("automation"), false);
    let switch = found
        .fields
        .iter()
        .find(|f| f["key"] == ULT_SWITCH)
        .expect("“大招”查得到那条的开关");
    assert_eq!(switch["label"], "对面大招好了");
    assert_eq!(switch["kind"], "boolean");
    assert_eq!(switch["value"], true);
    assert_eq!(switch["settable"], true);
    assert_eq!(switch["page"], "自动化 → 英雄联盟 → 对面大招好了");
    let own = ops::search(
        &registry,
        &settings,
        "",
        Some("automation.lol.enemy-ult"),
        false,
    );
    assert!(keys(&own.fields).contains(&ULT_SWITCH));

    // 权限：她默认允许；「设置 → 权限」把“改自动化参数”设成禁止就拒（和改参数一样）
    let her = Caller::companion();
    let keys_set = [ULT_SWITCH.to_string()];
    let is_switch = config_cmd::switch_in(&registry);
    assert!(is_switch(ULT_SWITCH));
    let allowed = kotone_core::permissions::Table::default();
    assert!(config_cmd::params_permitted_in(
        kotone_core::catalog::host::TOOL_CONFIG_SET,
        &her,
        &keys_set,
        false,
        &allowed,
        &is_switch,
    )
    .is_ok());
    let mut denied = kotone_core::permissions::Table::default();
    denied.companion.rules.insert(
        kotone_core::catalog::host::TOOL_AUTOMATION_SET_PARAMS.to_string(),
        kotone_core::permissions::Rule::Deny,
    );
    let refused = config_cmd::params_permitted_in(
        kotone_core::catalog::host::TOOL_CONFIG_SET,
        &her,
        &keys_set,
        false,
        &denied,
        &is_switch,
    )
    .unwrap_err();
    assert!(
        format!("{refused:?}").contains("automation.set_params"),
        "{refused:?}"
    );
    // 程序里：自带插件的自动化能改自己插件的参数（语音输入那样），开关不行
    let mut with_lol = kotone_core::permissions::Table::default();
    with_lol.plugin_automations.insert(
        "lol".into(),
        kotone_core::permissions::PluginAutomations {
            name: "英雄联盟".into(),
            builtin: true,
            ..Default::default()
        },
    );
    let own_program = Caller::automation(instance(ITEM), Author::Plugin { id: "lol".into() });
    assert!(config_cmd::params_permitted_in(
        kotone_core::catalog::host::TOOL_CONFIG_SET,
        &own_program,
        &[ALLIES.to_string()],
        true,
        &with_lol,
        &is_switch,
    )
    .is_ok());
    let program_switch = config_cmd::params_permitted_in(
        kotone_core::catalog::host::TOOL_CONFIG_SET,
        &own_program,
        &keys_set,
        true,
        &with_lol,
        &is_switch,
    )
    .unwrap_err();
    assert!(
        format!("{program_switch:?}").contains("程序里不能"),
        "{program_switch:?}"
    );
    // 第二批审查：认开关照目录里登记的那一项，不照键名——参数里叫 `enabled` 的（参数先登记、开关登记不上，目录里那一项是参数）
    // 照参数放行。这里让目录说这个键是参数
    let param_named_enabled = format!("automation.lol.{ITEM}.enabled");
    assert!(config_cmd::params_permitted_in(
        kotone_core::catalog::host::TOOL_CONFIG_SET,
        &own_program,
        std::slice::from_ref(&param_named_enabled),
        true,
        &with_lol,
        &|key: &str| key != param_named_enabled && is_switch(key),
    )
    .is_ok());

    // 关
    let off = ops::set(
        &registry,
        &rig,
        &history,
        &her,
        &[SetChange {
            key: ULT_SWITCH.into(),
            value: json!(false),
        }],
        "玩家说别报大招了",
    )
    .unwrap();
    assert_eq!(off.summary, "关掉了「对面大招好了」");
    let id = off.change_id.clone().unwrap();
    // 「自动化」页那条就是关着的（同一个开关），参数没动
    assert!(!switched_on(&rig.library.get(&instance(ULT)).unwrap()));
    assert!(rig.library.changed_params().is_empty());
    assert_eq!(rig.library.switches()[&instance(ULT)], json!(false));

    let (outputs, after) = play(&rig, &[ITEM, ULT], &events);
    let counts_after = by_source(&outputs);
    assert_eq!(counts_after.get(&from_ult), None, "{counts_after:?}");
    assert_eq!(counts_after[&from_item], counts[&from_item]);
    assert!(after.iter().all(|(name, _, _)| name == ITEM));
    let diffed = ops::diff(&registry, &rig.settings(), &history, None);
    let fields = diffed["fields"].as_array().unwrap();
    assert_eq!(keys(fields), [ULT_SWITCH]);
    assert_eq!(fields[0]["lastChange"]["reason"], "玩家说别报大招了");
    // 回执照历史读回来一样（撤销以后原地更新那张用它）
    assert_eq!(
        ops::recorded(&registry, &history, &id).unwrap().summary,
        "关掉了「对面大招好了」"
    );

    // 玩家点「撤销」：打开回来
    let back = ops::revert(
        &registry,
        &rig,
        &history,
        &Caller::Player,
        &RevertTarget::Change(id),
        None,
    )
    .unwrap();
    assert_eq!(back.summary, "打开了「对面大招好了」");
    assert!(switched_on(&rig.library.get(&instance(ULT)).unwrap()));
    let (_, again) = play(&rig, &[ITEM, ULT], &events);
    assert_eq!(again, before);
    assert!(
        ops::diff(&registry, &rig.settings(), &history, None)["fields"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    rig.shutdown();
}

// ---------------------------------------------------------------- 收尾小修 11f：自带自动化开关通知

impl Rig {
    /// 等跑着的 hello 把收到的自带自动化开关（`notifications/kotone/automations`）记进状态，等到是 `want` 为止。
    fn hello_saw_switches(&self, want: &Value) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let seen = self
                .host
                .state_of("hello")
                .and_then(|s| s.get("automations").cloned());
            if seen.as_ref() == Some(want) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

/// 玩家定的 1 下半（锚点原则 5“自带自动化开关通知”）：交给自动化库以后插件收到一份全量；她 `config.set` 关掉一条，插件收到；
/// 玩家点「撤销」打开回来，插件也收到；「自动化」页那个开关同一条路。英雄联盟在宿主里装着、没起来：宿主记着最新的那份
/// （起来时给它）。
#[test]
fn plugins_hear_their_switches_from_config_set_and_undo() {
    let rig = Rig::new();
    let registry = rig.catalog();
    let history = rig.history();
    // 一开始（交给库的那一下）：照各条的 default_enabled
    let initial =
        json!({"greet-aloud": true, "greet-ask": false, "greet-card": true, "greet-chat": false});
    assert!(rig.hello_saw_switches(&initial), "接上以后收到一份全量");
    let lol = rig.host.automation_switches("lol").expect("英雄联盟也交了");
    assert_eq!(lol.len(), 18);
    assert!(lol["augment-pick"]);
    assert!(lol["augment-scan"]);
    assert!(!lol["scout-on-loading"]);

    // 她 config.set 关掉“打招呼的卡片”
    let changed = ops::set(
        &registry,
        &rig,
        &history,
        &Caller::companion(),
        &[SetChange {
            key: "automation.hello.greet-card.enabled".into(),
            value: json!(false),
        }],
        "玩家说别放卡片了",
    )
    .unwrap();
    let id = changed.change_id.clone().unwrap();
    let off =
        json!({"greet-aloud": true, "greet-ask": false, "greet-card": false, "greet-chat": false});
    assert!(rig.hello_saw_switches(&off), "config.set 关掉的插件收到了");

    // 玩家点「撤销」
    ops::revert(
        &registry,
        &rig,
        &history,
        &Caller::Player,
        &RevertTarget::Change(id),
        None,
    )
    .unwrap();
    assert!(rig.hello_saw_switches(&initial), "撤销的插件也收到了");

    // 英雄联盟的“海斗三选一”：关掉以后宿主记着（它没起来，起来时给它）
    ops::set(
        &registry,
        &rig,
        &history,
        &Caller::Player,
        &[SetChange {
            key: "automation.lol.augment-pick.enabled".into(),
            value: json!(false),
        }],
        "玩家说海斗三选一不用看了",
    )
    .unwrap();
    assert!(!rig.host.automation_switches("lol").unwrap()["augment-pick"]);
    rig.shutdown();
}

/// 改了源码复制出来的那条还开着：插件那边照旧当开着（复制的那条还在用同样的事件）；复制的那条也关了才算关。
#[test]
fn a_forked_copy_keeps_the_switch_on() {
    let rig = Rig::new();
    let card = "hello.greet-card";
    let original = rig.library.get(card).unwrap();
    let mut draft = draft_of(&original);
    let kotone_script::library::AutomationBody::Program(program) = &mut draft.action;
    program.source = format!("{}\n-- 玩家改了一行\n", program.source);
    let settings = rig.shell.repo.snapshot();
    let copy = rig
        .library
        .save(
            draft,
            kotone_script::library::CreatedBy::User,
            &events(&rig.host, &settings),
        )
        .unwrap();
    crate::automation::follow_switches(&rig.host, &rig.library);
    assert_eq!(rig.library.switches()[card], json!(false), "原来那条关掉了");
    assert!(
        rig.host.automation_switches("hello").unwrap()["greet-card"],
        "复制的那条开着：照旧"
    );
    // 复制的那条也关了（触发关掉）
    let mut draft = draft_of(&copy);
    if let Some(on) = draft.on.as_mut() {
        on.set_enabled(false);
    }
    rig.library
        .save(
            draft,
            kotone_script::library::CreatedBy::User,
            &events(&rig.host, &settings),
        )
        .unwrap();
    crate::automation::follow_switches(&rig.host, &rig.library);
    assert!(!rig.host.automation_switches("hello").unwrap()["greet-card"]);
    rig.shutdown();
}

/// 照现在的样子拼一份草稿（「自动化」页保存时交来的那种）。
fn draft_of(a: &kotone_script::library::Automation) -> kotone_script::library::AutomationDraft {
    kotone_script::library::AutomationDraft {
        id: Some(a.id.clone()),
        name: a.name.clone(),
        description: a.description.clone(),
        params: a.params.clone(),
        action: a.action.clone(),
        schedule: a.schedule.clone(),
        on: a.on.clone(),
    }
}

/// 去掉注释行（`//` 开头的，含文档注释）：注释掉的代码不算数（第三批复审）。
fn code_only(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 自动化程序里的 `ocr()`（`DesktopHost::ocr`，要 `AppHandle`，照源码锁住）跟着程序的停止：识别带的是接到程序
/// `Cancel::token()` 上的 `OcrCancel::linked`，停下时排着的那一次出队（第三批审查；出队的行为见
/// `foundation::ocr_queue` 的 `a_stopped_automation_leaves_the_queue`）。
#[test]
fn the_program_ocr_follows_the_program_stop() {
    let program = code_only(include_str!("program.rs"));
    let ocr = &program[program
        .find("    fn ocr(&self, region: Region)")
        .expect("找不到 DesktopHost::ocr")..];
    let ocr = &ocr[..ocr.find("\n    }\n").expect("ocr 没收尾")];
    let token = ocr
        .find("let token = self.cancel.token();")
        .expect("不拿程序的停止标记了");
    let linked = ocr
        .find("OcrCancel::linked(move || token.is_cancelled())")
        .expect("识别不跟着程序的停止了");
    let used = ocr
        .find("ocr_image_with(&self.app, crop, &cancel)")
        .expect("识别没带这个取消");
    assert!(token < linked && linked < used, "{ocr}");
}

/// 11f 的真入口（第三批审查）：自带的自动化开关会变的每一处（「自动化」页改实例、存、删、确认工具、忘掉确认、卸插件、
/// 自带的自动化刷新）存完都把全量开关交给插件（`switches_follow`）。这些入口要 `AppHandle`，测不了真的调用，照源码锁住。
#[test]
fn every_real_entry_tells_plugins_their_switches() {
    fn body<'a>(source: &'a str, signature: &str) -> &'a str {
        let start = source
            .find(signature)
            .unwrap_or_else(|| panic!("找不到 {signature}"));
        let rest = &source[start + signature.len()..];
        let end = [
            "\n    fn ",
            "\nfn ",
            "\npub fn ",
            "\npub(crate) fn ",
            "\npub(super) fn ",
        ]
        .iter()
        .filter_map(|next| rest.find(next))
        .min()
        .unwrap_or(rest.len());
        &rest[..end]
    }
    let automation = code_only(include_str!("saved.rs"));
    let automation = automation.as_str();
    for signature in [
        "\npub fn set_instance(",
        "\npub(super) fn store(",
        "\npub fn delete(",
        "\npub(super) fn confirm_tools(",
        "\npub fn forget_confirmations(",
        "\npub(crate) fn plugin_removed(",
    ] {
        assert!(
            body(automation, signature).contains("switches_follow(app)"),
            "{} 不把开关交给插件了",
            signature.trim()
        );
    }
    assert!(
        body(&code_only(include_str!("bundled.rs")), "\npub fn refresh(")
            .contains("switches_follow(app)"),
        "bundled::refresh 不把开关交给插件了"
    );
}
