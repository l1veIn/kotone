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
//! 登记以后多出来的只有地基的 `kotone.state`（ADR 058 新加的，四个出口都有）：比之前先查它在、再把它拿掉。
//! 重新生成：`KOTONE_WRITE_SNAPSHOT=1 cargo test -p kotone-tauri exits_snapshot`（只在登记前生成一次；以后改了出口，
//! 要在提交说明里写清楚为什么变）。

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

#[test]
fn the_four_exits_list_what_they_listed_before_the_catalog() {
    let settings = Settings::default();
    let current = now(&settings);
    let write = std::env::var_os("KOTONE_WRITE_SNAPSHOT").is_some();
    let current = if write {
        current
    } else {
        without_new_state(current)
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT);
    if write {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut text = serde_json::to_string_pretty(&current).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        return;
    }
    let before: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("快照文件在仓库里")).unwrap();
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
