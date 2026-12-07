//! 语音回合的收尾：念 say、交给后台时替她说“交给我”、等待短句（ADR 029）。

use super::*;

use crate::companion::{fillers, follow_up, voice_reply};
use crate::foundation::output::deliver as output;
use crate::foundation::output::speech::Unspoken;
use crate::foundation::voice_timing;

/// 语音入口只说话、只交给后台的那一步之后就结束这一轮（ADR 029 第八节）。
pub(super) const VOICE_STOP_TOOLS: &[&str] = &[
    kotone_agent::catalog::TOOL_SAY,
    kotone_agent::catalog::TOOL_AGENT_START,
    kotone_agent::catalog::TOOL_AGENT_FOLLOWUP,
];

/// 语音入口这一轮结束后补一句固定的话（纯函数，ADR 029 第八节）：模型的正文不念，
/// 所以出错、没做完、或者忘了用 say 时，玩家至少知道去聊天里看。玩家自己停下的不说。
/// 自动化 `ask()` 交给她的一轮（`appended` 第一条是来源 `automation` 的消息）只写了字也不念“我写在聊天里了”：
/// 她可以不说（ADR 050 第 6 条），玩家也没在等她回答。
fn closing_line(appended: &[Message], stop: &StopReason) -> Option<&'static str> {
    let said = appended.iter().any(|m| match m {
        Message::Assistant { tool_calls, .. } => tool_calls.iter().any(|c| {
            c.name == kotone_agent::catalog::TOOL_SAY
                || c.name == kotone_agent::catalog::TOOL_ASK
                || kotone_agent::subagents::is_handoff_tool(&c.name)
        }),
        // 慢的工具转到了后台（ADR 029 §一，看存下来的标记，不看结果内容）：说过（或替她说过）“交给我”
        Message::Tool { background, .. } => *background,
        _ => false,
    });
    let wrote = appended
        .iter()
        .any(|m| matches!(m, Message::Assistant { text, .. } if !text.trim().is_empty()));
    match stop {
        StopReason::Cancelled => None,
        StopReason::Failed { .. } => Some(fillers::FAILED_IN_CHAT),
        StopReason::StepLimit | StopReason::TimeLimit | StopReason::Truncated => {
            Some(fillers::UNFINISHED_IN_CHAT)
        }
        StopReason::Completed
            if !said && wrote && !appended.first().is_some_and(is_automation_ask) =>
        {
            Some(fillers::WROTE_IN_CHAT)
        }
        StopReason::Completed => None,
    }
}

/// 这一轮 Kotone 替她说了“交给我，好了告诉你”没有（派活、或者慢的工具 3 秒转到后台，那一步没 say；
/// 纯函数）。那句还在合成、播放时这一轮可能已经结束了，计时由那句记，不能先丢掉。
fn handed_off(appended: &[Message]) -> bool {
    appended.iter().any(|m| match m {
        Message::Assistant { tool_calls, .. } => {
            tool_calls
                .iter()
                .any(|c| kotone_agent::subagents::is_handoff_tool(&c.name))
                && !tool_calls
                    .iter()
                    .any(|c| c.name == kotone_agent::catalog::TOOL_SAY)
        }
        Message::Tool { background, .. } => *background,
        _ => false,
    })
}

/// 这一轮里她说话时被玩家打断了没有（say 的结果里写着，纯函数）。
fn interrupted(appended: &[Message]) -> bool {
    appended.iter().any(|m| {
        matches!(m, Message::Tool { name, content, .. }
            if name == kotone_agent::catalog::TOOL_SAY && content.contains("玩家打断了"))
    })
}

/// 这一轮她最后念出来的那句（纯函数）：最后一次 `say` 的 text；之后又交给了后台、那一步没 say 的，
/// 是 Kotone 替她说的“交给我”。用来判断她是不是问了一句（ADR 033 2026-11-26 修订）。
fn last_spoken(appended: &[Message]) -> Option<String> {
    let mut last = None;
    for message in appended {
        match message {
            Message::Assistant { tool_calls, .. } => {
                let said = tool_calls
                    .iter()
                    .filter(|c| c.name == kotone_agent::catalog::TOOL_SAY)
                    .filter_map(|c| {
                        serde_json::from_str::<Value>(&c.arguments)
                            .ok()?
                            .get("text")?
                            .as_str()
                            .map(str::to_string)
                    })
                    .next_back();
                if let Some(text) = said {
                    last = Some(text);
                } else if tool_calls
                    .iter()
                    .any(|c| kotone_agent::subagents::is_handoff_tool(&c.name))
                {
                    last = Some(fillers::HANDOFF.to_string());
                }
            }
            Message::Tool {
                background: true, ..
            } => last = Some(fillers::HANDOFF.to_string()),
            _ => {}
        }
    }
    last
}

/// 游戏内一轮结束：她的话已经用 say 说过了（说完才结束这一轮）；需要时补一句固定的话，
/// 等播完再看还听不听（`follow`：语音入口正常答完；通话里接着听，说一句就走 / 录音笔里只在她问了一句之后，
/// 见 [`crate::companion::follow_up`]）。
#[allow(dead_code)]
pub(super) fn finish_voice_turn(
    app: &AppHandle,
    appended: &[Message],
    stop: &StopReason,
    follow: bool,
) {
    finish_voice_turn_mirrored(app, appended, stop, follow, None);
}

pub(super) fn finish_voice_turn_mirrored(
    app: &AppHandle,
    appended: &[Message],
    stop: &StopReason,
    follow: bool,
    mirror_device: Option<String>,
) {
    let line = closing_line(appended, stop);
    if line == Some(fillers::WROTE_IN_CHAT) {
        log::log("agent: speak-missing（语音回合没有用 say 回答）");
    }
    // 玩家按键打断了她：不再接着听（他已经在说了）。
    let follow = follow && !interrupted(appended);
    let handed_off = handed_off(appended);
    // 她最后说的那句：补了固定的话就是那句
    let spoken = match line {
        Some(line) => line.to_string(),
        None => last_spoken(appended).unwrap_or_default(),
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let epoch = follow_up::epoch();
        let shown = match line {
            Some(line) => {
                match deliver_voice_reply_mirrored(
                    &app,
                    line.to_string(),
                    None,
                    "closing",
                    mirror_device,
                )
                .await
                {
                    Ok(_) => line,
                    Err(e) => {
                        log::log(&format!("agent: 没能播出：{e}"));
                        return;
                    }
                }
            }
            None => {
                crate::bubble::finished(&app);
                // 这一轮一句也没说（例如被停下）：计时不写。替她说了“交给我”的由那句记（2026-11-25 真机：
                // 慢的工具转到后台时这一轮马上结束，先丢掉计时就没有 voice-timing 那一行了）
                if !handed_off {
                    voice_timing::discard();
                }
                // “交给我”、追问还在播：等它播完再接着听
                for _ in 0..300 {
                    if !crate::foundation::output::busy(&app) && !voice_reply::active() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                ""
            }
        };
        if follow {
            follow_up::after_reply(&app, epoch, shown, &spoken).await;
        }
        // 每个语音回合之后把填充话过一遍：命中缓存不花钱，也让它们不被挤出缓存。
        fillers::refresh(&app);
    });
}

/// 语音入口里琴音说的话：开着对话气泡时，气泡显示这句（念完再停一会儿），默认不再走弹幕
/// （除非设置了“回答同时用弹幕”）；关着时照旧按提醒方式播报。
///
/// `owner`：合成费用记到哪一轮；`kind`：写进计时日志（`answer` / `preamble` / `say`）。
/// 要念的话先合成好再交给气泡和播放（字和声音一起出来，也能记下第一次出声的时刻）；
/// 合成期间玩家按呼叫键打断了就不念。
#[allow(dead_code)]
pub(super) async fn deliver_voice_reply(
    app: &AppHandle,
    text: String,
    owner: Option<kotone_core::usage::Owner>,
    kind: &'static str,
) -> Result<Vec<DeliveryKind>, String> {
    deliver_voice_reply_mirrored(app, text, owner, kind, None).await
}

pub(super) async fn deliver_voice_reply_mirrored(
    app: &AppHandle,
    text: String,
    owner: Option<kotone_core::usage::Owner>,
    kind: &'static str,
    mirror_device: Option<String>,
) -> Result<Vec<DeliveryKind>, String> {
    let output = settings(app).output;
    let bubble = output.bubble;
    let wanted = output.default_delivery;
    // 拿着这一轮交付的方式：关了气泡照默认回答方式；开着气泡只出声（开了“回答同时用弹幕”再加弹幕）
    let mut kinds = Vec::new();
    if wanted.contains(&DeliveryKind::Voice) {
        kinds.push(DeliveryKind::Voice);
    }
    if bubble.also_danmaku && wanted.contains(&DeliveryKind::Danmaku) {
        kinds.push(DeliveryKind::Danmaku);
    }
    let turn_kinds = if bubble.enabled {
        kinds.clone()
    } else {
        wanted.clone()
    };
    let mut turn = None;
    let mut slot = None;
    if wanted.contains(&DeliveryKind::Voice) {
        // 合成费用记给这一轮的那一方（ADR 067），没有这一轮的算她现在替谁说
        let by = owner
            .as_ref()
            .map_or_else(output::her_caller, |o| o.source.clone());
        if let Some(owner) = owner {
            kotone_core::usage::claim_speech(&text, owner);
        }
        let epoch = follow_up::epoch();
        crate::foundation::output::voice::prepare_speech(app, &text, by).await;
        // 要出弹幕的先等弹幕位置（前一条弹幕飘完），字和声音一起出来
        slot = output::reserve_danmaku(app, &turn_kinds, &Default::default()).await?;
        // 前面还在念（填充话、工具前那句、正在念的别的话）：排说话队列，轮到她再念（她的话排在别人前面，ADR 061）。
        // 期间被呼叫键打断了就不念了，免得玩家说完话后又听到这句旧回答。
        let granted = output::her_turn(app, &text).await;
        if follow_up::epoch() != epoch {
            return Err("被呼叫键打断了".into());
        }
        match granted {
            Ok(granted) => turn = Some(granted),
            // 玩家让她停下了（“停下”正在做时没排上的也是：她这一轮正被停下，不改弹幕）
            Err(Unspoken::Stopped | Unspoken::WhileStopping) => return Err("提醒输出已停止".into()),
            // 麦克风一直开着：照以前改弹幕
            Err(unspoken) => {
                let reason = format!("语音未完成：{}", unspoken.reason());
                // 让出等好的弹幕位置（下面改弹幕时再排）
                drop(slot.take());
                if unspoken.falls_back() {
                    if let Err(e) =
                        output::deliver(app, text, vec![DeliveryKind::Danmaku], output::By::Her)
                            .await
                    {
                        return Err(format!("{reason}；{e}"));
                    }
                }
                return Err(reason);
            }
        }
    }
    voice_timing::sound(kind);
    voice_reply::remember_spoken(&text);
    if !bubble.enabled {
        return match turn {
            Some(turn) => {
                output::deliver_in_turn_mirrored(app, turn, slot, wanted, mirror_device).await
            }
            None => output::deliver(app, text, wanted, output::By::Her).await,
        };
    }
    let mut result = Ok(kinds.clone());
    let speak_app = app.clone();
    let speak_text = text.clone();
    crate::bubble::say(app, &text, || async {
        if let Some(turn) = turn {
            result = output::deliver_in_turn_mirrored(
                &speak_app,
                turn,
                slot,
                kinds,
                mirror_device,
            )
            .await;
        } else if !kinds.is_empty() {
            result = output::deliver(&speak_app, speak_text, kinds, output::By::Her).await;
        }
    })
    .await;
    result
}

/// 语音入口交给后台、这一步模型没说话：马上念预先合成的“交给我，好了告诉你”
/// （[`crate::companion::fillers::HANDOFF`]；不经过模型，命中缓存不花钱）。这一轮之后不再接填充话。
#[allow(dead_code)]
pub(super) fn say_handoff(app: &AppHandle) {
    say_handoff_mirrored(app, None);
}

pub(super) fn say_handoff_mirrored(app: &AppHandle, mirror_device: Option<String>) {
    LAST_SAY_MS.store(now_ms(), std::sync::atomic::Ordering::SeqCst);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        log::log(&format!("agent: 交给后台，先说“{}”", fillers::HANDOFF));
        if let Err(e) = deliver_voice_reply_mirrored(
            &app,
            fillers::HANDOFF.to_string(),
            None,
            "handoff",
            mirror_device,
        )
        .await
        {
            log::log(&format!("agent: “交给我”没能播出：{e}"));
        }
    });
}

/// 交给琴音后多久还没出声就先接一句（ADR 017 §5；ADR 029 §四 从 1.5 s 提前到 1.2 s，
/// 照声网 `response_wait_ms` 每轮最多一句、回答先到就不说）。
const FILLER_AFTER: std::time::Duration = std::time::Duration::from_millis(1_200);
/// 上一次说的填充话（不连着说同一句）。
static LAST_FILLER: Mutex<Option<&'static str>> = Mutex::new(None);
/// 最近一次 `reply.say` / 追问 / 工具前那句的时间（毫秒）：这一轮里已经出过声就不再接话。
pub(super) static LAST_SAY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 游戏内一轮开始时调用：1.2 秒后这一轮还没结束、也没出过声，就随机说一句预先合成好的短话
/// （[`crate::companion::fillers`]；不经过模型，不占步数，每轮最多一句）。没合成好的不说，正在播报时不说。
/// 返回的令牌在这一轮结束时取消。`agent.progressSpeech` 关掉时不说。
#[allow(dead_code)]
pub(super) fn progress_filler(
    app: &AppHandle,
    turn_cancel: &CancellationToken,
    owner: Option<kotone_core::usage::Owner>,
) -> CancellationToken {
    progress_filler_mirrored(app, turn_cancel, owner, None)
}

pub(super) fn progress_filler_mirrored(
    app: &AppHandle,
    turn_cancel: &CancellationToken,
    owner: Option<kotone_core::usage::Owner>,
    mirror_device: Option<String>,
) -> CancellationToken {
    let done = CancellationToken::default();
    if !settings(app).agent.progress_speech {
        return done;
    }
    let started = now_ms();
    let app = app.clone();
    let done_wait = done.clone();
    let turn_cancel = turn_cancel.clone();
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            _ = done_wait.cancelled() => return,
            _ = turn_cancel.cancelled() => return,
            _ = tokio::time::sleep(FILLER_AFTER) => {}
        }
        if LAST_SAY_MS.load(std::sync::atomic::Ordering::SeqCst) >= started
            || crate::foundation::output::busy(&app)
            || crate::bubble::is_speaking(&app)
            || voice_reply::active()
        {
            return;
        }
        let ready = fillers::ready_waiting(&app);
        let last = *LAST_FILLER.lock().unwrap();
        let Some(text) = fillers::pick(&ready, last, fillers::seed()) else {
            log::log("agent: 填充话还没合成好，这一轮不接话");
            return;
        };
        *LAST_FILLER.lock().unwrap() = Some(text);
        if let Some(owner) = owner {
            kotone_core::usage::claim_speech(text, owner);
        }
        log::log(&format!("agent: 先接一句“{text}”"));
        voice_timing::filler_started(text);
        let result = if mirror_device.is_some() {
            match output::her_turn(&app, text).await {
                Ok(turn) => {
                    output::deliver_in_turn_mirrored(
                        &app,
                        turn,
                        None,
                        vec![DeliveryKind::Voice],
                        mirror_device,
                    )
                    .await
                }
                Err(unspoken) => Err(unspoken.reason()),
            }
        } else {
            output::deliver(
                &app,
                text.to_string(),
                vec![DeliveryKind::Voice],
                output::By::Her,
            )
            .await
        };
        voice_timing::filler_ended();
        if let Err(e) = result {
            log::log(&format!("agent: 接话未能播出：{e}"));
        }
    });
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::agent::test_util::*;
    use kotone_ai::agent::ToolCall;

    #[test]
    fn only_speak_is_spoken_and_a_closing_line_covers_the_rest() {
        let done = StopReason::Completed;
        let say = |text: &str| assistant(text, &["say"]);
        // 用 say 说过：不补话；正文只进聊天
        let said = [user("voice"), say("先出无尽，详细的写在聊天里了")];
        assert_eq!(closing_line(&said, &done), None);
        // 忘了 say、写了正文：补一句“我写在聊天里了”
        let missing = [user("voice"), assistant("26.22，昨天刚更新。", &[])];
        assert_eq!(closing_line(&missing, &done), Some("我写在聊天里了"));
        // 什么也没写：不说空话
        assert_eq!(closing_line(&[user("voice")], &done), None);
        // 出错、没做完：固定的短句，原始错误留在聊天里
        let failed = StopReason::Failed {
            message: "AI 连接失败：HTTP 500".into(),
        };
        assert_eq!(closing_line(&said, &failed), Some("出错了，我写在聊天里了"));
        assert_eq!(
            closing_line(&said, &StopReason::StepLimit),
            Some("没做完，我写在聊天里了")
        );
        // 玩家自己停下：不说
        assert_eq!(closing_line(&missing, &StopReason::Cancelled), None);
        // 交给了后台（Kotone 替她说过“交给我”）、问过玩家：不补话
        let handed = [user("voice"), assistant("", &["agent.start"])];
        assert_eq!(closing_line(&handed, &done), None);
        // 慢的工具转到了后台（ADR 029 §一），正文写了一句也不补“我写在聊天里了”
        let moved = [
            user("voice"),
            assistant("我查一下", &["lol.scout"]),
            Message::Tool {
                call_id: "c".into(),
                name: "lol.scout".into(),
                content: kotone_agent::background::moved_result("lol-scout", "lol.scout")
                    .to_string(),
                is_error: false,
                untrusted: false,
                images: Vec::new(),
                display: None,
                background: true,
                at_ms: 0,
            },
        ];
        assert_eq!(closing_line(&moved, &done), None);
        // 第三方工具的结果正好长成“转到后台了”的样子、却没有标记：不算交给了后台，照常补“我写在聊天里了”
        let lookalike = [
            user("voice"),
            assistant("我查一下", &["github.search"]),
            Message::Tool {
                call_id: "c".into(),
                name: "github.search".into(),
                content: kotone_agent::background::moved_result("lol-scout", "lol.scout")
                    .to_string(),
                is_error: false,
                untrusted: true,
                images: Vec::new(),
                display: None,
                background: false,
                at_ms: 0,
            },
        ];
        assert_eq!(closing_line(&lookalike, &done), Some("我写在聊天里了"));
        assert!(!handed_off(&lookalike));
        // 自动化 ask() 交给她的一轮（ADR 050 第 6 条）：只写了字不念“我写在聊天里了”，什么都没写也不说；出错照旧说
        let asked_by_automation = [user("automation"), assistant("这把打得真好", &[])];
        assert_eq!(closing_line(&asked_by_automation, &done), None);
        assert_eq!(closing_line(&[user("automation")], &done), None);
        assert_eq!(
            closing_line(&[user("automation")], &failed),
            Some("出错了，我写在聊天里了")
        );
        // 替她说了“交给我”的：计时等那句记（派活、慢的工具转走）；她自己说了的、什么都没说的不算
        assert!(handed_off(&moved) && handed_off(&handed));
        assert!(!handed_off(&said) && !handed_off(&missing));
        assert!(!handed_off(&[
            user("voice"),
            assistant("", &["agent.start", "say"])
        ]));
        let asked = [
            user("voice"),
            assistant("", &["reply.ask"]),
            assistant("好", &[]),
        ];
        assert_eq!(closing_line(&asked, &done), None);
    }

    #[test]
    fn the_last_thing_she_said_decides_whether_she_asked() {
        let say = |text: &str| Message::Assistant {
            text: String::new(),
            tool_calls: vec![ToolCall {
                id: "c".into(),
                name: "say".into(),
                arguments: serde_json::json!({"text": text, "written": "细节"}).to_string(),
            }],
            reasoning: String::new(),
            usage: None,
            at_ms: 0,
        };
        assert_eq!(last_spoken(&[user("voice")]), None);
        // 最后一次 say 的 text（written 不念）
        let asked = [
            user("voice"),
            say("我查一下"),
            assistant("", &["web.search"]),
            say("今天有新版本，要我念一下改动吗？"),
        ];
        assert_eq!(
            last_spoken(&asked).as_deref(),
            Some("今天有新版本，要我念一下改动吗？")
        );
        // 问完又交给了后台（那一步没 say）：最后说的是 Kotone 替她说的“交给我”
        let handed = [
            user("voice"),
            say("要我帮你查吗？"),
            assistant("", &["agent.start"]),
        ];
        assert_eq!(
            last_spoken(&handed).as_deref(),
            Some(crate::companion::fillers::HANDOFF)
        );
        assert!(!crate::companion::follow_up::ends_with_question(
            crate::companion::fillers::HANDOFF
        ));
        // 参数坏了：当作没说
        assert_eq!(last_spoken(&[user("voice"), assistant("", &["say"])]), None);
    }

    #[test]
    fn an_interrupted_speak_stops_the_follow_up_listening() {
        let tool = |name: &str, content: &str| Message::Tool {
            call_id: "c".into(),
            name: name.into(),
            content: content.into(),
            is_error: false,
            untrusted: false,
            images: Vec::new(),
            display: None,
            background: false,
            at_ms: 0,
        };
        assert!(interrupted(&[tool(
            "say",
            r#"{"result":"玩家打断了，只说到：先出无尽。"}"#
        )]));
        assert!(!interrupted(&[tool("say", r#"{"result":"说完了"}"#)]));
        assert!(!interrupted(&[tool("web.search", "玩家打断了")]));
    }
}
