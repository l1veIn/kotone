//! ADR 073“怎么验收”第二条的端到端（这一期能做的部分）：模拟最近 5 分钟触发 5 条 `lol.enemy-item` 提醒 → `output.recent`
//! 返回 5 条带来源的记录 → `config.search` 命中 `kotone.output.speech.*` → `config.set` 改两项 → `config.diff` 只显示这两项 →
//! `config.revert` 后两项完全恢复原值。
//!
//! 走的是能力的同一份纯逻辑（`kotone_core::config::ops`、`kotone_core::output::recent::report`）和一份真的设置仓库、真的变更
//! 历史文件；桌面端只是把参数交进来、把存设置交给设置页的保存事务。
//!
//! **留给第 3 期**：ADR 那一条里 `config.search` 还要同时命中 `plugin.lol.*`、`automation.lol.*`——插件设置、自动化参数第 3 期
//! 才登记进配置目录，这里断言它们现在查不到、并说明为什么（第 3 期把这两条断言改成命中）。

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde_json::json;

use kotone_core::catalog::{Author, Caller};
use kotone_core::config::history::History;
use kotone_core::config::ops::{self, RevertTarget, SetChange};
use kotone_core::config::registry;
use kotone_core::output::recent::report;
use kotone_core::output::{OutputKind, OutputStatus, SharedOutputs};
use kotone_core::settings::{Settings, SettingsRepository};

#[test]
fn pushes_too_often_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let store = SettingsRepository::new_at(
        Arc::new(RwLock::new(Settings::default())),
        dir.path().join("config.json"),
    );
    let history = History::at(dir.path().join("config-history.jsonl"));
    let registry = registry::kotone();
    let before = ops::Store::settings(&store);

    // 1. 最近 5 分钟成装提醒发了 5 条（有合并的、过期的），更早的一条不算；别的来源一条
    let enemy_item = Caller::automation("lol.enemy-item", Author::Plugin { id: "lol".into() });
    let outputs = SharedOutputs::default();
    // 时间往后拨（不从现在往前减：开机不到 8 分钟时 Instant 减不下去）
    let long_ago = Instant::now();
    let now = long_ago + Duration::from_secs(8 * 60);
    outputs.record(
        long_ago,
        OutputKind::Say,
        enemy_item.clone(),
        "对面出了帽子",
        OutputStatus::Delivered,
    );
    for (i, status) in [
        OutputStatus::Delivered,
        OutputStatus::Merged,
        OutputStatus::Delivered,
        OutputStatus::Expired,
        OutputStatus::Merged,
    ]
    .into_iter()
    .enumerate()
    {
        outputs.record(
            now,
            OutputKind::Say,
            enemy_item.clone(),
            &format!("对面出了第 {} 件成装", i + 1),
            status,
        );
    }
    outputs.record(
        now,
        OutputKind::Line,
        Caller::plugin("lol"),
        "大龙还有 30 秒",
        OutputStatus::Delivered,
    );
    let recent = report(&outputs, now, Some(5), Some("automation:lol.enemy-item"));
    let rows = recent["outputs"].as_array().unwrap();
    assert_eq!(rows.len(), 5, "{recent}");
    assert!(rows
        .iter()
        .all(|r| r["from"] == "automation:lol.enemy-item" && r["caller"]["kind"] == "automation"));
    assert_eq!(rows[3]["status"], "expired");
    let all = report(&outputs, now, None, None);
    assert!(all["bySource"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["from"] == "automation:lol.enemy-item" && s["count"].as_u64() >= Some(5)));

    // 2. 查配置：口语的几个词命中说话队列的合并
    let settings = ops::Store::settings(&store);
    let found = ops::search(registry, &settings, "合并 推送 装备", None, false);
    let keys: Vec<&str> = found
        .fields
        .iter()
        .map(|f| f["key"].as_str().unwrap())
        .collect();
    assert!(
        keys.contains(&"kotone.output.speech.merge_window_ms"),
        "{keys:?}"
    );
    assert!(
        keys.contains(&"kotone.output.speech.merge_max_items"),
        "{keys:?}"
    );
    // 第 3 期：插件、自动化的这一期还没登记——查不到，说明为什么
    for scope in ["plugin.lol", "automation.lol"] {
        let none = ops::search(registry, &settings, "成装 装备", Some(scope), false);
        assert_eq!(none.total, 0, "{scope}");
        assert!(none.note.as_deref().unwrap_or("").contains("第 3 期"));
    }

    // 3. 改两项
    let her = Caller::companion();
    let changed = ops::set(
        registry,
        &store,
        &history,
        &her,
        &[
            SetChange {
                key: "kotone.output.speech.merge_window_ms".into(),
                value: json!(800),
            },
            SetChange {
                key: "kotone.output.speech.merge_max_items".into(),
                value: json!(5),
            },
        ],
        "玩家说现在推送有点频繁了",
    )
    .unwrap();
    assert!(
        changed.summary.contains("300 → 800 毫秒"),
        "{}",
        changed.summary
    );

    // 4. 偏离默认的只有这两项，带上次谁改的、为什么
    let settings = ops::Store::settings(&store);
    let diffed = ops::diff(registry, &settings, &history, None);
    let fields = diffed["fields"].as_array().unwrap();
    let keys: Vec<&str> = fields.iter().map(|f| f["key"].as_str().unwrap()).collect();
    assert_eq!(
        keys,
        [
            "kotone.output.speech.merge_window_ms",
            "kotone.output.speech.merge_max_items"
        ]
    );
    assert!(fields
        .iter()
        .all(|f| f["lastChange"]["reason"] == "玩家说现在推送有点频繁了"));

    // 5. 撤销以后完全恢复原值（设置整份和改之前一样，偏离默认的一项都没有）
    ops::revert(
        registry,
        &store,
        &history,
        &Caller::Player,
        &RevertTarget::Change(changed.change_id.unwrap()),
        None,
    )
    .unwrap();
    assert_eq!(ops::Store::settings(&store), before);
    let settings = ops::Store::settings(&store);
    assert!(ops::diff(registry, &settings, &history, None)["fields"]
        .as_array()
        .unwrap()
        .is_empty());
    // 历史里两次：改、撤销
    assert_eq!(history.read().len(), 4);
}
