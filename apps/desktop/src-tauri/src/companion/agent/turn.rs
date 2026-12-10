//! 跑一轮对话：收到消息、排队与插话、调用模型、事件转发、自动化结果交回对话。

use super::*;

/// 等待结果回到对话的执行记录最多记几条。
const MAX_RUN_OWNERS: usize = 200;

/// 一条要交给琴音的消息。
pub struct Outgoing {
    pub text: String,
    /// `chat` / `assistant-text`（聊天窗口，回复看文字）；`voice` / `quick-command` / `tool`
    /// （游戏内：快速模式，回复用语音 / 弹幕播出）。
    pub source: String,
    pub attachments: Vec<Attachment>,
}

/// 发一条消息：没有在跑就开始一轮；正在跑就作为插话。返回 `{status, conversationId}`。
pub fn send(app: &AppHandle, outgoing: Outgoing) -> Result<Value, String> {
    send_with_channel_share(app, outgoing, None)
}

pub(crate) fn send_with_channel_share(
    app: &AppHandle,
    outgoing: Outgoing,
    channel_share: Option<ChannelShareTurn>,
) -> Result<Value, String> {
    let trimmed = outgoing.text.trim().to_string();
    if trimmed.is_empty() {
        return Err("消息为空".into());
    }
    let text = if channel_share.is_some() {
        format!("[开黑频道队友语音] {trimmed}")
    } else {
        trimmed
    };
    // 游戏里用嘴说的（呼叫键、唤醒、接着听）；来自频道共享唤醒的队友语音不走玩家本地麦克风打断/退出/确认快捷判断。
    let voice =
        channel_share.is_none() && matches!(outgoing.source.as_str(), "wake-voice" | "voice");
    let spoken = is_spoken_source(&outgoing.source);
    if spoken {
        crate::foundation::voice_timing::recognized();
    }
    let name = settings(app).agent.identity.name;
    // 通话里玩家在她说话时开口了（ADR 033 第三节，她的声音这时压低着）：这句识别出来了，
    // 不算打断（空的、只是“嗯”、是她自己的回声）就恢复音量、她接着说；算就停下她，这句照常往下走。
    if voice && crate::companion::voice_reply::ducked_for().is_some() {
        if let Some(reason) = crate::companion::call::not_an_interruption(&text) {
            crate::companion::voice_reply::unduck(reason);
            kotone_core::usage::release_asr(None);
            crate::foundation::voice_timing::discard();
            // 识别成功后气泡会显示“在想”：收起（她接着说的下一句会再显示出来）
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                crate::bubble::finished(&app);
            });
            return Ok(json!({"status": "ignored", "reason": reason}));
        }
        tauri::async_runtime::spawn_blocking(|| {
            if crate::companion::voice_reply::barge_in() {
                log::log("agent: 玩家开口打断了她");
            }
        });
    }
    // 通话里说“退下 / 安静”这类（又不是“不用了”那样的回答）：先挂断，不当成问题的回答（见下面）。
    let exit = voice
        && crate::companion::call::active()
        && crate::companion::follow_up::is_exit_phrase(&text, &name)
        && crate::companion::voice_ask::parse_confirmation(&text).is_none();
    // 琴音刚用语音问了一句、正在等回答：这句语音就是回答，交回那次提问。
    if voice && !exit && crate::companion::voice_ask::deliver_answer(app, &text) {
        kotone_core::usage::release_asr(players_words_owner());
        crate::foundation::catalog::companion_record_user_message(now_ms());
        return Ok(json!({"status": "answered"}));
    }
    // 问完那几秒已经过了、确认还在等：这句只是“可以 / 不要”就交给它（rc3 真人测试：说了
    // “允许”还卡在确认上，只能去窗口里点）。
    if voice && super::answer_by_voice(app, &text) {
        kotone_core::usage::release_asr(players_words_owner());
        crate::foundation::voice_timing::discard();
        crate::foundation::catalog::companion_record_user_message(now_ms());
        if !is_running(app) {
            // 回答的是后台那件事：主会话没在跑，识别成功后显示的“在想”稍后收起。
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                crate::bubble::finished(&app);
            });
        }
        return Ok(json!({"status": "answered"}));
    }
    // 语音说“停下”：和停止热键、托盘「停下」一样停下一切正在碰玩家的事（ADR 062 的七件：排着的话、输入锁、
    // 全部自动化、这一轮和子会话、插件方法、外部 Agent 正在进行的调用、正在发的游戏聊天；玩家自己开的同传、音乐不停），
    // 不当成插话排队。
    if voice
        && is_stop_command(&text, &name)
        && crate::foundation::stop::stop_everything(app, "语音“停下”")
    {
        kotone_core::usage::release_asr(players_words_owner());
        crate::foundation::voice_timing::discard();
        return Ok(json!({"status": "stopped"}));
    }
    // 说“退下 / 安静 / 挂了 / 没事了 / 拜拜”：通话里任何时候都挂断——停掉她正在说的话和这一轮，
    // 交给后台的事不停（ADR 033 第二节，照 orb 的“退下”）；不在通话里只在她没在忙时安静结束
    // （ADR 029 §五；在忙时照常插话）。都不交给模型。
    let in_call = crate::companion::call::active();
    if voice
        && (in_call || !is_running(app))
        && crate::companion::follow_up::is_exit_phrase(&text, &name)
    {
        kotone_core::usage::release_asr(None);
        crate::foundation::voice_timing::discard();
        if in_call {
            crate::companion::call::end(app, "玩家说了退下");
            if is_running(app) {
                let _ = stop(app);
            }
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                crate::companion::assistant::stop_speech(app)
            });
        }
        log::log("agent: 玩家说了结束的话，安静结束");
        crate::foundation::catalog::companion_record_user_message(now_ms());
        // 识别成功后气泡会先显示“在想”：稍后收起。
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            crate::bubble::finished(&app);
        });
        return Ok(json!({"status": "dismissed"}));
    }
    let at_ms = now_ms();
    let from_player = channel_share.is_none();
    if let Some(cs) = channel_share {
        if let Ok(rt) = runtime(app) {
            let mut inner = rt.inner.lock().unwrap();
            if inner.channel_shares.len() >= 32 {
                inner.channel_shares.clear();
            }
            inner.channel_shares.insert(at_ms, cs);
        }
    }
    let result = send_message(
        app,
        Message::User {
            text,
            attachments: outgoing.attachments,
            source: outgoing.source,
            at_ms,
            context: String::new(),
        },
    );
    if result.is_ok() && from_player {
        crate::foundation::catalog::companion_record_user_message(at_ms);
    }
    if result.is_err() {
        if let Ok(rt) = runtime(app) {
            rt.inner.lock().unwrap().channel_shares.remove(&at_ms);
        }
    }
    if spoken {
        // 这句话的语音识别费用记到它进的那一轮（插话也是聊天里单独的一轮）。
        let owner = result.as_ref().ok().and_then(|v| {
            v["conversationId"]
                .as_str()
                .map(|id| kotone_core::usage::Owner::companion(id, Some(at_ms)))
        });
        kotone_core::usage::release_asr(owner);
    }
    result
}

/// 把一条消息交给主会话（当前对话）：没有在跑就开始一轮；正在跑就作为插话。
pub fn send_message(app: &AppHandle, message: Message) -> Result<Value, String> {
    drive_main(app, message, None)
}

/// 小窗明确显示的是哪段对话：不能把这条文字误送到后来切换的对话里。
pub(super) fn send_text_to(app: &AppHandle, text: String, id: &str) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("消息为空".into());
    }
    let at_ms = now_ms();
    let result = drive_main(
        app,
        Message::User {
            text: text.into(),
            attachments: Vec::new(),
            source: "chat".into(),
            at_ms,
            context: String::new(),
        },
        Some(id),
    );
    if result.is_ok() {
        crate::foundation::catalog::companion_record_user_message(at_ms);
    }
    result
}

struct TurnBusyGuard;

impl TurnBusyGuard {
    fn enter() -> Self {
        crate::foundation::catalog::companion_set_turn_busy(true);
        Self
    }
}

impl Drop for TurnBusyGuard {
    fn drop(&mut self) {
        crate::foundation::catalog::companion_set_turn_busy(false);
    }
}

fn drive_main(app: &AppHandle, message: Message, target: Option<&str>) -> Result<Value, String> {
    let rt = runtime(app)?;
    let store = store(app)?;
    let Started {
        conversation,
        message,
        cancel,
        inbox,
    } = match claim_main(&rt.inner, &store, message, target)? {
        Claim::Steered(id) => return Ok(json!({"status": "steered", "conversationId": id})),
        Claim::Started(started) => *started,
    };
    let turn_busy = TurnBusyGuard::enter();
    // 已经认领了：这里出错也要跑这一轮（否则 `running` 一直占着，之后的话全成了没人收的插话）
    if target.is_none() {
        if let Err(e) = store.set_current(Some(&conversation.id)) {
            log::log(&format!("agent: set current failed: {e}"));
        }
    }
    let id = conversation.id.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        drive(app, conversation, message, cancel, inbox, turn_busy).await;
    });
    Ok(json!({"status": "started", "conversationId": id}))
}

/// [`claim_main`] 的结果。
enum Claim {
    /// 已经有一轮在跑：交给它当插话（那段对话的 id）。
    Steered(String),
    /// 认领了主会话（`running`）：拿着这段对话开始一轮。
    Started(Box<Started>),
}

struct Started {
    conversation: Conversation,
    message: Message,
    cancel: CancellationToken,
    inbox: Arc<Inbox>,
}

/// 认领主会话，**认领之后再读对话**。往对话末尾追加的（推送、复盘提示、自动化的结果、交回的后台结果，
/// [`append_locked`]）和这里用同一把锁，读、改、存都在锁里，而且那段对话在跑时不写；所以认领之前写进去的，
/// 认领之后再读一定读得到，这一轮存盘不会把它们盖掉（审查 2026-11-25：先读对话再认领，中间那一下写进去的
/// 卡片会被这一轮拿着旧对话存盘时盖掉）。
fn claim_main(
    inner: &Mutex<Inner>,
    store: &ConversationStore,
    message: Message,
    target: Option<&str>,
) -> Result<Claim, String> {
    if let Some(running) = &inner.lock().unwrap().running {
        return steer(running, message, target);
    }
    // 先选好是哪段（读盘不占锁）
    let picked = if let Some(id) = target {
        if store.current().as_deref() != Some(id) {
            return Err("当前对话已切换，请在当前对话里发送".into());
        }
        store
            .load(id)?
            .filter(|c| c.parent.is_none())
            .ok_or("找不到可以发送消息的这段对话")?
    } else {
        pick_conversation(store)?
    };
    claim_picked(inner, store, picked, message, target)
}

fn steer(running: &Running, message: Message, target: Option<&str>) -> Result<Claim, String> {
    if target.is_some_and(|id| id != running.conversation_id) {
        return Err("琴音正在另一段对话里回答，请等她说完".into());
    }
    running.inbox.steer(message);
    Ok(Claim::Steered(running.conversation_id.clone()))
}

/// 这句话进哪段对话：当前对话。子会话的记录只能看：玩家选着它发消息时开一段新对话（子会话由父会话驱动，ADR 022）；
/// 没有当前对话也开一段新的（第一次存盘时才写盘）。
fn pick_conversation(store: &ConversationStore) -> Result<Conversation, String> {
    Ok(match store.current() {
        Some(id) => store
            .load(&id)?
            .filter(|c| c.parent.is_none())
            .unwrap_or_else(|| store.create()),
        None => store.create(),
    })
}

/// 认领选好的那段（[`claim_main`] 的后一半）：已经有一轮在跑就插话；认领了再读一次对话。
fn claim_picked(
    inner: &Mutex<Inner>,
    store: &ConversationStore,
    picked: Conversation,
    message: Message,
    target: Option<&str>,
) -> Result<Claim, String> {
    let cancel = CancellationToken::default();
    let inbox = Arc::new(Inbox::default());
    {
        let mut inner = inner.lock().unwrap();
        if let Some(running) = &inner.running {
            return steer(running, message, target);
        }
        inner.running = Some(Running {
            conversation_id: picked.id.clone(),
            cancel: cancel.clone(),
            inbox: inbox.clone(),
            moved_tool: false,
        });
    }
    // 认领了：从这里起没人再往这段对话里写（见上），再读一次拿到最新的。新开的还没存过盘（读到 None），
    // 读不了时用刚才读到的。
    let conversation = match store.load(&picked.id) {
        Ok(Some(c)) => c,
        Ok(None) => picked,
        Err(e) => {
            log::log(&format!("agent: reload after claim failed: {e}"));
            picked
        }
    };
    Ok(Claim::Started(Box::new(Started {
        conversation,
        message,
        cancel,
        inbox,
    })))
}

/// 往对话末尾追加的结果。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Appended {
    /// 存进对话了。
    Saved,
    /// 那段对话在跑，没写。
    Busy,
    /// 那段对话没了（被删了）。
    Gone,
}

/// 这段对话（主会话，或后台的一件事）正在跑的那一轮。
fn running_in<'a>(inner: &'a Inner, id: &str) -> Option<&'a Running> {
    inner
        .running
        .as_ref()
        .filter(|r| r.conversation_id == id)
        .or_else(|| inner.children.get(id).and_then(|c| c.running.as_ref()))
}

/// 往对话末尾追加几条，不叫模型。和 [`claim_main`] 认领 `running` 同一把锁，读、改、存都在锁里：正要开始的一轮
/// 在认领之后才读对话，看得到这里写的；那段对话正在跑时不写（那一轮存盘时会把这里写的盖掉），返回
/// [`Appended::Busy`]。所有往对话里追加的都走这里（原则 15）；她正忙时怎么排只写在 `when_free.rs`。
pub(super) fn append_locked(
    inner: &Mutex<Inner>,
    store: &ConversationStore,
    id: &str,
    messages: &[Message],
) -> Result<Appended, String> {
    let inner = inner.lock().unwrap();
    if running_in(&inner, id).is_some() {
        return Ok(Appended::Busy);
    }
    let Some(mut conversation) = store.load(id)? else {
        return Ok(Appended::Gone);
    };
    conversation.messages.extend(messages.iter().cloned());
    store.save(&mut conversation)?;
    Ok(Appended::Saved)
}

/// 原地换掉对话里的一条推送（ADR 043 D5：同一个 key 再推一次，内容变了；找不到那一条就追加），不叫模型。规矩和
/// [`append_locked`] 一样：同一把锁；那段对话正在跑时不写（那一轮存盘时会盖掉），返回 [`Appended::Busy`]，调用方排着、
/// 这一轮结束再改（`when_free.rs`）。推送是 `Notice`，不发给模型，改它不动发给模型的前缀。
pub(super) fn replace_locked(
    inner: &Mutex<Inner>,
    store: &ConversationStore,
    id: &str,
    notice: &Message,
) -> Result<Appended, String> {
    let inner = inner.lock().unwrap();
    if running_in(&inner, id).is_some() {
        return Ok(Appended::Busy);
    }
    let Some(mut conversation) = store.load(id)? else {
        return Ok(Appended::Gone);
    };
    kotone_agent::card_record::apply_replace(&mut conversation.messages, notice);
    store.save(&mut conversation)?;
    Ok(Appended::Saved)
}

/// 把对话里的一条推送挪到最后（ADR 043 D5 修订：带提醒的更新）：拿掉原来那条和跟着它的那句，`moved`（推送那条 +
/// 最多一句）接在末尾（`kotone_agent::card_record::apply_move`，找不到原来那条也照样接上），不叫模型。规矩和
/// [`replace_locked`] 一样：同一把锁；那段对话正在跑时不写，返回 [`Appended::Busy`]，调用方排着（`when_free.rs`）。
pub(super) fn move_locked(
    inner: &Mutex<Inner>,
    store: &ConversationStore,
    id: &str,
    moved: &[Message],
) -> Result<Appended, String> {
    let inner = inner.lock().unwrap();
    if running_in(&inner, id).is_some() {
        return Ok(Appended::Busy);
    }
    let Some(mut conversation) = store.load(id)? else {
        return Ok(Appended::Gone);
    };
    kotone_agent::card_record::apply_move(&mut conversation.messages, moved);
    store.save(&mut conversation)?;
    Ok(Appended::Saved)
}

/// 那段对话正有模型在跑一轮：作为插话交给它，返回 true。没在跑，或者在跑的是转到后台的工具（没有模型读收件箱，
/// 插不进话）：false。
pub(super) fn steer_locked(inner: &Mutex<Inner>, id: &str, messages: &[Message]) -> bool {
    let inner = inner.lock().unwrap();
    let Some(running) = running_in(&inner, id).filter(|r| !r.moved_tool) else {
        return false;
    };
    for message in messages {
        running.inbox.steer(message.clone());
    }
    true
}

/// 一轮接一轮地跑，直到没有待处理的消息。
async fn drive(
    app: AppHandle,
    mut conversation: Conversation,
    first: Message,
    cancel: CancellationToken,
    inbox: Arc<Inbox>,
    turn_busy: TurnBusyGuard,
) {
    let mut turn_busy = Some(turn_busy);
    let mut next = Some(first);
    loop {
        while let Some(user) = next.take() {
            let entry = entry_for(&app, &conversation.id, &user);
            let report = is_report(&user);
            if !report && is_player_message(&user) {
                remember_entry(&app, &conversation.id, entry);
                // 后台还有没交回的结果（主会话一直没空、或者 Kotone 重启过）：放在玩家这句话前面一起交给模型。
                inject_pending_reports(&app, &mut conversation);
            }
            let start = conversation.messages.len();
            inbox.take_delivered();
            let owner = turn_owner(&conversation.id, &user);
            let channel_share = peek_channel_share(&app, &user);
            let mirror_device = channel_share.as_ref().and_then(|c| c.mirror_device.clone());
            let voice_turn = follows_up(&user);
            // 游戏内入口：回答边生成边念（ADR 029 §六）；用不了时为 None，答完整段念。
            let voice = if entry == Entry::Call {
                crate::companion::voice_reply::VoiceTurn::new_mirrored(
                    &app,
                    &conversation.id,
                    owner.clone(),
                    mirror_device.clone(),
                )
            } else {
                None
            };
            // 后台的结果交回时不接“我看看”（玩家没在等）；自动化交给她的也不接（她可以不说，ADR 050）。
            let filler = wants_filler(entry, &user)
                .then(|| progress_filler_mirrored(&app, &cancel, owner, mirror_device.clone()));
            let stop = turn_with_channel_share(
                &app,
                &mut conversation,
                user.clone(),
                entry,
                &cancel,
                &inbox,
                None,
                voice.as_ref(),
                channel_share.as_ref(),
            )
            .await;
            clear_channel_share(&app, &user);
            if let Some(filler) = filler {
                filler.cancel();
            }
            if let Some(voice) = &voice {
                voice.close();
            }
            // 聊天窗口发起的一轮里，玩家在游戏里插了话（热键、唤醒）：回答也要播出来，
            // 否则人在游戏里听不到。
            let delivered = inbox.take_delivered();
            for m in &delivered {
                clear_channel_share(&app, m);
            }
            let game_steered = delivered.iter().any(|m| entry_of(m) == Entry::Call);
            if entry == Entry::Call || game_steered {
                let follow = channel_share.is_none()
                    && (voice_turn || delivered.iter().any(follows_up))
                    && stop == StopReason::Completed;
                finish_voice_turn_mirrored(
                    &app,
                    &conversation.messages[start.min(conversation.messages.len())..],
                    &stop,
                    follow,
                    mirror_device,
                );
            }
            if stop == StopReason::Cancelled || cancel.is_cancelled() {
                inbox.clear();
                break;
            }
            next = inbox.next_follow_up();
        }
        // 在同一把锁下确认没有新消息再收尾（send 也在这把锁下插话），不会丢消息。
        let Ok(rt) = runtime(&app) else { return };
        let mut inner = rt.inner.lock().unwrap();
        if !cancel.is_cancelled() {
            if let Some(message) = inbox.next_follow_up() {
                drop(inner);
                next = Some(message);
                continue;
            }
        }
        if inner
            .running
            .as_ref()
            .is_some_and(|r| r.conversation_id == conversation.id)
        {
            inner.running = None;
        }
        drop(turn_busy.take());
        drop(inner);
        break;
    }
    emit(&app, &conversation.id, json!({"kind": "idle"}));
}

/// 把还没交回的后台结果记进对话（不单独调用模型，玩家这句话的这一轮一起看）。
fn inject_pending_reports(app: &AppHandle, conversation: &mut Conversation) {
    let reports = take_unreported(app, &conversation.id);
    if reports.is_empty() {
        return;
    }
    let message = report_message(&reports);
    conversation.messages.push(message.clone());
    if let Ok(store) = store(app) {
        if let Err(e) = store.save(conversation) {
            log::log(&format!("agent: save failed: {e}"));
        }
    }
    emit(
        app,
        &conversation.id,
        event_json(&AgentEvent::Appended { message }),
    );
}

/// 开始前就失败（没有连接、工具服务未就绪）：把用户的话和原因记进对话。
fn fail_early(
    app: &AppHandle,
    store: &ConversationStore,
    conversation: &mut Conversation,
    user: Message,
    message: String,
) -> StopReason {
    let stop = StopReason::Failed { message };
    for m in [
        user,
        Message::Notice {
            text: stop.notice().unwrap_or_default(),
            at_ms: now_ms(),
            compaction: None,
            usage: None,
            recap: None,
            card: None,
            push: None,
        },
    ] {
        conversation.messages.push(m.clone());
        emit(
            app,
            &conversation.id,
            event_json(&AgentEvent::Appended { message: m }),
        );
    }
    if let Err(e) = store.save(conversation) {
        log::log(&format!("agent: save failed: {e}"));
    }
    emit(
        app,
        &conversation.id,
        event_json(&AgentEvent::Finished { stop: stop.clone() }),
    );
    stop
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn turn(
    app: &AppHandle,
    conversation: &mut Conversation,
    user: Message,
    entry: Entry,
    cancel: &CancellationToken,
    inbox: &Arc<Inbox>,
    child: Option<&ChildSpec>,
    voice: Option<&Arc<crate::companion::voice_reply::VoiceTurn>>,
) -> StopReason {
    turn_with_channel_share(
        app,
        conversation,
        user,
        entry,
        cancel,
        inbox,
        child,
        voice,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn turn_with_channel_share(
    app: &AppHandle,
    conversation: &mut Conversation,
    user: Message,
    entry: Entry,
    cancel: &CancellationToken,
    inbox: &Arc<Inbox>,
    child: Option<&ChildSpec>,
    voice: Option<&Arc<crate::companion::voice_reply::VoiceTurn>>,
    channel_share: Option<&ChannelShareTurn>,
) -> StopReason {
    let Ok(store) = store(app) else {
        return StopReason::Failed {
            message: "对话存储不可用".into(),
        };
    };
    let settings = settings(app);
    let mut connection = match crate::companion::companion::connection_ready(app, &settings) {
        Ok(c) => c,
        Err(e) => return fail_early(app, &store, conversation, user, e),
    };
    // 后台可以换一个模型（OpenClaw `subagents.model`；空 = 和琴音同一个）。
    if child.is_some() && !settings.agent.subagents.model.trim().is_empty() {
        connection.model = settings.agent.subagents.model.trim().to_string();
    }
    let Some(service) = crate::exits::tool_service::service(app) else {
        return fail_early(
            app,
            &store,
            conversation,
            user,
            "工具服务尚未就绪，请稍后再试".into(),
        );
    };
    let unready = service.unready_tools();
    let automations = offered_automations(app, &settings.agent.hidden_automations);
    let catalog = her_catalog(
        &settings,
        crate::foundation::catalog::catalog(),
        &unready,
        &automations,
        &crate::plugins::plugins::offers(app),
    );
    // 主会话只拿马上出结果的一小套，后台几乎全给（ADR 029 第二期）；一段对话里清单不变。
    let offered: Vec<String> = catalog
        .entries()
        .iter()
        .filter(|e| match child {
            Some(_) => kotone_agent::catalog::subagent_offers(e),
            None => kotone_agent::catalog::main_offers(e),
        })
        .map(|e| e.name.clone())
        .collect();
    // “你能做什么”按真实能做的事回答（ADR 028）；只给和玩家对话的主会话。
    let capabilities = if child.is_none() {
        capability_overview(&catalog)
    } else {
        String::new()
    };
    let session = match runtime(app) {
        Ok(rt) => rt
            .inner
            .lock()
            .unwrap()
            .sessions
            .entry(conversation.id.clone())
            .or_default()
            .clone(),
        Err(_) => Arc::new(Session::default()),
    };
    let mut user = user;
    if entry == Entry::Call && child.is_none() {
        attach_speech_screen(app, &mut user).await;
    }
    let provider = connection.provider.clone();
    let model_id = connection.model.clone();
    let ws = workspace();
    // 玩家这一轮说的原话（只有它能交给后台，ADR 030 第 2 节）：玩家的话进对话时记下。
    let player: PlayerWords = Arc::default();
    // 最近一条进对话的用户消息是不是玩家的（标“玩家开的”用，ADR 062 第 2 期）：插进来的听到的话、后台交回的结果进来就不是了。
    let latest_from_player: LatestFromPlayer = Arc::default();
    // 这一轮从玩家这句话开始读到过外面的东西没有（交给后台时继承，ADR 030 第 3 节）。
    let turn_taint: TurnTaint = Arc::default();
    // 语音入口的主会话：交给后台（派活、慢的工具转走）这一步没说话时，Kotone 替她说“交给我”（一步最多一次）。
    let voice_main = entry == Entry::Call && child.is_none();
    // 初次见面引导回合：宿主自动将每阶段回复的首行自然口语经地基队列播报（跳过系统机械音、零额外 LLM 轮次）。
    let is_onboarding = entry == Entry::Chat
        && child.is_none()
        && matches!(&user, Message::User { source, .. } if source == "onboarding");
    let handoff: Arc<Mutex<kotone_agent::background::HandoffLine>> = Arc::default();
    let port = KotonePort::new(
        service,
        catalog,
        settings.agent.permissions.clone(),
        session,
        DesktopBuiltins {
            voice: voice_main,
            speech: voice.cloned(),
            app: app.clone(),
            session: format!("agent:{}", conversation.id),
            player: player.clone(),
            latest_from_player: latest_from_player.clone(),
            child: child.is_some(),
            turn_taint: turn_taint.clone(),
            handoff: voice_main.then(|| handoff.clone()),
            channel_share_mode: channel_share.map(|c| c.permission_mode),
            mirror_device: channel_share.and_then(|c| c.mirror_device.clone()),
        },
        DesktopAsker {
            app: app.clone(),
            conversation_id: conversation.id.clone(),
            entry,
            child: child.cloned(),
        },
    )
    .with_scope(if entry == Entry::Call && child.is_none() {
        Scope::Game
    } else {
        Scope::Full
    })
    .with_workspace(ws.clone())
    .with_tool_filter(offered);
    // 主会话里任何工具执行超过 3 秒没回来就转到后台（ADR 029 §一，MCP 方案第 1.5 期）；后台本来就在后台。
    let port = if child.is_none() {
        port.with_background(kotone_agent::background::WINDOW)
    } else {
        port
    };
    // 现在在玩的游戏（游戏库的状态），没有就是最近一次在玩的（ADR 069 第 4 期以前一直记着的“当前游戏配置”，审查 3）；都没有时
    // 附注里不写游戏、不附游戏记忆
    let profile = kotone_core::known_games::playing_or_last().unwrap_or_default();
    let profile_game = Some(profile.id.as_str()).filter(|id| !id.is_empty());
    let session_state = runtime(app).ok().and_then(|rt| {
        rt.inner
            .lock()
            .unwrap()
            .sessions
            .get(&conversation.id)
            .cloned()
    });
    let snapshot = match &session_state {
        Some(session) => session
            .snapshot
            .get_or_init(|| ws.snapshot(&settings.agent.identity.name, profile_game))
            .clone(),
        None => ws.snapshot(&settings.agent.identity.name, profile_game),
    };
    // 系统提示在这段对话第一次用时生成、之后不变（照 DeepSeek Harness，前缀缓存才命中）；
    // 每轮会变的（入口、当前游戏、时间）写进这条消息前面的附注。
    let system = {
        let make = || match child {
            Some(spec) => child_prompt(
                &snapshot.name,
                &spec.label,
                &snapshot.skills,
                settings.browser.enabled,
            ),
            None => system_prompt(&PromptContext {
                automations: &automations,
                workspace: Some(&snapshot),
                capabilities: &capabilities,
            }),
        };
        match &session_state {
            Some(session) => session.system.get_or_init(make).clone(),
            None => make(),
        }
    };
    if let Message::User { context, .. } = &mut user {
        if context.is_empty() {
            *context = match child {
                None => main_turn_context(
                    app,
                    &settings,
                    entry,
                    &profile,
                    &snapshot,
                    session_state.as_deref(),
                    &ws,
                ),
                Some(_) => child_turn_context(
                    &kotone_core::agent::now_label(),
                    profile.name.trim(),
                    &profile.id,
                ),
            };
        }
        if let Some(cs) = channel_share {
            let procs = if cs.processes.is_empty() {
                "开黑语音软件".to_string()
            } else {
                cs.processes.join("、")
            };
            let mode_note = match cs.permission_mode {
                kotone_core::assistant::ChannelSharePermissionMode::Full => {
                    "权限档位：全权模式（与玩家正常对话权限一致）。"
                }
                kotone_core::assistant::ChannelSharePermissionMode::ChatOnly => {
                    "权限档位：仅对话查询（安全档）——只允许只读信息查询与口头回复，禁止操作电脑、模拟游戏按键或发送聊天、修改设置。"
                }
            };
            context.push_str(&format!(
                "\n【语音来源】这句话来自开黑频道共享唤醒（监听程序：{procs}），是语音频道里的队友在向你提问；请尽量简短、自然地口头回答。{mode_note}"
            ));
        }
    }
    let mut model = AgentModel::for_connection(connection);
    // DeepSeek 官方最佳实践（ADR 026）：内容审核、思考强度、会话标题。
    let title_cell: Arc<Mutex<Option<String>>> = Arc::default();
    if let Some(deepseek) = model.deepseek() {
        deepseek.safety_check = settings.agent.safety_check;
        deepseek.reasoning_effort = effort_for(
            entry,
            child.is_some(),
            &settings.agent.game_effort,
            &settings.agent.chat_effort,
        );
        if child.is_none() && conversation.auto_title.is_none() {
            let cell = title_cell.clone();
            deepseek.title = Some(kotone_ai::agent::deepseek::TitleRequest::new(move |t| {
                *cell.lock().unwrap() = Some(t);
            }));
        }
    }
    let limits = match child {
        Some(_) => subagent_limits(settings.agent.compact_at_tokens),
        None if entry == Entry::Call => call_limits(settings.agent.compact_at_tokens, &user),
        None => AgentLimits {
            compact_at_tokens: settings.agent.compact_at_tokens,
            ..chat_limits()
        },
    };
    let conversation_id = conversation.id.clone();
    let shared = Mutex::new(conversation.clone());
    let tool_names: Mutex<HashMap<String, String>> = Mutex::default();
    // 这一轮算谁花的（ADR 067）：玩家的话是她自己，自动化 `ask()` 交给她的是那条自动化……插进来的话认得出就换成它的。
    let spender =
        Mutex::new(spender_of(&user).unwrap_or_else(kotone_core::catalog::Caller::companion));
    // 后台的费用记到派它出去的那段对话、那一轮（玩家在聊天里看得到这件事花了多少）。
    let record_usage = |kind, usage: &kotone_ai::agent::TokenUsage| match child {
        // 后台的事记给它现在的那一方（这一轮里读了同传的技能、调了同传的工具就改记同传，`subagents::note_tool_call`）
        Some(spec) => crate::foundation::usage::record_model_for(
            kind,
            &provider,
            &model_id,
            &super::subagents::child_spec(app, &conversation_id)
                .map_or_else(|| spec.owner.clone(), |now| now.owner),
            usage,
        ),
        None => crate::foundation::usage::record_model(
            kind,
            &provider,
            &model_id,
            &conversation_id,
            &spender.lock().unwrap().clone(),
            usage,
        ),
    };
    let on_event = |event: AgentEvent| {
        if voice_main
            && matches!(
                event,
                AgentEvent::MessageChunk { .. }
                    | AgentEvent::ThoughtChunk { .. }
                    | AgentEvent::ToolCallChunk { .. }
                    | AgentEvent::ToolCall { .. }
                    | AgentEvent::Appended {
                        message: Message::Assistant { .. }
                    }
            )
        {
            crate::foundation::voice_timing::first_token();
        }
        // 语音入口：只念 say 的字，模型一边写参数一边念（ADR 029 第六、八节）。
        if let Some(voice) = voice {
            match &event {
                AgentEvent::StepStarted { .. } => voice.on_step(),
                AgentEvent::ToolCallChunk {
                    index,
                    call_id,
                    name,
                    chunk,
                } => {
                    if voice.on_args(*index, call_id, name, chunk) {
                        // 开口了：这一轮不再接填充话
                        LAST_SAY_MS.store(now_ms(), std::sync::atomic::Ordering::SeqCst);
                    }
                }
                AgentEvent::ToolCall { call } => voice.on_call(&call.id),
                AgentEvent::Discarded { .. } => voice.on_discard(),
                _ => {}
            }
        }
        // 语音入口交给后台、这一步没说话：Kotone 替她说“交给我，好了告诉你”（不等模型）。慢的工具
        // 3 秒后转到后台时也看这一步（DesktopBuiltins::move_to_background）。
        let handoff_mirror = channel_share.and_then(|c| c.mirror_device.clone());
        if voice_main {
            if let AgentEvent::Appended {
                message: Message::Assistant { tool_calls, .. },
            } = &event
            {
                if handoff.lock().unwrap().on_step(tool_calls) {
                    say_handoff_mirrored(app, handoff_mirror.clone());
                }
            }
        }
        match &event {
            // 玩家的话（含插话）进了对话：这之后的读屏、搜索费用记到这一轮；记下原话（能交给后台）
            // 和他是怎么说的（后台的结果、确认照它开口或写字）。
            AgentEvent::Appended {
                message:
                    Message::User {
                        at_ms,
                        source,
                        text,
                        attachments,
                        ..
                    },
            } if child.is_none() => {
                let spent_by = {
                    let mut spender = spender.lock().unwrap();
                    if let Some(now) = spender_from(source, *at_ms) {
                        *spender = now;
                    }
                    spender.clone()
                };
                kotone_core::usage::set_turn(Some(kotone_core::usage::Owner::new(
                    conversation_id.clone(),
                    Some(*at_ms),
                    spent_by,
                )));
                // 玩家亲口的话；还有玩家刚点了 Kotone 自带插件的自动化、它 `ask()` 替玩家说的那句（第 4 步 6b，ADR 071“页面上的
                // 开始”，[`asked_for_player`]：同传首页的“开始”）——这一轮照玩家的话办（能交给后台、能标“玩家开的”），花的钱
                // 照旧记给那条自动化（上面）；从哪个入口说的照旧只认玩家亲口的
                let players = counts_as_players(source, *at_ms);
                note_latest(&latest_from_player, players);
                if players {
                    *player.lock().unwrap() = Some((text.clone(), *at_ms));
                }
                if kotone_agent::subagents::is_player_source(source) {
                    remember_entry(app, &conversation_id, entry_of_source(source));
                }
                if players {
                    // 玩家新说了一句：读没读过外面的东西从这里重新算（附带的截图、数据算外面的；
                    // Kotone 自己写的“开口时的前台窗口”说明不算，否则用嘴派的活每次都要先问）。
                    *turn_taint.lock().unwrap() = attachments
                        .iter()
                        .any(|a| !crate::companion::speech_screen::is_turn_note(a))
                        .then(|| "玩家这句话附带了截图或数据".to_string());
                }
            }
            // ADR 030：读到了外面的东西（不可信的工具结果）。主会话记在这一轮（交给后台时继承），
            // 后台记在它自己的登记里。执行工具的结果不按“不可信”算，看 kotone-exec 给的 taints。
            AgentEvent::Appended {
                message:
                    Message::Tool {
                        name,
                        untrusted: true,
                        ..
                    },
            } if !kotone_agent::exec::is_exec_tool(name) => {
                let why = format!("读了 {name} 的结果（屏幕、聊天、网页这类别人写的内容）");
                match child {
                    None => {
                        turn_taint.lock().unwrap().get_or_insert(why);
                    }
                    Some(spec) => mark_subagent_taint(app, spec, &why),
                }
            }
            // 后台收到的别人说的话（同传听到的一句）或附带的数据。
            AgentEvent::Appended {
                message:
                    Message::User {
                        source,
                        attachments,
                        ..
                    },
            } if child.is_some() && (source == "heard" || !attachments.is_empty()) => {
                if let Some(spec) = child {
                    mark_subagent_taint(app, spec, "收到了别人说的话或附带的数据");
                }
            }
            // 后台每调用一次模型，卡片上的“第 n 步”加一。
            AgentEvent::StepStarted { .. } => {
                if let Some(spec) = child {
                    update_subagent(app, &spec.parent, &spec.name, |a| a.steps += 1);
                }
            }
            _ => {}
        }
        match &event {
            AgentEvent::Appended { message } => {
                let mut c = shared.lock().unwrap();
                c.messages.push(message.clone());
                if let Some(title) = title_cell.lock().unwrap().take() {
                    log::log(&format!("agent: conversation {conversation_id} titled"));
                    c.auto_title = Some(title);
                }
                if let Err(e) = store.save(&mut c) {
                    log::log(&format!("agent: save failed: {e}"));
                }
                if let Message::Assistant {
                    text,
                    tool_calls,
                    usage,
                    ..
                } = message
                {
                    if let Some(usage) = usage {
                        record_usage(kotone_core::usage::UsageKind::Chat, usage);
                    }
                    if is_onboarding
                        && (tool_calls.is_empty()
                            || tool_calls
                                .iter()
                                .any(|c| c.name == kotone_agent::catalog::TOOL_ASK_USER))
                    {
                        if let Some(spoken) = onboarding_spoken_line(text) {
                            if crate::foundation::output::voice::engine(app)
                                != kotone_core::assistant::TtsEngine::System
                            {
                                let greet_app = app.clone();
                                let greet_cancel = cancel.clone();
                                tauri::async_runtime::spawn(async move {
                                    if greet_cancel.is_cancelled() {
                                        return;
                                    }
                                    let _ = crate::foundation::output::deliver::deliver(
                                        &greet_app,
                                        spoken,
                                        vec![kotone_core::output::DeliveryKind::Voice],
                                        crate::foundation::output::deliver::By::Others {
                                            caller: kotone_core::catalog::Caller::Kotone,
                                            source: "Kotone".into(),
                                            urgency: kotone_core::output::DEFAULT_URGENCY,
                                            expires: Some(std::time::Duration::from_secs(12)),
                                            fallback: false,
                                            key: Some("onboarding:voice".into()),
                                        },
                                    )
                                    .await;
                                });
                            }
                        }
                    }
                }
            }
            AgentEvent::Compacted { index, message } => {
                let mut c = shared.lock().unwrap();
                let at = (*index).min(c.messages.len());
                c.messages.insert(at, message.clone());
                if let Err(e) = store.save(&mut c) {
                    log::log(&format!("agent: save failed: {e}"));
                }
                if let Message::Notice {
                    usage: Some(usage), ..
                } = message
                {
                    record_usage(kotone_core::usage::UsageKind::Compaction, usage);
                }
                log::log(&format!(
                    "agent: compacted conversation {conversation_id} at {at}"
                ));
            }
            AgentEvent::Discarded { usage } => {
                log::log("agent: empty reply discarded, asking again");
                if let Some(usage) = usage {
                    record_usage(kotone_core::usage::UsageKind::Chat, usage);
                }
            }
            AgentEvent::StepStarted { .. } if entry == Entry::Call => {
                crate::bubble::thinking(app, "在想…");
            }
            AgentEvent::ToolCall { call } => {
                tool_names
                    .lock()
                    .unwrap()
                    .insert(call.id.clone(), call.name.clone());
                if child.is_some() {
                    super::subagents::note_tool_call(
                        app,
                        &conversation_id,
                        &call.name,
                        &call.arguments,
                    );
                }
                let narrated = [
                    kotone_agent::catalog::TOOL_SAY,
                    kotone_agent::catalog::TOOL_ASK,
                ];
                if entry == Entry::Call && !narrated.contains(&call.name.as_str()) {
                    crate::bubble::thinking(app, crate::bubble::tool_label(&call.name));
                }
            }
            AgentEvent::ToolCallUpdate {
                call_id,
                status: ToolStatus::Completed,
                content: Some(content),
            } => {
                let name = tool_names.lock().unwrap().get(call_id).cloned();
                if name.is_some_and(|n| n == "automation.run" || n.starts_with(SAVED_PREFIX)) {
                    remember_run(app, content, &conversation_id);
                }
            }
            _ => {}
        }
        // 工具参数的片段只给念 say 用，不发给界面。
        if !matches!(event, AgentEvent::ToolCallChunk { .. }) {
            emit(app, &conversation_id, event_json(&event));
        }
    };
    let mut history = conversation.messages.clone();
    let stop = run_turn(
        &model,
        &port,
        &mut history,
        Turn {
            system: &system,
            user,
            limits: &limits,
            cancel,
            inbox: Some(inbox),
        },
        &on_event,
    )
    .await;
    if child.is_none() {
        kotone_core::usage::set_turn(None);
    }
    *conversation = shared.into_inner().unwrap();
    stop
}

/// 呼叫 / 快捷指令 / 工具入口（`assistant.submit`）交给她。立即返回，结果在后台播出。
pub fn submit_from_assistant(
    app: &AppHandle,
    text: String,
    source: &str,
) -> Result<String, String> {
    let result = send(
        app,
        Outgoing {
            text,
            source: source.to_string(),
            attachments: Vec::new(),
        },
    )?;
    Ok(match result["status"].as_str() {
        Some("steered") => "正在处理，已把这句话交给她".into(),
        Some("answered") => "已回答".into(),
        _ => "已交给她".into(),
    })
}

/// 频道共享唤醒收到的队友语音交给她（按 `ChannelShareTurn` 记下权限档位与镜像设备）。
pub(crate) fn submit_channel_share_from_assistant(
    app: &AppHandle,
    text: String,
    processes: Vec<String>,
    permission_mode: kotone_core::assistant::ChannelSharePermissionMode,
    mirror_device: Option<String>,
) -> Result<String, String> {
    let result = send_with_channel_share(
        app,
        Outgoing {
            text,
            source: "wake-voice".to_string(),
            attachments: Vec::new(),
        },
        Some(ChannelShareTurn {
            processes,
            permission_mode,
            mirror_device,
        }),
    )?;
    Ok(match result["status"].as_str() {
        Some("steered") => "正在处理，已把频道队友这句话交给她".into(),
        _ => "已交给她".into(),
    })
}

fn peek_channel_share(app: &AppHandle, user: &Message) -> Option<ChannelShareTurn> {
    let Message::User { at_ms, .. } = user else {
        return None;
    };
    runtime(app)
        .ok()
        .and_then(|rt| rt.inner.lock().unwrap().channel_shares.get(at_ms).cloned())
}

fn clear_channel_share(app: &AppHandle, user: &Message) {
    let Message::User { at_ms, .. } = user else {
        return;
    };
    if let Ok(rt) = runtime(app) {
        rt.inner.lock().unwrap().channel_shares.remove(at_ms);
    }
}

/// 玩家亲口说的一句不进对话（回答她的提问、语音确认、“停下”）：识别费用照旧记到正在跑的那一轮（那段对话、那一轮），但算
/// 伙伴的（ADR 067）——那一轮可能是自动化 `ask()`、外部 Agent 交给她的，玩家开口说的话不算它们花的。
fn players_words_owner() -> Option<kotone_core::usage::Owner> {
    players_words(kotone_core::usage::current_turn())
}

fn players_words(turn: Option<kotone_core::usage::Owner>) -> Option<kotone_core::usage::Owner> {
    turn.map(|t| kotone_core::usage::Owner {
        source: kotone_core::catalog::Caller::companion(),
        ..t
    })
}

/// `automation.run` / `saved.*` 的结果里有执行记录 id：记下它属于哪段对话。
fn remember_run(app: &AppHandle, content: &str, conversation_id: &str) {
    let Some(id) = serde_json::from_str::<Value>(content)
        .ok()
        .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_string))
    else {
        return;
    };
    if let Ok(rt) = runtime(app) {
        let mut inner = rt.inner.lock().unwrap();
        if inner.run_owners.len() >= MAX_RUN_OWNERS {
            inner.run_owners.clear();
        }
        inner.run_owners.insert(id, conversation_id.to_string());
    }
}

/// 调度器的结束回调：由对话发起的执行，把结果放回那段对话。
pub fn on_run_finished(app: &AppHandle, run: &Run) {
    let Ok(rt) = runtime(app) else { return };
    let Some(conversation_id) = rt.inner.lock().unwrap().run_owners.remove(&run.id) else {
        return;
    };
    let status = match run.status {
        RunStatus::Finished => "已完成",
        RunStatus::Failed => "失败",
        RunStatus::Cancelled => "已停止",
        RunStatus::Missed => "错过了",
        RunStatus::Pending | RunStatus::Running => return,
    };
    let message = Message::User {
        text: format!(
            "（系统消息，不是玩家说的话：自动化「{}」{status}。执行记录见附件；需要的话告诉玩家结果。）",
            run.title()
        ),
        attachments: vec![Attachment::Data {
            label: "执行记录".into(),
            text: crate::automation::run_json(run, false).to_string(),
        }],
        source: "automation".into(),
        at_ms: now_ms(),
        context: String::new(),
    };
    // 主会话或后台的那件事还有模型在跑：作为插话交给它。没在跑：只记进对话，不自动调用模型（不花钱）；玩家下次说话时
    // 模型能看到。插不进话（转到后台的工具在跑）、她正忙：排着，空了再记（when_free.rs，不丢）。
    match post(app, &conversation_id, &[message], IfBusy::Steer) {
        Ok(Posted::Gone) => log::log(&format!(
            "agent: 自动化 {} 的结果没交回：对话 {conversation_id} 没了",
            run.id
        )),
        Ok(_) => {}
        Err(e) => log::log(&format!("agent: run result not saved: {e}")),
    }
}

// ---------- 内置动作与询问 ----------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::agent::test_util::*;

    fn open_store() -> (tempfile::TempDir, ConversationStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConversationStore::open(dir.path()).unwrap();
        (dir, store)
    }

    /// 一段已有一问一答的当前对话。
    fn current(store: &ConversationStore) -> String {
        let mut c = store.create();
        c.messages = vec![user("chat"), assistant("在呢", &[])];
        store.save(&mut c).unwrap();
        store.set_current(Some(&c.id)).unwrap();
        c.id
    }

    fn card() -> Vec<Message> {
        vec![
            pushed("开局战绩"),
            Message::User {
                text: "（系统消息，不是玩家说的话：……）".into(),
                attachments: Vec::new(),
                source: kotone_agent::card_record::SOURCE.into(),
                at_ms: 1,
                context: String::new(),
            },
        ]
    }

    /// 一条推送（卡片），卡片名是 `title`（原地更新时换它）。
    fn pushed(title: &str) -> Message {
        Message::Notice {
            text: format!("英雄联盟 推送：{title}"),
            at_ms: 1,
            compaction: None,
            usage: None,
            recap: None,
            card: None,
            push: Some(
                json!({"plugin": "lol", "trigger": "opening", "key": "opening:42",
                "card": {"title": title, "ui": {"uri": "ui://kotone/lol/match"}, "structuredContent": {}}}),
            ),
        }
    }

    fn has_card(messages: &[Message]) -> bool {
        kotone_agent::card_record::find(messages, "lol:opening:42").is_some()
    }

    #[test]
    fn targeted_input_does_not_send_to_another_conversation() {
        let (_dir, store) = open_store();
        let id = current(&store);
        let mut other = store.create();
        store.save(&mut other).unwrap();
        let inner = Mutex::new(Inner::default());

        assert!(claim_main(&inner, &store, Message::user("过期草稿"), Some(&other.id)).is_err());
        let Claim::Started(started) =
            claim_main(&inner, &store, Message::user("在吗"), Some(&id)).unwrap()
        else {
            panic!("当前对话应该开始一轮")
        };
        assert!(claim_main(&inner, &store, Message::user("不该插话"), Some(&other.id)).is_err());
        assert!(started.inbox.next_follow_up().is_none());
        assert!(matches!(
            claim_main(&inner, &store, Message::user("补充"), Some(&id)).unwrap(),
            Claim::Steered(steered) if steered == id
        ));
    }

    /// 审查 2026-11-25 的交错：玩家的话进来、主会话选好了对话（读了盘）还没认领，推送正好在这一下记进对话。
    /// 认领之后再读，这一轮拿到的是带卡片的对话；这一轮存盘（照 `turn` 的 on_event）以后卡片和那句话都还在。
    #[test]
    fn a_card_saved_between_picking_and_claiming_survives_the_turn() {
        let (_dir, store) = open_store();
        let id = current(&store);
        let inner = Mutex::new(Inner::default());

        let picked = pick_conversation(&store).unwrap();
        assert_eq!(picked.id, id);
        assert!(!has_card(&picked.messages));
        // 这时候还没人认领：推送记进去了
        assert_eq!(
            append_locked(&inner, &store, &id, &card()).unwrap(),
            Appended::Saved
        );
        let Claim::Started(started) =
            claim_picked(&inner, &store, picked, Message::user("对面谁最菜"), None).unwrap()
        else {
            panic!("没在跑，应该开始一轮")
        };
        let mut conversation = started.conversation;
        assert!(
            has_card(&conversation.messages),
            "认领之后再读，拿到带卡片的"
        );
        // 这一轮：玩家的话和回答进对话、存盘
        conversation.messages.push(Message::user("对面谁最菜"));
        conversation.messages.push(assistant("寒冰", &[]));
        store.save(&mut conversation).unwrap();
        let saved = store.load(&id).unwrap().unwrap();
        assert!(has_card(&saved.messages), "存盘没盖掉卡片");
        assert!(saved.messages.iter().any(
            |m| matches!(m, Message::User { source, .. } if source == kotone_agent::card_record::SOURCE)
        ));
        assert_eq!(saved.messages.len(), 6);
    }

    /// 认领之后（她在这一轮里）：等的不写（压着，等这一轮结束）、插话的交给这一轮，文件一个字不动；
    /// 这一轮结束（`running` 清掉）以后再记，接在她的回答后面。另一段对话照常能写，没了的对话报 Gone。
    #[test]
    fn while_a_turn_runs_its_conversation_is_not_written() {
        let (_dir, store) = open_store();
        let id = current(&store);
        let inner = Mutex::new(Inner::default());
        let Claim::Started(started) =
            claim_main(&inner, &store, Message::user("在吗"), None).unwrap()
        else {
            panic!()
        };
        let Started {
            mut conversation,
            inbox,
            ..
        } = *started;
        assert_eq!(conversation.id, id);
        let before = store.load(&id).unwrap().unwrap().messages.len();
        assert_eq!(
            append_locked(&inner, &store, &id, &card()).unwrap(),
            Appended::Busy
        );
        let report = vec![Message::user("<agent-report>")];
        assert!(steer_locked(&inner, &id, &report));
        assert!(
            matches!(inbox.next_follow_up(), Some(Message::User { text, .. }) if text == "<agent-report>"),
            "交回的结果作为插话给这一轮"
        );
        assert_eq!(store.load(&id).unwrap().unwrap().messages.len(), before);
        // 再来一句：插话，不另开一轮
        assert!(matches!(
            claim_main(&inner, &store, Message::user("还有"), None).unwrap(),
            Claim::Steered(steered) if steered == id
        ));
        // 别的对话不受影响
        let mut other = store.create();
        store.save(&mut other).unwrap();
        assert_eq!(
            append_locked(&inner, &store, &other.id, &card()).unwrap(),
            Appended::Saved
        );
        assert_eq!(
            append_locked(&inner, &store, "c-gone", &card()).unwrap(),
            Appended::Gone
        );
        // 这一轮存盘、结束
        conversation.messages.push(assistant("在", &[]));
        store.save(&mut conversation).unwrap();
        inner.lock().unwrap().running = None;
        assert!(!steer_locked(&inner, &id, &report), "没在跑：插不进话");
        assert_eq!(
            append_locked(&inner, &store, &id, &card()).unwrap(),
            Appended::Saved
        );
        let saved = store.load(&id).unwrap().unwrap().messages;
        assert!(matches!(&saved[saved.len() - 3], Message::Assistant { text, .. } if text == "在"));
        assert!(has_card(&saved[saved.len() - 2..]));
    }

    /// ADR 043 D5：原地更新一条推送也守同一条规矩——那段对话在跑时不写（Busy，调用方排着）；不在跑时换掉那一条，
    /// 位置不动、不多一条；那一条不在了就追加；对话没了报 Gone。
    #[test]
    fn a_push_is_replaced_in_place_only_while_its_conversation_is_idle() {
        let (_dir, store) = open_store();
        let id = current(&store);
        let inner = Mutex::new(Inner::default());
        assert_eq!(
            append_locked(&inner, &store, &id, &card()).unwrap(),
            Appended::Saved
        );
        let Claim::Started(started) =
            claim_main(&inner, &store, Message::user("在吗"), None).unwrap()
        else {
            panic!()
        };
        let mut conversation = started.conversation;
        let position = conversation
            .messages
            .iter()
            .position(|m| kotone_agent::card_record::card_id(m).is_some())
            .unwrap();
        assert_eq!(
            replace_locked(&inner, &store, &id, &pushed("开局战绩（更新）")).unwrap(),
            Appended::Busy,
            "在跑：不写"
        );
        // 这一轮存盘、结束
        conversation.messages.push(Message::user("在吗"));
        conversation.messages.push(assistant("在", &[]));
        store.save(&mut conversation).unwrap();
        inner.lock().unwrap().running = None;
        let length = store.load(&id).unwrap().unwrap().messages.len();
        assert_eq!(
            replace_locked(&inner, &store, &id, &pushed("开局战绩（更新）")).unwrap(),
            Appended::Saved
        );
        let saved = store.load(&id).unwrap().unwrap().messages;
        assert_eq!(saved.len(), length, "不多一条");
        assert_eq!(saved[position], pushed("开局战绩（更新）"), "位置不动");
        assert!(matches!(saved.last(), Some(Message::Assistant { text, .. }) if text == "在"));
        assert_eq!(
            replace_locked(&inner, &store, "c-gone", &pushed("x")).unwrap(),
            Appended::Gone
        );
    }

    /// 后台的一件事在跑时它那段对话也不写；转到后台的工具没有模型读收件箱，插不进话（算在忙）。
    #[test]
    fn running_background_conversations_are_not_written_either() {
        let (_dir, store) = open_store();
        let mut child = store.create();
        child.parent = Some("c-main".into());
        store.save(&mut child).unwrap();
        let inner = Mutex::new(Inner::default());
        let running = |moved_tool| Child {
            spec: ChildSpec {
                parent: "c-main".into(),
                name: "x".into(),
                label: "x".into(),
                owner: kotone_core::usage::Owner::background("c-main", None),
            },
            running: Some(Running {
                conversation_id: child.id.clone(),
                cancel: CancellationToken::default(),
                inbox: Arc::default(),
                moved_tool,
            }),
            waiters: HashMap::new(),
            ask: None,
            carried: Vec::new(),
        };
        let message = [Message::user("自动化跑完了")];
        inner
            .lock()
            .unwrap()
            .children
            .insert(child.id.clone(), running(false));
        assert!(steer_locked(&inner, &child.id, &message));
        assert_eq!(
            append_locked(&inner, &store, &child.id, &message).unwrap(),
            Appended::Busy
        );
        inner
            .lock()
            .unwrap()
            .children
            .insert(child.id.clone(), running(true));
        assert!(!steer_locked(&inner, &child.id, &message));
        assert_eq!(
            append_locked(&inner, &store, &child.id, &message).unwrap(),
            Appended::Busy
        );
        assert!(store.load(&child.id).unwrap().unwrap().messages.is_empty());
    }

    /// ADR 067：玩家在别人（自动化 `ask()`、外部 Agent）交给她的那一轮里开口说“停下”、回答、确认：识别费用还记在那一轮上，
    /// 但算伙伴的，不算那一方的。
    #[test]
    fn the_players_own_words_are_hers_even_in_someone_elses_turn() {
        use kotone_core::catalog::caller::{Author, Caller};
        let asked = kotone_core::usage::Owner::new(
            "c-main",
            Some(42),
            Caller::automation("a-1", Author::Player),
        );
        let owner = players_words(Some(asked)).unwrap();
        assert_eq!(
            (owner.conversation.as_str(), owner.turn),
            ("c-main", Some(42))
        );
        assert_eq!(owner.source, Caller::companion());
        assert_eq!(players_words(None), None);
    }

    #[test]
    fn onboarding_spoken_line_extracts_clean_first_banter_line() {
        let reply = "## 把脉\n喂喂能听到吗？哇，**9800X3D** 配 `4070 SUPER` 带 60Hz 屏，显卡委屈坏了！\n\n- 鼠标加速还开着";
        assert_eq!(
            onboarding_spoken_line(reply).as_deref(),
            Some("喂喂能听到吗？哇，9800X3D 配 4070 SUPER 带 60Hz 屏，显卡委屈坏了！")
        );
        let long = "第一句特别短。第二句也很短！第三句继续说很多很多很多很多很多很多很多很多很多很多很多很多很多很多很多很多很多字。";
        assert_eq!(
            onboarding_spoken_line(long).as_deref(),
            Some("第一句特别短。第二句也很短！")
        );
        assert_eq!(onboarding_spoken_line("- 只有列表\n- 没有口语"), None);
    }
}

/// 从初次见面引导回复的正文里摘取第一句适合念出来的自然口语（跳过 Markdown 标题/列表/代码块，
/// 清理行内格式符，并在句末截断到 72 字以内），供宿主呈现层经地基说话队列异步播报。
fn onboarding_spoken_line(text: &str) -> Option<String> {
    let mut in_fence = false;
    let first = text.lines().find_map(|raw| {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            return None;
        }
        if in_fence || trimmed.is_empty() {
            return None;
        }
        if trimmed.starts_with('#')
            || trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed.starts_with("> ")
            || trimmed.starts_with('|')
        {
            return None;
        }
        let cleaned = trimmed
            .replace("**", "")
            .replace("__", "")
            .replace("~~", "")
            .replace('`', "");
        let cleaned = cleaned.trim().trim_end_matches([':', '：']).trim();
        if cleaned.chars().count() < 4 {
            return None;
        }
        Some(cleaned.to_string())
    })?;
    const MAX_CHARS: usize = 72;
    let chars: Vec<char> = first.chars().collect();
    if chars.len() <= MAX_CHARS {
        return Some(first);
    }
    let slice = &chars[..MAX_CHARS];
    if let Some(pos) = slice
        .iter()
        .rposition(|&c| matches!(c, '。' | '！' | '？' | '!' | '?' | '～' | '~'))
    {
        if pos >= 8 {
            return Some(slice[..=pos].iter().collect());
        }
    }
    Some(slice.iter().collect())
}
