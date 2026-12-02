//! ADR 067“用量按来源记”的验收：用量账本里每一条都有 `source`（伙伴的主会话 / 后台的事、插件、三种作者的自动化、外部 Agent、
//! 语音合成、语音识别、文字识别、联网搜索），老账本里没有 `source` 的旧条目照样读得进来、单独成“以前的（没记来源）”一组，
//! 旧内容不改写。
//!
//! 进程里的账本只能开一次（`usage::enable`），所以整条路径放在一个测试里走完。

use std::io::Write;

use kotone_core::catalog::caller::{Author, Caller};
use kotone_core::usage::{self, Owner, SourceGroup, UsageKind, UsageLedger, UsageRecord};

/// 老账本（ADR 067 以前）里的两行：没有 `source`。
const LEGACY_LINES: &str = concat!(
    r#"{"atMs":1,"kind":"chat","provider":"deepseek","model":"deepseek-chat","conversation":"c-old","inputTokens":100,"cost":0.01,"currency":"CNY"}"#,
    "\n",
    r#"{"atMs":2,"kind":"tts","provider":"deepseek","characters":4,"cost":0.0002,"currency":"CNY"}"#,
    "\n",
);

fn model(source: Caller, conversation: &str) -> UsageRecord {
    UsageRecord {
        at_ms: kotone_core::clock::now_ms(),
        kind: Some(UsageKind::Chat),
        provider: "deepseek".into(),
        model: "deepseek-chat".into(),
        conversation: Some(conversation.into()),
        input_tokens: Some(1_000),
        output_tokens: Some(10),
        source: Some(source),
        ..Default::default()
    }
}

#[test]
fn every_ledger_entry_has_a_source_and_old_entries_stay_readable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage.jsonl");
    std::fs::File::create(&path)
        .unwrap()
        .write_all(LEGACY_LINES.as_bytes())
        .unwrap();
    usage::enable(&path);

    let player_automation = Caller::automation("a-player", Author::Player);
    let companion_automation = Caller::automation("a-companion", Author::Companion);
    let plugin_automation =
        Caller::automation("lol.enemy-item", Author::Plugin { id: "lol".into() });
    let agent = Caller::external_connection("Claude", "c-123456");

    // 1. 模型：伙伴的主会话、后台的事、插件（游戏库的复盘）、自动化 ask() 叫她跑的一轮、外部 Agent 交给她的一轮
    usage::record(model(Caller::companion(), "c-main"));
    usage::record(model(Caller::Companion { background: true }, "c-main"));
    usage::record(model(Caller::plugin("game-library"), ""));
    usage::record(model(plugin_automation.clone(), "c-main"));
    usage::record(model(agent.clone(), "c-main"));
    // 调用方漏给了来源：记成 Kotone 自己（不空着）
    usage::record(UsageRecord {
        source: None,
        ..model(Caller::companion(), "c-main")
    });

    // 2. 语音合成：她这一轮的话（带对话）、插件推送、三种作者的自动化 say()、外部 Agent 的 say、玩家点的试听
    usage::claim_speech("我看看对面的装备", Owner::companion("c-main", Some(42)));
    usage::record_tts("deepseek", "", "我看看对面的装备");
    usage::claim_speech_by("大龙还有一分钟刷新", Caller::plugin("lol"));
    usage::record_tts("deepseek", "", "大龙还有一分钟刷新");
    for (who, text) in [
        (player_automation.clone(), "该买眼了"),
        (companion_automation.clone(), "记得喝水"),
        (plugin_automation.clone(), "对面打野出了重伤"),
        (agent.clone(), "我把战绩整理好了"),
        (Caller::Player, "试听这一句"),
    ] {
        usage::claim_speech_by(text, who);
        usage::record_tts("minimax", "speech-2.8-turbo", text);
    }
    // 说话队列把两条别人的话合并成一句念：各记各的
    usage::claim_speech_by("该回城了", player_automation.clone());
    usage::claim_speech_by("小龙刷新了", Caller::plugin("lol"));
    usage::record_tts("deepseek", "", "该回城了；小龙刷新了");
    // 没人认领的（漏接的路）：记成 Kotone 自己，不是“不归任何对话”的空来源
    usage::record_tts("deepseek", "", "没有人登记过的一句");

    // 3. 语音识别：她在听（扣住，交给对话时归那一轮）、自动化的“听一句”
    usage::hold_asr();
    usage::record_asr("deepseek", "", 2_000);
    usage::release_asr(Some(Owner::companion("c-main", Some(43))));
    usage::listening_for(Some(player_automation.clone()));
    usage::record_asr("deepseek", "", 1_500);
    // “听一句”什么时候算结束由“听”的编排器管（回到空闲时清掉，kotone-stt 的 tests/listen_usage.rs 走真的生命周期）；
    // 这里不手动清。同传那样自己录音、自己识别的，调用方在识别线程上说明替谁识别，先于“听一句”算
    usage::with_source(&Caller::companion(), || {
        usage::record_asr("deepseek", "", 800)
    });

    // 4. 文字识别：她这一轮看的、插件看的、自动化看的；5. 联网搜索
    usage::set_turn(Some(Owner::companion("c-main", Some(44))));
    usage::with_source(&Caller::companion(), || {
        usage::record_ocr("deepseek", "deepseek-ocr", 1)
    });
    usage::with_source(&Caller::plugin("lol"), || {
        usage::record_ocr("deepseek", "deepseek-ocr", 1)
    });
    usage::with_source(&companion_automation, || {
        usage::record_ocr("deepseek", "deepseek-ocr", 1)
    });
    usage::record_search_for("deepseek", "search", None);
    usage::set_turn(None);

    // 账本：旧的两行原样还在，新写的每一行都有 source
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(LEGACY_LINES), "旧内容不改写");
    let new_lines: Vec<&str> = text[LEGACY_LINES.len()..].lines().collect();
    assert!(new_lines.len() >= 20, "{}", new_lines.len());
    for line in &new_lines {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(value["source"].is_object(), "没有来源：{line}");
    }

    let records = UsageLedger::new(&path).read_since(0);
    assert_eq!(records.len(), 2 + new_lines.len(), "旧行照样读得进来");
    assert!(records[..2].iter().all(|r| r.source.is_none()));
    assert!(records[2..].iter().all(|r| r.source.is_some()));
    let sources = |kind: UsageKind| -> Vec<Caller> {
        records[2..]
            .iter()
            .filter(|r| r.kind == Some(kind))
            .map(|r| r.source.clone().unwrap())
            .collect()
    };
    let tts = sources(UsageKind::Tts);
    for who in [
        Caller::companion(),
        Caller::plugin("lol"),
        player_automation.clone(),
        companion_automation.clone(),
        plugin_automation.clone(),
        Caller::external_agent("Claude"),
        Caller::Player,
        Caller::Kotone,
    ] {
        assert!(tts.contains(&who), "语音合成里没有 {who:?}：{tts:?}");
    }
    // 她这一轮的那句还记在那一轮上
    assert!(records.iter().any(|r| r.kind == Some(UsageKind::Tts)
        && r.turn == Some(42)
        && r.source == Some(Caller::companion())));
    // 外部 Agent 只记名字（连接编号不进账本）
    assert!(!text.contains("c-123456"));
    assert_eq!(
        sources(UsageKind::Asr),
        vec![
            Caller::companion(),
            player_automation.clone(),
            Caller::companion()
        ]
    );
    assert_eq!(
        sources(UsageKind::Ocr),
        vec![
            Caller::companion(),
            Caller::plugin("lol"),
            companion_automation.clone()
        ]
    );
    assert_eq!(sources(UsageKind::Search), vec![Caller::companion()]);

    // 按来源分组：旧行单独一组，排在最后
    let groups = usage::by_source(&records);
    let kinds: Vec<SourceGroup> = groups.iter().map(|g| g.group.clone()).collect();
    for group in [
        SourceGroup::Companion,
        SourceGroup::Plugin { id: "lol".into() },
        SourceGroup::Plugin {
            id: "game-library".into(),
        },
        SourceGroup::PlayerAutomations,
        SourceGroup::CompanionAutomations,
        SourceGroup::ExternalAgent {
            name: "Claude".into(),
        },
        SourceGroup::Player,
        SourceGroup::Kotone,
    ] {
        assert!(kinds.contains(&group), "{group:?} 不在 {kinds:?}");
    }
    let legacy = groups.last().unwrap();
    assert_eq!(legacy.group, SourceGroup::Legacy);
    assert_eq!(legacy.totals.requests, 2);
    // 插件带的自动化归到那个插件
    let lol = groups
        .iter()
        .find(|g| g.group == SourceGroup::Plugin { id: "lol".into() })
        .unwrap();
    assert!(lol
        .items
        .iter()
        .any(|(source, _)| source.as_ref() == Some(&plugin_automation)));
}
