//! `config.search` / `set` / `diff` / `revert` 的纯逻辑（ADR 073 第 2 期）。端到端（最近输出 → 查 → 改 → 偏离 → 撤销）在
//! `crates/kotone-core/tests/config_tools.rs`。

use std::sync::{Arc, RwLock};

use serde_json::{json, Value};

use super::*;
use crate::catalog::Author;
use crate::config::registry::{self, Entry, Registry};
use crate::config::spec::{FieldKind, FieldSpec};
use crate::settings::{Settings, SettingsRepository};

const MERGE: &str = "kotone.output.speech.merge_window_ms";
const MAX_ITEMS: &str = "kotone.output.speech.merge_max_items";
const QUEUE: &str = "kotone.output.speech.queue_max_len";

struct Fixture {
    _dir: tempfile::TempDir,
    store: SettingsRepository,
    history: History,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = SettingsRepository::new_at(
        Arc::new(RwLock::new(Settings::default())),
        dir.path().join("config.json"),
    );
    let history = History::at(dir.path().join("config-history.jsonl"));
    Fixture {
        _dir: dir,
        store,
        history,
    }
}

fn json(settings: &Settings) -> Value {
    serde_json::to_value(settings).unwrap()
}

fn change(key: &str, value: Value) -> SetChange {
    SetChange {
        key: key.into(),
        value,
    }
}

fn kotone() -> &'static Registry {
    registry::kotone()
}

fn spec(key: &str, kind: FieldKind) -> FieldSpec {
    FieldSpec {
        key: key.into(),
        kind,
        label: "测试项".into(),
        description: "测试用".into(),
        options: Vec::new(),
        default: None,
        required: false,
        min: None,
        max: None,
        show_if: None,
        group: None,
        common: true,
        tags: Vec::new(),
        effect: Default::default(),
    }
}

/// 一份带凭据、权限、插件设置的目录（地基的目录里现在没有 `secret`；插件的 `secret` 第 3 期起由外壳拼进来，这里手写一个）。
fn with_secrets() -> Registry {
    let mut registry = Registry::new();
    registry
        .register(Entry::settings(
            "fake.token",
            spec("kotone.fake.token", FieldKind::Secret),
            None,
        ))
        .unwrap();
    let mut mode = spec("kotone.agent.permissions.mode", FieldKind::Enum);
    mode.options = vec!["default".into(), "allow-all".into()];
    registry
        .register(Entry::settings("agent.permissions.mode", mode, None))
        .unwrap();
    registry
        .register(Entry {
            spec: spec("plugin.farm.token", FieldKind::Secret),
            store: registry::Store::PluginSettings {
                plugin: "farm".into(),
            },
            page: None,
            except: Vec::new(),
        })
        .unwrap();
    registry
}

/// 口语也查得到：“合并 推送”命中说话队列的几项，名字、标签命中的排前面；“推送太吵了”这种没空格的说法带着标签也算。
#[test]
fn search_finds_the_speech_queue_by_words_and_tags() {
    let settings = serde_json::to_value(Settings::default()).unwrap();
    let found = search(kotone(), &settings, "合并 推送", None, false);
    let keys: Vec<&str> = found
        .fields
        .iter()
        .map(|f| f["key"].as_str().unwrap())
        .collect();
    assert!(keys[..2].contains(&MERGE), "{keys:?}");
    assert!(keys[..2].contains(&MAX_ITEMS), "{keys:?}");
    let first = &found.fields[0];
    for field in [
        "label",
        "description",
        "kind",
        "default",
        "value",
        "modified",
        "settable",
    ] {
        assert!(first.get(field).is_some(), "{field}: {first}");
    }
    assert_eq!(first["modified"], false);
    assert_eq!(first["settable"], true);
    let loud = search(kotone(), &settings, "推送太吵了", None, false);
    assert!(loud.fields.iter().any(|f| f["key"] == MERGE), "{loud:?}");
    // 按命名空间、键的前缀
    let speech = search(
        kotone(),
        &settings,
        "",
        Some("kotone.output.speech.*"),
        false,
    );
    assert_eq!(speech.total, 4);
    assert!(search(kotone(), &settings, "", Some("kotone.output.speech"), false).total == 4);
    // 只有地基的目录（没装插件桥上的插件）：插件、自动化查不到，说明为什么（第 3 期起装了的查得到，见 plugin_and_automation_*）
    let plugin = search(kotone(), &settings, "成装", Some("plugin"), false);
    assert_eq!(plugin.total, 0);
    assert!(plugin.note.unwrap().contains("现在装着的插件里没有"));
}

/// 一次最多给 20 条；只要改过的。
#[test]
fn search_is_capped_and_can_show_only_modified() {
    let settings = serde_json::to_value(Settings::default()).unwrap();
    let all = search(kotone(), &settings, "", None, false);
    assert_eq!(all.fields.len(), SEARCH_LIMIT);
    assert!(all.total > SEARCH_LIMIT && all.truncated);
    assert_eq!(search(kotone(), &settings, "", None, true).total, 0);
    let mut changed = Settings::default();
    changed.output.speech.merge_window_ms = 800;
    let changed = serde_json::to_value(changed).unwrap();
    let modified = search(kotone(), &changed, "", None, true);
    assert_eq!(modified.total, 1);
    assert_eq!(modified.fields[0]["value"], 800);
    assert_eq!(modified.fields[0]["default"], 300);
}

/// 提权开关、对外工具服务、结构化的值查得到，但标着不能经 config.set 改、写明为什么。
#[test]
fn search_says_what_cannot_be_set() {
    let settings = serde_json::to_value(Settings::default()).unwrap();
    for key in [
        "kotone.run_as_admin_on_start",
        "kotone.tool_service.enabled",
        "kotone.plugins.*",
    ] {
        let entry = kotone().get(key).unwrap();
        let shown = describe(kotone(), entry, &settings);
        assert_eq!(shown["settable"], false, "{key}");
        assert!(shown["whyNot"].as_str().unwrap().contains(key), "{key}");
    }
}

/// `secret` 的值从 search / diff / describe 出去都是 `***`，明文一个字都不出去。
#[test]
fn secrets_never_leave_through_search_or_diff() {
    let registry = with_secrets();
    let settings = json!({
        "fake": {"token": "sk-地基明文"},
        "plugins": {"farm": {"settings": {"token": "sk-插件明文"}}}
    });
    let found = search(&registry, &settings, "", None, false);
    assert_eq!(found.total, 3);
    let text = serde_json::to_string(&found).unwrap();
    assert!(!text.contains("明文"), "{text}");
    assert!(text.contains(registry::SECRET_MASK));
    let f = fixture();
    let diffed = diff(&registry, &settings, &f.history, None);
    let text = diffed.to_string();
    assert!(!text.contains("明文"), "{text}");
    assert!(diffed["fields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["value"] == registry::SECRET_MASK));
}

/// 伙伴改两项：一次存好、一条历史（一个 change_id，带调用方、改前改后、原因），回执一句话写清改了什么；diff 只显示这两项，
/// 带上次谁改的、为什么。
#[test]
fn set_writes_once_records_history_and_shows_in_diff() {
    let f = fixture();
    let her = Caller::companion();
    let outcome = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(MERGE, json!(800)), change(MAX_ITEMS, json!(5))],
        "玩家说推送太频繁了",
    )
    .unwrap();
    let id = outcome.change_id.clone().unwrap();
    assert_eq!(
        outcome.summary,
        "把低紧急度提醒合并等待 300 → 800 毫秒；把一次最多合并几条 3 → 5"
    );
    assert_eq!(outcome.changed.len(), 2);
    assert_eq!(
        outcome.paths,
        ["output.speech.mergeWindowMs", "output.speech.mergeMaxItems"]
    );
    assert_eq!(f.store.snapshot().output.speech.merge_window_ms, 800);
    assert_eq!(f.store.snapshot().output.speech.merge_max_items, 5);
    let lines = f.history.find(&id);
    assert_eq!(lines.len(), 2);
    assert!(lines
        .iter()
        .all(|l| l.caller == her && l.reason == "玩家说推送太频繁了"));
    assert_eq!(
        (lines[0].before.clone(), lines[0].after.clone()),
        (Some(json!(300)), Some(json!(800)))
    );
    let settings = f.store.settings();
    let diffed = diff(kotone(), &settings, &f.history, None);
    let fields = diffed["fields"].as_array().unwrap();
    let keys: Vec<&str> = fields.iter().map(|f| f["key"].as_str().unwrap()).collect();
    assert_eq!(keys, [MERGE, MAX_ITEMS]);
    assert_eq!(fields[0]["lastChange"]["changeId"], id.as_str());
    assert_eq!(fields[0]["lastChange"]["reason"], "玩家说推送太频繁了");
    assert_eq!(fields[0]["lastChange"]["caller"]["kind"], "companion");
    assert_eq!(fields[0]["default"], 300);
    // 只看说话队列那一组
    assert_eq!(
        diff(kotone(), &settings, &f.history, Some("kotone.assistant"))["fields"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    // 改成本来的值：什么都不存、不记
    let same = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(MERGE, json!(800))],
        "再来一次",
    )
    .unwrap();
    assert_eq!(same.change_id, None);
    assert_eq!(same.unchanged, [MERGE]);
    assert_eq!(f.history.read().len(), 2);
}

/// 一项不行整批不写：超范围、类型不对、键不存在、写两次——设置和历史一点都没动，报错把每一项的原因都说了。
#[test]
fn one_bad_change_writes_nothing() {
    let f = fixture();
    let her = Caller::companion();
    for (bad, why) in [
        (change(QUEUE, json!(99)), "范围"),
        (change(QUEUE, json!("很多")), "一个数"),
        (
            change("kotone.output.speech.no_such", json!(1)),
            "config.search",
        ),
        (change(MERGE, json!(500)), "写了两次"),
    ] {
        let error = set(
            kotone(),
            &f.store,
            &f.history,
            &her,
            &[change(MERGE, json!(800)), bad],
            "试试",
        )
        .unwrap_err();
        assert!(
            error.contains(why) && error.starts_with("一项都没改"),
            "{error}"
        );
        assert_eq!(f.store.settings(), json(&Settings::default()));
        assert!(f.history.read().is_empty());
    }
    // 校验过了、存的时候设置自己不收（小数放不进整数）：也是整个不存、不记
    let error = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(MAX_ITEMS, json!(4)), change(MERGE, json!(800.5))],
        "试试",
    )
    .unwrap_err();
    assert!(error.contains("配置项不合法"), "{error}");
    assert_eq!(f.store.settings(), json(&Settings::default()));
    assert!(f.history.read().is_empty());
}

/// 一次最多 10 项，`reason` 必填（空白不算）。
#[test]
fn at_most_ten_changes_and_a_reason() {
    let f = fixture();
    let her = Caller::companion();
    let eleven: Vec<SetChange> = (0..11).map(|n| change(MERGE, json!(n * 10))).collect();
    let error = set(kotone(), &f.store, &f.history, &her, &eleven, "太多了").unwrap_err();
    assert!(error.contains("最多改 10 项"), "{error}");
    for reason in ["", "   "] {
        let error = set(
            kotone(),
            &f.store,
            &f.history,
            &her,
            &[change(MERGE, json!(800))],
            reason,
        )
        .unwrap_err();
        assert!(error.contains("reason 必填"), "{error}");
    }
    assert!(set(kotone(), &f.store, &f.history, &her, &[], "空的").is_err());
    assert_eq!(f.store.settings(), json(&Settings::default()));
    assert!(f.history.read().is_empty());
}

/// 权限表本身、凭据、提权开关、对外工具服务、结构化的值一律拒绝；目录里没有的插件、自动化的键查不到就不改（第 3 期起在目录里的
/// 能改，见 plugin_and_automation_*）；凭据的明文不出现在报错里。
#[test]
fn permissions_secrets_and_elevation_are_refused() {
    let f = fixture();
    let her = Caller::companion();
    for (key, value, why) in [
        ("kotone.run_as_admin_on_start", json!(false), "提权"),
        ("kotone.tool_service.enabled", json!(true), "对外工具服务"),
        (
            "kotone.plugins.*",
            json!({"lol": {"enabled": false}}),
            "结构化",
        ),
        ("kotone.hotkeys.bindings", json!([]), "结构化"),
        // 第 3 期起插件的设置、自动化的参数在目录里，这一份目录里没有这两个插件：查不到就不改
        ("plugin.lol.region", json!("hn1"), "配置目录里没有"),
        (
            "automation.lol.enemy-item.scope",
            json!("key"),
            "配置目录里没有",
        ),
        (
            "kotone.agent.permissions",
            json!({"mode": "allow-all"}),
            "config.search",
        ),
    ] {
        let error = set(
            kotone(),
            &f.store,
            &f.history,
            &her,
            &[change(MERGE, json!(800)), change(key, value)],
            "试试",
        )
        .unwrap_err();
        assert!(error.contains(why), "{key}: {error}");
    }
    assert_eq!(f.store.settings(), json(&Settings::default()));
    // 目录里登记了的凭据、权限表（这一份测试目录）：一样拒绝
    let registry = with_secrets();
    for (key, why) in [
        ("kotone.fake.token", "秘密"),
        ("plugin.farm.token", "秘密"),
        ("kotone.agent.permissions.mode", "权限"),
    ] {
        let error = set(
            &registry,
            &f.store,
            &f.history,
            &her,
            &[change(key, json!("sk-明文"))],
            "试试",
        )
        .unwrap_err();
        assert!(error.contains(why), "{key}: {error}");
        assert!(!error.contains("明文"), "{error}");
    }
    assert!(f.history.read().is_empty());
    // 外部 Agent、自动化也一样（不看调用方）
    for caller in [
        Caller::external_agent("Claude"),
        Caller::automation("a-1", Author::Player),
    ] {
        assert!(set(
            kotone(),
            &f.store,
            &f.history,
            &caller,
            &[change("kotone.run_as_admin_on_start", json!(false))],
            "试试"
        )
        .is_err());
    }
}

/// 按某次改动撤销：恢复到改之前，自己也记一条（`reverts` 指着撤销的那次），所以还能再撤销回来；那几项之后又被改过的不撤。
#[test]
fn revert_restores_and_can_itself_be_reverted() {
    let f = fixture();
    let her = Caller::companion();
    let first = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(MERGE, json!(800)), change(MAX_ITEMS, json!(5))],
        "玩家说推送太频繁了",
    )
    .unwrap();
    let id = first.change_id.unwrap();
    let undo = revert(
        kotone(),
        &f.store,
        &f.history,
        &Caller::Player,
        &RevertTarget::Change(id.clone()),
        None,
    )
    .unwrap();
    assert_eq!(f.store.settings(), json(&Settings::default()));
    assert_eq!(undo.reverts.as_deref(), Some(id.as_str()));
    assert_eq!(
        undo.summary,
        "把低紧急度提醒合并等待 800 → 300 毫秒；把一次最多合并几条 5 → 3"
    );
    let undo_id = undo.change_id.unwrap();
    let lines = f.history.find(&undo_id);
    assert!(lines
        .iter()
        .all(|l| l.caller == Caller::Player && l.reason == format!("撤销 {id}")));
    let settings = f.store.settings();
    assert!(diff(kotone(), &settings, &f.history, None)["fields"]
        .as_array()
        .unwrap()
        .is_empty());
    // 同一次不能撤两遍（现在的值已经不是那次改成的）
    let again = revert(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &RevertTarget::Change(id.clone()),
        None,
    )
    .unwrap_err();
    assert!(again.contains("又改过"), "{again}");
    // 撤销撤销：回到 800 / 5（那次撤销是玩家做的，只有玩家能再撤回来，见 only_the_player_can_revert_what_the_player_did）
    revert(
        kotone(),
        &f.store,
        &f.history,
        &Caller::Player,
        &RevertTarget::Change(undo_id),
        None,
    )
    .unwrap();
    assert_eq!(f.store.snapshot().output.speech.merge_window_ms, 800);
    assert_eq!(f.store.snapshot().output.speech.merge_max_items, 5);
    // 之后又被改过的：整批不撤
    let later = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(MERGE, json!(1200))],
        "再大一点",
    )
    .unwrap();
    let refused = revert(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &RevertTarget::Change(id),
        None,
    );
    assert!(refused.unwrap_err().contains("又改过"));
    assert_eq!(f.store.snapshot().output.speech.merge_window_ms, 1200);
    assert!(later.change_id.is_some());
    // 找不到的
    assert!(revert(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &RevertTarget::Change("cfg-x".into()),
        None
    )
    .unwrap_err()
    .contains("找不到"));
}

/// 回执撤销以后原地更新：从变更历史里找回那一次（谁改的、哪几项、同一句摘要、原因）。
#[test]
fn a_change_can_be_read_back_for_its_receipt() {
    let f = fixture();
    let her = Caller::companion();
    let done = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(MERGE, json!(800)), change(MAX_ITEMS, json!(5))],
        "玩家说推送太频繁了",
    )
    .unwrap();
    let id = done.change_id.clone().unwrap();
    let back = recorded(kotone(), &f.history, &id).unwrap();
    assert_eq!(back.caller, her);
    assert_eq!(back.items, done.changed);
    assert_eq!(back.summary, done.summary);
    assert_eq!(back.reason, "玩家说推送太频繁了");
    assert!(recorded(kotone(), &f.history, "cfg-x").is_none());
}

/// 按键恢复默认：只动给的那几项，也记历史；已经是默认的不动；不能经这里改的拒绝。
#[test]
fn revert_by_keys_goes_back_to_defaults() {
    let f = fixture();
    let her = Caller::companion();
    set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(MERGE, json!(800)), change(QUEUE, json!(4))],
        "玩家说推送太频繁了",
    )
    .unwrap();
    let back = revert(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &RevertTarget::Keys(vec![MERGE.into(), MAX_ITEMS.into()]),
        Some("玩家说合并等太久"),
    )
    .unwrap();
    assert_eq!(back.changed.len(), 1);
    assert_eq!(back.unchanged, [MAX_ITEMS]);
    assert_eq!(f.store.snapshot().output.speech.merge_window_ms, 300);
    assert_eq!(f.store.snapshot().output.speech.queue_max_len, 4);
    assert_eq!(
        f.history.find(back.change_id.as_ref().unwrap())[0].reason,
        "玩家说合并等太久"
    );
    let refused = revert(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &RevertTarget::Keys(vec![QUEUE.into(), "kotone.run_as_admin_on_start".into()]),
        None,
    )
    .unwrap_err();
    assert!(refused.contains("提权"), "{refused}");
    assert_eq!(f.store.snapshot().output.speech.queue_max_len, 4);
}

/// 回执的那句话：开关写开 / 关，文字加「」，毫秒带单位。
#[test]
fn summaries_read_like_a_sentence() {
    let item = |key: &str, label: &str, before: Value, after: Value| Item {
        key: key.into(),
        label: label.into(),
        before,
        after,
        switch: false,
    };
    assert_eq!(
        summary(&[item(
            "kotone.browser.enabled",
            "内置浏览器",
            json!(true),
            json!(false)
        )]),
        "把内置浏览器 开 → 关"
    );
    assert_eq!(
        summary(&[item(
            "kotone.assistant.call_mode",
            "呼叫方式",
            json!("auto"),
            json!("")
        )]),
        "把呼叫方式 「自动」 → 空"
    );
}

/// 第 4 步 8f 审查：插件带的自动化的参数，回执带上是哪条（目录里那一项位置的最后一段）——“把「装备提醒」的范围 「every」 →
/// 「key」”；插件的设置、Kotone 自己的照旧；没有位置的自动化参数照旧只写参数名。
#[test]
fn receipts_name_the_automation_of_a_param() {
    let mut scope = spec("automation.demo.alerts.scope", FieldKind::Enum);
    scope.label = "范围".into();
    let mut tone = spec("plugin.demo.tone", FieldKind::String);
    tone.label = "语气".into();
    let mut bare = spec("automation.demo.bare.level", FieldKind::Number);
    bare.label = "等级".into();
    let registry = registry::with_foundation(vec![
        Entry::automation(
            "demo.alerts",
            scope,
            Some("自动化 → 示例 → 装备提醒".into()),
        ),
        Entry::plugin("demo", tone, Some("插件 → 示例 → 设置".into())),
        Entry::automation("demo.bare", bare, None),
    ]);
    let item = |key: &str, label: &str, before: Value, after: Value| Item {
        key: key.into(),
        label: label.into(),
        before,
        after,
        switch: false,
    };
    let items = [
        item(
            "automation.demo.alerts.scope",
            "范围",
            json!("every"),
            json!("key"),
        ),
        item("plugin.demo.tone", "语气", json!("随意"), json!("正式")),
        item("automation.demo.bare.level", "等级", json!(1), json!(2)),
        item(
            "kotone.browser.enabled",
            "内置浏览器",
            json!(true),
            json!(false),
        ),
    ];
    assert_eq!(
        summary_in(&registry, &items),
        "把「装备提醒」的范围 「every」 → 「key」；把语气 「随意」 → 「正式」；把等级 1 → 2；把内置浏览器 开 → 关"
    );
    // 不看目录的那一种照旧
    assert_eq!(summary(&items[..1]), "把范围 「every」 → 「key」");
}

/// 能经 `config.set` / `config.revert` 直接改的键整张锁住（审查后从黑名单改成白名单，待玩家定）：新加的设置默认不在里面，要放进来
/// 得改 `foundation::AGENT_SETTABLE` 和这张表。
#[test]
fn only_the_allowlist_can_be_set_directly() {
    let mut settable: Vec<&str> = kotone()
        .entries()
        .iter()
        .filter(|e| refusal(e).is_none())
        .map(|e| e.key())
        .collect();
    settable.sort_unstable();
    assert_eq!(
        settable,
        [
            "kotone.assistant.speech_rate",
            "kotone.assistant.speech_volume",
            "kotone.output.bubble.card_mode",
            "kotone.output.chat_stream_fold",
            "kotone.output.danmaku.color",
            "kotone.output.danmaku.emote",
            "kotone.output.danmaku.font_size",
            "kotone.output.danmaku.opacity_percent",
            "kotone.output.danmaku.speed_px_per_sec",
            "kotone.output.danmaku.top_offset_px",
            "kotone.output.speech.interrupt_min_urgency",
            "kotone.output.speech.merge_max_items",
            "kotone.output.speech.merge_window_ms",
            "kotone.output.speech.queue_max_len",
            "kotone.radial_menu.deadzone_px",
            "kotone.radial_menu.enabled",
            "kotone.radial_menu.sound_enabled",
            "kotone.radial_menu.sound_volume",
            "kotone.sound_feedback.record.enabled",
            "kotone.sound_feedback.record.sound_id",
            "kotone.sound_feedback.record.volume",
        ]
    );
    // 白名单上的每一个键都在目录里（写错名字不会悄悄少一项）
    for key in crate::config::foundation::AGENT_SETTABLE {
        assert!(kotone().get(key).is_some(), "{key}");
    }
    // 审查时实测能不问就改的几项：现在都拒绝，指她用 settings.update（会先问玩家）
    let f = fixture();
    let her = Caller::companion();
    for (key, value) in [
        ("kotone.agent.safety_check", json!(false)),
        ("kotone.hotkeys.hold_ms", json!(500)),
        ("kotone.hotkey_backend", json!("hook")),
        ("kotone.assistant.route", json!("agent")),
        ("kotone.assistant.companion.auto_send", json!(true)),
        ("kotone.browser.enabled", json!(false)),
        (
            "kotone.download.gh_proxy",
            json!("https://example.invalid/"),
        ),
        ("kotone.ui.update_prompt_disabled", json!(true)),
        ("kotone.diagnostics.recording", json!(true)),
        ("kotone.vad.threshold", json!(0.6)),
    ] {
        assert!(kotone().get(key).is_some(), "{key}");
        let error = set(
            kotone(),
            &f.store,
            &f.history,
            &her,
            &[change(key, value)],
            "试试",
        )
        .unwrap_err();
        assert!(
            error.contains("settings.update") && error.contains("先问玩家"),
            "{key}: {error}"
        );
        let shown = describe(kotone(), kotone().get(key).unwrap(), &f.store.settings());
        assert_eq!(shown["settable"], false, "{key}");
    }
    assert_eq!(f.store.settings(), json(&Settings::default()));
    assert!(f.history.read().is_empty());
}

/// 白名单里的数值项都有范围（min、max），超了整批不改；说明表里写了范围的别的数值项也带上（`vad.threshold` 设 50 不再被接受）。
#[test]
fn allowlisted_numbers_have_a_range() {
    for key in crate::config::foundation::AGENT_SETTABLE {
        let spec = &kotone().get(key).unwrap().spec;
        if spec.kind == FieldKind::Number {
            assert!(
                spec.min.is_some() && spec.max.is_some(),
                "{key}: {:?} {:?}",
                spec.min,
                spec.max
            );
        }
    }
    let threshold = &kotone().get("kotone.vad.threshold").unwrap().spec;
    assert_eq!((threshold.min, threshold.max), (Some(0.0), Some(1.0)));
    assert!(threshold.check(&json!(50)).is_err());
    let f = fixture();
    for (key, bad) in [
        ("kotone.assistant.speech_volume", json!(150)),
        ("kotone.assistant.speech_rate", json!(-11)),
        ("kotone.output.danmaku.font_size", json!(8)),
        ("kotone.output.danmaku.opacity_percent", json!(9)),
        ("kotone.output.danmaku.speed_px_per_sec", json!(601)),
        ("kotone.output.danmaku.top_offset_px", json!(-1)),
        ("kotone.sound_feedback.record.volume", json!(101)),
    ] {
        let error = set(
            kotone(),
            &f.store,
            &f.history,
            &Caller::companion(),
            &[change(key, bad)],
            "试试",
        )
        .unwrap_err();
        assert!(error.contains(key), "{key}: {error}");
    }
    assert_eq!(f.store.settings(), json(&Settings::default()));
}

/// 凭据库写不进去时留在配置里的明文 Key（`engineOptions.online-asr.accessToken`……）：search / diff 出去是 `***`，别的字段照常。
#[test]
fn keys_left_inside_engine_options_are_masked() {
    let mut settings = json(&Settings::default());
    settings["engineOptions"] = json!({
        "online-asr": {"accessToken": "明文-火山", "apiSecret": "明文-讯飞", "model": "volcano-asr"},
        "openai-compat-tts": {"apiKey": "明文-兼容", "voice": "alloy"},
        "sherpa-streaming": {"provider": "cpu", "accessToken": ""}
    });
    let found = search(
        kotone(),
        &settings,
        "",
        Some("kotone.engine_options"),
        false,
    );
    assert!(found.total >= 1, "{found:?}");
    let text = serde_json::to_string(&found).unwrap();
    assert!(!text.contains("明文"), "{text}");
    let value = &found.fields[0]["value"];
    assert_eq!(value["online-asr"]["accessToken"], registry::SECRET_MASK);
    assert_eq!(value["online-asr"]["apiSecret"], registry::SECRET_MASK);
    assert_eq!(value["online-asr"]["model"], "volcano-asr");
    assert_eq!(value["openai-compat-tts"]["apiKey"], registry::SECRET_MASK);
    assert_eq!(value["openai-compat-tts"]["voice"], "alloy");
    assert_eq!(value["sherpa-streaming"]["accessToken"], "");
    let f = fixture();
    let diffed = diff(kotone(), &settings, &f.history, None);
    let text = diffed.to_string();
    assert!(!text.contains("明文"), "{text}");
    assert!(diffed["fields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["key"] == "kotone.engine_options.*"
            && f["value"]["online-asr"]["accessToken"] == registry::SECRET_MASK));
}

/// 先记变更历史再存设置：历史记不上就一项都不改（改了却撤销不了不行）；改成了就一定有 change_id（回执一定有得放）。
#[test]
fn a_history_that_cannot_be_written_changes_nothing() {
    let f = fixture();
    // 历史文件的位置是个目录：写不进去
    let broken = History::at(f._dir.path());
    let error = set(
        kotone(),
        &f.store,
        &broken,
        &Caller::companion(),
        &[change(MERGE, json!(800))],
        "玩家说推送太频繁了",
    )
    .unwrap_err();
    assert!(
        error.contains("变更历史") && error.contains("一项都没改"),
        "{error}"
    );
    assert_eq!(f.store.settings(), json(&Settings::default()));
    // 能写的时候：改成了就有 change_id
    let done = set(
        kotone(),
        &f.store,
        &f.history,
        &Caller::companion(),
        &[change(MERGE, json!(800))],
        "玩家说推送太频繁了",
    )
    .unwrap();
    assert!(done.change_id.is_some() && !done.changed.is_empty());
}

/// 存的时候在保存事务里再比一次改之前的值：读完以后设置页又改了那一项，这次整个不存，刚记的历史也拿掉。
#[test]
fn a_change_made_elsewhere_meanwhile_stops_the_save() {
    struct Racing<'a> {
        inner: &'a SettingsRepository,
    }
    impl Store for Racing<'_> {
        fn settings(&self) -> Value {
            self.inner.settings()
        }
        fn preview(&self, patch: &Value) -> Result<Value, String> {
            self.inner.preview(patch)
        }
        fn apply(&self, patch: &Value, expect: &[(String, Value)]) -> Result<Value, String> {
            // 设置页恰好在这时存了
            self.inner
                .apply(&json!({"output": {"speech": {"mergeWindowMs": 1200}}}), &[])
                .unwrap();
            self.inner.apply(patch, expect)
        }
    }
    let f = fixture();
    let racing = Racing { inner: &f.store };
    let error = set(
        kotone(),
        &racing,
        &f.history,
        &Caller::companion(),
        &[change(MERGE, json!(800))],
        "玩家说推送太频繁了",
    )
    .unwrap_err();
    assert!(error.contains("刚被别处改过"), "{error}");
    assert_eq!(f.store.snapshot().output.speech.merge_window_ms, 1200);
    assert!(f.history.read().is_empty(), "{:?}", f.history.read());
}

/// 几个线程同时改同一项：一个接一个做，历史里每一次的“改之前”都是上一次改成的，最后的值是最后一次改成的。
#[test]
fn concurrent_sets_keep_the_history_true() {
    let f = fixture();
    std::thread::scope(|scope| {
        for i in 0..8 {
            let (store, history) = (&f.store, &f.history);
            scope.spawn(move || {
                set(
                    kotone(),
                    store,
                    history,
                    &Caller::companion(),
                    &[change(MERGE, json!(400 + i * 100))],
                    "并发",
                )
                .unwrap();
            });
        }
    });
    let lines: Vec<_> = f
        .history
        .read()
        .into_iter()
        .filter(|l| l.key == MERGE)
        .collect();
    assert_eq!(lines.len(), 8);
    assert_eq!(lines[0].before, Some(json!(300)));
    for pair in lines.windows(2) {
        assert_eq!(pair[1].before, pair[0].after, "{lines:?}");
    }
    assert_eq!(
        Some(json!(f.store.snapshot().output.speech.merge_window_ms)),
        lines[7].after
    );
}

/// 玩家自己做的那一次（例如回执上点的「撤销」）她、外部 Agent、自动化都不能经 config.revert 推翻；玩家自己可以。
#[test]
fn only_the_player_can_revert_what_the_player_did() {
    let f = fixture();
    let her = Caller::companion();
    let set_by_her = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(MERGE, json!(800))],
        "玩家说推送太频繁了",
    )
    .unwrap();
    let undo = revert(
        kotone(),
        &f.store,
        &f.history,
        &Caller::Player,
        &RevertTarget::Change(set_by_her.change_id.unwrap()),
        None,
    )
    .unwrap();
    let undo_id = undo.change_id.unwrap();
    for caller in [
        her.clone(),
        Caller::external_agent("Claude"),
        Caller::automation("a-1", Author::Player),
    ] {
        let error = revert(
            kotone(),
            &f.store,
            &f.history,
            &caller,
            &RevertTarget::Change(undo_id.clone()),
            None,
        )
        .unwrap_err();
        assert!(error.contains("玩家自己做的"), "{caller:?}: {error}");
    }
    assert_eq!(f.store.snapshot().output.speech.merge_window_ms, 300);
    assert!(revert(
        kotone(),
        &f.store,
        &f.history,
        &Caller::Player,
        &RevertTarget::Change(undo_id),
        None,
    )
    .is_ok());
    assert_eq!(f.store.snapshot().output.speech.merge_window_ms, 800);
}

/// diff 的“上次谁改的”只在那次改成的就是现在的值时才附上；后来在设置页改过的注明“后来在别处改过”。
#[test]
fn diff_names_the_last_change_only_while_it_still_holds() {
    let f = fixture();
    set(
        kotone(),
        &f.store,
        &f.history,
        &Caller::companion(),
        &[change(MERGE, json!(800))],
        "玩家说推送太频繁了",
    )
    .unwrap();
    let held = diff(kotone(), &f.store.settings(), &f.history, None);
    assert!(held["fields"][0].get("lastChange").is_some(), "{held}");
    assert!(
        held["fields"][0].get("changedElsewhere").is_none(),
        "{held}"
    );
    // 设置页改成了别的（不记变更历史）
    f.store
        .apply(&json!({"output": {"speech": {"mergeWindowMs": 1200}}}), &[])
        .unwrap();
    let moved = diff(kotone(), &f.store.settings(), &f.history, None);
    let field = &moved["fields"][0];
    assert_eq!(field["key"], MERGE);
    assert!(field.get("lastChange").is_none(), "{moved}");
    assert!(
        field["changedElsewhere"]
            .as_str()
            .unwrap()
            .contains("后来在别处改过"),
        "{moved}"
    );
}

/// 按设置的类型往返以后再比：`f32` 存的 0.6 再设 0.6 不出空回执（算没改）；数按精度写，不写 0.6000000238。
#[test]
fn values_are_compared_and_shown_as_they_are_stored() {
    let f = fixture();
    f.store
        .apply(&json!({"vad": {"threshold": 0.6}}), &[])
        .unwrap();
    let settings = f.store.settings();
    let key = "kotone.vad.threshold";
    let entry = kotone().get(key).unwrap();
    let stored = kotone().current(key, &settings).unwrap();
    assert_ne!(stored, json!(0.6), "f32 往返以后不是 0.6 这个 f64");
    // 跳过白名单（vad.threshold 不在里面），直接看保存那一步怎么比
    let planned = vec![Planned {
        entry,
        before: stored.clone(),
        after: json!(0.6),
    }];
    let outcome = commit(
        kotone(),
        &f.store,
        &f.history,
        &Caller::companion(),
        &settings,
        planned,
        "再设一次",
        None,
    )
    .unwrap();
    assert_eq!(outcome.change_id, None);
    assert!(outcome.changed.is_empty());
    assert_eq!(outcome.unchanged, [key]);
    assert!(f.history.read().is_empty());
    assert_eq!(value_text(&stored), "0.6");
    assert_eq!(value_text(&json!(0.25)), "0.25");
    assert_eq!(value_text(&json!(800)), "800");
    assert_eq!(value_text(&json!(-0.0000001)), "0");
}

/// 回执的那句话：选项写名字不写 id，英文、数字开头的名字和“把”之间空一格。
/// 审查第 5 条：查出来的一项带选项的名字（界面上显示名字，不显示 `one-shot` 这种 id；和回执摘要同一份名字）；整组映射里不归它管的
/// 成员只写给伙伴（`agentNote`），玩家看得到的说明里没有。
#[test]
fn described_fields_name_their_options_and_keep_agent_notes_apart() {
    let registry = kotone();
    let settings = json(&Settings::default());
    let call_mode = describe(
        registry,
        registry.get("kotone.assistant.call_mode").unwrap(),
        &settings,
    );
    assert_eq!(call_mode["optionNames"]["one-shot"], "说一句就走");
    assert_eq!(call_mode["optionNames"]["auto"], "自动");
    assert_eq!(
        call_mode["optionNames"].as_object().unwrap().len(),
        call_mode["options"].as_array().unwrap().len()
    );
    assert_eq!(
        option_text("kotone.assistant.call_mode", &json!("one-shot")),
        "「说一句就走」"
    );
    let plugins = describe(
        registry,
        registry.get("kotone.plugins.*").unwrap(),
        &settings,
    );
    let description = plugins["description"].as_str().unwrap();
    assert!(!description.contains("plugin.<"), "{description}");
    assert!(!description.contains("settingsVersion"), "{description}");
    let note = plugins["agentNote"].as_str().unwrap();
    assert!(note.contains("settings、settingsVersion"), "{note}");
    assert!(note.contains("plugin.<插件 id>.*"), "{note}");
    // 没有选项名字、没有不归它管的成员的：不多给
    let merge = describe(registry, registry.get(MERGE).unwrap(), &settings);
    assert!(merge.get("optionNames").is_none());
    assert!(merge.get("agentNote").is_none());
}

#[test]
fn summaries_use_option_names_and_spacing() {
    let item = |key: &str, label: &str, before: Value, after: Value| Item {
        key: key.into(),
        label: label.into(),
        before,
        after,
        switch: false,
    };
    assert_eq!(
        summary(&[item(
            "kotone.output.danmaku.emote",
            "弹幕琴音表情",
            json!("hello"),
            json!("cheering")
        )]),
        "把弹幕琴音表情 「打招呼」 → 「加油」"
    );
    assert_eq!(
        summary(&[item(
            "kotone.agent.safety_check",
            "DeepSeek 内容审核",
            json!(true),
            json!(false)
        )]),
        "把 DeepSeek 内容审核 开 → 关"
    );
    // 不在可选值里的照原样
    assert_eq!(
        summary(&[item(
            "kotone.output.danmaku.emote",
            "弹幕琴音表情",
            json!("none"),
            json!("wave")
        )]),
        "把弹幕琴音表情 「不显示」 → 「wave」"
    );
}

// ---------- 第 3 期：插件的设置、自动化的参数 ----------

const TONE: &str = "plugin.farm.tone";
const GREETING: &str = "plugin.farm.greeting";
const TOKEN: &str = "plugin.farm.token";
const SCOPE: &str = "automation.lol.enemy-item.scope";
const SECRET: &str = "sk-明文-4242";
const MOOD: &str = "plugin.zoo.mood";
const ZOO_HOME: &str = "plugin.zoo.home";
const ZOO_LAUNCHER: &str = "plugin.zoo.launcher";

/// 外壳那样的存放处：地基的设置在设置仓库里（插件的设置也在里面，`plugins.<id>.settings`），自动化实例改过的参数另放，
/// 凭据库里存着哪些插件 `secret` 只给键。`fail_params`：自动化库存不进去（磁盘满了之类）。
///
/// 插件的设置照插件页那条路存（[`Store::apply_plugin`] = 先跑插件的保存前测试）：`test_fails` 里的插件测试不过；
/// `net_down_after_test`：有一个测试不过以后，所有插件的测试都过不了（例如断网了）。往回退走 [`Store::restore_plugin`]（不跑测试），
/// `fail_restore`：连按原样写回也写不进去。`calls` 按先后记下每一次存（`params:<实例>`、`settings`、`plugin:<插件>`、
/// `restore:<插件>`）。
struct Mixed {
    f: Fixture,
    params: std::sync::Mutex<Map<String, Value>>,
    /// 插件带的自动化开不开（收尾小修 11c；空的照默认）。
    switches: std::sync::Mutex<Map<String, Value>>,
    secrets_set: Vec<String>,
    fail_params: std::sync::atomic::AtomicBool,
    fail_switch: std::sync::atomic::AtomicBool,
    test_fails: std::sync::Mutex<std::collections::BTreeSet<String>>,
    net_down_after_test: std::sync::atomic::AtomicBool,
    fail_restore: std::sync::atomic::AtomicBool,
    calls: std::sync::Mutex<Vec<String>>,
}

impl Mixed {
    /// 变更历史照整份目录判 `secret`（和外壳一样）。
    fn new() -> Self {
        let mut f = fixture();
        f.history =
            History::at(f._dir.path().join("config-history.jsonl")).with_registry(Arc::new(full()));
        Self {
            f,
            params: Default::default(),
            switches: Default::default(),
            secrets_set: vec![TOKEN.into()],
            fail_params: Default::default(),
            fail_switch: Default::default(),
            test_fails: Default::default(),
            net_down_after_test: Default::default(),
            fail_restore: Default::default(),
            calls: Default::default(),
        }
    }

    fn plugin_values(&self) -> Map<String, Value> {
        self.values_of("farm")
    }

    fn values_of(&self, plugin: &str) -> Map<String, Value> {
        self.f
            .store
            .snapshot()
            .plugins
            .get(plugin)
            .map(|p| p.settings.clone())
            .unwrap_or_default()
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn call(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }
}

impl Store for Mixed {
    fn settings(&self) -> Value {
        registry::with_switches(
            registry::snapshot(
                json(&self.f.store.snapshot()),
                self.params.lock().unwrap().clone(),
                self.secrets_set.clone(),
            ),
            self.switches.lock().unwrap().clone(),
        )
    }
    fn preview(&self, patch: &Value) -> Result<Value, String> {
        self.f.store.preview(patch)
    }
    fn apply(&self, patch: &Value, expect: &[(String, Value)]) -> Result<Value, String> {
        self.call("settings".into());
        self.f.store.apply(patch, expect)
    }
    fn apply_plugin(&self, plugin: &str, values: &Map<String, Value>) -> Result<(), String> {
        self.call(format!("plugin:{plugin}"));
        let mut failing = self.test_fails.lock().unwrap();
        if failing.contains(plugin) {
            if self
                .net_down_after_test
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                failing.extend(["farm".to_string(), "zoo".to_string()]);
            }
            return Err(format!("{plugin} 的保存前测试没过：连不上"));
        }
        drop(failing);
        self.f.store.apply_plugin(plugin, values)
    }
    fn restore_plugin(&self, plugin: &str, values: &Map<String, Value>) -> Result<(), String> {
        self.call(format!("restore:{plugin}"));
        if self.fail_restore.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("设置文件写不进去".into());
        }
        self.f.store.apply_plugin(plugin, values)
    }
    fn apply_params(&self, automation: &str, params: &Map<String, Value>) -> Result<(), String> {
        self.call(format!("params:{automation}"));
        if self.fail_params.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("自动化库写不进去".into());
        }
        let mut all = self.params.lock().unwrap();
        let mine = all
            .entry(automation.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        let map = mine.as_object_mut().unwrap();
        for (short, value) in params {
            if value.is_null() {
                map.remove(short);
            } else {
                map.insert(short.clone(), value.clone());
            }
        }
        if map.is_empty() {
            all.remove(automation);
        }
        Ok(())
    }
    fn apply_switch(&self, automation: &str, enabled: bool) -> Result<(), String> {
        self.call(format!("switch:{automation}:{enabled}"));
        if self.fail_switch.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("自动化库写不进去（开关）".into());
        }
        self.switches
            .lock()
            .unwrap()
            .insert(automation.to_string(), Value::Bool(enabled));
        Ok(())
    }
}

/// 地基的 + 两个插件（farm：问候语、语气、口令；zoo：心情、一个文件夹、一个文件）的设置 + 英雄联盟带的一条自动化（enemy-item）
/// 的参数。
fn full() -> Registry {
    let mut greeting = spec(GREETING, FieldKind::String);
    greeting.label = "问候语".into();
    greeting.default = Some(json!("你好"));
    let mut tone = spec(TONE, FieldKind::Enum);
    tone.label = "语气".into();
    tone.options = vec!["随意".into(), "正式".into()];
    tone.default = Some(json!("随意"));
    let token = spec(TOKEN, FieldKind::Secret);
    let mut scope = spec(SCOPE, FieldKind::Enum);
    scope.label = "报哪些装备".into();
    scope.description = "全部装备还是只报关键装备".into();
    scope.options = vec!["all".into(), "key".into()];
    scope.default = Some(json!("all"));
    let farm = |s: FieldSpec| Entry::plugin("farm", s, Some("插件 → 农场 → 设置".into()));
    let mut mood = spec(MOOD, FieldKind::Enum);
    mood.label = "心情".into();
    mood.options = vec!["平静".into(), "开心".into()];
    mood.default = Some(json!("平静"));
    let mut home = spec(ZOO_HOME, FieldKind::Directory);
    home.label = "园子在哪".into();
    let mut launcher = spec(ZOO_LAUNCHER, FieldKind::File);
    launcher.label = "启动程序".into();
    let zoo = |s: FieldSpec| Entry::plugin("zoo", s, Some("插件 → 动物园 → 设置".into()));
    registry::with_foundation(vec![
        farm(greeting),
        farm(tone),
        farm(token),
        zoo(mood),
        zoo(home),
        zoo(launcher),
        Entry::automation(
            "lol.enemy-item",
            scope,
            Some("自动化 → 英雄联盟 → 敌人出装".into()),
        ),
    ])
}

/// 验收（ADR 073 第 3 期）：插件的设置、自动化的参数查得到（现在的值、默认值、改没改过、能不能改）、改得了（各自的存放处，只存
/// 非默认）、偏离里只有改了的、撤销完全恢复；和地基的一起改是一次修改。
#[test]
fn plugin_and_automation_entries_are_searched_set_diffed_and_reverted() {
    let m = Mixed::new();
    let registry = full();
    let her = Caller::companion();
    let found = search(&registry, &m.settings(), "语气", None, false);
    let tone = found.fields.iter().find(|f| f["key"] == TONE).unwrap();
    assert_eq!(tone["value"], "随意");
    assert_eq!(tone["default"], "随意");
    assert_eq!(tone["modified"], false);
    assert_eq!(tone["settable"], true);
    assert_eq!(tone["page"], "插件 → 农场 → 设置");
    let items = search(
        &registry,
        &m.settings(),
        "关键装备",
        Some("automation"),
        false,
    );
    assert_eq!(items.total, 1);
    assert_eq!(items.fields[0]["key"], SCOPE);
    assert_eq!(items.note, None);

    let outcome = set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[
            change(MERGE, json!(800)),
            change(TONE, json!("正式")),
            change(SCOPE, json!("key")),
        ],
        "玩家说推送太吵",
    )
    .unwrap();
    let id = outcome.change_id.clone().unwrap();
    assert_eq!(outcome.changed.len(), 3);
    assert!(outcome.summary.contains("语气"), "{}", outcome.summary);
    assert_eq!(outcome.paths, ["output.speech.mergeWindowMs"]);
    assert_eq!(
        m.plugin_values(),
        *json!({"tone": "正式"}).as_object().unwrap()
    );
    assert_eq!(
        *m.params.lock().unwrap(),
        *json!({"lol.enemy-item": {"scope": "key"}})
            .as_object()
            .unwrap()
    );
    let diff = diff(&registry, &m.settings(), &m.f.history, None);
    let keys: Vec<&str> = diff["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["key"].as_str().unwrap())
        .collect();
    // 口令存着（`***`）也算偏离默认，但不是这次改的
    assert_eq!(keys, [MERGE, TONE, TOKEN, SCOPE]);
    let only_mine: Vec<&Value> = diff["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f.get("lastChange").is_some())
        .collect();
    assert_eq!(only_mine.len(), 3);
    assert_eq!(diff["fields"][2]["value"], "***");

    let back = revert(
        &registry,
        &m,
        &m.f.history,
        &Caller::Player,
        &RevertTarget::Change(id.clone()),
        None,
    )
    .unwrap();
    assert_eq!(back.reverts.as_deref(), Some(id.as_str()));
    // 完全恢复：插件的设置、自动化的参数都不再存（只存非默认）
    assert!(m.plugin_values().is_empty(), "{:?}", m.plugin_values());
    assert!(m.params.lock().unwrap().is_empty());
    assert_eq!(
        json(&m.f.store.snapshot())["output"],
        json(&Settings::default())["output"]
    );
    // 改成默认值也是不再存；按键恢复默认一样
    set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[change(SCOPE, json!("key"))],
        "再改",
    )
    .unwrap();
    revert(
        &registry,
        &m,
        &m.f.history,
        &her,
        &RevertTarget::Keys(vec![SCOPE.into()]),
        None,
    )
    .unwrap();
    assert!(m.params.lock().unwrap().is_empty());
    set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[change(TONE, json!("正式"))],
        "再改",
    )
    .unwrap();
    set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[change(TONE, json!("随意"))],
        "改回",
    )
    .unwrap();
    assert!(m.plugin_values().is_empty());
    // 选项外的值、没有的参数：一项都不改
    let error = set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[change(MERGE, json!(900)), change(SCOPE, json!("most"))],
        "试试",
    )
    .unwrap_err();
    assert!(error.contains(SCOPE), "{error}");
    let error = set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[change("automation.lol.enemy-item.colour", json!("red"))],
        "试试",
    )
    .unwrap_err();
    assert!(error.contains("配置目录里没有"), "{error}");
    assert_eq!(
        json(&m.f.store.snapshot())["output"],
        json(&Settings::default())["output"]
    );
}

/// 插件的 `secret`：查、偏离、历史、回执里只有 `***`，不能经 config.set / config.revert 改，说明里也没有明文。
#[test]
fn plugin_secrets_never_show_and_cannot_be_set() {
    let m = Mixed::new();
    let registry = full();
    let found = search(&registry, &m.settings(), "", Some("plugin.farm"), false);
    let token = found.fields.iter().find(|f| f["key"] == TOKEN).unwrap();
    assert_eq!(token["value"], "***");
    assert_eq!(token["settable"], false);
    assert!(token["whyNot"].as_str().unwrap().contains("秘密"));
    for target in [
        Err(change(TOKEN, json!(SECRET))),
        Ok(RevertTarget::Keys(vec![TOKEN.into()])),
    ] {
        let error = match target {
            Err(c) => set(
                &registry,
                &m,
                &m.f.history,
                &Caller::companion(),
                &[c],
                "试试",
            ),
            Ok(t) => revert(&registry, &m, &m.f.history, &Caller::companion(), &t, None),
        }
        .unwrap_err();
        assert!(error.contains("秘密"), "{error}");
        assert!(!error.contains(SECRET), "{error}");
    }
    assert!(m.f.history.read().is_empty());
    let outcome = set(
        &registry,
        &m,
        &m.f.history,
        &Caller::companion(),
        &[change(GREETING, json!("早"))],
        "试试",
    )
    .unwrap();
    let everything = format!(
        "{} {} {} {}",
        serde_json::to_string(&found).unwrap(),
        diff(&registry, &m.settings(), &m.f.history, None),
        serde_json::to_string(&outcome).unwrap(),
        std::fs::read_to_string(m.f._dir.path().join("config-history.jsonl")).unwrap(),
    );
    assert!(!everything.contains(SECRET), "{everything}");
    // 历史照目录判：目录里是普通设置的插件键照常记值（撤销要用），是 secret 的才遮；只有地基目录的历史拿不准，照旧当它是
    let last = m.f.history.read().pop().unwrap();
    assert_eq!(last.key, GREETING);
    assert!(!last.secret);
    assert_eq!(last.after, Some(json!("早")));
    let unsure = History::at(m.f._dir.path().join("other.jsonl"));
    unsure
        .record(vec![Change::new(
            Caller::companion(),
            GREETING.to_string(),
            None,
            Some(json!("早")),
            false,
            "试试",
        )])
        .unwrap();
    assert!(unsure.read()[0].secret);
}

/// 存到一半失败（自动化库写不进去；参数排第一个存，后面的地基的、插件的都还没动）：什么都没改，刚记的那次从历史里拿掉。
#[test]
fn a_failed_save_puts_everything_back() {
    let m = Mixed::new();
    m.fail_params
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let registry = full();
    let error = set(
        &registry,
        &m,
        &m.f.history,
        &Caller::companion(),
        &[
            change(MERGE, json!(800)),
            change(TONE, json!("正式")),
            change(SCOPE, json!("key")),
        ],
        "试试",
    )
    .unwrap_err();
    assert!(error.contains("自动化库写不进去"), "{error}");
    assert!(m.plugin_values().is_empty());
    assert!(m.params.lock().unwrap().is_empty());
    assert_eq!(
        json(&m.f.store.snapshot())["output"],
        json(&Settings::default())["output"]
    );
    assert!(m.f.history.read().is_empty());
}

/// 存的先后：自动化的参数 → 地基的 → 插件（插件的保存前测试可能联网、可能不过，排最后）。第二个插件测试不过、这时候第一个插件
/// 的测试也过不了了（断网）：第一个插件按原样写回（[`Store::restore_plugin`]，不再跑测试）退得回去，地基的、参数也退回去，
/// 一项都没改，历史里没有这一次。
#[test]
fn the_plugins_go_last_and_roll_back_without_their_test() {
    let m = Mixed::new();
    m.test_fails.lock().unwrap().insert("zoo".into());
    m.net_down_after_test
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let registry = full();
    let error = set(
        &registry,
        &m,
        &m.f.history,
        &Caller::companion(),
        &[
            change(MOOD, json!("开心")),
            change(TONE, json!("正式")),
            change(MERGE, json!(800)),
            change(SCOPE, json!("key")),
        ],
        "试试",
    )
    .unwrap_err();
    assert!(error.starts_with(NOTHING_CHANGED), "{error}");
    assert!(error.contains("zoo 的保存前测试没过"), "{error}");
    assert_eq!(
        m.calls(),
        [
            "params:lol.enemy-item",
            "settings",
            "plugin:farm",
            "plugin:zoo",
            // 往回退：倒着来，插件按原样写回
            "restore:farm",
            "settings",
            "params:lol.enemy-item",
        ]
    );
    // 这时候 farm 的测试确实也过不了：照存的那条路退不回去
    assert!(m.apply_plugin("farm", &Map::new()).is_err());
    assert!(m.plugin_values().is_empty(), "{:?}", m.plugin_values());
    assert!(m.values_of("zoo").is_empty());
    assert!(m.params.lock().unwrap().is_empty());
    assert_eq!(
        json(&m.f.store.snapshot())["output"],
        json(&Settings::default())["output"]
    );
    assert!(m.f.history.read().is_empty());
}

/// 往回退也没退成（插件的设置写回不进去）：不说“一项都没改”，照实说哪几项停在了新值；历史里留着只有这几项的那一次，回执照常
/// 出（有 `change_id`），撤销它就改回去。
#[test]
fn a_rollback_that_fails_says_what_stayed_and_can_be_undone() {
    let m = Mixed::new();
    m.test_fails.lock().unwrap().insert("zoo".into());
    m.fail_restore
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let registry = full();
    let outcome = set(
        &registry,
        &m,
        &m.f.history,
        &Caller::companion(),
        &[
            change(MOOD, json!("开心")),
            change(TONE, json!("正式")),
            change(MERGE, json!(800)),
            change(SCOPE, json!("key")),
        ],
        "试试",
    )
    .unwrap();
    let failed = outcome.failed.clone().expect("说了没存成");
    assert!(!failed.contains(NOTHING_CHANGED), "{failed}");
    assert!(failed.contains("zoo 的保存前测试没过"), "{failed}");
    assert!(failed.contains("停在了新值：语气"), "{failed}");
    let keys: Vec<&str> = outcome.changed.iter().map(|i| i.key.as_str()).collect();
    assert_eq!(keys, [TONE]);
    assert!(outcome.summary.contains("语气"), "{}", outcome.summary);
    assert!(outcome.paths.is_empty());
    let json_out = serde_json::to_value(&outcome).unwrap();
    assert_eq!(json_out["failed"], failed.as_str());
    // 真的停在新值；别的都退回去了
    assert_eq!(
        m.plugin_values(),
        *json!({"tone": "正式"}).as_object().unwrap()
    );
    assert!(m.values_of("zoo").is_empty());
    assert!(m.params.lock().unwrap().is_empty());
    assert_eq!(
        json(&m.f.store.snapshot())["output"],
        json(&Settings::default())["output"]
    );
    // 历史里留着这一次，只有停在新值的那一项
    let id = outcome.change_id.clone().expect("有 change_id：回执照常出");
    let kept = m.f.history.find(&id);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].key, TONE);
    assert_eq!(m.f.history.read().len(), 1);
    // 写得进去了：撤销它就改回去
    m.fail_restore
        .store(false, std::sync::atomic::Ordering::SeqCst);
    m.test_fails.lock().unwrap().clear();
    let back = revert(
        &registry,
        &m,
        &m.f.history,
        &Caller::Player,
        &RevertTarget::Change(id.clone()),
        None,
    )
    .unwrap();
    assert_eq!(back.failed, None);
    assert_eq!(back.reverts.as_deref(), Some(id.as_str()));
    assert!(m.plugin_values().is_empty(), "{:?}", m.plugin_values());
}

/// 插件的设置、自动化的参数里的文件夹、文件路径（`directory` / `file`，例如外部程序的启动路径）：经 config.set / config.revert
/// 一律不能改，说明里指她让玩家去插件页改（最保守、待玩家定）。别的同一个插件的设置照常能改。
#[test]
fn directory_and_file_settings_cannot_be_set() {
    let m = Mixed::new();
    let registry = full();
    let found = search(&registry, &m.settings(), "", Some("plugin.zoo"), false);
    for key in [ZOO_HOME, ZOO_LAUNCHER] {
        let field = found.fields.iter().find(|f| f["key"] == key).unwrap();
        assert_eq!(field["settable"], false, "{field}");
        assert!(
            field["whyNot"]
                .as_str()
                .unwrap()
                .contains("「插件 → 动物园 → 设置」"),
            "{field}"
        );
    }
    let mood = found.fields.iter().find(|f| f["key"] == MOOD).unwrap();
    assert_eq!(mood["settable"], true);
    let error = set(
        &registry,
        &m,
        &m.f.history,
        &Caller::companion(),
        &[
            change(MOOD, json!("开心")),
            change(ZOO_HOME, json!("C:/Games/Zoo")),
        ],
        "试试",
    )
    .unwrap_err();
    assert!(error.contains("文件夹路径"), "{error}");
    assert!(
        error.contains("请玩家自己在「插件 → 动物园 → 设置」里改"),
        "{error}"
    );
    let error = revert(
        &registry,
        &m,
        &m.f.history,
        &Caller::companion(),
        &RevertTarget::Keys(vec![ZOO_LAUNCHER.into()]),
        None,
    )
    .unwrap_err();
    assert!(error.contains("文件路径"), "{error}");
    assert!(m.values_of("zoo").is_empty());
    assert!(m.f.history.read().is_empty());
    // 自动化的参数一样
    let mut exe = spec("automation.lol.enemy-item.exe", FieldKind::File);
    exe.label = "外部程序".into();
    let why = refusal(&Entry::automation("lol.enemy-item", exe, None)).unwrap();
    assert!(
        why.contains("文件路径") && why.contains("它的页面"),
        "{why}"
    );
}

/// `config.set` / `config.revert` 改到插件的设置、自动化的参数时顺带照 `automation.set_params` 判（[`also_for`]）；只改地基的
/// 不带。同一张权限表下，改这些的结论和直接调 `automation.set_params` 一样（伙伴那一行的几种设置、外部 Agent、插件带的自动化
/// 两档）；只改地基的不受 `automation.set_params` 的规则影响。
#[test]
fn config_set_on_plugins_and_automations_decides_like_set_params() {
    use crate::catalog::host::{TOOL_CONFIG_REVERT, TOOL_CONFIG_SET, WRITES_CONFIG};
    use crate::permissions::{Decision, Mode, Policy, Rule, Table};
    let on = |keys: &[&str]| json!({"changes": keys.iter().map(|k| json!({"key": k, "value": 1})).collect::<Vec<_>>(), "reason": "x"});
    assert!(also_for(TOOL_CONFIG_SET, &on(&[MERGE])).is_none());
    assert!(also_for(TOOL_CONFIG_SET, &on(&[MERGE, TONE])).is_some());
    assert!(also_for(TOOL_CONFIG_SET, &on(&[SCOPE])).is_some());
    assert!(also_for(TOOL_CONFIG_REVERT, &json!({"keys": [SCOPE]})).is_some());
    assert!(also_for(TOOL_CONFIG_REVERT, &json!({"keys": [MERGE]})).is_none());
    assert!(also_for("automation.save", &on(&[SCOPE])).is_none());
    // 和目录里 automation.set_params 的副作用一样
    let cap = crate::catalog::host::host_capabilities()
        .into_iter()
        .find(|c| c.name == crate::catalog::host::TOOL_AUTOMATION_SET_PARAMS)
        .unwrap();
    assert_eq!(cap.side_effects, PARAMS_SIDE_EFFECTS);

    let word = |d: Decision| match d {
        Decision::Allow => "allow",
        Decision::Ask { .. } => "ask",
        Decision::Deny { .. } => "deny",
    };
    let effects = [WRITES_CONFIG];
    let config_set = |also: bool| {
        crate::permissions::Request::new(TOOL_CONFIG_SET, &effects)
            .with_also(also.then(params_request))
    };
    let set_params = params_request();
    let tables: Vec<Table> = [
        Policy::default(),
        Policy {
            mode: Mode::ReadOnly,
            ..Policy::default()
        },
        Policy {
            rules: [(set_params.name.to_string(), Rule::Ask)].into(),
            ..Policy::default()
        },
        Policy {
            rules: [(set_params.name.to_string(), Rule::Deny)].into(),
            ..Policy::default()
        },
    ]
    .into_iter()
    .map(|policy| {
        let mut table = Table::from(policy);
        // 插件带的自动化的两档：Kotone 自己带的插件（lol）、第三方插件（demo，玩家点过“好”）
        table.plugin_automations = [
            (
                "lol".to_string(),
                crate::permissions::PluginAutomations {
                    name: "英雄联盟".into(),
                    builtin: true,
                    ..Default::default()
                },
            ),
            (
                "demo".to_string(),
                crate::permissions::PluginAutomations {
                    name: "演示".into(),
                    accepted: true,
                    ..Default::default()
                },
            ),
        ]
        .into();
        table
    })
    .collect();
    let builtin_plugin = Caller::automation("lol.enemy-item", Author::Plugin { id: "lol".into() });
    let third_party = Caller::automation("demo.ping", Author::Plugin { id: "demo".into() });
    let callers = [
        Caller::companion(),
        Caller::external_agent("Claude"),
        Caller::Player,
        builtin_plugin.clone(),
        third_party.clone(),
    ];
    let mut seen = Vec::new();
    for table in &tables {
        for caller in &callers {
            let via_config = word(table.decide(caller, &config_set(true)));
            let direct = word(table.decide(caller, &set_params));
            let foundation_only = word(table.decide(caller, &config_set(false)));
            seen.push((via_config, direct));
            // config.set 自己默认允许（ADR 073 玩家定的）：改插件、自动化的结论就是 set_params 的
            if foundation_only == "allow" {
                assert_eq!(via_config, direct, "{caller:?} {:?}", table.companion);
            } else {
                assert_eq!(via_config, foundation_only, "{caller:?}");
            }
        }
    }
    // 伙伴那一行：默认直接做、只读拒、先问就问、禁止就拒（和 automation.set_params 一样）
    let her: Vec<&str> = seen
        .iter()
        .step_by(callers.len())
        .map(|(v, _)| *v)
        .collect();
    assert_eq!(her, ["allow", "deny", "ask", "deny"]);
    // 插件带的自动化两档：内置的、第三方的，改插件、自动化的都和直接调 automation.set_params 一样要确认（程序里另由外壳拒）
    for caller in [&builtin_plugin, &third_party] {
        assert_eq!(
            word(tables[0].decide(caller, &config_set(true))),
            word(tables[0].decide(caller, &set_params)),
            "{caller:?}"
        );
        assert_eq!(
            word(tables[0].decide(caller, &config_set(true))),
            "ask",
            "{caller:?}"
        );
    }
    // 第三方没点过“好”：都拒
    let mut unaccepted = tables[0].clone();
    unaccepted
        .plugin_automations
        .get_mut("demo")
        .unwrap()
        .accepted = false;
    assert_eq!(
        word(unaccepted.decide(&third_party, &config_set(true))),
        "deny"
    );
    assert_eq!(word(unaccepted.decide(&third_party, &set_params)), "deny");
    // 只改地基的：automation.set_params 设成禁止也不影响
    assert_eq!(
        word(tables[3].decide(&Caller::companion(), &config_set(false))),
        "allow"
    );
}

// ---------- 插件带的自动化那一条的开关（收尾小修 11c，玩家 2026-12-05 定的 #4） ----------

const ITEM_SWITCH: &str = "automation.lol.enemy-item.enabled";

impl Mixed {
    /// 变更历史照带开关的整份目录判 `secret`（[`full_with_switch`]，和外壳一样）。
    fn with_switch() -> Self {
        let mut m = Self::new();
        m.f.history = History::at(m.f._dir.path().join("config-history.jsonl"))
            .with_registry(Arc::new(full_with_switch()));
        m
    }
}

/// [`full`] 加上那条自动化的开关（[`Entry::automation_switch`]，和外壳 `kotone_script::bundled::config_entries` 一样排在参数后面）。
fn full_with_switch() -> Registry {
    let mut registry = full();
    registry
        .register(Entry::automation_switch(
            "lol.enemy-item",
            "敌人出装",
            "对面出了装备，照参数报一句",
            true,
            Some("自动化 → 英雄联盟 → 敌人出装".into()),
        ))
        .unwrap();
    registry
}

/// 开关查得到（名字就是那条自动化的名字，口语“关掉”也命中）、关得掉（走「自动化」页那条路 `apply_switch`）、回执写“关掉了「…」”、
/// 偏离里有它、撤销能打开回来（回执写“打开了「…」”）、按键恢复默认；不是布尔的值一项都不改。
#[test]
fn a_bundled_automation_can_be_switched_off_and_back_on() {
    let m = Mixed::with_switch();
    let registry = full_with_switch();
    let her = Caller::companion();
    let found = search(
        &registry,
        &m.settings(),
        "敌人出装",
        Some("automation"),
        false,
    );
    let switch = found
        .fields
        .iter()
        .find(|f| f["key"] == ITEM_SWITCH)
        .expect("按那条自动化的名字查得到开关");
    assert_eq!(switch["label"], "敌人出装");
    assert_eq!(switch["kind"], "boolean");
    assert_eq!(switch["value"], true);
    assert_eq!(switch["default"], true);
    assert_eq!(switch["modified"], false);
    assert_eq!(switch["settable"], true);
    assert_eq!(switch["page"], "自动化 → 英雄联盟 → 敌人出装");
    let description = switch["description"].as_str().unwrap();
    assert!(description.contains("关掉就整条不跑"), "{description}");
    assert!(description.contains("「自动化」页"), "{description}");
    assert!(description.contains("对面出了装备"), "{description}");
    let spoken = search(&registry, &m.settings(), "关掉", Some("automation"), false);
    assert!(spoken.fields.iter().any(|f| f["key"] == ITEM_SWITCH));

    // 关
    let off = set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[change(ITEM_SWITCH, json!(false))],
        "玩家说别报出装了",
    )
    .unwrap();
    let id = off.change_id.clone().unwrap();
    assert_eq!(off.summary, "关掉了「敌人出装」");
    assert_eq!(off.changed.len(), 1);
    assert!(off.changed[0].switch);
    assert_eq!(off.changed[0].before, json!(true));
    assert_eq!(off.changed[0].after, json!(false));
    assert!(off.paths.is_empty());
    assert_eq!(m.calls(), ["switch:lol.enemy-item:false"]);
    assert_eq!(
        *m.switches.lock().unwrap(),
        *json!({"lol.enemy-item": false}).as_object().unwrap()
    );
    // 参数不动
    assert!(m.params.lock().unwrap().is_empty());
    // 回执的样子照历史读回来一样
    let recorded = recorded(&registry, &m.f.history, &id).unwrap();
    assert_eq!(recorded.summary, "关掉了「敌人出装」");
    assert!(recorded.items[0].switch);
    // 序列化给界面：开关那一项带 switch，别的不带（旧的回执样子不变）
    let item = serde_json::to_value(&off.changed[0]).unwrap();
    assert_eq!(item["switch"], true);
    let diff = diff(&registry, &m.settings(), &m.f.history, Some("automation"));
    let fields = diff["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0]["key"], ITEM_SWITCH);
    assert_eq!(fields[0]["value"], false);
    assert_eq!(fields[0]["default"], true);
    assert_eq!(fields[0]["lastChange"]["changeId"], id.as_str());
    // 已经关着再关：没有改动、不出回执
    let again = set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[change(ITEM_SWITCH, json!(false))],
        "再关一次",
    )
    .unwrap();
    assert!(again.change_id.is_none());

    // 撤销：打开回来
    let back = revert(
        &registry,
        &m,
        &m.f.history,
        &Caller::Player,
        &RevertTarget::Change(id.clone()),
        None,
    )
    .unwrap();
    assert_eq!(back.reverts.as_deref(), Some(id.as_str()));
    assert_eq!(back.summary, "打开了「敌人出装」");
    assert_eq!(
        *m.switches.lock().unwrap(),
        *json!({"lol.enemy-item": true}).as_object().unwrap()
    );
    assert!(diff_keys(&registry, &m).is_empty());

    // 再关、按键恢复默认（开着）
    set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[change(ITEM_SWITCH, json!(false))],
        "再关",
    )
    .unwrap();
    let default = revert(
        &registry,
        &m,
        &m.f.history,
        &her,
        &RevertTarget::Keys(vec![ITEM_SWITCH.into()]),
        None,
    )
    .unwrap();
    assert_eq!(default.summary, "打开了「敌人出装」");
    assert_eq!(m.switches.lock().unwrap()["lol.enemy-item"], json!(true));

    // 不是布尔的值：一项都不改
    let before = m.calls().len();
    let error = set(
        &registry,
        &m,
        &m.f.history,
        &her,
        &[
            change(ITEM_SWITCH, json!("off")),
            change(SCOPE, json!("key")),
        ],
        "试试",
    )
    .unwrap_err();
    assert!(error.contains(ITEM_SWITCH), "{error}");
    assert_eq!(m.calls().len(), before);
}

fn diff_keys(registry: &Registry, m: &Mixed) -> Vec<String> {
    diff(registry, &m.settings(), &m.f.history, None)["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["key"].as_str().map(str::to_string))
        .filter(|k| k != TOKEN)
        .collect()
}

/// 参数和开关一起改：先存参数再开关（[`Writes::apply`]）；开关存不进去，参数退回去，一项都没改、历史里没有这一次。
#[test]
fn a_switch_that_cannot_be_saved_puts_the_params_back() {
    let m = Mixed::with_switch();
    m.fail_switch
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let registry = full_with_switch();
    let error = set(
        &registry,
        &m,
        &m.f.history,
        &Caller::companion(),
        &[
            change(SCOPE, json!("key")),
            change(ITEM_SWITCH, json!(false)),
        ],
        "试试",
    )
    .unwrap_err();
    assert!(error.contains("开关"), "{error}");
    assert_eq!(
        m.calls(),
        [
            "params:lol.enemy-item",
            "switch:lol.enemy-item:false",
            "params:lol.enemy-item"
        ]
    );
    assert!(m.params.lock().unwrap().is_empty());
    assert!(m.switches.lock().unwrap().is_empty());
    assert!(m.f.history.read().is_empty());
}

/// 开关的键在自动化的命名空间里：经 config.set / config.revert 改它，权限照 `automation.set_params` 再判一次（和参数一样）。
#[test]
fn switching_an_automation_is_judged_like_set_params() {
    use crate::catalog::host::{TOOL_CONFIG_REVERT, TOOL_CONFIG_SET};
    let on = json!({"changes": [{"key": ITEM_SWITCH, "value": false}], "reason": "x"});
    assert!(also_for(TOOL_CONFIG_SET, &on).is_some());
    assert!(also_for(TOOL_CONFIG_REVERT, &json!({"keys": [ITEM_SWITCH]})).is_some());
    assert!(touches_plugins_or_automations(&[ITEM_SWITCH.to_string()]));
    // 键写错了（没有这个开关）照样说为什么
    let m = Mixed::with_switch();
    let error = set(
        &full_with_switch(),
        &m,
        &m.f.history,
        &Caller::companion(),
        &[change("automation.lol.nothing.enabled", json!(false))],
        "x",
    )
    .unwrap_err();
    assert!(error.contains("配置目录里没有"), "{error}");
}

/// 主聊天页轻流水收纳与小窗卡片显示模式接入配置目录：口语可搜到、在白名单内、改后生成可读回执且可按 change_id / keys 撤销。
#[test]
fn chat_stream_fold_and_bubble_card_mode_config_ops_roundtrip() {
    use crate::output::settings::{BubbleCardMode, ChatStreamFold};

    const CHAT_FOLD: &str = "kotone.output.chat_stream_fold";
    const CARD_MODE: &str = "kotone.output.bubble.card_mode";

    let f = fixture();
    let her = Caller::companion();
    let settings = f.store.settings();

    // 口语搜索可命中两项
    let card_hit = search(kotone(), &settings, "小窗改成只显示摘要", None, false);
    assert!(
        card_hit.fields.iter().any(|item| item["key"] == CARD_MODE),
        "{card_hit:?}"
    );
    let fold_hit = search(kotone(), &settings, "聊天流水全部展开", None, false);
    assert!(
        fold_hit.fields.iter().any(|item| item["key"] == CHAT_FOLD),
        "{fold_hit:?}"
    );

    let card_desc = describe(kotone(), kotone().get(CARD_MODE).unwrap(), &settings);
    assert_eq!(card_desc["settable"], true);
    assert_eq!(card_desc["default"], "full");
    assert_eq!(card_desc["options"], json!(["full", "summary"]));
    assert_eq!(card_desc["optionNames"]["summary"], "仅显示摘要");

    let fold_desc = describe(kotone(), kotone().get(CHAT_FOLD).unwrap(), &settings);
    assert_eq!(fold_desc["settable"], true);
    assert_eq!(fold_desc["default"], "live");
    assert_eq!(
        fold_desc["options"],
        json!(["live", "after_turn", "expand", "hide"])
    );
    assert_eq!(fold_desc["optionNames"]["after_turn"], "稍后收纳");

    // 非法枚举值被整批拒绝，不落盘、不记历史
    let bad = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[
            change(CHAT_FOLD, json!("expand")),
            change(CARD_MODE, json!("compact")),
        ],
        "试试非法枚举",
    )
    .unwrap_err();
    assert!(
        bad.starts_with(NOTHING_CHANGED) && bad.contains(CARD_MODE),
        "{bad}"
    );
    assert_eq!(
        f.store.snapshot().output.chat_stream_fold,
        ChatStreamFold::Live
    );
    assert_eq!(
        f.store.snapshot().output.bubble.card_mode,
        BubbleCardMode::Full
    );
    assert!(f.history.read().is_empty());

    // 正常修改两项 → 回执带选项中文名、diff 准确列出
    let outcome = set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[
            change(CHAT_FOLD, json!("expand")),
            change(CARD_MODE, json!("summary")),
        ],
        "玩家说小窗改成只显示摘要，聊天流水全部展开",
    )
    .unwrap();
    let change_id = outcome.change_id.clone().unwrap();
    assert_eq!(
        outcome.summary,
        "把聊天轻流水收纳方式 「实时收纳」 → 「全部展开」；把小窗卡片显示模式 「完整内容」 → 「仅显示摘要」"
    );
    assert_eq!(
        outcome.paths,
        ["output.chatStreamFold", "output.bubble.cardMode"]
    );
    assert_eq!(
        f.store.snapshot().output.chat_stream_fold,
        ChatStreamFold::Expand
    );
    assert_eq!(
        f.store.snapshot().output.bubble.card_mode,
        BubbleCardMode::Summary
    );

    let settings = f.store.settings();
    let diffed = diff(kotone(), &settings, &f.history, None);
    let keys: Vec<&str> = diffed["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, [CARD_MODE, CHAT_FOLD]);

    // 按 change_id 撤销 → 完全恢复默认
    let undone = revert(
        kotone(),
        &f.store,
        &f.history,
        &Caller::Player,
        &RevertTarget::Change(change_id),
        None,
    )
    .unwrap();
    assert_eq!(
        undone.summary,
        "把聊天轻流水收纳方式 「全部展开」 → 「实时收纳」；把小窗卡片显示模式 「仅显示摘要」 → 「完整内容」"
    );
    assert_eq!(
        f.store.snapshot().output.chat_stream_fold,
        ChatStreamFold::Live
    );
    assert_eq!(
        f.store.snapshot().output.bubble.card_mode,
        BubbleCardMode::Full
    );

    // 改到 after_turn / hide 再按键恢复默认
    set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(CHAT_FOLD, json!("after_turn"))],
        "稍后收纳",
    )
    .unwrap();
    assert_eq!(
        f.store.snapshot().output.chat_stream_fold,
        ChatStreamFold::AfterTurn
    );
    set(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &[change(CHAT_FOLD, json!("hide"))],
        "隐藏轻流水",
    )
    .unwrap();
    assert_eq!(
        f.store.snapshot().output.chat_stream_fold,
        ChatStreamFold::Hide
    );
    revert(
        kotone(),
        &f.store,
        &f.history,
        &her,
        &RevertTarget::Keys(vec![CHAT_FOLD.into()]),
        Some("恢复默认收纳"),
    )
    .unwrap();
    assert_eq!(
        f.store.snapshot().output.chat_stream_fold,
        ChatStreamFold::Live
    );
}

#[test]
fn channel_share_wake_fields_work_in_config_catalog() {
    let f = fixture();
    let settings = f.store.settings();
    let found = search(kotone(), &settings, "频道共享", None, false);
    let keys: Vec<&str> = found
        .fields
        .iter()
        .map(|item| item["key"].as_str().unwrap())
        .collect();
    for expected in [
        "kotone.assistant.wake.channel_share.enabled",
        "kotone.assistant.wake.channel_share.processes",
        "kotone.assistant.wake.channel_share.mirror_output_device",
        "kotone.assistant.wake.channel_share.permission_mode",
    ] {
        assert!(keys.contains(&expected), "missing {expected} in {keys:?}");
        let entry = kotone().get(expected).unwrap();
        let shown = describe(kotone(), entry, &settings);
        assert_eq!(shown["settable"], false, "{expected}");
    }

    // 高风险开关和权限必须经过玩家确认（settings.update），config.set 直接拒绝
    let refused = set(
        kotone(),
        &f.store,
        &f.history,
        &Caller::companion(),
        &[change(
            "kotone.assistant.wake.channel_share.enabled",
            json!(true),
        )],
        "擅自开启频道共享",
    );
    assert!(refused.is_err());

    // 通过 settings.update 路径（Store::apply）写入后，config.search(modifiedOnly=true) 能精确识别变化
    f.store
        .apply(
            &json!({
                "assistant": {
                    "wake": {
                        "channelShare": {
                            "enabled": true,
                            "processes": ["KOOK.exe", "Discord.exe"],
                            "mirrorOutputDevice": "CABLE Input (VB-Audio Virtual Cable)",
                            "permissionMode": "chat-only"
                        }
                    }
                }
            }),
            &[],
        )
        .unwrap();
    let snap = f.store.snapshot();
    assert!(snap.assistant.wake.channel_share.enabled);
    assert_eq!(
        snap.assistant.wake.channel_share.processes,
        vec!["KOOK.exe", "Discord.exe"]
    );
    assert_eq!(
        snap.assistant.wake.channel_share.permission_mode,
        crate::assistant::ChannelSharePermissionMode::ChatOnly
    );

    let modified = search(kotone(), &f.store.settings(), "频道共享", None, true);
    assert_eq!(modified.total, 4);
}
