//! 地基的输出（ADR 058 第 2 期起登记进能力目录；ADR 061 把七个输出都收进来、只排一个说话队列）。现在有两样：“说一句”
//! [`say`]（伙伴的 `speak`、外部 Agent 的 `agent.reply`、插件的 `Host::speak` 并成这一个名字），和“发到游戏聊天”
//! [`game_chat_send`]（入口在地基，ADR 041；ADR 058 第 3 期从 `kotone-agent` 的 `body.rs` 挪过来）。
//!
//! **过渡（ADR 061 统一 `say` 的参数之前）**：三条路还照原来的实现交付，参数也还不一样，所以每个出口按自己的视图给
//! （[`super::capability::View`]），不把对方的话给另一方：
//! - 伙伴看到的和她以前的 `speak` 一字不差（只是名字换成 `say`）：`text`（≤300）、`written`，她那段说明；执行走她的内置动作
//!   （`kotone-agent` 的 `BuiltinHost::say`：念出来、`written` 只写进聊天、打字的一轮不念）；
//! - 外部 Agent 看到的和以前的 `agent.reply` 一样（事件改名成 `say.delivered` / `say.failed`）：`text`（≤2000）、`requestId`、
//!   `outputs`、`wait`；执行走工具服务（受理、排在别的输出后面、等麦克风空闲）。结果的 Schema 引用了用户请求的样子，由
//!   工具服务登记时接上（`kotone-tools` 的 `catalog.rs`）；
//! - 插件是 `Host::say`（插件桥出口还没有，ADR 065）。

use serde_json::json;

use super::capability::{Capability, Exit, Route};
use crate::send_to_game::{CHANNEL_ALL, CHANNEL_TEAM, MAX_LINES, MAX_LINE_CHARS, MAX_TEXT_CHARS};

/// 说一句。
pub const SAY: &str = "say";

/// 伙伴看到的说明（她以前的 `speak`，名字换成 `say`）。
const SAY_FOR_HER: &str = "对玩家说话：text 会被原样念出来（只有这里的字会念，你的回复正文只显示在聊天窗口）。一两句口语，像打电话一样；说名字不说路径，网址只说网站名，不念代码、命令和编号，不用列表、Markdown 和表情。要讲的多时 text 只说一句结论，详细内容（步骤、要点、完整出装）写在 written 里：只显示在聊天窗口、不念。这一步只调用 say 时，说完这一轮就结束（没有下一步），所以要写的细节一定放进 written。";

/// 外部 Agent 看到的说明（以前的 `agent.reply`，事件改了名）。
const SAY_FOR_AGENTS: &str = "Tell the user something through Kotone: speak it (system voice / Kokoro) and/or show it as danmaku. With requestId it answers that user request (may be called more than once); without, it is an unsolicited notice. By default it returns as soon as the reply is accepted (status=accepted, deliveryId) and delivers in the background, queued behind other output and after the microphone is free; the outcome arrives as say.delivered / say.failed events carrying the deliveryId. wait=true blocks until delivery finishes (bounded by timeoutMs; long speech may exceed it).";

/// 目录里的“说一句”：给伙伴、给外部 Agent（程序里用全局函数 `say()`，不经 `tool()`）。
pub fn say() -> Capability {
    Capability::new(
        SAY,
        SAY_FOR_HER,
        json!({"type": "object", "additionalProperties": false, "required": ["text"], "properties": {
            "text": {"type": "string", "minLength": 1, "maxLength": 300, "description": "念出来的话"},
            "written": {"type": "string", "maxLength": 4000, "description": "可选：只显示在聊天窗口、不念的详细内容"}
        }}),
        &["speaks-or-shows-text"],
        Route::Output,
    )
    .view(
        Exit::External,
        SAY_FOR_AGENTS,
        json!({
            "type": "object",
            "required": ["text"],
            "additionalProperties": false,
            "properties": {
                "requestId": {"type": "string"},
                "text": {"type": "string", "minLength": 1, "maxLength": 2000},
                "outputs": {"type": "array", "items": {"enum": ["speech", "danmaku"]}, "description": "缺省用设置里的默认回答方式"},
                "wait": {"type": "boolean", "default": false, "description": "true：等播完 / 弹幕滚完再返回（受 timeoutMs 约束）"}
            }
        }),
    )
    .open_to(true, true, false)
}

/// 发到游戏聊天：替玩家往游戏聊天里发一句。名字不变：玩家设过的权限、外部 Agent 都认它（ADR 039 D2 第 4 问）。
pub const GAME_CHAT: &str = "game_chat.send";

/// 目录里的“发到游戏聊天”：给伙伴、给外部 Agent（程序里用全局函数 `chat()`；按键打字，`tool()` 不能调，ADR 046 D2），经桌面
/// 执行（[`Route::Body`]：入口是 `send_to_game`，她和外部 Agent 走同一个实现）。`_meta`（MCP Apps 的 `ui`）和结果 Schema 照插件的
/// 工具写；影响分级照标记算（`input` 是对外：锚点“发到游戏聊天”）。不再写执行记录（2026-11-27 玩家：那不是自动化），副作用
/// 只有按键 / 发话。
pub fn game_chat_send() -> Capability {
    let mut cap = Capability::new(
        GAME_CHAT,
        format!(
            "替玩家把话发到当前游戏的聊天（按前台那个游戏的游戏配置：开聊天框键、频道与时序），默认发到队伍频道、按发送键（跟随用户的“自动发送”设置）。只在玩家明确要你替他说话或发送翻译时用；写成玩家本人的口吻，不加署名和引号。要发几条（例如战绩一人一条）就写成几行，一行发一条（最多 {MAX_LINES} 行，每行最多 {MAX_LINE_CHARS} 字）。英雄联盟客户端在前台时（选英雄、房间里）经英雄联盟插件走客户端的聊天接口发，不按键，几行连成一条，那里只有队伍频道（自定义对局两边都看得到）、不能只打进聊天框不发。结果说走了哪条路（route：keys 按键 / console 控制台 / client 客户端的聊天接口）、发到哪个频道、发了几行；没发出去会说原因（例如前台不是游戏、修饰键一直按着、正在发别的），不要自己重发同一句。"
        ),
        json!({"type": "object", "additionalProperties": false, "required": ["text"], "properties": {
            "text": {"type": "string", "minLength": 1, "maxLength": MAX_TEXT_CHARS, "description": format!("要发的话；多行时一行发一条（最多 {MAX_LINES} 行，每行最多 {MAX_LINE_CHARS} 字）")},
            "channel": {"type": "string", "enum": [CHANNEL_TEAM, CHANNEL_ALL], "description": "team = 队伍（缺省），all = 所有人（对面也看得到）；游戏配置里没有“所有人”频道时不发"},
            "send": {"type": "boolean", "description": "缺省跟随用户设置；false 只打进聊天框不发送（只能一行）"}
        }}),
        &["input"],
        Route::Body,
    )
    .output(json!({"type": "object"}))
    .open_to(true, true, false);
    cap.meta = Some(json!({"ui": {"visibility": ["model", "app"]}}));
    cap
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 各出口只看到自己的：她没有外部 Agent 的参数和英文说明，外部 Agent 没有她的 `written`。
    #[test]
    fn each_exit_sees_only_its_own_view() {
        let say = say();
        let hers = say.input_for(Exit::Companion);
        let props = hers["properties"].as_object().unwrap();
        assert_eq!(props.keys().collect::<Vec<_>>(), ["text", "written"]);
        assert_eq!(hers["properties"]["text"]["maxLength"], 300);
        assert!(say
            .description_for(Exit::Companion)
            .starts_with("对玩家说话"));
        assert!(!say.description_for(Exit::Companion).contains("External"));
        let theirs = say.input_for(Exit::External);
        assert!(theirs["properties"].get("written").is_none());
        assert_eq!(theirs["properties"]["text"]["maxLength"], 2000);
        assert!(say
            .description_for(Exit::External)
            .contains("say.delivered / say.failed"));
        assert!(!say.description_for(Exit::External).contains("对玩家说话"));
        assert!(say.exits.companion && say.exits.external && !say.exits.automation);
    }

    /// 发到游戏聊天：说明、参数、副作用和以前（她的内置工具 → 语音输入插件的工具 → 本体 ToolSpec）一样；按键打字，程序里
    /// 不能调（用 `chat()`）；对外。
    #[test]
    fn game_chat_send_is_registered_like_before() {
        use super::super::capability::Effect;
        let send = game_chat_send();
        assert_eq!(send.name, "game_chat.send");
        assert_eq!(send.side_effects, ["input"]);
        assert!(!send.untrusted && send.visible_to_model);
        assert_eq!(send.effect, Effect::External);
        assert!(send.exits.companion && send.exits.external && !send.exits.automation);
        let props = &send.input["properties"];
        assert_eq!(props["channel"]["enum"], json!(["team", "all"]));
        assert_eq!(props["text"]["maxLength"], json!(2000));
        // 加的都是可选参数：只给 text 的旧调用照旧
        assert_eq!(send.input["required"], json!(["text"]));
        assert!(send.description.contains("一行发一条"));
        // ADR 041 第 2 期：说明里讲清选英雄、房间里走客户端的聊天接口，和 route 的三个值
        assert!(
            send.description.contains("客户端的聊天接口") && send.description.contains("client")
        );
    }
}
