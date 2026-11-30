//! 本体的“发到游戏聊天”（`game_chat.send`）在伙伴这一头剩下的：参数 → 发到游戏的入口的请求（[`chat_request`]）。
//! 名字、说明、参数登记在地基的能力目录里（ADR 058 第 3 期：[`kotone_core::catalog::output::game_chat_send`]），她经
//! [`crate::port::BuiltinHost::body_tool`] 交给桌面执行，外部 Agent 经工具服务交给桌面，两条路走同一个实现。

use kotone_core::catalog::Caller;
use kotone_core::output::game_chat::{
    ChannelPick, ChatRequest, CHANNEL_ALL, CHANNEL_TEAM, MAX_TEXT_CHARS,
};
use serde_json::Value;

/// 替玩家往游戏聊天里发一句（地基的输出，[`kotone_core::catalog::output::GAME_CHAT`]）。
pub const TOOL_GAME_CHAT: &str = kotone_core::catalog::output::GAME_CHAT;

/// 这个名字是不是本体经桌面执行的工具（[`kotone_core::catalog::Route::Body`]）。
pub fn owns(name: &str) -> bool {
    name == TOOL_GAME_CHAT
}

/// 工具服务 `system.capabilities` 里的样子（给外部 Agent、MCP）：照目录里的那条生成
/// （[`kotone_tools::catalog::service_spec`]）；测试里的假宿主用它当“宿主执行的工具”。
pub fn service_specs() -> Vec<Value> {
    let ready = kotone_tools::catalog::Readiness {
        windows_ready: true,
        capture_ready: true,
        reason: None,
        ocr_ready: true,
        ocr_reason: None,
        host_tools_ready: true,
    };
    vec![kotone_tools::catalog::service_spec(
        &kotone_core::catalog::output::game_chat_send(),
        &ready,
    )]
}

/// `game_chat.send` 的参数 → 发到游戏的入口的请求。分行、行数、每行字数在入口里查（只有一处规矩）；
/// `auto_send` = 玩家的“自动发送”设置（`send` 缺省时用）。截止时间、取消由调用方补。
pub fn chat_request(
    arguments: &Value,
    auto_send: bool,
    caller: Caller,
) -> Result<ChatRequest, String> {
    let text = arguments.get("text").and_then(Value::as_str).unwrap_or("");
    if text.trim().is_empty() {
        return Err("要发的话是空的".into());
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(format!("要发的话超过 {MAX_TEXT_CHARS} 字"));
    }
    let channel = match arguments.get("channel") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if id == CHANNEL_TEAM || id == CHANNEL_ALL => Some(ChannelPick {
            id: id.clone(),
            for_game: None,
        }),
        Some(other) => {
            return Err(format!(
                "channel 只能是 team（队伍）或 all（所有人），不是 {other}"
            ))
        }
    };
    let send = match arguments.get("send") {
        None | Some(Value::Null) => auto_send,
        Some(Value::Bool(send)) => *send,
        Some(other) => return Err(format!("send 只能是 true 或 false，不是 {other}")),
    };
    let mut request = ChatRequest::new(text, caller);
    request.channel = channel;
    request.send = send;
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 名字只认这一个；工具服务里的样子不属于哪个插件。定义的测试在 `kotone_core::catalog::output`。
    #[test]
    fn game_chat_send_is_the_bodys() {
        assert!(owns("game_chat.send") && !owns("game_chat") && !owns("game_chat.read"));
        let spec = &service_specs()[0];
        assert_eq!(spec["name"], "game_chat.send");
        assert_eq!(spec["sideEffects"], json!(["input"]));
        assert!(spec.get("plugin").is_none(), "本体的工具不属于哪个插件");
    }

    #[test]
    fn chat_request_reads_text_channel_and_send() {
        let r = chat_request(
            &json!({"text": "亚索 2/0/1\n劫 0/2/0"}),
            true,
            Caller::companion(),
        )
        .unwrap();
        assert_eq!(r.text, "亚索 2/0/1\n劫 0/2/0", "分行交给入口");
        assert!(r.send && r.channel.is_none());
        assert_eq!(r.caller, Caller::companion());
        let r = chat_request(
            &json!({"text": "gg", "channel": "all", "send": false}),
            true,
            Caller::tool_service(),
        )
        .unwrap();
        assert_eq!(r.channel.unwrap().id, "all");
        assert!(!r.send);
        // send 缺省跟随玩家设置
        assert!(
            !chat_request(&json!({"text": "gg"}), false, Caller::tool_service())
                .unwrap()
                .send
        );
        for bad in [
            json!({}),
            json!({"text": "  \n "}),
            json!({"text": "gg", "channel": "party"}),
            json!({"text": "gg", "send": "yes"}),
        ] {
            assert!(
                chat_request(&bad, true, Caller::tool_service()).is_err(),
                "{bad}"
            );
        }
        assert!(chat_request(
            &json!({"text": "字".repeat(2001)}),
            true,
            Caller::tool_service()
        )
        .is_err());
    }
}
