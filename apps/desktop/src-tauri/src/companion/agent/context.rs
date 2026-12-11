//! 一轮对话开始前要定的事：从哪个入口来、限制、思考强度、每轮附注、说话那一刻的屏幕、“停下”。

use super::*;

/// 语音入口的上限（ADR 014 §4：先给常用工具、限制步数，玩家在等）。语音入口也能查找工具、
/// 用 reply.ask 追问玩家（等回答要时间），所以比最初的 6 步 / 60 秒宽一些。
pub(super) fn game_limits() -> AgentLimits {
    AgentLimits {
        max_steps: 10,
        max_duration: std::time::Duration::from_secs(120),
        ..chat_limits()
    }
}

/// 聊天窗口的上限；两个入口一旦用上 game.look / game.act（一边看一边操作游戏），
/// 本轮放宽到 30 步、5 分钟（ADR 019 决定 6）。
pub(super) fn chat_limits() -> AgentLimits {
    AgentLimits {
        extend_on: kotone_agent::catalog::COMPUTER_USE_TOOLS
            .iter()
            .map(|t| t.to_string())
            .collect(),
        extended_steps: 30,
        extended_duration: std::time::Duration::from_secs(300),
        compact_at_tokens: kotone_core::agent::DEFAULT_COMPACT_AT_TOKENS,
        max_consecutive_identical_calls: 6,
        ..AgentLimits::default()
    }
}

/// 消息来源 → 入口：聊天窗口里打的字是聊天，其余（热键语音、快捷指令、工具）都在游戏里。
pub(super) fn entry_of(message: &Message) -> Entry {
    match message {
        Message::User { source, .. } => entry_of_source(source),
        _ => Entry::Call,
    }
}

pub(super) fn entry_of_source(source: &str) -> Entry {
    if matches!(source, "chat" | "assistant-text" | "onboarding") {
        Entry::Chat
    } else {
        Entry::Call
    }
}

/// 玩家用嘴说的（经过语音识别）：唤醒、呼叫键、聊天页的语音按钮。
pub(super) fn is_spoken_source(source: &str) -> bool {
    matches!(source, "wake-voice" | "voice" | "assistant-text")
}

/// 自动化 `ask()` 交给她的一轮（来源 `automation`，ADR 045 D2）：她可以不说（ADR 050 第 6 条）——空回复不重发、
/// 不替她说“我看看”、只写了字也不念“我写在聊天里了”。走的还是语音入口，别的规矩照旧。
pub(super) fn is_automation_ask(message: &Message) -> bool {
    matches!(message, Message::User { source, .. } if source == "automation")
}

/// 语音入口主会话的上限：只说话（或只交给后台、慢的工具转到了后台）的一步之后就结束，不再调用模型
/// （ADR 029 第八节、§一）；自动化交给她的一轮空回复不重发（[`is_automation_ask`]）。
pub(super) fn call_limits(compact_at_tokens: u64, user: &Message) -> AgentLimits {
    AgentLimits {
        compact_at_tokens,
        stop_after: VOICE_STOP_TOOLS.iter().map(|t| t.to_string()).collect(),
        stop_after_background: true,
        retry_empty_reply: !is_automation_ask(user),
        ..game_limits()
    }
}

/// 这一轮 1.2 秒没出声时替她说“我看看”吗：语音入口才说；后台交回的结果（玩家没在等）、自动化交给她的（她可以不说，
/// 说了“我看看”又不说话就没头没尾）不说。
pub(super) fn wants_filler(entry: Entry, user: &Message) -> bool {
    entry == Entry::Call && !is_report(user) && !is_automation_ask(user)
}

/// 语音入口的一轮：回答念完后接着听（ADR 029 §五）。快捷指令也算（玩家在游戏里、按键叫她）。
pub(super) fn follows_up(message: &Message) -> bool {
    matches!(message, Message::User { source, .. }
        if matches!(source.as_str(), "wake-voice" | "voice" | "quick-command"))
}

/// 这一轮从哪个入口来：后台交回的结果跟随玩家最近一次说话的方式（用嘴说的就开口说一句，打字的就写一句）。
pub(super) fn entry_for(app: &AppHandle, conversation: &str, user: &Message) -> Entry {
    if is_report(user) {
        return last_entry(app, conversation).unwrap_or(Entry::Chat);
    }
    entry_of(user)
}

pub(super) fn is_report(message: &Message) -> bool {
    matches!(message, Message::User { source, .. } if source == kotone_agent::subagents::REPORT_SOURCE)
}

pub(super) fn is_player_message(message: &Message) -> bool {
    matches!(message, Message::User { source, .. } if kotone_agent::subagents::is_player_source(source))
}

/// 交给模型的已保存自动化：没被隐藏、模型能调用（没有必填图片、不会叫她、程序里的工具名都是直接写的），最多 30 个。
/// 等玩家确认的照样给：她运行时拿到“要先在「自动化」页点允许”，好告诉玩家（ADR 046 D3）。
pub(super) fn offered_automations(
    app: &AppHandle,
    hidden: &[String],
) -> Vec<kotone_script::library::Automation> {
    crate::automation::saved_list(app)
        .into_iter()
        .filter(|a| !hidden.contains(&a.id))
        // 插件带的自动化（ADR 067 第 2 期）不当 `saved.*` 工具给她：她要用经 automation.run / set_params
        .filter(|a| a.instance.is_none())
        // 这里只看给不给，和工具清单无关，所以传空清单；`saved.*` 的副作用（按程序调的工具算，ADR 046 D5）在
        // `Catalog::build` 里按她这段对话的工具清单算
        .filter(|a| saved_entry(a, &[]).is_some())
        .take(MAX_SAVED_TOOLS)
        .collect()
}

/// 她的全部工具（一段对话开始时定下清单，ADR 024）：能力目录里给她的（ADR 058），现在没就绪的（`unready`，工具服务
/// 报的）说明前面标出来。玩家在设置里关了内置浏览器（`browser.enabled`，ADR 038）时没有 `browser.*`；关之前就开始的
/// 对话再调用时回“内置浏览器关着”。
pub(crate) fn her_catalog(
    settings: &kotone_core::settings::Settings,
    capabilities: &kotone_core::catalog::CapabilityCatalog,
    unready: &std::collections::BTreeMap<String, String>,
    automations: &[kotone_script::library::Automation],
    plugins: &[kotone_core::catalog::tool::Offer],
) -> Catalog {
    let catalog = Catalog::build(capabilities, automations, plugins).not_ready(unready);
    if settings.browser.enabled {
        catalog
    } else {
        catalog.without_browser()
    }
}

/// 思考强度（DeepSeek）：语音入口的主会话默认不思考（ADR 029 §一：玩家本机实测开着思考
/// “你能做什么”模型要 19.6 秒；Pipecat、xiaozhi 对 DeepSeek 也默认关掉），玩家在设置里明确选了
/// 才按他选的；子会话和聊天窗口照旧（空 = 服务商默认）。
pub(super) fn effort_for(entry: Entry, child: bool, game: &str, chat: &str) -> Option<String> {
    match entry {
        Entry::Call if !child && game.trim().is_empty() => Some("none".into()),
        Entry::Call => valid_effort(game),
        Entry::Chat => valid_effort(chat),
    }
}

/// 这句话的费用归属：这段对话、这句话开始的那一轮，算谁花的（[`spender_of`]，认不出的算她自己）。
pub(super) fn turn_owner(conversation: &str, user: &Message) -> Option<kotone_core::usage::Owner> {
    match user {
        Message::User { at_ms, .. } => Some(kotone_core::usage::Owner::new(
            conversation,
            Some(*at_ms),
            spender_of(user).unwrap_or_else(kotone_core::catalog::Caller::companion),
        )),
        _ => None,
    }
}

/// 这句话让她跑的一轮算谁花的钱（ADR 067“用量按来源记”）：玩家亲口说的、打的字是她自己（伙伴）；自动化 `ask()` 交给她
/// 的是那条自动化（[`super::relay::asked_by`]）；外部 Agent 经 `assistant.submit` 交给她的是外部 Agent（工具服务这一路
/// 还分不出名字，ADR 064 接上真名）。别的（后台交回的结果、执行结果的系统消息、旁听到的话……）认不出：None，调用方接着算
/// 原来那一方。
pub(super) fn spender_of(message: &Message) -> Option<kotone_core::catalog::Caller> {
    match message {
        Message::User { source, at_ms, .. } => spender_from(source, *at_ms),
        _ => None,
    }
}

/// 同 [`spender_of`]：按这句话的来源和时刻认。
pub(super) fn spender_from(source: &str, at_ms: u64) -> Option<kotone_core::catalog::Caller> {
    if kotone_agent::subagents::is_player_source(source) {
        return Some(kotone_core::catalog::Caller::companion());
    }
    match source {
        "tool" => Some(kotone_core::catalog::Caller::tool_service()),
        "automation" => super::relay::asked_by(at_ms),
        _ => None,
    }
}

/// 主会话这一轮的附注：入口、现在几点、当前游戏；游戏变了（或第一次出现）再附上玩家写的游戏说明，
/// 系统提示里的游戏记忆不是这个游戏的就附上这个游戏的记忆。
pub(super) fn main_turn_context(
    app: &AppHandle,
    settings: &kotone_core::settings::Settings,
    entry: Entry,
    game: &kotone_core::known_games::KnownGame,
    snapshot: &kotone_agent::workspace::Snapshot,
    session: Option<&kotone_agent::port::Session>,
    ws: &Workspace,
) -> String {
    let profile = game;
    let game = profile.name.trim().to_string();
    let changed = match session {
        Some(session) => {
            let mut last = session.last_game.lock().unwrap();
            let changed = last.as_deref() != Some(profile.id.as_str());
            *last = Some(profile.id.clone());
            changed
        }
        None => true,
    };
    let snapshot_game = snapshot.game.as_ref().map(|(id, _)| id.as_str());
    let other_memory = (changed && snapshot_game != Some(profile.id.as_str()))
        .then(|| ws.game_memory(&profile.id))
        .flatten()
        .filter(|m| !m.trim().is_empty());
    // 旧的“陪玩说明”（游戏配置里的）ADR 069 第 4 期随游戏配置删了：玩家写的升级时搬进了她的游戏记忆，自带的挪进了那个游戏的
    // 插件给她的文字
    let notes = None;
    let now = kotone_core::agent::now_label();
    // 聊天窗口里才写“怎么叫她”（回答“你能做什么”、给下一步建议用）；语音入口玩家已经在叫她了。
    let hotkey = display_hotkey(settings.call_hotkey());
    let wake_phrase = (entry == Entry::Chat && settings.assistant.wake.enabled)
        .then(|| crate::companion::roles::wake_keywords(app).1);
    let calling = (entry == Entry::Chat).then(|| Calling {
        hotkey: &hotkey,
        wake_phrase: wake_phrase.as_deref(),
        asr: asr_state(app, settings),
    });
    turn_context(&TurnContext {
        entry,
        game: &game,
        game_id: &profile.id,
        game_notes: notes,
        game_memory: other_memory.as_deref(),
        now: &now,
        calling,
    })
}

/// 呼叫键给玩家看的写法（`Backquote` → `~`）。
fn display_hotkey(combo: &str) -> String {
    combo.trim().replace("Backquote", "~")
}

/// 语音识别现在的情况（ADR 056：只问“听”就绪没有）：在线识别有 Key 就就绪；本地识别要先加载。
fn asr_state(app: &AppHandle, settings: &kotone_core::settings::Settings) -> AsrState {
    use kotone_stt::hearing::local_model::LocalModelPhase;
    let online = kotone_stt::hearing::asr_is_remote(settings);
    let (ready, phase) = app
        .try_state::<crate::foundation::hearing::HearingManager>()
        .map(|manager| (manager.hearing.ready(), manager.hearing.phase()))
        .unwrap_or((false, LocalModelPhase::Unloaded));
    match (online, ready, phase) {
        (true, true, _) => AsrState::OnlineReady,
        (true, false, _) => AsrState::OnlineNotReady,
        (false, true, _) => AsrState::LocalStarted,
        (false, false, LocalModelPhase::Loading) => AsrState::LocalPreparing,
        (false, false, _) => AsrState::LocalNotStarted,
    }
}

/// 语音入口：附上玩家开口时的前台窗口（标题、程序名），告诉模型要看屏幕就调用 `screen.at_speech`
/// （ADR 029 §二）。以前这里每轮先截图 + 在线文字识别，玩家本机实测固定多等 12 秒。
pub(super) async fn attach_speech_screen(app: &AppHandle, user: &mut Message) {
    let Message::User {
        attachments,
        source,
        at_ms,
        ..
    } = user
    else {
        return;
    };
    if !attachments.is_empty() {
        return;
    }
    let text = match source.as_str() {
        "wake-voice" | "voice" => {
            let shot = crate::companion::speech_screen::latest(app).await;
            crate::companion::speech_screen::turn_note(shot.as_deref(), *at_ms)
        }
        // 快捷指令没有收音，也就没有开口时的截图。
        "quick-command" => crate::companion::speech_screen::turn_note(None, *at_ms),
        _ => return,
    };
    attachments.push(Attachment::Data {
        label: crate::companion::speech_screen::NOTE_LABEL.into(),
        text,
    });
}

/// 设置里的思考强度：只认 DeepSeek 接受的几个值，其余（含空）用服务商默认。
fn valid_effort(effort: &str) -> Option<String> {
    matches!(effort, "none" | "low" | "high" | "max").then(|| effort.to_string())
}

/// 玩家说的是不是“停下”（整句只有停止的意思，去掉标点、语气词和开头叫的名字：当前角色名或琴音）。
pub(super) fn is_stop_command(text: &str, name: &str) -> bool {
    let core: String = text
        .chars()
        .filter(|c| !c.is_ascii_punctuation() && !"，。！？、…~～ 　".contains(*c))
        .collect();
    let name = name.trim();
    let core = if !name.is_empty() && core.starts_with(name) {
        &core[name.len()..]
    } else {
        core.trim_start_matches("琴音")
    };
    let core = core
        .trim_end_matches(['吧', '啊', '呀', '了', '吗'])
        .to_lowercase();
    matches!(
        core.as_str(),
        "停" | "停下" | "停下来" | "停止" | "停一下" | "快停" | "别动" | "住手" | "不要动" | "stop"
    )
}

// ---------- 对话管理 ----------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::agent::test_util::*;

    /// 设置里关了内置浏览器（ADR 038）：她的清单（主会话和后台）里没有 `browser.*`，调用回“关着”；开着照旧。
    #[test]
    fn browser_switch_decides_whether_she_gets_browser_tools() {
        let mut settings = kotone_core::settings::Settings::default();
        assert!(settings.browser.enabled);
        let on = her_catalog(
            &settings,
            &kotone_agent::catalog::own_catalog(),
            &Default::default(),
            &[],
            &[],
        );
        for name in kotone_agent::browser::TOOLS {
            let entry = on.get(name).unwrap_or_else(|| panic!("开着时有 {name}"));
            assert!(
                kotone_agent::catalog::subagent_offers(entry),
                "后台有 {name}"
            );
        }
        settings.browser.enabled = false;
        let off = her_catalog(
            &settings,
            &kotone_agent::catalog::own_catalog(),
            &Default::default(),
            &[],
            &[],
        );
        let offered: Vec<&str> = off
            .entries()
            .iter()
            .filter(|e| {
                kotone_agent::catalog::subagent_offers(e) || kotone_agent::catalog::main_offers(e)
            })
            .map(|e| e.name.as_str())
            .collect();
        assert!(
            !offered.iter().any(|n| n.starts_with("browser.")),
            "{offered:?}"
        );
        assert!(offered.contains(&"shell.run"), "别的后台工具照旧");
        assert_eq!(
            off.switched_off("browser.snapshot"),
            Some(kotone_agent::browser::OFF)
        );
        assert!(capability_overview(&on).contains("browser.open"));
        assert!(!capability_overview(&off).contains("browser."));
    }

    #[test]
    fn chat_window_text_is_chat_everything_else_is_in_game() {
        assert_eq!(entry_of(&user("chat")), Entry::Chat);
        assert_eq!(entry_of(&user("assistant-text")), Entry::Chat);
        assert_eq!(entry_of(&user("onboarding")), Entry::Chat);
        assert!(!wants_filler(Entry::Chat, &user("onboarding")));
        for source in ["voice", "quick-command", "tool", "automation", ""] {
            assert_eq!(entry_of(&user(source)), Entry::Call, "{source}");
        }
    }

    /// ADR 050 第 6 条：自动化 `ask()` 交给她的一轮可以不说——空回复不重发、不替她说“我看看”；玩家自己开口的一轮照旧。
    #[test]
    fn an_automation_ask_may_stay_silent_and_player_turns_are_unchanged() {
        let automation = user("automation");
        assert!(is_automation_ask(&automation));
        assert_eq!(entry_of(&automation), Entry::Call, "走的还是语音入口");
        let asked = call_limits(1000, &automation);
        assert!(!asked.retry_empty_reply);
        assert!(!wants_filler(Entry::Call, &automation));
        for source in ["voice", "wake-voice", "quick-command", "tool"] {
            let player = user(source);
            assert!(!is_automation_ask(&player), "{source}");
            let limits = call_limits(1000, &player);
            assert!(limits.retry_empty_reply, "{source}");
            assert_eq!(limits.stop_after, asked.stop_after);
            assert!(limits.stop_after_background && limits.compact_at_tokens == 1000);
            assert!(wants_filler(Entry::Call, &player), "{source}");
        }
        // 聊天窗口、后台交回的结果照旧不接“我看看”
        assert!(!wants_filler(Entry::Chat, &user("chat")));
        assert!(!wants_filler(
            Entry::Call,
            &user(kotone_agent::subagents::REPORT_SOURCE)
        ));
    }

    #[test]
    fn voice_turns_do_not_think_unless_the_player_chose_to() {
        // 语音入口的主会话：空 = 不思考（ADR 029）
        assert_eq!(
            effort_for(Entry::Call, false, "", "").as_deref(),
            Some("none")
        );
        assert_eq!(
            effort_for(Entry::Call, false, " ", "high").as_deref(),
            Some("none")
        );
        // 玩家明确选了就照办
        assert_eq!(
            effort_for(Entry::Call, false, "high", "").as_deref(),
            Some("high")
        );
        assert_eq!(
            effort_for(Entry::Call, false, "none", "").as_deref(),
            Some("none")
        );
        // 子会话、聊天窗口：空 = 服务商默认（不变）
        assert_eq!(effort_for(Entry::Call, true, "", ""), None);
        assert_eq!(effort_for(Entry::Chat, false, "", ""), None);
        assert_eq!(
            effort_for(Entry::Chat, false, "", "low").as_deref(),
            Some("low")
        );
        assert_eq!(effort_for(Entry::Chat, false, "", "bogus"), None);
    }

    #[test]
    fn spoken_sources_and_follow_up_turns() {
        for source in ["wake-voice", "voice", "assistant-text"] {
            assert!(is_spoken_source(source), "{source}");
        }
        for source in ["chat", "quick-command", "tool", "automation"] {
            assert!(!is_spoken_source(source), "{source}");
        }
        // 呼叫键、唤醒、快捷指令（含接着听本身）答完接着听；聊天窗口、系统消息不接着听
        for source in ["wake-voice", "voice", "quick-command"] {
            assert!(follows_up(&user(source)), "{source}");
        }
        for source in ["chat", "assistant-text", "tool", "automation", "heard"] {
            assert!(!follows_up(&user(source)), "{source}");
        }
        let owner = turn_owner("c1", &user("voice")).unwrap();
        assert_eq!((owner.conversation.as_str(), owner.turn), ("c1", Some(0)));
        assert!(turn_owner("c1", &assistant("", &[])).is_none());
        // ADR 067：玩家的话算她自己；外部 Agent 交给她的算外部 Agent
        assert_eq!(owner.source, kotone_core::catalog::Caller::companion());
        assert_eq!(
            turn_owner("c1", &user("tool")).unwrap().source,
            kotone_core::catalog::Caller::tool_service()
        );
    }

    #[test]
    fn stop_commands_are_recognized_only_alone() {
        for t in [
            "停下",
            "停下！",
            "琴音，停下吧",
            "大肥鱼，停下",
            "别动了",
            "Stop.",
            "停一下",
            "住手",
        ] {
            assert!(is_stop_command(t, "大肥鱼"), "{t}");
        }
        for t in ["停下来帮我看看地图", "不要停", "帮我打开背包", "停车场在哪"]
        {
            assert!(!is_stop_command(t, "大肥鱼"), "{t}");
        }
    }

    #[test]
    fn computer_use_widens_both_entries_to_thirty_steps_and_five_minutes() {
        for limits in [game_limits(), chat_limits()] {
            assert!(limits.extend_on.iter().any(|t| t == "game.act"));
            assert_eq!(limits.extended_steps, 30);
            assert_eq!(limits.extended_duration.as_secs(), 300);
        }
    }

    #[test]
    fn game_limits_are_tighter_than_chat() {
        let game = game_limits();
        let chat = chat_limits();
        assert!(game.max_steps < chat.max_steps);
        assert!(game.max_duration < chat.max_duration);
    }
}
