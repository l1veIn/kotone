//! 四个出口列出的工具的快照（ADR 058 第 1 期的必须测试）：建能力目录、把现有工具登记进去之前，先把每个出口现在
//! 列出的东西存成快照（`snapshots/058-exits-before.json`，跟仓库一起提交），改完以后照同一份比——只包一层，不改行为。
//!
//! - 伙伴：她一轮拿到的整份清单（名字、分组、来源、参数、副作用、结果可不可信、主会话拿不拿、后台拿不拿、本来要等）；
//! - 自动化：程序里 `tool()` 调每个名字现在怎么样（保存的自动化、临时程序各一份；就是「自动化」页“会调用：…”那一行）；
//! - 外部 Agent：工具服务 `system.capabilities` 的 `tools`（全部就绪时），MCP 和 `kotone-cli tools list` 都照它列；
//!   MCP 那份名字对照在 kotone-cli 里另有快照（`crates/kotone-cli/src/snapshots/058-mcp-before.json`）。
//!
//! 说明文字和输出 Schema 只存指纹（太长）；参数 Schema 整份存。设置用默认设置（插件按默认开关）。
//!
//! 登记以后多出来的只有地基的 `kotone.state`（ADR 058 新加的，四个出口都有）：比之前先查它在、再把它拿掉。第 2 期的合并、
//! 改名（[`MERGED`]）照对照表还原回去再比，差异逐项写在 [`as_before_the_merge`] 里，断言只有这些差异。
//! 快照只在登记前生成过一次，不重新生成：出口以后再变，就在这里写明变了什么。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use kotone_core::settings::Settings;

const SNAPSHOT: &str = "src/foundation/snapshots/058-exits-before.json";

/// 稳定的短指纹（FNV-1a 64）：快照里放长文字的位置。
fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn fingerprint_json(value: &Value) -> String {
    fingerprint(&serde_json::to_string(value).unwrap())
}

fn all_ready() -> kotone_tools::catalog::Readiness {
    kotone_tools::catalog::Readiness {
        windows_ready: true,
        capture_ready: true,
        reason: None,
        ocr_ready: true,
        ocr_reason: None,
        host_tools_ready: true,
    }
}

/// 外部 Agent 看到的 `system.capabilities` 的 `tools`（全部就绪）。
fn external_specs(settings: &Settings) -> Vec<Value> {
    // 工具服务照能力目录列（ADR 058），再接上开着的插件的（`AppHost::plugin_tools`）
    let mut specs = kotone_tools::catalog::tool_specs(super::capabilities::catalog(), &all_ready());
    specs.extend(crate::exits::tool_service::hosted_tool_specs(settings));
    specs
}

fn companion(settings: &Settings) -> Value {
    let catalog = crate::companion::agent::her_catalog(
        settings,
        super::capabilities::catalog(),
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(settings),
    );
    Value::Array(
        catalog
            .entries()
            .iter()
            .map(|e| {
                json!({
                    "name": e.name,
                    "group": e.group,
                    "source": format!("{:?}", e.source),
                    "untrusted": e.untrusted,
                    "main": kotone_agent::catalog::main_offers(e),
                    "background": kotone_agent::catalog::subagent_offers(e),
                    "ownWait": e.own_wait,
                    "bindable": e.bindable(),
                    "sideEffects": e.side_effects,
                    "parameters": e.parameters,
                    "description": fingerprint(&e.description),
                })
            })
            .collect(),
    )
}

fn external(settings: &Settings) -> Value {
    Value::Array(
        external_specs(settings)
            .into_iter()
            .map(|mut spec| {
                let description = spec["description"].as_str().unwrap_or("").to_string();
                spec["description"] = json!(fingerprint(&description));
                let output = spec["outputSchema"].clone();
                spec["outputSchema"] = json!(fingerprint_json(&output));
                spec
            })
            .collect(),
    )
}

/// 程序里调这些名字现在怎么样：她清单里的、外部 Agent 清单里的，加几个没有的。
fn automation(settings: &Settings) -> Value {
    let rules = crate::automation::ToolRules::of(settings.clone());
    let mut names: BTreeSet<String> = crate::foundation::hotkey_bind::catalog(settings)
        .entries()
        .iter()
        .map(|e| e.name.clone())
        .collect();
    for spec in external_specs(settings) {
        names.insert(spec["name"].as_str().unwrap().to_string());
    }
    names.insert("nope.tool".into());
    let saved: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut out = serde_json::Map::new();
    for name in names {
        out.insert(
            name.clone(),
            json!({
                "saved": format!("{:?}", rules.state(&name, Some(&saved))),
                "adhoc": format!("{:?}", rules.state(&name, None)),
            }),
        );
    }
    Value::Object(out)
}

fn now(settings: &Settings) -> Value {
    json!({
        "companion": companion(settings),
        "automation": automation(settings),
        "external": external(settings),
    })
}

/// 拿掉 ADR 058 新加的 `kotone.state`（先查四个出口都有它：她的清单里、外部 Agent 的列表里、程序里能调）。
fn without_new_state(mut current: Value) -> Value {
    let name = kotone_core::catalog::state::NAME;
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = list
            .iter()
            .position(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{exit} 里没有 {name}"));
        list.remove(at);
    }
    let programs = current["automation"].as_object_mut().unwrap();
    let state = programs.remove(name).expect("程序里能调 kotone.state");
    assert_eq!(state, json!({"saved": "Ready", "adhoc": "Ready"}));
    current
}

/// 第 2 期合并、改名（ADR 058）：（旧名，新名，并进来的是什么）。`kotone_core::upgrade::RENAMED_TOOLS` 是同一张表。
const MERGED: &[(&str, &str, &str)] = &[
    ("speak", "say", "伙伴的说一句（她的内置动作）"),
    ("agent.reply", "say", "外部 Agent 的说一句（工具服务）"),
];

fn position(list: &[Value], name: &str) -> usize {
    list.iter()
        .position(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("没有 {name}"))
}

/// 照合并、改名表把现在的样子还原成改名前的，逐项写明差异，并断言只有这些差异。`say` 每个出口按自己的视图给
/// （ADR 061 统一参数以前的过渡，`kotone_core::catalog::output`），所以：
/// - 伙伴：`say` 除名字外和以前的 `speak` 完全一样（位置、参数、说明；说明里“只调用 speak 时”跟着改成 say）；
/// - 外部 Agent：`say` 除名字外和以前的 `agent.reply` 完全一样（位置、参数、结果；说明和结果里的事件改名成
///   `say.delivered` / `say.failed`）；`event.read` 的说明（从事件目录生成）里事件也跟着改名；
/// - 伙伴和外部 Agent：`automation.run` 的说明里举的例子 `speak` 换成 `say`；
/// - 自动化：`speak` 的说法换成 `say`；`agent.reply` 并进了 `say`（以前就找不到，现在没有这个名字）。
fn as_before_the_merge(mut current: Value, before: &Value) -> Value {
    let catalog = super::capabilities::catalog();
    let say = catalog.get("say").unwrap();
    use kotone_core::catalog::Exit;
    // 伙伴
    let old_list = before["companion"].as_array().unwrap();
    let list = current["companion"].as_array_mut().unwrap();
    assert!(!list.iter().any(|t| t["name"] == "speak"), "不留旧名");
    let at = position(list, "say");
    assert_eq!(at, position(old_list, "speak"), "位置不变");
    let hers = say.description_for(Exit::Companion);
    assert!(hers.contains("只调用 say 时") && !hers.contains("External"));
    assert_eq!(
        json!(fingerprint(
            &hers.replace("只调用 say 时", "只调用 speak 时")
        )),
        old_list[at]["description"],
        "她那段说明照旧"
    );
    list[at]["name"] = json!("speak");
    list[at]["description"] = old_list[at]["description"].clone();
    // automation.run 的说明里“只有她在对话里有的”举的例子跟着改了名（speak → say）
    let run = catalog.get("automation.run").unwrap().description.clone();
    assert!(run.contains("only 琴音 has in conversation (say, web.search"));
    let run = json!(fingerprint(
        &run.replace("(say, web.search", "(speak, web.search")
    ));
    for exit in ["companion", "external"] {
        let list = current[exit].as_array_mut().unwrap();
        let at = position(list, "automation.run");
        list[at]["description"] = run.clone();
    }
    // 外部 Agent
    let old_list = before["external"].as_array().unwrap();
    let list = current["external"].as_array_mut().unwrap();
    assert!(!list.iter().any(|t| t["name"] == "agent.reply"), "不留旧名");
    let at = position(list, "say");
    assert_eq!(at, position(old_list, "agent.reply"), "位置不变");
    let theirs = say.description_for(Exit::External);
    assert!(!theirs.contains("对玩家说话"));
    let renamed = |text: &str| {
        text.replace(
            "say.delivered / say.failed",
            "agent.reply.delivered / agent.reply.failed",
        )
        .replace("say.delivered", "agent.reply.delivered")
    };
    assert_eq!(
        json!(fingerprint(&renamed(theirs))),
        old_list[at]["description"],
        "外部 Agent 那段说明照旧（事件改了名）"
    );
    let output = serde_json::to_string(say.output.as_ref().unwrap()).unwrap();
    assert_eq!(
        json!(fingerprint(&renamed(&output))),
        old_list[at]["outputSchema"],
        "结果 Schema 只有事件改了名"
    );
    list[at]["name"] = json!("agent.reply");
    list[at]["description"] = old_list[at]["description"].clone();
    list[at]["outputSchema"] = old_list[at]["outputSchema"].clone();
    // event.read 的说明从事件目录生成：里面的 agent.reply.delivered / failed 跟着改成了 say.delivered / failed
    let read = position(list, "event.read");
    let text = catalog.get("event.read").unwrap().description.replace(
        "say.delivered, say.failed",
        "agent.reply.delivered, agent.reply.failed",
    );
    assert_ne!(list[read]["description"], old_list[read]["description"]);
    list[read]["description"] = json!(fingerprint(&text));
    // 自动化
    let programs = current["automation"].as_object_mut().unwrap();
    for (old, new, _) in MERGED {
        assert!(!programs.contains_key(*old), "不留旧名 {old}");
        assert!(programs.contains_key(*new));
    }
    let say = programs.remove("say").unwrap();
    let old_speak = before["automation"]["speak"].clone();
    assert_eq!(
        say.to_string(),
        old_speak.to_string().replace("speak", "say"),
        "程序里调 say 和以前调 speak 一样（只在和她的对话里用）"
    );
    programs.insert("speak".into(), old_speak);
    // agent.reply 并进了 say：以前程序里就找不到它，现在没有这个名字
    assert!(before["automation"]["agent.reply"]
        .as_object()
        .unwrap()
        .values()
        .all(|v| v.as_str().unwrap().contains("找不到工具 agent.reply")));
    programs.insert(
        "agent.reply".into(),
        before["automation"]["agent.reply"].clone(),
    );
    current
}

#[test]
fn the_four_exits_list_what_they_listed_before_the_catalog() {
    let settings = Settings::default();
    let current = now(&settings);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT);
    let before: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("快照文件在仓库里")).unwrap();
    let current = as_before_the_merge(without_new_state(current), &before);
    for exit in ["companion", "automation", "external"] {
        let size = match &before[exit] {
            Value::Array(items) => items.len(),
            Value::Object(items) => items.len(),
            _ => 0,
        };
        assert!(size > 20, "{exit} 的快照不该是空的");
        if before[exit] != current[exit] {
            let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap();
            let (a, b) = (pretty(&before[exit]), pretty(&current[exit]));
            let line = a
                .lines()
                .zip(b.lines())
                .position(|(x, y)| x != y)
                .unwrap_or(0);
            panic!(
                "{exit} 和登记前不一样，第 {line} 行附近：\n之前：{}\n现在：{}",
                a.lines()
                    .skip(line.saturating_sub(3))
                    .take(8)
                    .collect::<Vec<_>>()
                    .join("\n"),
                b.lines()
                    .skip(line.saturating_sub(3))
                    .take(8)
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
    }
}

/// 目录里登记的“给自动化”（`exits.automation`）和程序里 `tool()` 真正的判断（`program_callable`，ADR 046 D2）对得上：
/// 第 1 期 effect、exits 只登记、不参与判断，这里保证登记的和行为一致。不给她的，程序里也调不了（目录里找不到）。
#[test]
fn registered_automation_exits_match_what_programs_can_call() {
    use kotone_core::catalog::Exit;
    let settings = Settings::default();
    let her = crate::foundation::hotkey_bind::catalog(&settings);
    for capability in super::capabilities::catalog().entries() {
        let callable = her
            .get(&capability.name)
            .is_some_and(|entry| kotone_agent::permissions::program_callable(entry).is_ok());
        assert_eq!(
            capability.exits.contains(Exit::Automation),
            callable,
            "{}",
            capability.name
        );
        if capability.companion_only {
            assert!(
                !capability.exits.contains(Exit::External),
                "{}",
                capability.name
            );
        }
    }
}

/// 影响分级登记（第 1 期只登记、不参与判断）：锚点点名的几样在对的那一档；目录里每个标记都在对应表里（不靠“表里没有算
/// 对外”兜底）。
#[test]
fn every_capability_has_an_effect_from_the_table() {
    use kotone_core::catalog::{Effect, EFFECT_OF};
    let catalog = super::capabilities::catalog();
    for capability in catalog.entries() {
        for label in &capability.side_effects {
            assert!(
                EFFECT_OF.iter().any(|(known, _)| known == label),
                "{} 的 {label} 不在对应表里",
                capability.name
            );
        }
    }
    let effect = |name: &str| catalog.get(name).unwrap().effect;
    assert_eq!(effect("screen.capture"), Effect::Read);
    assert_eq!(effect("ocr.recognize"), Effect::Read);
    assert_eq!(effect(kotone_core::catalog::state::NAME), Effect::Read);
    assert_eq!(effect("settings.update"), Effect::Local);
    assert_eq!(effect("automation.save"), Effect::Local);
    assert_eq!(effect("models.download"), Effect::Local);
    assert_eq!(effect("game.launch"), Effect::Local);
    assert_eq!(effect("game.act"), Effect::Game);
    // 往高归的（UNSURE）：程序能发到游戏聊天、叫她、调任意工具；命令能联网花钱；在线识别上传计费
    assert_eq!(effect("automation.run"), Effect::External);
    assert_eq!(effect("shell.run"), Effect::External);
    assert_eq!(effect("voice.listen.start"), Effect::External);
    assert_eq!(effect("game_chat.send"), Effect::External);
    assert_eq!(effect("web.search"), Effect::External);
    assert_eq!(effect("companion.check"), Effect::External);
}

/// ADR 058 验收第 1 条：删掉目录里一条，四个出口同时少了它——她的清单、外部 Agent 的工具服务列表、MCP 列的工具、
/// 程序里的 `tool()`（找不到）。没删的那份里四处都有它（对照）。
#[test]
fn removing_a_capability_removes_it_from_every_exit() {
    let settings = Settings::default();
    let name = "settings.get";
    let full = super::capabilities::assemble(&super::capabilities::service_limits());
    assert_eq!(&full, super::capabilities::catalog().as_ref());
    let fewer = full.clone().without(name);
    let saved: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (catalog, present) in [(&full, true), (&fewer, false)] {
        let her = crate::companion::agent::her_catalog(
            &settings,
            catalog,
            &BTreeMap::new(),
            &[],
            &crate::plugins::plugins::offers_for(&settings),
        );
        assert_eq!(her.get(name).is_some(), present, "伙伴");
        let specs = kotone_tools::catalog::tool_specs(catalog, &all_ready());
        assert_eq!(
            specs.iter().any(|s| s["name"] == name),
            present,
            "外部 Agent"
        );
        let mcp = kotone_cli::mcp_listed_tools(&specs);
        assert_eq!(
            mcp.iter().any(|t| t["name"] == "kotone_settings_get"),
            present,
            "MCP"
        );
        let state = format!(
            "{:?}",
            crate::automation::ToolRules::with_catalog(settings.clone(), catalog)
                .state(name, Some(&saved))
        );
        assert_eq!(state == "Ready", present, "自动化：{state}");
        if !present {
            assert!(state.contains("找不到工具 settings.get"), "{state}");
        }
    }
}
