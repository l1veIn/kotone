//! 地基能力 `llm.complete`（单次无状态大模型补全）：
//!
//! - 默认走玩家为伙伴配置好的 API 连接（[`crate::companion::companion::connection_ready`]），调用
//!   [`kotone_ai::once::chat_once_with_usage`] 并记入用量账本（`UsageKind::Other`）。
//! - 传入 `tool` 时，按严格白名单转给符合同一接口的自定义 / 第三方插件工具（绝不分发给核心 / 宿主工具、仅页面工具或游戏输入工具）。

use kotone_core::catalog::capability::GAME_INPUT_LABELS;
use kotone_core::catalog::tool::ToolSpec;
use kotone_core::catalog::Caller;
use kotone_core::settings::Settings;
use kotone_plugin::manifest::Audience;
use kotone_tools::host::HostError;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::automation::ToolRules;
use crate::plugins::host::builtin::{audiences, Audiences};
use crate::plugins::host::third_party;
use crate::plugins::plugins::{self, PluginEntry, PluginKind};

const MAX_SYSTEM_CHARS: usize = 16_000;
const MAX_INPUT_CHARS: usize = 16_000;
const MAX_MESSAGES: usize = 64;
const MAX_MESSAGE_CHARS: usize = 8_000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LlmCompleteArgs {
    #[serde(default)]
    system: Option<String>,
    #[serde(default)]
    messages: Option<Vec<LlmMessageArg>>,
    input: String,
    #[serde(default)]
    json: Option<bool>,
    #[serde(default)]
    temperature: Option<f64>,
    #[serde(default)]
    max_tokens: Option<u32>,
    #[serde(default)]
    tool: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LlmMessageArg {
    role: String,
    content: String,
}

#[derive(Debug, Clone, PartialEq)]
struct ValidatedArgs {
    system: Option<String>,
    messages: Vec<kotone_ai::once::Message>,
    input: String,
    json: bool,
    json_explicit: bool,
    temperature: Option<f64>,
    max_tokens: Option<u32>,
    delegate_tool: Option<String>,
}

fn validate_args(args: Value) -> Result<ValidatedArgs, HostError> {
    let parsed: LlmCompleteArgs = super::catalog::parse(
        kotone_core::catalog::host::foundation::TOOL_LLM_COMPLETE,
        args,
    )?;

    let input = parsed.input.trim();
    if input.is_empty() || input.chars().count() > MAX_INPUT_CHARS {
        return Err(HostError::InvalidArguments(format!(
            "llm.complete: input 不能为空且最多 {MAX_INPUT_CHARS} 字"
        )));
    }

    let system = match parsed
        .system
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => {
            if s.chars().count() > MAX_SYSTEM_CHARS {
                return Err(HostError::InvalidArguments(format!(
                    "llm.complete: system 最多 {MAX_SYSTEM_CHARS} 字"
                )));
            }
            Some(s.to_string())
        }
        None => None,
    };

    let mut messages = Vec::new();
    if let Some(list) = parsed.messages {
        if list.len() > MAX_MESSAGES {
            return Err(HostError::InvalidArguments(format!(
                "llm.complete: messages 最多 {MAX_MESSAGES} 条"
            )));
        }
        for msg in list {
            if msg.role != "user" && msg.role != "assistant" {
                return Err(HostError::InvalidArguments(
                    "llm.complete: messages[].role 只能是 user 或 assistant".into(),
                ));
            }
            if msg.content.chars().count() > MAX_MESSAGE_CHARS {
                return Err(HostError::InvalidArguments(format!(
                    "llm.complete: messages[].content 最多 {MAX_MESSAGE_CHARS} 字"
                )));
            }
            messages.push(kotone_ai::once::Message {
                role: msg.role,
                content: msg.content,
            });
        }
    }

    if let Some(temp) = parsed.temperature {
        if !temp.is_finite() || !(0.0..=2.0).contains(&temp) {
            return Err(HostError::InvalidArguments(
                "llm.complete: temperature 必须在 0.0 到 2.0 之间".into(),
            ));
        }
    }

    if let Some(max_tokens) = parsed.max_tokens {
        if !(1..=4096).contains(&max_tokens) {
            return Err(HostError::InvalidArguments(
                "llm.complete: maxTokens 必须在 1 到 4096 之间".into(),
            ));
        }
    }

    let delegate_tool = parsed
        .tool
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != kotone_core::catalog::host::foundation::TOOL_LLM_COMPLETE)
        .map(str::to_string);

    Ok(ValidatedArgs {
        system,
        messages,
        input: input.to_string(),
        json: parsed.json.unwrap_or(false),
        json_explicit: parsed.json.is_some(),
        temperature: parsed.temperature,
        max_tokens: parsed.max_tokens,
        delegate_tool,
    })
}

/// 剥掉可选的 ```json ... ``` 代码块并解析 JSON。
pub(crate) fn parse_json_reply(text: &str) -> Result<Value, String> {
    let trimmed = text.trim();
    let inner = if let Some(after_open) = trimmed.strip_prefix("```") {
        let body = after_open
            .find('\n')
            .map(|idx| &after_open[idx + 1..])
            .unwrap_or(after_open);
        body.trim_end().strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };
    serde_json::from_str::<Value>(inner).map_err(|e| format!("模型返回的 JSON 格式不正确：{e}"))
}

fn is_tool_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !name.ends_with('.')
        && !name.contains("..")
}

fn validate_delegate_name(target: &str) -> Result<(), HostError> {
    if !is_tool_name(target) || kotone_core::catalog::capability::is_automation_tool(target) {
        return Err(HostError::InvalidArguments(format!(
            "llm.complete: 非法的目标工具名 {target}"
        )));
    }
    Ok(())
}

fn validate_delegate_target(
    target: &str,
    plugin: &PluginEntry,
    spec: &ToolSpec,
    audiences: &Audiences,
    settings: &Settings,
    rules: &ToolRules,
    caller: &Caller,
) -> Result<(), HostError> {
    if !spec.for_model() {
        return Err(HostError::Failed(format!(
            "{target} 只给插件的页面用，不能通过 llm.complete 调用"
        )));
    }
    let visible = match &plugin.kind {
        PluginKind::Builtin { .. } => {
            audiences.sees(target, Audience::Automation)
                || audiences.sees(target, Audience::Companion)
        }
        PluginKind::ThirdParty(_) => {
            third_party::for_automation(&plugin.id, target)
                || third_party::for_companion(&plugin.id, target)
        }
    };
    if !visible {
        return Err(HostError::Failed(format!(
            "{target} 不对自动化或伙伴开放，不能通过 llm.complete 调用"
        )));
    }
    if spec
        .side_effects
        .iter()
        .any(|s| GAME_INPUT_LABELS.contains(&s.as_str()))
    {
        return Err(HostError::Failed(format!(
            "{target} 会往游戏里按键或打字，不能通过 llm.complete 调用"
        )));
    }
    if matches!(caller, Caller::ExternalAgent { .. })
        && matches!(plugin.kind, PluginKind::ThirdParty(_))
    {
        return Err(HostError::Failed(format!(
            "{target} 是第三方插件工具，不转给外部 Agent"
        )));
    }
    if !plugins::enabled(settings, plugin) {
        return Err(HostError::Failed(format!(
            "「{}」插件关着（在左侧栏的「插件」里可以打开）",
            plugin.name
        )));
    }
    rules
        .entry(target, None)
        .map(|_| ())
        .map_err(|state| HostError::Failed(state.refusal(target)))
}

fn build_forward_args(validated: &ValidatedArgs) -> Value {
    let mut forward = serde_json::Map::new();
    if let Some(ref system) = validated.system {
        forward.insert("system".into(), json!(system));
    }
    if !validated.messages.is_empty() {
        forward.insert(
            "messages".into(),
            Value::Array(
                validated
                    .messages
                    .iter()
                    .map(|m| json!({"role": m.role, "content": m.content}))
                    .collect(),
            ),
        );
    }
    forward.insert("input".into(), json!(validated.input));
    if validated.json_explicit {
        forward.insert("json".into(), json!(validated.json));
    }
    if let Some(temp) = validated.temperature {
        forward.insert("temperature".into(), json!(temp));
    }
    if let Some(max_tokens) = validated.max_tokens {
        forward.insert("maxTokens".into(), json!(max_tokens));
    }
    Value::Object(forward)
}

fn normalize_tool_reply(
    tool: &str,
    result: kotone_core::catalog::tool::ToolResult,
    want_json: bool,
) -> Result<Value, HostError> {
    if let Some(obj) = result.content.as_object() {
        if obj.get("status").and_then(Value::as_str) == Some("disabled") {
            let reason = obj
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("插件当前已关闭");
            return Err(HostError::Failed(reason.to_string()));
        }
    }
    let mut text = match &result.content {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let mut parsed_json: Option<Value> = None;

    if let Some(structured) = result.structured_content {
        if let Some(obj) = structured.as_object() {
            if let Some(t) = obj.get("text").and_then(Value::as_str) {
                text = t.to_string();
            } else if text.trim().is_empty() {
                text = structured.to_string();
            }
            if let Some(j) = obj.get("json").filter(|v| !v.is_null()) {
                parsed_json = Some(j.clone());
            } else if !obj.contains_key("text") {
                parsed_json = Some(structured);
            }
        } else if !structured.is_null() {
            if text.trim().is_empty() {
                text = structured.to_string();
            }
            parsed_json = Some(structured);
        }
    }

    if want_json && parsed_json.is_none() {
        parsed_json = Some(parse_json_reply(&text).map_err(HostError::Failed)?);
    }

    if text.trim().is_empty() && parsed_json.is_none() {
        return Err(HostError::Failed(format!("{tool} 返回了空结果")));
    }

    let mut out = json!({
        "text": text,
        "tool": tool,
    });
    if let Some(j) = parsed_json {
        out["json"] = j;
    }
    Ok(out)
}

/// 执行 `llm.complete`。
pub(crate) async fn complete(app: &AppHandle, args: Value, caller: &Caller) -> super::catalog::HostResult {
    let validated = validate_args(args)?;

    if let Some(ref target) = validated.delegate_tool {
        validate_delegate_name(target)?;
        let (plugin, spec) = plugins::any_owner(target)
            .and_then(|p| {
                let spec = p.tools().into_iter().find(|t| t.name == *target)?;
                Some((p, spec))
            })
            .ok_or_else(|| {
                HostError::InvalidArguments(format!("llm.complete: 找不到插件工具 {target}"))
            })?;
        let settings = app
            .state::<crate::SharedState>()
            .settings
            .read()
            .unwrap()
            .clone();
        let rules = ToolRules::of(settings.clone()).for_caller(caller);
        validate_delegate_target(
            target,
            &plugin,
            &spec,
            audiences(),
            &settings,
            &rules,
            caller,
        )?;
        let forward = build_forward_args(&validated);
        let result = plugins::call(app, target, &forward, caller.clone())
            .await
            .map_err(HostError::Failed)?;
        return normalize_tool_reply(target, result, validated.json);
    }

    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let connection = crate::companion::companion::connection_ready(app, &settings)
        .map_err(HostError::Failed)?;

    let mut messages = Vec::with_capacity(validated.messages.len() + 2);
    if let Some(system) = validated.system {
        messages.push(kotone_ai::once::Message {
            role: "system".into(),
            content: system,
        });
    }
    messages.extend(validated.messages);
    messages.push(kotone_ai::once::Message {
        role: "user".into(),
        content: validated.input,
    });

    let body = kotone_ai::once::request_body_with_options(
        &connection,
        &messages,
        validated.temperature,
        validated.max_tokens,
        validated.json,
    );
    let cancel = kotone_core::cancel::CancellationToken::default();
    let reply = kotone_ai::once::chat_once_with_usage(
        &kotone_ai::once::client(),
        &connection,
        body,
        &cancel,
    )
    .await
    .map_err(|e| HostError::Failed(e.to_string()))?;

    if let Some(ref usage) = reply.usage {
        crate::foundation::usage::record_model(
            kotone_core::usage::UsageKind::Other,
            &connection.provider,
            &connection.model,
            "",
            caller,
            usage,
        );
    }

    let parsed_json = if validated.json {
        Some(parse_json_reply(&reply.text).map_err(HostError::Failed)?)
    } else {
        None
    };

    let mut out = json!({
        "text": reply.text,
        "model": connection.model,
        "provider": connection.provider,
        "tool": kotone_core::catalog::host::foundation::TOOL_LLM_COMPLETE,
    });
    if let Some(j) = parsed_json {
        out["json"] = j;
    }
    if let Some(usage) = reply.usage {
        if let Ok(v) = serde_json::to_value(usage) {
            out["usage"] = v;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::catalog::tool::{ToolResult, ToolSpec};
    use kotone_core::catalog::Author;
    use kotone_core::permissions::{PluginAutomations, Policy, Rule, Table};

    #[test]
    fn validate_args_enforces_strict_bounds_and_roles() {
        assert!(validate_args(json!({"input": "hello"})).is_ok());
        assert!(validate_args(json!({
            "system": "sys",
            "messages": [{"role": "user", "content": "hi"}, {"role": "assistant", "content": "ok"}],
            "input": "next",
            "json": true,
            "temperature": 0.5,
            "maxTokens": 512,
            "tool": "my.llm"
        }))
        .is_ok());

        for bad in [
            json!({}),
            json!({"input": "   "}),
            json!({"input": "x".repeat(16_001)}),
            json!({"input": "ok", "system": "x".repeat(16_001)}),
            json!({"input": "ok", "messages": [{"role": "system", "content": "hijack"}]}),
            json!({"input": "ok", "messages": [{"role": "tool", "content": "hijack"}]}),
            json!({"input": "ok", "messages": [{"role": "user", "content": "x".repeat(8_001)}]}),
            json!({"input": "ok", "messages": vec![json!({"role": "user", "content": "a"}); 65]}),
            json!({"input": "ok", "temperature": -0.1}),
            json!({"input": "ok", "temperature": 2.1}),
            json!({"input": "ok", "maxTokens": 0}),
            json!({"input": "ok", "maxTokens": 4097}),
            json!({"input": "ok", "unknown": 1}),
        ] {
            assert!(validate_args(bad.clone()).is_err(), "{bad}");
        }

        // tool = "llm.complete" or whitespace falls back to default built-in path
        assert_eq!(
            validate_args(json!({"input": "hi", "tool": "llm.complete"}))
                .unwrap()
                .delegate_tool,
            None
        );
        assert_eq!(
            validate_args(json!({"input": "hi", "tool": "  "}))
                .unwrap()
                .delegate_tool,
            None
        );
    }

    #[test]
    fn parse_json_reply_strips_markdown_fences() {
        assert_eq!(
            parse_json_reply("```json\n{\"a\": 1}\n```").unwrap(),
            json!({"a": 1})
        );
        assert_eq!(
            parse_json_reply("```\n[1, 2]\n```").unwrap(),
            json!([1, 2])
        );
        assert_eq!(parse_json_reply("{\"ok\":true}").unwrap(), json!({"ok": true}));
        assert!(parse_json_reply("not json").is_err());
    }

    #[test]
    fn delegate_validation_rejects_core_page_only_game_input_and_disabled() {
        for bad_name in ["automation.run", "saved.foo", "bad name", "1bad"] {
            assert!(validate_delegate_name(bad_name).is_err(), "{bad_name}");
        }
        assert!(plugins::any_owner("settings.get").is_none());
        assert!(plugins::any_owner("shell.run").is_none());
        assert!(plugins::any_owner("llm.complete").is_none());

        // Builtin plugin entry for testing
        let plugin = PluginEntry {
            id: "mock".into(),
            name: "Mock".into(),
            description: "Mock".into(),
            enabled_by_default: true,
            games: vec![],
            sources: vec![],
            notices: vec![],
            references: vec![],
            kind: PluginKind::Builtin {
                tools: vec![
                    ToolSpec::new("mock.llm", "custom llm", json!({"type": "object"})),
                    ToolSpec::new("mock.page", "page only", json!({"type": "object"})).app_only(),
                    ToolSpec::new("mock.chat", "game input", json!({"type": "object"}))
                        .side_effects(&["input"]),
                ],
                needs: &[],
            },
        };
        let mut settings = Settings::default();
        let rules = ToolRules::of(settings.clone());
        let aud = audiences();

        // Page-only rejected
        let page_spec = &plugin.tools()[1];
        assert!(validate_delegate_target(
            "mock.page",
            &plugin,
            page_spec,
            aud,
            &settings,
            &rules,
            &Caller::companion(),
        )
        .is_err());

        // GameInput rejected
        let input_spec = &plugin.tools()[2];
        assert!(validate_delegate_target(
            "mock.chat",
            &plugin,
            input_spec,
            aud,
            &settings,
            &rules,
            &Caller::companion(),
        )
        .is_err());

        // Disabled plugin rejected
        settings
            .plugins
            .entry("mock".into())
            .or_default()
            .enabled = Some(false);
        let llm_spec = &plugin.tools()[0];
        assert!(validate_delegate_target(
            "mock.llm",
            &plugin,
            llm_spec,
            aud,
            &settings,
            &rules,
            &Caller::companion(),
        )
        .is_err());
    }

    #[test]
    fn delegate_validation_checks_tool_rules_for_real_builtin_and_policy() {
        let plugin = plugins::owner("game-library.find").expect("game-library exists");
        let spec = plugin
            .tools()
            .into_iter()
            .find(|t| t.name == "game-library.find")
            .unwrap();
        let settings = Settings::default();
        let rules = ToolRules::of(settings.clone());
        assert!(validate_delegate_target(
            "game-library.find",
            plugin,
            &spec,
            audiences(),
            &settings,
            &rules,
            &Caller::companion(),
        )
        .is_ok());

        // Real page-only tool: game-library.games -> rejected
        let page_spec = plugin
            .tools()
            .into_iter()
            .find(|t| t.name == "game-library.games")
            .unwrap();
        assert!(validate_delegate_target(
            "game-library.games",
            plugin,
            &page_spec,
            audiences(),
            &settings,
            &rules,
            &Caller::companion(),
        )
        .is_err());

        // Real GameInput tool: lol.shout -> rejected
        let lol = plugins::owner("lol.shout").expect("lol exists");
        let shout_spec = lol
            .tools()
            .into_iter()
            .find(|t| t.name == "lol.shout")
            .unwrap();
        assert!(validate_delegate_target(
            "lol.shout",
            lol,
            &shout_spec,
            audiences(),
            &settings,
            &rules,
            &Caller::companion(),
        )
        .is_err());

        // User denied that tool -> ToolRules rejects
        let mut denied_settings = Settings::default();
        denied_settings.agent.permissions = Policy {
            rules: [("game-library.find".into(), Rule::Deny)].into(),
            ..Default::default()
        };
        let denied_rules = ToolRules::of(denied_settings.clone());
        assert!(validate_delegate_target(
            "game-library.find",
            plugin,
            &spec,
            audiences(),
            &denied_settings,
            &denied_rules,
            &Caller::companion(),
        )
        .is_err());

        // Unaccepted third-party plugin automation -> ToolRules rejects
        let mut table = Table::default();
        table.plugin_automations.insert(
            "tp".into(),
            PluginAutomations {
                builtin: false,
                accepted: false,
                ..Default::default()
            },
        );
        let tp_rules = ToolRules::of(settings.clone()).for_plugin("tp", table);
        assert!(validate_delegate_target(
            "game-library.find",
            plugin,
            &spec,
            audiences(),
            &settings,
            &tp_rules,
            &Caller::automation("tp.auto", Author::Plugin { id: "tp".into() }),
        )
        .is_err());
    }

    #[test]
    fn normalize_tool_reply_handles_text_structured_and_json() {
        let plain = normalize_tool_reply(
            "custom.llm",
            ToolResult::content(Value::String("hello".into())),
            false,
        )
        .unwrap();
        assert_eq!(plain, json!({"text": "hello", "tool": "custom.llm"}));

        let fenced = normalize_tool_reply(
            "custom.llm",
            ToolResult::content(Value::String("```json\n{\"k\":42}\n```".into())),
            true,
        )
        .unwrap();
        assert_eq!(fenced["json"], json!({"k": 42}));
        assert_eq!(fenced["tool"], "custom.llm");

        let mut structured = ToolResult::content(Value::String("ignored".into()));
        structured.structured_content = Some(json!({"text": "from-struct", "json": {"ok": true}}));
        let norm = normalize_tool_reply("custom.llm", structured, true).unwrap();
        assert_eq!(
            norm,
            json!({"text": "from-struct", "json": {"ok": true}, "tool": "custom.llm"})
        );

        let disabled = ToolResult::content(json!({"status": "disabled", "text": "插件关着"}));
        assert!(normalize_tool_reply("custom.llm", disabled, false).is_err());
    }
}
