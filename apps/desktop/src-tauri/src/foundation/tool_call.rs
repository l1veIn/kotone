//! 按来源调一个工具：玩家设下的热键（ADR 040 第 3 期）和自动化程序里的 `tool()`（ADR 046 D1）共用这一份。
//!
//! 能不能调由调用方先判（热键 [`super::hotkey_bind::state`]，程序 `automation::ToolRules`），这里只管经哪条路调：
//! 工具服务的经进程内的工具服务；本体的（`game_chat.send`）照“替玩家发言”的前台规矩；插件的照自动化的规矩（第三方的
//! 也能调：是玩家在 Kotone 里设下的，不是转给外部 Agent）。调用方（ADR 057 的 [`Caller`]）：程序里的是那条自动化，
//! 热键是 [`Caller::hotkey`]（玩家写的自动化）。
//! 结果整理成一样的形状（[`Reply`]）：给她的那份，和插件给的结构化结果。等多久、停下怎么办由调用方管。

use serde_json::Value;
use tauri::AppHandle;

use crate::exits::tool_service;
use crate::plugins::plugins;

use kotone_agent::catalog::{Source, ToolEntry};
use kotone_core::catalog::Caller;

/// 谁在调。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum By {
    /// 玩家按了热键。
    Hotkey,
    /// 自动化程序里的 `tool()`：这条自动化（[`Caller::Automation`]）。
    Program(Caller),
}

impl By {
    /// 调用方（ADR 057）。
    fn who(&self) -> Caller {
        match self {
            By::Hotkey => Caller::hotkey(),
            By::Program(caller) => caller.clone(),
        }
    }

    /// 本体工具记下的调用方（发到游戏的记录里看得到）。
    fn caller(&self) -> &'static str {
        match self {
            By::Hotkey => "hotkey",
            By::Program(_) => "automation",
        }
    }

    fn service_not_ready(&self) -> &'static str {
        match self {
            By::Hotkey => "工具服务还没准备好，过一会再按",
            By::Program(_) => "工具服务还没准备好",
        }
    }

    fn not_bindable(&self, tool: &str) -> String {
        match self {
            By::Hotkey => format!("{tool} 不能绑热键（只在和她的对话里用）"),
            // 说一句：程序里有自己的 say() 函数（ADR 058 第 2 期）
            By::Program(_) if tool == kotone_core::catalog::output::SAY => {
                format!("{tool} 程序里调不了：程序里用 say()")
            }
            By::Program(_) => format!("{tool} 只在和她的对话里用，程序里调不了"),
        }
    }
}

/// 工具回来的东西。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reply {
    /// 给她的那份：工具服务的 `result`（没有时是 null），插件、本体的 `content`。
    pub content: Value,
    /// 插件、本体给的结构化结果（`structuredContent`，例如 `lol.match` 给程序的那份）；工具服务的没有。
    pub structured: Option<Value>,
}

impl Reply {
    /// 给程序的那份（ADR 046 D1）：有结构化结果用它，没有用给她的那份。
    pub(crate) fn for_program(&self) -> &Value {
        self.structured.as_ref().unwrap_or(&self.content)
    }
}

impl From<kotone_plugin_api::ToolResult> for Reply {
    fn from(result: kotone_plugin_api::ToolResult) -> Self {
        Self {
            content: result.content,
            structured: result.structured_content,
        }
    }
}

/// 调 `entry` 这个工具。`Err` 是工具自己说没成（工具服务 ok = false、插件返回错误），或者这条路走不通。
pub(crate) async fn call(
    app: &AppHandle,
    entry: &ToolEntry,
    args: Value,
    by: By,
) -> Result<Reply, String> {
    let tool = entry.name.as_str();
    match &entry.source {
        Source::Service => {
            let service = tool_service::service(app).ok_or(by.service_not_ready())?;
            let envelope = service
                .call(kotone_tools::protocol::ToolCallRequest {
                    request_id: None,
                    tool: tool.to_string(),
                    arguments: args,
                    timeout_ms: None,
                })
                .await;
            if envelope.ok {
                Ok(Reply {
                    content: envelope.result.unwrap_or(Value::Null),
                    structured: None,
                })
            } else {
                Err(envelope
                    .error
                    .map(|e| e.message)
                    .unwrap_or_else(|| format!("{tool} 没成")))
            }
        }
        Source::Body => super::game_chat::body_tool(app, tool, &args, by.caller(), by.who(), None)
            .await
            .map(Reply::from),
        Source::Plugin { .. } => plugins::call(app, tool, &args, by.who())
            .await
            .map(Reply::from),
        _ => Err(by.not_bindable(tool)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 程序拿到的是结构化结果（`lol.match` 的那份），没有就是给她的那份；热键弹幕那一行看给她的那份。
    #[test]
    fn programs_get_the_structured_result_when_there_is_one() {
        let mut result = kotone_plugin_api::ToolResult::content(json!("这局 12:30，3 比 5"));
        result.structured_content = Some(json!({"status": "ok", "gameTime": 750}));
        let reply = Reply::from(result);
        assert_eq!(reply.for_program()["gameTime"], 750);
        assert_eq!(reply.content, json!("这局 12:30，3 比 5"));
        let plain = Reply::from(kotone_plugin_api::ToolResult::content(
            json!({"status": "need_login"}),
        ));
        assert_eq!(plain.for_program(), &json!({"status": "need_login"}));
    }

    /// 热键的说法一点不变（「过一会再按」「不能绑热键」），程序的说法不提热键。
    #[test]
    fn hotkeys_and_programs_word_it_their_own_way() {
        let program = By::Program(Caller::automation(
            "a-1",
            kotone_core::catalog::Author::Player,
        ));
        assert_eq!(
            By::Hotkey.service_not_ready(),
            "工具服务还没准备好，过一会再按"
        );
        assert!(!program.service_not_ready().contains("按"));
        assert_eq!(
            By::Hotkey.not_bindable("say"),
            "say 不能绑热键（只在和她的对话里用）"
        );
        assert!(program.not_bindable("say").contains("程序里用 say()"));
        assert!(program.not_bindable("web.search").contains("程序里调不了"));
        assert_eq!(
            (By::Hotkey.caller(), program.caller()),
            ("hotkey", "automation")
        );
        // ADR 057：热键照玩家写的自动化的规矩，程序是它自己那条自动化
        assert_eq!(By::Hotkey.who(), Caller::hotkey());
        assert_eq!(
            program.who(),
            Caller::automation("a-1", kotone_core::catalog::Author::Player)
        );
    }
}
