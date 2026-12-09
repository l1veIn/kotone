//! 工具宿主：桌面端执行的内置工具，以及权限询问（界面卡片 / 语音追问）。

use super::*;

use crate::companion::{
    key_request, speech_screen, user_question, voice_ask, voice_reply, web_tools,
};
use crate::foundation::hearing::app_audio as voice_listen;
use crate::foundation::{computer, game_chat};
use crate::plugins::plugins;
use kotone_core::catalog::Caller;

pub(super) struct DesktopBuiltins {
    pub(super) app: AppHandle,
    /// 语音入口的一轮：说的话走对话气泡。
    pub(super) voice: bool,
    /// 语音入口边生成边念 say 的那一路（流式语音用不了时为 None，整段念）。
    pub(super) speech: Option<Arc<voice_reply::VoiceTurn>>,
    /// 写进执行记录的发起方：`agent:<对话 id>`。
    pub(super) session: String,
    /// 玩家这一轮说的原话（交给后台时附上）。
    pub(super) player: PlayerWords,
    /// 最近一条进对话的用户消息是不是玩家的（标“玩家开的”用，ADR 062 第 2 期）。
    pub(super) latest_from_player: LatestFromPlayer,
    /// 这是后台的事的一轮（调插件、发聊天时调用方记成 `Companion { background: true }`）。
    pub(super) child: bool,
    /// 这一轮读到过外面的东西没有（交给后台时继承，ADR 030）。
    pub(super) turn_taint: TurnTaint,
    /// 语音入口的主会话：这一步替她说过“交给我”没有（慢的工具转到后台时看，ADR 029 §一）。
    pub(super) handoff: Option<Arc<Mutex<kotone_agent::background::HandoffLine>>>,
    /// 若本轮来自开黑频道共享唤醒，这里记录队友权限档位。
    pub(super) channel_share_mode: Option<kotone_core::assistant::ChannelSharePermissionMode>,
    /// 本轮同步镜像播放的目标设备（如 `CABLE Input`），普通轮为 `None`。
    pub(super) mirror_device: Option<String>,
}

/// 纯函数：在开黑频道共享唤醒下判别某个工具在当前权限档位是否允许执行。
pub(crate) fn channel_share_tool_allowed(
    mode: kotone_core::assistant::ChannelSharePermissionMode,
    tool_name: &str,
    effect: kotone_core::catalog::capability::Effect,
    side_effects: &[String],
) -> Result<(), String> {
    use kotone_core::assistant::ChannelSharePermissionMode;
    use kotone_core::catalog::capability::Effect;

    if mode == ChannelSharePermissionMode::Full {
        return Ok(());
    }
    if matches!(
        tool_name,
        kotone_agent::catalog::TOOL_SAY
            | kotone_core::catalog::output::DANMAKU
            | kotone_core::catalog::output::CARD
    ) {
        return Ok(());
    }
    let blocked_name = matches!(
        tool_name,
        "settings.update"
            | "automation.save"
            | "automation.run"
            | "automation.stop"
            | kotone_agent::catalog::TOOL_AGENT_START
            | kotone_agent::catalog::TOOL_AGENT_FOLLOWUP
            | kotone_agent::catalog::TOOL_AGENT_STOP
            | "connections.request_key"
            | kotone_agent::catalog::TOOL_ASK_USER
            | "plugins.install"
            | "plugins.set_enabled"
            | "exec"
            | "game.act"
            | "game_chat.send"
            | "voice-input.send"
            | "game-voice.say"
    ) || tool_name.starts_with("computer.")
        || tool_name.starts_with("input.")
        || tool_name.starts_with("exec.")
        || tool_name.starts_with("saved.")
        || tool_name.starts_with("overlay.");
    let blocked_side_effect = side_effects.iter().any(|s| {
        matches!(
            s.as_str(),
            "input"
                | "speaks-to-teammates"
                | "writes-files"
                | "exec"
                | "admin"
                | "modifies-settings"
                | "computer"
        )
    });
    if !blocked_name && !blocked_side_effect && effect == Effect::Read {
        return Ok(());
    }
    Err(format!(
        "当前处于开黑频道共享「仅对话查询（安全档）」，不允许执行 {tool_name}（仅允许只读查询与口头回复）"
    ))
}

impl DesktopBuiltins {
    fn conversation_id(&self) -> String {
        self.session.trim_start_matches("agent:").to_string()
    }

    /// 调插件、发聊天时记成谁：前台的她，或者后台的事。
    fn caller(&self) -> Caller {
        companion_caller(self.child)
    }

    /// 这一轮里开的事能不能标“玩家开的”（ADR 062 第 2 期，规则在 `kotone_core::stop::companion_turn`）。
    fn started_by(&self) -> kotone_core::stop::StartedBy {
        kotone_core::stop::companion_turn(
            self.child,
            self.latest_from_player
                .load(std::sync::atomic::Ordering::SeqCst),
            self.turn_taint.lock().unwrap().is_some(),
        )
    }
}

/// 插件工具的结果里开的那一路“听”的 id（`session`）：结构化结果里的，或者给她的那份（对象、或者是一段 JSON 文字）里的。
fn listen_session_of(result: &kotone_core::catalog::tool::ToolResult) -> Option<String> {
    let from = |v: &Value| v.get("session").and_then(Value::as_str).map(str::to_string);
    result
        .structured_content
        .as_ref()
        .and_then(from)
        .or_else(|| from(&result.content))
        .or_else(|| {
            result
                .content
                .get("text")
                .and_then(Value::as_str)
                .and_then(|t| serde_json::from_str::<Value>(t).ok())
                .as_ref()
                .and_then(from)
        })
}

/// 伙伴调工具时的调用方：后台的事是 `background: true`。
fn companion_caller(child: bool) -> Caller {
    Caller::Companion { background: child }
}

/// 真机测试用（只在调试版）：`KOTONE_TEST_SLOW_TOOL=web.search:5000` 让这个内置工具先等这么多毫秒，
/// 测“主会话里超过 3 秒没回来就转到后台”（ADR 029 §一；`scripts/manual-e2e/slow_tool_voice_real.py`）。
#[cfg(debug_assertions)]
async fn test_slow_tool(tool: &str) {
    let Ok(spec) = std::env::var("KOTONE_TEST_SLOW_TOOL") else {
        return;
    };
    let Some((name, ms)) = spec.split_once(':') else {
        return;
    };
    if let (true, Ok(ms)) = (name.trim() == tool, ms.trim().parse::<u64>()) {
        log::log(&format!("agent: test hook: {tool} waits {ms} ms first"));
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    }
}

impl BuiltinHost for DesktopBuiltins {
    async fn builtin(&self, tool: &str, arguments: &Value) -> Result<Value, String> {
        #[cfg(debug_assertions)]
        test_slow_tool(tool).await;
        let caller = self.conversation_id();
        match tool {
            kotone_agent::catalog::TOOL_AGENT_START => {
                let inherited = self.turn_taint.lock().unwrap().clone();
                agent_start(
                    &self.app,
                    &caller,
                    &self.player,
                    self.started_by(),
                    inherited,
                    self.voice,
                    arguments,
                )
                .await
            }
            kotone_agent::catalog::TOOL_AGENT_FOLLOWUP => {
                let inherited = self.turn_taint.lock().unwrap().clone();
                agent_followup(
                    &self.app,
                    &caller,
                    &self.player,
                    inherited,
                    self.voice,
                    arguments,
                )
                .await
            }
            kotone_agent::catalog::TOOL_AGENT_LIST => agent_list(&self.app, &caller),
            kotone_agent::catalog::TOOL_AGENT_STOP => {
                let name = str_arg(arguments, "name");
                if !subagents_of(&self.app, &caller)
                    .iter()
                    .any(|a| a.name == name)
                {
                    return Err(format!("后台没有叫 {name} 的事（agent.list 看看）"));
                }
                Ok(json!({"stopped": stop_subagent(&self.app, &caller, name, "主会话停掉了它")}))
            }
            "connections.request_key" => {
                key_request::request(&self.app, &caller, self.voice, arguments).await
            }
            kotone_agent::catalog::TOOL_ASK_USER => {
                user_question::ask(&self.app, &caller, self.voice, arguments).await
            }
            // 地基的“听某个程序”（第 4 步 6c，ADR 071：以前她自己的一对开始听 / 不听了并进来）：`stop = true` 停掉这段对话名下的
            kotone_agent::catalog::TOOL_LISTEN_APP => {
                if arguments.get("stop").and_then(Value::as_bool) == Some(true) {
                    Ok(json!({"stopped": voice_listen::stop_owner(&self.app, &caller)}))
                } else {
                    crate::foundation::hearing::listen_app(&self.app, &caller, arguments)
                }
            }
            "web.search" => web_tools::search(&self.app, &caller, arguments).await,
            kotone_agent::catalog::TOOL_SCREEN_AT_SPEECH => speech_screen::tool(&self.app).await,
            "web.fetch" => web_tools::fetch(&self.app, &caller, arguments).await,
            // 一段时间的记录（ADR 069 第 3 期，对局复盘叫她以后读这一局）
            kotone_agent::match_log::TOOL_MATCH_LOG => {
                crate::companion::match_log::read(&self.app, arguments)
            }
            // 屏幕标注（ADR 074 第 2 期，地基的覆盖层）：调用方是她（前台）或后台的事，各算各的上限
            kotone_core::catalog::output::OVERLAY_DRAW => {
                crate::foundation::overlay::annotations::draw(&self.app, &self.caller(), arguments)
            }
            kotone_core::catalog::output::OVERLAY_CLEAR => {
                crate::foundation::overlay::annotations::clear(&self.app, &self.caller(), arguments)
            }
            // 卡片（第 4 步 6b，ADR 071：她当同传时 `card {key: "interpreter.match"}` 原地更新“这局的同传”）：只给后台的事（主会话的
            // 回答本来就在聊天里，目录里不给它）；记成“她”放的，带 key 的按这件后台的事分（下一次同传另起一张）
            kotone_core::catalog::output::CARD => {
                if !self.child {
                    return Err("card 只给后台的事用；前台直接写在回复里".into());
                }
                let card = kotone_core::output::args::parse_card(arguments)?;
                let from = super::CardFrom::Companion {
                    task: caller.clone(),
                    label: super::child_spec(&self.app, &caller)
                        .map(|spec| spec.label)
                        .unwrap_or_default(),
                };
                super::post_card(&self.app, &from, &card, &self.caller())
                    .map(|outcome| json!({"outcome": outcome}))
            }
            other => Err(format!("{other} 在这里不可用")),
        }
    }

    /// 插件的工具（ADR 038）：交给插件执行。
    async fn plugin(
        &self,
        tool: &str,
        arguments: &Value,
    ) -> Result<kotone_core::catalog::tool::ToolResult, String> {
        // 前台的主会话在处理玩家亲口的话时，插件能在这一次里标“玩家开的”（ADR 062 第 2 期：例如她替玩家放的歌）；后台的事、
        // 最近一条不是玩家的、读过外面的东西的那一轮标不上
        let players_turn = self.started_by() == kotone_core::stop::StartedBy::PlayersOwnWords;
        let result =
            plugins::call_in_turn(&self.app, tool, arguments, self.caller(), players_turn).await?;
        // 后台的事经插件开的一路“听”（同传的 speaker.start / mic.start，第 4 步 6b）：记在这件事名下——停下时它算“名下有监听”
        // （标了“玩家开的”的只停这一轮）、停掉这件事时一起停
        if self.child {
            if let Some(session) = listen_session_of(&result) {
                crate::foundation::hearing::plugin_listen::claim(
                    tool,
                    &session,
                    &self.conversation_id(),
                );
            }
        }
        Ok(result)
    }

    /// 本体用 ToolSpec 登记的工具（ADR 039 D2：`game_chat.send`）：执行记录记在这段对话下；
    /// 截止时间用入口自己的默认值（ADR 041）。
    async fn body_tool(
        &self,
        tool: &str,
        arguments: &Value,
    ) -> Result<kotone_core::catalog::tool::ToolResult, String> {
        game_chat::body_tool(
            &self.app,
            tool,
            arguments,
            &self.session,
            self.caller(),
            None,
        )
        .await
    }

    async fn exec(
        &self,
        _call_id: &str,
        tool: &str,
        arguments: &Value,
        confirm: bool,
        cancel: &CancellationToken,
    ) -> ToolOutcome {
        // 浏览器（ADR 031）和执行命令、读写文件（ADR 030）都只给后台，都经这里。
        if kotone_agent::browser::is_browser_tool(tool) {
            return browser_tool(
                &self.app,
                &self.conversation_id(),
                tool,
                arguments,
                confirm,
                cancel,
            )
            .await;
        }
        exec_tool(
            &self.app,
            &self.conversation_id(),
            tool,
            arguments,
            confirm,
            cancel,
        )
        .await
    }

    fn companion_policy(&self) -> Option<kotone_core::permissions::Policy> {
        Some(settings(&self.app).agent.permissions)
    }

    /// `game.act` 落在最近一次 `game.look` 的那个游戏里（权限表 `game:<id>`，ADR 059）。
    fn scope(&self, tool: &str, _arguments: &Value) -> Option<kotone_core::permissions::Scope> {
        (tool == kotone_core::permissions::GAME_ACT)
            .then(|| computer::latest_scope(&self.app))
            .flatten()
    }

    /// 她这一轮的规则，换上这一刻的游戏配置和同意过的网站（游戏配置可能刚改过，现查）。
    fn scoped_table(
        &self,
        table: &kotone_core::permissions::Table,
    ) -> kotone_core::permissions::ScopedTable {
        let mut now = kotone_core::permissions::store::table();
        now.table_mut().companion = table.companion.clone();
        now
    }

    /// 主会话里一个工具 3 秒没回来（ADR 029 §一）：登记成一件后台的事（卡片），语音回合这一步没说话就
    /// 替她说“交给我，好了告诉你”。
    fn move_to_background(
        &self,
        moved: &kotone_agent::background::Moved,
    ) -> Result<String, String> {
        let inherited = self.turn_taint.lock().unwrap().clone();
        let name = move_tool(
            &self.app,
            &self.conversation_id(),
            &self.player,
            inherited,
            moved,
        )?;
        if self
            .handoff
            .as_ref()
            .is_some_and(|line| line.lock().unwrap().on_moved())
        {
            say_handoff_mirrored(&self.app, self.mirror_device.clone());
        }
        Ok(name)
    }

    fn background_finished(
        &self,
        name: &str,
        moved: &kotone_agent::background::Moved,
        outcome: ToolOutcome,
    ) {
        finish_moved(&self.app, &self.conversation_id(), name, moved, outcome);
    }

    fn allow_tool(
        &self,
        entry: &kotone_agent::catalog::ToolEntry,
        _arguments: &Value,
    ) -> Result<(), String> {
        if let Some(mode) = self.channel_share_mode {
            let effect = kotone_core::catalog::capability::effect_of(&entry.side_effects);
            return channel_share_tool_allowed(mode, &entry.name, effect, &entry.side_effects);
        }
        Ok(())
    }

    async fn ask(&self, question: String, wait_seconds: u64) -> Result<Value, String> {
        LAST_SAY_MS.store(now_ms(), std::sync::atomic::Ordering::SeqCst);
        match voice_ask::ask(&self.app, &question, wait_seconds).await? {
            Some(answer) => Ok(json!({"answered": true, "answer": answer})),
            None => Ok(json!({"answered": false, "note": "玩家没有回答"})),
        }
    }

    async fn say(&self, call_id: &str, text: String) -> Result<Value, String> {
        LAST_SAY_MS.store(now_ms(), std::sync::atomic::Ordering::SeqCst);
        // 合成费用记到这一轮。
        let owner = kotone_core::usage::current_turn()
            .filter(|t| t.conversation == self.conversation_id())
            .unwrap_or_else(|| {
                kotone_core::usage::Owner::new(
                    self.conversation_id(),
                    None,
                    crate::foundation::output::deliver::her_caller(),
                )
            });
        // 聊天窗口放行的短句开麦（如初次见面破冰）：
        // 1) 拒绝 Windows SAPI 机械音；2) 限制 80 字以内；3) 6s 合成硬超时且不回退桌面弹幕；
        // 4) 合成完毕后后台异步播报、立即返回，让文字和选择卡片边播边出现。
        if !self.voice {
            let engine = crate::foundation::output::voice::engine(&self.app);
            if engine == kotone_core::assistant::TtsEngine::System {
                return Ok(json!({
                    "spoken": false,
                    "note": "当前仅系统机械音，已跳过语音；继续用文字回复"
                }));
            }
            let spoken_text: String = text.trim().chars().take(80).collect();
            if spoken_text.is_empty() {
                return Ok(json!({"spoken": false}));
            }
            let Ok((speaker, req)) =
                crate::foundation::output::voice::speaker_and_request(&self.app, &spoken_text)
            else {
                return Ok(json!({
                    "spoken": false,
                    "note": "语音输出未就绪，已静默降级为文字回复"
                }));
            };
            kotone_core::usage::claim_speech(&spoken_text, owner);
            let synth_speaker = speaker.clone();
            let synth_req = req.clone();
            let synth = tokio::time::timeout(
                std::time::Duration::from_secs(6),
                tauri::async_runtime::spawn_blocking(move || synth_speaker.synthesize(synth_req)),
            )
            .await;
            match synth {
                Ok(Ok(Ok(_))) => {
                    crate::companion::voice_reply::remember_spoken(&spoken_text);
                    tauri::async_runtime::spawn_blocking(move || {
                        let _ = speaker.speak(req);
                    });
                    return Ok(json!({"spoken": true, "text": spoken_text}));
                }
                _ => {
                    let cancel_speaker = speaker.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        let _ = cancel_speaker.cancel();
                    });
                    return Ok(json!({
                        "spoken": false,
                        "note": "语音合成超时或暂不可用，已静默降级为文字回复"
                    }));
                }
            }
        }
        // 已经边生成边念了：补上最后的字，等念完（或被打断）。
        if let Some(reply) = self.speech.as_ref().and_then(|v| v.take(call_id, &text)) {
            return voice_reply::spoken_result(&reply.finish(&text).await);
        }
        // 整段念（流式语音用不了，或别的服务商不流式给参数）。
        match deliver_voice_reply_mirrored(
            &self.app,
            text,
            Some(owner),
            "say",
            self.mirror_device.clone(),
        )
        .await
        {
            Ok(_) => voice_reply::spoken_result(&voice_reply::Spoken::Done),
            Err(e) if e.contains("打断") => {
                voice_reply::spoken_result(&voice_reply::Spoken::Interrupted(String::new()))
            }
            Err(e) => Err(e),
        }
    }

    async fn danmaku(&self, text: String) -> Result<Value, String> {
        crate::foundation::output::deliver::deliver(
            &self.app,
            text,
            vec![DeliveryKind::Danmaku],
            crate::foundation::output::deliver::By::Her,
        )
        .await?;
        Ok(json!({"shown": true}))
    }

    async fn remind(
        &self,
        delay_seconds: u64,
        text: String,
        delivery: Vec<DeliveryKind>,
    ) -> Result<Value, String> {
        crate::automation::schedule_reminder(
            &self.app,
            &Caller::companion(),
            Some(&self.session),
            text,
            delivery,
            delay_seconds,
        )
    }
}

pub(super) struct DesktopAsker {
    pub(super) app: AppHandle,
    pub(super) conversation_id: String,
    pub(super) entry: Entry,
    /// 后台的一件事：不自己弹窗，经主会话问玩家（ADR 029 第三节）。
    pub(super) child: Option<ChildSpec>,
}

impl Asker for DesktopAsker {
    async fn ask(&self, request: PermissionRequest, cancel: &CancellationToken) -> Answer {
        if let Some(spec) = &self.child {
            let question = kotone_agent::subagents::question(&spec.label, &request.reason);
            return subagent_ask(&self.app, spec, &self.conversation_id, question, cancel).await;
        }
        let (tx, rx) = oneshot::channel();
        let ask_id = {
            let Ok(rt) = runtime(&self.app) else {
                return Answer::Deny;
            };
            let mut inner = rt.inner.lock().unwrap();
            inner.next_ask += 1;
            let id = format!("ask-{}", inner.next_ask);
            inner.asks.insert(id.clone(), tx);
            id
        };
        let reason = request.reason.clone();
        let _ = self.app.emit(
            ASK_EVENT,
            json!({"askId": ask_id, "conversationId": self.conversation_id, "request": request}),
        );
        // 这一轮被停止或超时时，循环会直接丢掉这个 future：由守卫在任何结束方式下
        // 清掉登记并通知界面收起按钮。
        let mut guard = AskGuard {
            app: self.app.clone(),
            ask_id,
            conversation_id: self.conversation_id.clone(),
            answer: Answer::Deny,
        };
        let mut rx = rx;
        if self.entry == Entry::Call {
            // 语音入口：先用语音问，听玩家说“好 / 不要”；没听清时之后用嘴说“可以 / 不要”也算
            // （[`super::answer_by_voice`]），窗口按钮一直可用。
            add_spoken_ask(&self.app, SpokenAsk::Main(guard.ask_id.clone()));
            let question = voice_ask::confirmation_question(&reason);
            let voice = async {
                match voice_ask::ask(&self.app, &question, 6).await {
                    Ok(Some(text)) => voice_ask::parse_confirmation(&text),
                    Ok(None) => None,
                    Err(e) => {
                        log::log(&format!("agent: 语音确认没能进行：{e}"));
                        None
                    }
                }
            };
            let decided = tokio::select! {
                biased;
                _ = cancel.cancelled() => Some(Answer::Deny),
                answer = &mut rx => Some(answer.unwrap_or(Answer::Deny)),
                heard = voice => heard.map(|ok| if ok { Answer::AllowOnce } else { Answer::Deny }),
            };
            if let Some(answer) = decided {
                guard.answer = answer;
                return guard.answer;
            }
            let app = self.app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = crate::foundation::output::deliver::deliver(
                    &app,
                    voice_ask::NOT_HEARD.into(),
                    vec![DeliveryKind::Voice],
                    crate::foundation::output::deliver::By::Her,
                )
                .await;
            });
        }
        guard.answer = tokio::select! {
            biased;
            _ = cancel.cancelled() => Answer::Deny,
            answer = rx => answer.unwrap_or(Answer::Deny),
        };
        guard.answer
    }
}

/// 外部 Agent 要做有影响的事，问玩家一次（ADR 059 第 2 期）：用她那张确认卡片（`kotone://agent-ask`，带 `external`），界面在
/// 窗口右下角的浮层里显示（`ExternalAgentAsks.svelte`，哪一页都看得到），写明哪个外部 Agent、要做什么、参数；中间那个按钮在
/// 这里是“这次连接都允许”。界面经同一个 `agent_answer` 回答。工具服务在外面套 60 秒，到时丢掉这个 future，守卫收起卡片。
pub(crate) async fn ask_for_external_agent(
    app: &AppHandle,
    ask: kotone_tools::permission::PlayerAsk,
) -> kotone_tools::permission::AskAnswer {
    use kotone_tools::permission::AskAnswer;
    let (tx, rx) = oneshot::channel();
    let ask_id = {
        let Ok(rt) = runtime(app) else {
            // 伙伴的运行时还没准备好：没法问，按没回答算
            return AskAnswer::NobodyToAsk;
        };
        let mut inner = rt.inner.lock().unwrap();
        inner.next_ask += 1;
        let id = format!("ask-{}", inner.next_ask);
        inner.asks.insert(id.clone(), tx);
        id
    };
    let request = PermissionRequest {
        call_id: String::new(),
        tool: ask.tool.clone(),
        title: ask.title.clone(),
        reason: ask.reason.clone(),
        arguments: ask.arguments.clone(),
    };
    log::log(&format!(
        "agent: 外部 Agent「{}」（{}）要 {}，问玩家",
        ask.agent, ask.connection, ask.tool
    ));
    let _ = app.emit(
        ASK_EVENT,
        json!({
            "askId": ask_id,
            "conversationId": "",
            "request": request,
            "external": {"agent": ask.agent, "connection": ask.connection},
        }),
    );
    let mut guard = AskGuard {
        app: app.clone(),
        ask_id,
        conversation_id: String::new(),
        answer: Answer::Deny,
    };
    guard.answer = rx.await.unwrap_or(Answer::Deny);
    match guard.answer {
        Answer::AllowOnce => AskAnswer::AllowOnce,
        Answer::AllowForConversation => AskAnswer::AllowForConnection,
        Answer::Deny => AskAnswer::Deny,
    }
}

struct AskGuard {
    app: AppHandle,
    ask_id: String,
    conversation_id: String,
    answer: Answer,
}

impl Drop for AskGuard {
    fn drop(&mut self) {
        if let Ok(rt) = runtime(&self.app) {
            let mut inner = rt.inner.lock().unwrap();
            inner.asks.remove(&self.ask_id);
            let spoken = SpokenAsk::Main(self.ask_id.clone());
            inner.spoken_asks.retain(|a| *a != spoken);
        }
        let _ = self.app.emit(
            ASK_RESOLVED_EVENT,
            json!({"askId": self.ask_id, "conversationId": self.conversation_id, "answer": self.answer}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::gate::{CallScope, HostGate, PageClicks};

    /// ADR 062 第 2 期：后台的事那一轮调插件（例如 `music.play`）记成 `Companion { background: true }`，标不上“玩家开的”——
    /// 就算这一轮看起来“有玩家的话”也一样；前台的她在处理玩家亲口的话时标得上。
    #[test]
    fn a_background_task_s_music_play_cannot_mark_player_started() {
        use kotone_core::stop::{companion_turn, PlayerStarted, StartedBy};
        // 网易云音乐第 4 步 4a 搬上了插件桥：放行的门只拿插件 id（第 9c 期起）
        assert!(crate::plugins::plugins::builtins().any(|p| p.id == "music"));
        let marks = PlayerStarted::default();
        let clicks = PageClicks::default();
        let now = std::time::Instant::now();
        for (child, expect) in [(true, false), (false, true)] {
            let caller = companion_caller(child);
            assert_eq!(caller, Caller::Companion { background: child });
            let players_turn = companion_turn(child, true, false) == StartedBy::PlayersOwnWords;
            let (scope, _end) = CallScope::open("music", &caller);
            // 后台的事那一份就算误传了 true，调用方也不对
            let gate = HostGate::for_call("music", scope.players_turn(&caller, true));
            let marked = gate
                .mark_player_started(&marks, "playing", &clicks, now)
                .is_ok();
            assert_eq!(marked, expect, "child = {child}");
            assert_eq!(players_turn, expect);
            marks.clear("music", "playing");
        }
    }

    #[test]
    fn channel_share_chat_only_restricts_mutating_tools() {
        use kotone_core::assistant::ChannelSharePermissionMode;
        use kotone_core::catalog::capability::Effect;

        // Full mode allows everything
        assert!(channel_share_tool_allowed(
            ChannelSharePermissionMode::Full,
            "computer.click",
            Effect::Local,
            &[],
        )
        .is_ok());

        // ChatOnly allows safe replies and Effect::Read tools
        for allowed in ["say", "danmaku", "card"] {
            assert!(
                channel_share_tool_allowed(
                    ChannelSharePermissionMode::ChatOnly,
                    allowed,
                    Effect::Local,
                    &[],
                )
                .is_ok(),
                "{allowed} should be allowed"
            );
        }
        assert!(channel_share_tool_allowed(
            ChannelSharePermissionMode::ChatOnly,
            "web.search",
            Effect::Read,
            &[],
        )
        .is_ok());
        assert!(channel_share_tool_allowed(
            ChannelSharePermissionMode::ChatOnly,
            "lol.match",
            Effect::Read,
            &[],
        )
        .is_ok());

        // ChatOnly blocks computer, game input, chat send, voice say, exec, settings, and mutating effects
        for (name, effect, side_effects) in [
            ("computer.click", Effect::Local, vec![]),
            ("game.act", Effect::Game, vec!["input".to_string()]),
            ("input.key", Effect::Game, vec![]),
            ("game_chat.send", Effect::Game, vec!["input".to_string()]),
            (
                "voice-input.send",
                Effect::External,
                vec!["input".to_string()],
            ),
            (
                "game-voice.say",
                Effect::External,
                vec!["speaks-to-teammates".to_string()],
            ),
            ("settings.update", Effect::Local, vec![]),
            ("exec", Effect::Local, vec![]),
            ("saved.my_macro", Effect::Read, vec![]),
            (
                "file.write",
                Effect::Local,
                vec!["writes-files".to_string()],
            ),
        ] {
            assert!(
                channel_share_tool_allowed(
                    ChannelSharePermissionMode::ChatOnly,
                    name,
                    effect,
                    &side_effects,
                )
                .is_err(),
                "{name} should be blocked in ChatOnly"
            );
        }
    }
}
