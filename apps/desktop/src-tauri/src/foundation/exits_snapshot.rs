//! 当前 0.2.0 能力目录与四出口（伙伴 / 自动化 / 外部 Agent / 插件桥）契约测试（ADR 058 / 061 / 065）。
//!
//! 锁住核心不变量：
//! - 目录里每个能力都有清晰可见性、影响分级（副作用标记全在对应表里）与非空说明，`companion_only` 不漏给外部 Agent；
//! - 内置插件注册的工具合法无重名且不与核心目录冲突，`page`-only 工具绝不泄漏给伙伴 / 外部 Agent / MCP / 自动化；
//! - 同一能力在四个出口的名字、参数 Schema、说明与权限决定一致，删掉一条四出口同时消失；
//! - 仓库内没有第二处手写工具清单，`docs/tool-service.md`、`integrations/skills/kotone/SKILL.md` 与前端工具表均与当前目录同步；
//! - 每个 `Route::Host` 能力在所属块的 `host_tools.rs` 里都有处理分支。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use kotone_core::settings::Settings;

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

fn external_specs(settings: &Settings) -> Vec<Value> {
    let mut specs = kotone_tools::catalog::tool_specs(super::catalog::catalog(), &all_ready());
    specs.extend(crate::exits::tool_service::hosted_tool_specs(settings));
    specs
}

fn known_tool_names() -> BTreeSet<String> {
    let mut names: BTreeSet<String> = super::catalog::catalog()
        .entries()
        .iter()
        .map(|c| c.name.clone())
        .collect();
    for plugin in crate::plugins::host::builtin::entries() {
        names.extend(plugin.tools().into_iter().map(|t| t.name));
    }
    names
}

/// 每个内置目录能力都有唯一名字、非空说明、合法副作用与影响分级，且 `exits.automation` 与 `program_callable` 对齐。
#[test]
fn every_catalog_capability_is_well_formed() {
    use kotone_core::catalog::{Effect, Exit, EFFECT_OF};
    let settings = Settings::default();
    let catalog = super::catalog::catalog();
    let her = crate::foundation::hotkey_bind::catalog(&settings);

    let mut seen = BTreeSet::new();
    for cap in catalog.entries() {
        assert!(!cap.name.trim().is_empty(), "能力名不能为空");
        assert!(seen.insert(cap.name.as_str()), "能力重名：{}", cap.name);
        assert!(
            !cap.description.trim().is_empty(),
            "{} 说明不能为空",
            cap.name
        );
        for label in &cap.side_effects {
            assert!(
                EFFECT_OF.iter().any(|(known, _)| known == label),
                "{} 的副作用标记 {label} 不在 EFFECT_OF 表里",
                cap.name
            );
        }
        if cap.companion_only {
            assert!(
                !cap.exits.contains(Exit::External),
                "{} 标为 companion_only 却暴露给外部 Agent",
                cap.name
            );
        }
        let callable = her
            .get(&cap.name)
            .is_some_and(|entry| kotone_agent::permissions::program_callable(entry).is_ok());
        assert_eq!(
            cap.exits.contains(Exit::Automation),
            callable,
            "{} 的 exits.automation 与 program_callable 不一致",
            cap.name
        );
    }

    let effect = |name: &str| catalog.get(name).unwrap().effect;
    assert_eq!(effect("screen.capture"), Effect::Read);
    assert_eq!(effect("ocr.recognize"), Effect::Read);
    assert_eq!(effect(kotone_core::catalog::state::NAME), Effect::Read);
    assert_eq!(effect("settings.update"), Effect::Local);
    assert_eq!(effect("automation.save"), Effect::Local);
    assert_eq!(effect("models.download"), Effect::Local);
    assert_eq!(
        kotone_core::catalog::effect_of(&["launches-program"]),
        Effect::Local
    );
    assert_eq!(effect("game.act"), Effect::Game);
    for external in [
        "automation.run",
        "shell.run",
        kotone_core::listen_app::LISTEN_APP,
        kotone_core::listen_app::LISTEN_MIC,
        "game_chat.send",
        "web.search",
        "companion.check",
    ] {
        assert_eq!(effect(external), Effect::External, "{external}");
    }
}

/// 内置插件注册的工具合法无重名、不与核心目录冲突，且 `page`-only（或空 `visible_to`）工具绝不泄漏给伙伴、外部 Agent、MCP 与自动化。
#[test]
fn builtin_plugins_have_valid_unique_tools_and_page_only_never_leaks() {
    use kotone_plugin::Audience;

    let mut all_on = Settings::default();
    for entry in crate::plugins::host::builtin::entries() {
        all_on.plugins.entry(entry.id.clone()).or_default().enabled = Some(true);
    }

    let catalog = super::catalog::catalog();
    let core_names: BTreeSet<&str> = catalog.entries().iter().map(|c| c.name.as_str()).collect();
    let her = crate::companion::agent::her_catalog(
        &all_on,
        catalog,
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&all_on),
    );
    let external = external_specs(&all_on);
    let external_names: BTreeSet<&str> =
        external.iter().filter_map(|s| s["name"].as_str()).collect();
    let mcp_names: BTreeSet<String> = kotone_cli::mcp_listed_tools(&external)
        .into_iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    let hotkey_cat = crate::foundation::hotkey_bind::catalog(&all_on);
    let rules = crate::automation::ToolRules::of(all_on.clone());
    let saved: BTreeMap<String, Vec<String>> = BTreeMap::new();

    let mut plugin_tools = BTreeSet::new();
    let mut page_only_count = 0usize;

    for (manifest, _) in crate::plugins::host::builtin::launches() {
        for tool in manifest.tools {
            assert!(
                !tool.name.trim().is_empty(),
                "插件 {} 存在空工具名",
                manifest.id
            );
            assert!(
                !tool.description.trim().is_empty(),
                "插件工具 {} 说明为空",
                tool.name
            );
            assert!(
                !core_names.contains(tool.name.as_str()),
                "插件工具 {} 与核心目录重名",
                tool.name
            );
            assert!(
                plugin_tools.insert(tool.name.clone()),
                "内置插件工具重名：{}",
                tool.name
            );

            let for_non_page = tool.visible_to.iter().any(|a| {
                matches!(
                    a,
                    Audience::Companion | Audience::External | Audience::Automation
                )
            });
            if !for_non_page {
                page_only_count += 1;
                assert!(
                    her.get(&tool.name).is_none(),
                    "page-only 工具 {} 泄漏给了伙伴",
                    tool.name
                );
                assert!(
                    !external_names.contains(tool.name.as_str()),
                    "page-only 工具 {} 泄漏给了外部 Agent",
                    tool.name
                );
                assert!(
                    !mcp_names.contains(&format!("kotone_{}", tool.name.replace('.', "_"))),
                    "page-only 工具 {} 泄漏给了 MCP",
                    tool.name
                );
                assert!(
                    hotkey_cat.get(&tool.name).is_none(),
                    "page-only 工具 {} 泄漏进了热键/程序目录",
                    tool.name
                );
                for (label, state) in [
                    (
                        "saved",
                        format!("{:?}", rules.state(&tool.name, Some(&saved))),
                    ),
                    ("adhoc", format!("{:?}", rules.state(&tool.name, None))),
                ] {
                    assert!(
                        state.starts_with("Blocked") || state.starts_with("Refused"),
                        "page-only 工具 {} 在自动化（{label}）里未拒绝：{state}",
                        tool.name
                    );
                }
            }
        }
    }
    assert!(plugin_tools.len() > 20, "内置插件工具数量异常");
    assert!(page_only_count > 5, "应覆盖多条 page-only 插件工具");
}

/// 删掉目录里一条，四个出口（伙伴 / 外部 Agent / MCP / 自动化）同时少了它。
#[test]
fn removing_a_capability_removes_it_from_every_exit() {
    let settings = Settings::default();
    let name = "settings.get";
    let full = super::catalog::assemble(&super::catalog::service_limits());
    assert_eq!(&full, super::catalog::catalog().as_ref());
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

/// 同一能力在各出口的名字、参数 Schema、说明与权限判断一致。
#[test]
fn every_capability_has_one_name_one_schema_and_one_decision_on_every_exit() {
    use kotone_agent::permissions::{
        hotkey_standing, program_standing, Decide, Decision, Mode, Policy, Rule, Standing,
    };
    let settings = Settings::default();
    let catalog = super::catalog::catalog();
    let her = crate::companion::agent::her_catalog(
        &settings,
        catalog,
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&settings),
    );
    let external = kotone_tools::catalog::tool_specs(catalog, &all_ready());
    let mcp = kotone_cli::mcp_listed_tools(&external);
    let mut checked = 0;

    for cap in catalog.entries() {
        let name = cap.name.as_str();
        let entry = her.get(name);
        assert_eq!(entry.is_some(), cap.exits.companion, "{name} 伙伴可见性");
        if let Some(entry) = entry {
            let mut expected = cap.input.clone();
            expected["type"] = json!("object");
            if expected.get("properties").is_none() {
                expected["properties"] = json!({});
            }
            assert_eq!(entry.parameters, expected, "{name} 伙伴参数");
        }
        let spec = external.iter().find(|s| s["name"] == name);
        assert_eq!(
            spec.is_some(),
            cap.exits.external,
            "{name} 外部 Agent 可见性"
        );
        if let Some(spec) = spec {
            assert_eq!(spec["inputSchema"], cap.input, "{name} 外部 Agent 参数");
            let tool = mcp
                .iter()
                .find(|t| t["name"] == format!("kotone_{}", name.replace('.', "_")));
            if kotone_cli::MCP_UNLISTED.contains(&name) {
                assert!(tool.is_none(), "{name} 不应列为动态 MCP 工具");
            } else {
                let tool = tool.unwrap_or_else(|| panic!("MCP 缺少 {name}"));
                let mut schema = tool["inputSchema"].clone();
                schema["type"] = cap.input["type"].clone();
                assert_eq!(schema, cap.input, "{name} MCP 参数");
                assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
            }
        }
        if let (Some(entry), Some(spec)) = (entry, spec) {
            assert_eq!(
                entry.description,
                spec["description"].as_str().unwrap(),
                "{name} 说明一致"
            );
        }
        let Some(entry) = entry else { continue };
        let policies = [
            Policy::default(),
            Policy {
                mode: Mode::ReadOnly,
                ..Policy::default()
            },
            Policy {
                mode: Mode::AllowAll,
                ..Policy::default()
            },
            Policy {
                rules: BTreeMap::from([(name.to_string(), Rule::Deny)]),
                ..Policy::default()
            },
            Policy {
                rules: BTreeMap::from([(name.to_string(), Rule::Ask)]),
                ..Policy::default()
            },
            Policy {
                rules: BTreeMap::from([(name.to_string(), Rule::Allow)]),
                ..Policy::default()
            },
        ];
        for policy in &policies {
            let expected = match policy.decide(entry, &json!({})) {
                Decision::Allow => "run",
                Decision::Ask { .. } => "confirm",
                Decision::Deny { .. } => "refused",
            };
            let word = |d: &Standing| match d {
                Standing::Run => "run",
                Standing::Confirm { .. } => "confirm",
                Standing::Refused { .. } => "refused",
            };
            if entry.bindable() {
                assert_eq!(
                    word(&hotkey_standing(policy, entry, &json!({}), None)),
                    expected,
                    "{name} 热键与伙伴结论一致（{policy:?}）"
                );
            }
            if cap.exits.automation {
                assert_eq!(
                    word(&program_standing(policy, entry, None, true)),
                    expected,
                    "{name} 保存自动化与伙伴结论一致（{policy:?}）"
                );
                let adhoc_expected = if expected == "confirm" {
                    "refused"
                } else {
                    expected
                };
                assert_eq!(
                    word(&program_standing(policy, entry, None, false)),
                    adhoc_expected,
                    "{name} 临时程序（{policy:?}）"
                );
            } else {
                assert_eq!(
                    word(&program_standing(policy, entry, None, true)),
                    "refused",
                    "{name} 不给自动化时程序里调不了"
                );
            }
            checked += 1;
        }
    }
    assert!(checked > 100, "{checked}");
}

/// 输出原子动作 `say` / `danmaku` / `card` 在伙伴、外部 Agent、MCP 三出口参数与可见性契约一致。
#[test]
fn the_outputs_are_listed_as_written() {
    let settings = Settings::default();
    let catalog = super::catalog::catalog();
    let her = crate::companion::agent::her_catalog(
        &settings,
        catalog,
        &BTreeMap::new(),
        &[],
        &crate::plugins::plugins::offers_for(&settings),
    );
    let say = her.get("say").unwrap();
    let keys: Vec<&String> = say.parameters["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["text", "written", "urgency", "expires", "fallback"]);
    assert_eq!(say.side_effects, ["speaks-or-shows-text"]);

    let card = her.get("card").unwrap();
    assert!(!kotone_agent::catalog::main_offers(card));
    assert!(kotone_agent::catalog::subagent_offers(card));
    assert!(her.get("danmaku").is_some());

    let external = kotone_tools::catalog::tool_specs(catalog, &all_ready());
    let mcp = kotone_cli::mcp_listed_tools(&external);
    for (name, mcp_name) in [
        ("say", "kotone_say"),
        ("danmaku", "kotone_danmaku"),
        ("card", "kotone_card"),
    ] {
        let spec = external.iter().find(|s| s["name"] == name).unwrap();
        assert_eq!(spec["effect"], "local", "{name}");
        let tool = mcp.iter().find(|t| t["name"] == mcp_name).unwrap();
        assert_eq!(tool["inputSchema"], spec["inputSchema"], "{name}");
        assert_eq!(
            tool["annotations"],
            json!({"readOnlyHint": false, "openWorldHint": false}),
            "{name}"
        );
    }
}

/// 全仓库没有残留旧静态手写工具表。
#[test]
fn no_second_handwritten_tool_list_is_left() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let gone = [
        "BASE_TOOLS",
        "HOST_TOOLS",
        "HOST_BUILTINS",
        "UNTRUSTED_RESULTS",
        "NOT_FOR_COMPANION",
        "FOR_PLUGINS",
        "COMPANION_ONLY",
    ];
    let mut found = Vec::new();
    let mut stack = vec![root.join("crates"), root.join("apps/desktop/src-tauri/src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.ends_with("exits_snapshot.rs")
            {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                for name in gone {
                    let hit = text.match_indices(name).any(|(i, _)| {
                        let before = text[..i].chars().next_back();
                        let after = text[i + name.len()..].chars().next();
                        let ident =
                            |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                        !ident(before) && !ident(after)
                    });
                    if hit {
                        found.push(format!("{} 里有 {name}", path.display()));
                    }
                }
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

const DOC_BEGIN: &str = "<!-- 下面这张表从能力目录生成（foundation/exits_snapshot.rs 的 the_tool_tables_in_the_docs_come_from_the_catalog），别手改 -->";
const DOC_END: &str = "<!-- 生成的表到这里 -->";

fn effect_zh(effect: kotone_core::catalog::Effect) -> &'static str {
    use kotone_core::catalog::Effect;
    match effect {
        Effect::Read => "只读",
        Effect::Local => "动本机",
        Effect::Game => "动游戏",
        Effect::External => "对外",
    }
}

fn owner_zh(owner: &kotone_core::catalog::Block) -> String {
    use kotone_core::catalog::Block;
    match owner {
        Block::Foundation => "地基".into(),
        Block::Companion => "伙伴".into(),
        Block::Automation => "自动化".into(),
        Block::Plugin { id } => format!("插件 `{id}`"),
    }
}

fn tool_service_table() -> String {
    let catalog = super::catalog::catalog();
    let mut out = vec![
        "| 工具 | 影响 | 也给 | 哪一块实现 |".to_string(),
        "| --- | --- | --- | --- |".to_string(),
    ];
    for cap in kotone_tools::catalog::listed(catalog) {
        let mut also = Vec::new();
        if cap.exits.companion {
            also.push("伙伴");
        }
        if cap.exits.automation {
            also.push("自动化 `tool()`");
        }
        if cap.exits.plugin {
            also.push("插件桥（ADR 065）");
        }
        out.push(format!(
            "| `{}` | {} | {} | {} |",
            cap.name,
            effect_zh(cap.effect),
            if also.is_empty() {
                "—".to_string()
            } else {
                also.join("、")
            },
            owner_zh(&cap.owner)
        ));
    }
    out.join("\n")
}

fn skill_table() -> String {
    let catalog = super::catalog::catalog();
    let mut out = vec![
        "| Tool | Effect | readOnlyHint (MCP) |".to_string(),
        "| --- | --- | --- |".to_string(),
    ];
    for cap in kotone_tools::catalog::listed(catalog) {
        out.push(format!(
            "| `{}` | {} | {} |",
            cap.name,
            cap.effect.as_str(),
            cap.effect == kotone_core::catalog::Effect::Read
        ));
    }
    out.join("\n")
}

fn generated_section(text: &str) -> Option<&str> {
    let start = text.find(DOC_BEGIN)? + DOC_BEGIN.len();
    let end = text[start..].find(DOC_END)? + start;
    Some(text[start..end].trim())
}

/// 文档里的工具表从能力目录生成（兼容 CRLF）：`docs/tool-service.md` 与 `integrations/skills/kotone/SKILL.md`
/// 与当前目录一致，且正文中提到的工具名均存在于目录或内置插件。
#[test]
fn the_tool_tables_in_the_docs_come_from_the_catalog() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for (file, table) in [
        ("docs/tool-service.md", tool_service_table()),
        ("integrations/skills/kotone/SKILL.md", skill_table()),
    ] {
        let path = root.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        let current = generated_section(&text).unwrap_or_else(|| panic!("{file} 里没有生成的表"));
        if current.replace("\r\n", "\n") == table {
            continue;
        }
        let write = std::env::var("KOTONE_WRITE_DOCS").as_deref() == Ok("1")
            && std::env::var_os("CI").is_none();
        if write {
            let start = text.find(DOC_BEGIN).unwrap() + DOC_BEGIN.len();
            let end = text[start..].find(DOC_END).unwrap() + start;
            let replaced = format!("{}\n{table}\n{}", &text[..start], &text[end..]);
            std::fs::write(&path, replaced).unwrap();
            panic!("{file} 的工具表已重新生成，请检查后提交");
        }
        panic!("{file} 的工具表和能力目录不一样（本机 KOTONE_WRITE_DOCS=1 重新生成）");
    }

    let text = std::fs::read_to_string(root.join("docs/tool-service.md")).unwrap();
    let known = known_tool_names();
    let section = &text[text.find("## 5. 已实现工具").unwrap()..text.find("## 6.").unwrap()];
    let mut seen = 0;
    for line in section.lines().filter(|l| l.starts_with("| `")) {
        let first = line.split('|').nth(1).unwrap_or("");
        for name in first.split('`').skip(1).step_by(2) {
            seen += 1;
            assert!(
                known.contains(name),
                "docs/tool-service.md 第 5 节提到的 {name} 不在能力目录里"
            );
        }
    }
    assert!(seen > 80, "{seen}");

    let skill = std::fs::read_to_string(root.join("integrations/skills/kotone/SKILL.md")).unwrap();
    let body = &skill[..skill.find(DOC_BEGIN).unwrap()];
    let spaces: BTreeSet<&str> = known
        .iter()
        .filter_map(|n| n.split_once('.').map(|(p, _)| p))
        .collect();
    let events: BTreeSet<String> = crate::foundation::bus::event_catalog(&Settings::default())
        .entries()
        .iter()
        .map(|e| e.spec.kind.clone())
        .collect();
    let settings = serde_json::to_value(Settings::default()).unwrap();
    let is_setting = |path: &str| {
        path.split('.')
            .try_fold(&settings, |v, key| v.get(key))
            .is_some()
    };
    let mut checked = 0;
    for word in body.split('`').skip(1).step_by(2) {
        let looks = !word.is_empty()
            && word.contains('.')
            && word
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_');
        let Some((space, _)) = word.split_once('.') else {
            continue;
        };
        let file = word.rsplit_once('.').is_some_and(|(_, ext)| {
            [
                "exe", "md", "json", "toml", "js", "ts", "rs", "py", "log", "zip", "png",
            ]
            .contains(&ext)
        });
        if !looks || file || !spaces.contains(space) || events.contains(word) || is_setting(word) {
            continue;
        }
        checked += 1;
        assert!(
            known.contains(word),
            "SKILL.md 提到的 {word} 不在能力目录里"
        );
    }
    assert!(checked > 20, "{checked}");
}

/// 前端两张按工具名写的表（`TOOL_LOCATIONS`、`toolLabels`）只引用真实工具或旧对话兼容名。
#[test]
fn frontend_tool_tables_name_real_tools() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let keys = |file: &str, start: &str| -> Vec<String> {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let from = text
            .find(start)
            .unwrap_or_else(|| panic!("{file} 里没有 {start}"))
            + start.len();
        let end = text[from..].find("\n};").unwrap() + from;
        text[from..end]
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//") && !l.is_empty())
            .map(|l| {
                l.split(':')
                    .next()
                    .unwrap()
                    .trim()
                    .trim_matches('"')
                    .to_string()
            })
            .collect()
    };
    const OLD_CONVERSATIONS: &[&str] = &[
        "reply.say",
        "session.spawn",
        "session.send",
        "session.list",
        "session.history",
        "session.stop",
        "ask",
        "game.list",
        "game.focus",
        "game.launch",
        "game.close",
        "game.installed",
        "game.state",
        "voice_chat.status",
        "voice_chat.install",
        "voice_chat.default_mic",
        "voice_chat.say",
        "game_voice.say",
        "voice_chat.test",
        "music",
        "voice.listen.stop",
        "interpreter.show",
    ];
    let known = known_tool_names();
    let locations = keys(
        "src/lib/stores/navigation.ts",
        "const TOOL_LOCATIONS: Record<string, [string, string]> = {",
    );
    assert!(locations.len() > 10);
    for key in &locations {
        assert!(
            known.contains(key),
            "TOOL_LOCATIONS 里的 {key} 不是现在的工具"
        );
    }
    let labels = keys(
        "src/lib/agent.ts",
        "const toolLabels: Record<string, string> = {",
    );
    assert!(labels.len() > 40);
    for key in &labels {
        assert!(
            known.contains(key) || OLD_CONVERSATIONS.contains(&key.as_str()),
            "toolLabels 里的 {key} 不是现在的工具"
        );
    }
}

/// 每个 `Route::Host` 能力在所属块的 `host_tools.rs` 里都有处理分支。
#[test]
fn every_host_capability_has_a_handler_in_its_block() {
    use super::catalog::{host_block, HostBlock};
    use kotone_core::catalog::Route;
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/kotone-core/src/catalog/host");
    let mut consts = BTreeMap::new();
    for entry in std::fs::read_dir(&core).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("pub const ") {
                let (name, value) = rest.split_once(": &str = ").unwrap();
                consts.insert(
                    name.to_string(),
                    value.trim_end_matches(';').trim_matches('"').to_string(),
                );
            }
        }
    }
    let arms = |file: &str| -> BTreeSet<String> {
        let text = std::fs::read_to_string(src.join(file)).unwrap();
        let mut out = BTreeSet::new();
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix("c::").and_then(|l| l.split(" =>").next()) {
                if let Some(tool) = consts.get(name) {
                    out.insert(tool.clone());
                }
            }
            for (arm, tool) in [
                (
                    "kotone_core::catalog::state::NAME =>",
                    kotone_core::catalog::state::NAME,
                ),
                (
                    "kotone_core::catalog::state::GET =>",
                    kotone_core::catalog::state::GET,
                ),
                (
                    "kotone_core::catalog::state::SCHEMA =>",
                    kotone_core::catalog::state::SCHEMA,
                ),
            ] {
                if line.starts_with(arm) {
                    out.insert(tool.to_string());
                }
            }
        }
        out
    };
    let handled = BTreeMap::from([
        (HostBlock::Foundation, arms("foundation/host_tools.rs")),
        (HostBlock::Companion, arms("companion/host_tools.rs")),
        (HostBlock::Automation, arms("automation/host_tools.rs")),
    ]);
    let mut checked = 0;
    for cap in super::catalog::catalog()
        .entries()
        .iter()
        .filter(|c| c.route == Route::Host)
    {
        let block = host_block(&cap.owner);
        assert!(
            handled[&block].contains(&cap.name),
            "{}（{:?}）在 {block:?} 的 host_tools.rs 里没有处理",
            cap.name,
            cap.owner
        );
        checked += 1;
    }
    assert_eq!(
        checked, 70,
        "67 个宿主能力 + kotone.state / state.get / state.schema"
    );
}
