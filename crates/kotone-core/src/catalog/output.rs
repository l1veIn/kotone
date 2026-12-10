//! 地基的输出（ADR 061“七个输出，一个名字”）：伙伴、自动化、插件、外部 Agent 碰到玩家的方式只有这一套，每个一个名字、
//! 一份说明和参数（ADR 058 第 2 期的 `Capability.views` 过渡在第 2 期删掉：每个出口看到的是同一份）。
//!
//! | 输出 | 名字 | 给谁（这一期） | 程序里 |
//! |---|---|---|---|
//! | 说一句 | [`SAY`] | 伙伴、外部 Agent | `say()` |
//! | 弹幕 | [`DANMAKU`] | 伙伴、外部 Agent | `danmaku()` |
//! | 卡片 / 一行字 | [`CARD`] | 外部 Agent | `card{}`、`line()` |
//! | 发到游戏聊天 | [`GAME_CHAT`] | 伙伴、外部 Agent | `chat()` |
//! | 说到游戏语音里 | [`GAME_VOICE`] | 伙伴、外部 Agent、自动化（第 4 步 3b：方法由游戏语音插件经插件桥给） | `tool("game_voice.say")` |
//! | 叫伙伴 | [`ASK`] | — | `ask()` |
//! | 问玩家 | [`ASK_PLAYER`] | — | `ask_player()` |
//!
//! 覆盖层的屏幕标注（ADR 074 第 2 期，[`overlay`]）：`overlay.draw` / `overlay.clear` 照 ADR 能力表开“四出口”——伙伴、外部
//! Agent（工具服务交给桌面执行）、程序里 `draw{}` / `clear()`，插件桥照目录标上（ADR 065 做好再接）。和弹幕同属输出的第一档
//! （ADR 059：对她、自动化、外部 Agent 默认允许）。`overlay.media` 只留名字（`crate::overlay::MEDIA`），不登记。
//!
//! 伙伴自己的 `say` 照她的内置动作念（边生成边念是它的流式版本，`written` 只写进聊天、打字的一轮不念）；外部 Agent 的经工具
//! 服务（受理、排地基唯一的说话队列、`say.delivered` / `say.failed` 事件）；程序里的 `say()` 排同一个队列。卡片不给伙伴（她
//! 的回答本来就在会话里），问玩家她用 `reply.ask`（ADR 061：`reply.ask` 是 `ask_player` 在通话里的样子）。参数的检查和缺省值
//! 在 [`crate::output::args`]，各出口共用。

use serde_json::json;

use super::capability::{Capability, Effect, Exits, Route};
use crate::output::args::{
    CARD_LINES_KEPT, DEFAULT_ASK_TIMEOUT_SECS, DEFAULT_EXPIRES_SECS, MAX_ASK_CHARS,
    MAX_ASK_PLAYER_CHARS, MAX_ASK_TIMEOUT_SECS, MAX_CARD_DETAIL_CHARS, MAX_CARD_KEY_CHARS,
    MAX_CARD_LINE_CHARS, MAX_CHOICES, MAX_CHOICE_CHARS, MAX_EXPIRES_SECS, MAX_SAY_CHARS,
    MAX_SUMMARY_CHARS, MAX_WRITTEN_CHARS, MIN_ASK_TIMEOUT_SECS, TONES,
};
use crate::output::game_chat::{
    CHANNEL_ALL, CHANNEL_TEAM, MAX_LINES, MAX_LINE_CHARS, MAX_TEXT_CHARS,
};
use crate::output::{DEFAULT_URGENCY, MAX_URGENCY};

/// 说一句。
pub const SAY: &str = "say";
/// 弹幕。
pub const DANMAKU: &str = "danmaku";
/// 卡片 / 一行字。
pub const CARD: &str = "card";
/// 发到游戏聊天：替玩家往游戏聊天里发一句。名字不变：玩家设过的权限、外部 Agent 都认它（ADR 039 D2 第 4 问）。
pub const GAME_CHAT: &str = "game_chat.send";
/// 读游戏聊天（入口，ADR 061 第 4 期；方法是以前的 `companion.read_chat`：截前台、有聊天区就只识别那块）。
pub const GAME_CHAT_READ: &str = super::host::TOOL_GAME_CHAT_READ;
/// 叫伙伴。
pub const ASK: &str = "ask";
/// 问玩家。
pub const ASK_PLAYER: &str = "ask_player";
/// 屏幕标注/贴图：画（ADR 074）。
pub const OVERLAY_DRAW: &str = "overlay.draw";
/// 屏幕标注/贴图：清掉在屏内容（ADR 074）。
pub const OVERLAY_CLEAR: &str = "overlay.clear";
/// 屏幕标注/贴图：列出当前在屏的覆盖层条目。
pub const OVERLAY_LIST: &str = "overlay.list";

/// `say` 的说明的前一半：伙伴以前那段（她的 `speak`，ADR 058 第 2 期起叫 `say`）。
pub const SAY_FOR_HER: &str = "对玩家说话：text 会被原样念出来（只有这里的字会念，你的回复正文只显示在聊天窗口）。一两句口语，像打电话一样；说名字不说路径，网址只说网站名，不念代码、命令和编号，不用列表、Markdown 和表情。要讲的多时 text 只说一句结论，详细内容（步骤、要点、完整出装）写在 written 里：只显示在聊天窗口、不念。在通话入口里，这一步只调用 say 时说完这一轮就结束（没有下一步），所以要写的细节一定放进 written；在聊天窗口引导里调 say 只负责后台发声，不会结束本轮。";

/// `say` 的说明的后一半（ADR 061 统一参数）：别的调用方怎么排队；伙伴自己的回答不看这几个参数。
pub const SAY_FOR_OTHERS: &str = "（别的调用方——自动化、外部 Agent——用同一个 say：用当前会话的角色的声音念出来，和伙伴排同一个说话队列：她在说话时先等着，玩家按着呼叫键时不插嘴。urgency 0–3（缺省 1），≥2 的可以打断正在念的、更不要紧的提醒；expires 多少秒以后就不用说了（缺省 10）；fallback 念不出来、过时了改成弹幕（缺省是）。你（伙伴）自己的回答不用填这三个参数；written 只有伙伴的回答能用。）";

/// 目录里的“说一句”：给伙伴、给外部 Agent（程序里用全局函数 `say()`，不经 `tool()`）。结果的 Schema 由工具服务登记时接上
/// （`kotone-tools` 的 `service_tools.rs`：受理即返回）。
pub fn say() -> Capability {
    Capability::new(
        SAY,
        format!("{SAY_FOR_HER}{SAY_FOR_OTHERS}"),
        json!({"type": "object", "additionalProperties": false, "required": ["text"], "properties": {
            "text": {"type": "string", "minLength": 1, "maxLength": MAX_SAY_CHARS, "description": "念出来的话"},
            "written": {"type": "string", "maxLength": MAX_WRITTEN_CHARS, "description": "可选：只显示在聊天窗口、不念的详细内容"},
            "urgency": {"type": "integer", "minimum": 0, "maximum": MAX_URGENCY, "description": format!("多要紧，0–{MAX_URGENCY}，缺省 {DEFAULT_URGENCY}；你（伙伴）自己的回答不用填")},
            "expires": {"type": "integer", "minimum": 1, "maximum": MAX_EXPIRES_SECS, "description": format!("多少秒以后就不用说了，缺省 {DEFAULT_EXPIRES_SECS}；你（伙伴）自己的回答不用填")},
            "fallback": {"type": "boolean", "description": "念不出来、过时了改成弹幕，缺省 true；你（伙伴）自己的回答不用填"}
        }}),
        &["speaks-or-shows-text"],
        Route::Output,
    )
    .open_to(true, true, false)
    .lua(&["say"])
}

/// 目录里的“弹幕”：给伙伴（她以前的内置动作 `danmaku`，说明和参数一字不改）、给外部 Agent（程序里 `danmaku()`）。弹幕不排
/// 说话队列（不出声），全局只有一个弹幕位置。
pub fn danmaku() -> Capability {
    Capability::new(
        DANMAKU,
        "在玩家屏幕上发一条弹幕（不出声，支持多轨并发，发出后立刻返回不阻塞）。适合局内实时提示、吐槽、同传翻译或任何想飘过屏幕的短句。",
        json!({"type": "object", "additionalProperties": false, "required": ["text"], "properties": {
            "text": {"type": "string", "minLength": 1, "maxLength": MAX_SAY_CHARS}
        }}),
        &["speaks-or-shows-text"],
        Route::Output,
    )
    .open_to(true, true, false)
    .lua(&["danmaku"])
}

/// 目录里的“卡片 / 一行字”：落进当前会话，悬浮窗按规则弹出（和插件的推送同一条路）。必带 `summary`；同一个 `key` 原地
/// 更新；`tell_her` 才进伙伴的上下文。给外部 Agent（程序里 `card{}`，只有 summary 的简写 `line()`）；第 4 步 6b 起也给伙伴
/// （ADR 071：她当同传时用它原地更新“这局的同传”；她这一头只给后台的事，主会话的回答本来就在聊天里）。界面（ADR 066 的 MCP Apps
/// 页面）只有插件带的自动化能带（`output::args`）。
pub fn card() -> Capability {
    Capability::new(
        CARD,
        format!("在当前会话里放一张卡片：玩家在 Kotone 的聊天里看得到，悬浮窗显示一行；不出声、不叫伙伴。summary 是一句文字摘要（一行，最多 {MAX_SUMMARY_CHARS} 字）；同一个 key 再发一次是原地更新那一张，不另发；append = {{text, detail}} 往这张卡片里追加一行（text 一行正文，detail 下面一行小字，要带 key；卡片里留最近 {CARD_LINES_KEPT} 行；上一行追加后 10 分钟没有新的，下一行另起一张）；floating = false 时不在悬浮窗显示、只记进聊天；tell_her = true 时这句摘要也作为一条消息进伙伴的上下文（她下一轮看得到），缺省不进；tone = good / ok / bad 时这一行按好 / 可以 / 不好上色（例如“我们赛点”是 good、“对面赛点”是 bad），缺省不上色。卡片上写明是谁发的。"),
        json!({"type": "object", "additionalProperties": false, "required": ["summary"], "properties": {
            "summary": {"type": "string", "minLength": 1, "maxLength": MAX_SUMMARY_CHARS, "description": "一句文字摘要（一行）"},
            "key": {"type": "string", "minLength": 1, "maxLength": MAX_CARD_KEY_CHARS, "description": "同一个 key 再发是原地更新；缺省每次都是新的一张"},
            "append": {"type": "object", "additionalProperties": false, "required": ["text"], "description": "往同一个 key 的卡片里追加一行（要带 key）", "properties": {
                "text": {"type": "string", "minLength": 1, "maxLength": MAX_CARD_LINE_CHARS, "description": "这一行的正文"},
                "detail": {"type": "string", "maxLength": MAX_CARD_DETAIL_CHARS, "description": "正文下面一行小字（可选）"}
            }},
            "floating": {"type": "boolean", "description": "false：不在悬浮窗显示，只记进聊天；缺省 true"},
            "tell_her": {"type": "boolean", "description": "true：摘要也进伙伴的上下文；缺省 false"},
            "tone": {"type": "string", "enum": TONES, "description": "可选：这一行的好坏（上色）：good 好、ok 可以、bad 不好；缺省不上色"}
        }}),
        &["speaks-or-shows-text"],
        Route::Output,
    )
    .output(json!({"type": "object", "required": ["outcome"], "properties": {
        "outcome": {"enum": ["posted", "updated", "unchanged"]}
    }}))
    .open_to(true, true, false)
    .lua(&["card", "line"])
}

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
    .open_to(true, true, false)
    .lua(&["chat"]);
    cap.meta = Some(json!({"ui": {"visibility": ["model", "app"]}}));
    cap
}

/// 目录里的“叫伙伴”：往当前会话放一条带来源的消息，让伙伴跑一轮（会花钱）。程序里是 `ask()`（只在保存的自动化里能用，
/// 话里不能带从游戏事件填进来的值，ADR 045 D2）；别的出口这一期没有（外部 Agent 的 `assistant.submit` 由 ADR 064 删掉）。
pub fn ask() -> Capability {
    Capability::new(
        ASK,
        format!("叫伙伴：往当前会话放一条带来源的消息（最多 {MAX_ASK_CHARS} 字），让她跑一轮（每次花一次 AI 调用）。返回交出去没有。"),
        json!({"type": "object", "additionalProperties": false, "required": ["text"], "properties": {
            "text": {"type": "string", "minLength": 1, "maxLength": MAX_ASK_CHARS}
        }}),
        &["submits-assistant-request"],
        Route::Output,
    )
    .exits(Exits::NONE)
    .lua(&["ask"])
}

/// 目录里的“问玩家”：问一句、等玩家回答——卡片上的按钮（缺省“可以 / 不要”，`choices` 可以换），或者通话里说出来；返回选中
/// 的那一项，超时返回空。影响是只读（ADR 061 的表）。程序里是 `ask_player()`；伙伴在通话里用 `reply.ask`。
pub fn ask_player() -> Capability {
    Capability::new(
        ASK_PLAYER,
        format!("问玩家一句（最多 {MAX_ASK_PLAYER_CHARS} 字），等玩家回答：卡片上的按钮（缺省“可以 / 不要”，choices 可以换成别的，最多 {MAX_CHOICES} 个），或者通话里说出来。返回玩家选的那一项；timeout 秒（缺省 {DEFAULT_ASK_TIMEOUT_SECS}）内没回答返回空。"),
        json!({"type": "object", "additionalProperties": false, "required": ["text"], "properties": {
            "text": {"type": "string", "minLength": 1, "maxLength": MAX_ASK_PLAYER_CHARS},
            "choices": {"type": "array", "minItems": 1, "maxItems": MAX_CHOICES, "items": {"type": "string", "minLength": 1, "maxLength": MAX_CHOICE_CHARS}},
            "timeout": {"type": "integer", "minimum": MIN_ASK_TIMEOUT_SECS, "maximum": MAX_ASK_TIMEOUT_SECS}
        }}),
        &["speaks-or-shows-text"],
        Route::Output,
    )
    .effect(Effect::Read)
    .exits(Exits::NONE)
    .lua(&["ask_player"])
}

/// 目录里的“画标注”（ADR 074 第 2 期）：在玩家屏幕上画框、圆圈、箭头、短文字、高亮，几秒后自动消失；点击穿透、不抢焦点、
/// 不进截图。四出口（ADR 074 能力表）：伙伴（她的内置动作，桌面执行）、外部 Agent（工具服务交给桌面执行）、程序里 `draw{…}`，
/// 插件桥标上（ADR 065 做好再接）。
pub fn overlay_draw() -> Capability {
    use crate::overlay::draw::{
        MAX_CAPTION_CHARS, MAX_KEY_CHARS, MAX_RADIUS_PX, MAX_SHAPES_PER_CALL, MAX_SRC_CHARS,
        MAX_STROKE_PX, MAX_TEXT_CHARS, MAX_TEXT_PX, MIN_TEXT_PX,
    };
    use crate::overlay::limits::{DEFAULT_TTL_MS, TRUSTED_MAX_TTL_MS};
    Capability::new(
        OVERLAY_DRAW,
        format!("在玩家屏幕的原生透明覆盖层上画图形、实色遮罩、文字或贴图（含 PNG/JPG/WebP/GIF 动图）：点击完全穿透、不抢焦点，默认允许 OBS 录屏捕捉，绝不需要写 PowerShell/WinForms 弹窗。\n\
支持图形 type：\n\
- image：贴图/梗图护体（x, y, w, h, src；src 可直接填 http/https 图片链接或本地图片路径，Kotone 会自动安全下载缓存并渲染在独立媒体层；可选 fit: contain|cover|fill、opacity 0–1、radius 圆角、caption 底部配字）；\n\
- rect：框或实色遮罩（x, y, w, h；不填 fill 为空心框，填 fill: \"#000000\" + opacity 可做恐怖游戏挡屏黑幕/半透明遮罩；可选 color、stroke_width、radius）；\n\
- circle：圆圈（x, y, r；可选 color、fill、opacity、stroke_width）；\n\
- arrow：箭头（x1, y1 → x2, y2；可选 color、stroke_width）；\n\
- text：多行文字（x, y, text，最多 {MAX_TEXT_CHARS} 字 6 行；可选 color、font_size、background 底托色、opacity）；\n\
- highlight：高亮区域（x, y, w, h；可选 color、opacity）。\n\
坐标都是 0–1 归一化比例：space = screen（缺省）按整块屏，space = game 按前台游戏窗口。伙伴和玩家自动化支持大面积遮挡（最高 100%）、常驻显示（persistent = true 或 ttl_ms = 0，直到 overlay.clear 或全局停下热键清屏）以及一键开关切换（toggle = true 配合 key：已在屏上则立刻收起，不在屏上则画上去）。第三方插件仍受 25% 面积与 30 秒限制。同一个 key 再画是原地更新；压在避让区上默认跳过，需画在避让区写 allow_in_avoid_zone = true。"),
        json!({"type": "object", "additionalProperties": false, "required": ["shapes"], "properties": {
            "shapes": {"type": "array", "minItems": 1, "maxItems": MAX_SHAPES_PER_CALL, "items": {
                "type": "object", "additionalProperties": false, "required": ["type"], "properties": {
                    "type": {"enum": ["rect", "circle", "arrow", "text", "highlight", "image"]},
                    "x": {"type": "number", "minimum": 0, "maximum": 1},
                    "y": {"type": "number", "minimum": 0, "maximum": 1},
                    "w": {"type": "number", "minimum": 0, "maximum": 1},
                    "h": {"type": "number", "minimum": 0, "maximum": 1},
                    "r": {"type": "number", "minimum": 0, "maximum": 1},
                    "x1": {"type": "number", "minimum": 0, "maximum": 1},
                    "y1": {"type": "number", "minimum": 0, "maximum": 1},
                    "x2": {"type": "number", "minimum": 0, "maximum": 1},
                    "y2": {"type": "number", "minimum": 0, "maximum": 1},
                    "text": {"type": "string", "minLength": 1, "maxLength": MAX_TEXT_CHARS},
                    "src": {"type": "string", "minLength": 1, "maxLength": MAX_SRC_CHARS, "description": "image 专用：本地图片路径或 http/https 图片链接（PNG/JPG/WebP/GIF）"},
                    "fit": {"enum": ["contain", "cover", "fill"], "description": "image 专用：适配方式，缺省 contain"},
                    "caption": {"type": "string", "maxLength": MAX_CAPTION_CHARS, "description": "image 专用：底部配字"},
                    "color": {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$", "description": "单图形颜色覆写 #RRGGBB"},
                    "fill": {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$", "description": "rect / circle 实色填充 #RRGGBB"},
                    "background": {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$", "description": "text 底部圆角背景色 #RRGGBB"},
                    "opacity": {"type": "number", "minimum": 0, "maximum": 1},
                    "stroke_width": {"type": "number", "minimum": 0, "maximum": MAX_STROKE_PX},
                    "font_size": {"type": "number", "minimum": MIN_TEXT_PX, "maximum": MAX_TEXT_PX},
                    "radius": {"type": "number", "minimum": 0, "maximum": MAX_RADIUS_PX}
                }}},
            "space": {"enum": ["screen", "game"], "description": "坐标按什么算：screen（缺省）整块屏，game 前台游戏窗口"},
            "key": {"type": "string", "minLength": 1, "maxLength": MAX_KEY_CHARS, "description": "同一个 key 再画是原地更新；配合 toggle=true 可做一键开关"},
            "ttl_ms": {"type": "integer", "minimum": 0, "maximum": TRUSTED_MAX_TTL_MS, "description": format!("多久后自动消失（毫秒），缺省 {DEFAULT_TTL_MS}；传 0 或 persistent=true 表示常驻不自动消失（仅伙伴/玩家）")},
            "persistent": {"type": "boolean", "description": "true：常驻显示直到 overlay.clear 或全局停下热键（仅伙伴与玩家自动化可用）"},
            "toggle": {"type": "boolean", "description": "true（需带 key）：如果该 key 已在屏上就立刻清掉，否则画上去，适合一键挡屏热键"},
            "color": {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$", "description": "整组默认颜色 #RRGGBB，缺省琥珀色"},
            "allow_in_avoid_zone": {"type": "boolean", "description": "true：压在避让区（例如小地图）上也画；缺省 false"}
        }}),
        &["speaks-or-shows-text"],
        Route::Output,
    )
    .output(json!({"type": "object", "required": ["key", "drawn"], "properties": {
        "key": {"type": "string"},
        "drawn": {"type": "integer"},
        "truncated": {"type": "integer"},
        "skipped": {"type": "integer"},
        "ttlMs": {"type": "integer"},
        "persistent": {"type": "boolean"},
        "toggled": {"enum": ["on", "off"]},
        "cleared": {"type": "integer"}
    }}))
    .open_to(true, true, true)
    .lua(&["draw"])
}

/// 目录里的“清掉标注/贴图”（ADR 074 第 2 期）：清掉覆盖层内容（按 key，或者全部）。出口同 [`overlay_draw`]，程序里 `clear()`。
pub fn overlay_clear() -> Capability {
    Capability::new(
        OVERLAY_CLEAR,
        "清掉用 overlay.draw 画在屏幕上的标注或贴图：给 key 只清那一组，不给清掉你画的全部（伙伴主会话与后台子代理互通，可互清）。",
        json!({"type": "object", "additionalProperties": false, "properties": {
            "key": {"type": "string", "minLength": 1, "maxLength": crate::overlay::draw::MAX_KEY_CHARS}
        }}),
        &["speaks-or-shows-text"],
        Route::Output,
    )
    .output(json!({"type": "object", "required": ["cleared"], "properties": {
        "cleared": {"type": "integer"}
    }}))
    .open_to(true, true, true)
    .lua(&["clear"])
}

/// 目录里的“查看当前在屏覆盖层”：列出当前显示中的标注和贴图 key、数量、是否常驻与剩余时间。
pub fn overlay_list() -> Capability {
    Capability::new(
        OVERLAY_LIST,
        "列出当前在屏幕覆盖层上显示中的标注与贴图（key、数量、是否常驻、剩余毫秒数、图形类型）。可用于确认挡屏护体或标注是否正在显示。",
        json!({"type": "object", "additionalProperties": false, "properties": {}}),
        &[],
        Route::Output,
    )
    .effect(Effect::Read)
    .output(json!({"type": "object", "required": ["items"], "properties": {
        "items": {"type": "array", "items": {
            "type": "object",
            "required": ["key", "owner", "count", "persistent", "kinds"],
            "properties": {
                "key": {"type": "string"},
                "owner": {"type": "string"},
                "count": {"type": "integer"},
                "persistent": {"type": "boolean"},
                "remainingMs": {"type": ["integer", "null"]},
                "kinds": {"type": "array", "items": {"type": "string"}}
            }
        }}
    }}))
    .open_to(true, true, true)
    .lua(&["has_drawing"])
}

/// 覆盖层的屏幕标注与贴图（ADR 074）：登记在工具服务那一块（外部 Agent 经它调，`kotone_tools::service_tools`）。
pub fn overlay() -> Vec<Capability> {
    vec![overlay_draw(), overlay_clear(), overlay_list()]
}

/// 出口这一期都关着的几个输出（目录里登记、程序里有简写）：叫伙伴、问玩家。外壳合成目录时接在电脑操作的原语后面。说一句、
/// 弹幕、卡片、说到游戏语音里（第 4 步 3b 起）登记在工具服务那一块（外部 Agent 经它调），发到游戏聊天登记在伙伴那一块（本体用
/// ToolSpec）。
pub fn not_exposed() -> Vec<Capability> {
    vec![ask(), ask_player()]
}

/// 地基的输出（测试、文档用）。说到游戏语音里由 `game-voice` 插件的 `game-voice.say` 工具直接提供。
pub fn all() -> Vec<Capability> {
    let mut caps = vec![say(), danmaku(), card(), game_chat_send()];
    caps.extend(not_exposed());
    caps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::capability::Exit;

    /// ADR 061：地基输出各一个名字、一份说明和参数（没有按出口给的视图）；`say` 统一的参数是 text、urgency、expires、
    /// fallback，伙伴那份的 `written` 留着（只有她的回答能用）。
    #[test]
    fn seven_outputs_one_name_each() {
        let all = all();
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, [SAY, DANMAKU, CARD, GAME_CHAT, ASK, ASK_PLAYER]);
        crate::catalog::CapabilityCatalog::new(all.clone()).unwrap();
        let say = say();
        // 照登记的先后（workspace 的 serde_json 开了 preserve_order）：念的 text 第一
        let props: Vec<&String> = say.input["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(props, ["text", "written", "urgency", "expires", "fallback"]);
        assert_eq!(say.input["required"], json!(["text"]));
        assert_eq!(say.input["properties"]["text"]["maxLength"], 300);
        assert_eq!(say.input["properties"]["urgency"]["maximum"], 3);
        assert!(say.description.starts_with(SAY_FOR_HER));
        assert!(say.exits.companion && say.exits.external && !say.exits.automation);
        // 卡片：必带 summary，可带 key、tell_her；第 4 步 6b 起也给伙伴（以前不给：她当同传时原地更新“这局的同传”，只给后台的事
        // 由 kotone-agent 的主会话清单管）
        let card = card();
        assert_eq!(card.input["required"], json!(["summary"]));
        assert!(card.exits.contains(Exit::Companion) && card.exits.contains(Exit::External));
        // 只读、动本机、对外（ADR 061 的表）
        let effect = |name: &str| all.iter().find(|c| c.name == name).unwrap().effect;
        assert_eq!(effect(SAY), Effect::Local);
        assert_eq!(effect(DANMAKU), Effect::Local);
        assert_eq!(effect(CARD), Effect::Local);
        assert_eq!(effect(GAME_CHAT), Effect::External);
        assert_eq!(effect(ASK), Effect::External);
        assert_eq!(effect(ASK_PLAYER), Effect::Read);
    }

    /// 发到游戏聊天：说明、参数、副作用和以前（她的内置工具 → 语音输入插件的工具 → 本体 ToolSpec）一样；按键打字，程序里
    /// 不能调（用 `chat()`）；对外。
    #[test]
    fn game_chat_send_is_registered_like_before() {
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
