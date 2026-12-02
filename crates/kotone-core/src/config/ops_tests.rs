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

/// 一份带凭据、权限、插件设置的目录（地基的目录里现在没有 `secret`，插件的第 3 期才登记）。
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
    // 插件、自动化第 3 期才接：查不到，说明为什么
    let plugin = search(kotone(), &settings, "成装", Some("plugin"), false);
    assert_eq!(plugin.total, 0);
    assert!(plugin.note.unwrap().contains("第 3 期"));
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

/// 权限表本身、凭据、提权开关、对外工具服务、结构化的值一律拒绝；插件、自动化的还不能改；凭据的明文不出现在报错里。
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
        ("plugin.lol.region", json!("hn1"), "还不能改"),
        ("automation.lol.enemy-item.scope", json!("key"), "还不能改"),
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
            "kotone.output.danmaku.color",
            "kotone.output.danmaku.emote",
            "kotone.output.danmaku.font_size",
            "kotone.output.danmaku.speed_px_per_sec",
            "kotone.output.danmaku.top_offset_px",
            "kotone.output.speech.interrupt_min_urgency",
            "kotone.output.speech.merge_max_items",
            "kotone.output.speech.merge_window_ms",
            "kotone.output.speech.queue_max_len",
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
        ("kotone.agent.match_recap", json!(false)),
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
#[test]
fn summaries_use_option_names_and_spacing() {
    let item = |key: &str, label: &str, before: Value, after: Value| Item {
        key: key.into(),
        label: label.into(),
        before,
        after,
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
