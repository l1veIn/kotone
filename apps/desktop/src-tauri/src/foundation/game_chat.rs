//! 发到游戏（ADR 041）在桌面端的那一面。入口本身（排队、等修饰键、按前台挑配置、频道、逐行发）在
//! `kotone_core::output::game_chat`；这里只做桌面端的事：
//!
//! - 全进程只有一份的入口和那一把输入锁（`SharedState.game_chat`，`lib.rs` 建，语音输入经编排器用同一份）；
//! - 本体工具 `game_chat.send`（她：发起方 `agent:<对话 id>`；外部 Agent：`tool-service`）从这里进入口
//!   （旧工具 `companion.type` 和旧陪玩流程的“帮忙打字”以前也走这里，ADR 053 退掉了）；
//! - 在阻塞线程里跑入口，看门狗只防系统调用被安全软件挂住；
//! - 不写执行记录：替玩家发的字不是自动化，她发了什么在那段聊天里看（2026-11-27 玩家，ADR 014 §3 的修订）；
//! - 插件的发法（ADR 041 D3：英雄联盟客户端，选英雄、房间里走客户端的聊天接口，不按键）照插件标准 0.2 登记的窗口方法
//!   （清单 `[[methods]]` 带 `windows`）走插件桥的入口回调（ADR 065，`plugins::host::methods`）。以前老插件表清单里的
//!   `[[send_to_game]]` 包成入口的发法（`providers` / `PluginChat`），第 4 步 8d-2b 英雄联盟搬上插件桥时删了；入口那一头
//!   （kotone-core 的 `ChatProvider`、`GameChat::with_providers`、旧清单的 `send_to_game`）8d-3 删了（ADR 068）。
//!
//! 工具服务调用时带它自己的期限（减一点余量）进来：入口保证期限前返回真实结果——排不上就一个键都不按，
//! 下一行来不及就不开始——不会出现“报超时、其实字发出去了”，外部 Agent 也就不会因此重发（ADR 041 实施记录）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kotone_core::computer::input::Inject;
use kotone_core::inject::{CancelToken, FocusBackend, InjectError, Injector, TargetWindow};
use kotone_core::input_lock::{
    InputBusy, InputHolder, InputLock, InputUse, LockError, INPUT_LOCK_WAIT,
};
#[cfg(test)]
use kotone_core::output::game_chat::SendRoute;
use kotone_core::output::game_chat::{
    estimate_line, strict_front, wait_modifiers_with, ChatFailure, ChatOutcome, ChatRequest,
    ChatTarget, Clock, GameChat, KeyPorts, KeysMethod, RealClock, SendToGame, DEFAULT_DEADLINE,
    LINE_INTERVAL,
};
use kotone_core::process_log::EventData;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::SharedState;

/// 工具服务的期限里留给“把结果送回去”的余量。
const SERVICE_MARGIN: Duration = Duration::from_millis(300);
/// 截止时间之后阻塞线程还没回来，再等这么久就不等了（只有系统调用被挂住时才会走到）。
const WATCHDOG_GRACE: Duration = Duration::from_secs(2);
/// 转发到语音输入插件时轮询取消标记的间隔。
const FORWARD_CANCEL_POLL: Duration = Duration::from_millis(50);

/// 阶段 3B：薄转发壳调用的语音输入插件工具名。
const VOICE_INPUT_SEND: &str = "voice-input.send";
const VOICE_INPUT_CHANNEL_NEXT: &str = "voice-input.channel.next";
const VOICE_INPUT_CHANNEL_CURRENT: &str = "voice-input.channel.current";

/// 语音输入插件未开启时的可读错误。
pub const VOICE_INPUT_DISABLED: &str = "语音输入插件未开启，无法发送游戏聊天";
/// 语音输入插件未开启时切频道的可读错误。
pub const VOICE_INPUT_CHANNEL_DISABLED: &str = "语音输入插件未开启，无法切换频道";

/// 宿主那一份入口。
pub fn entry(app: &AppHandle) -> Arc<GameChat> {
    app.state::<SharedState>().game_chat.clone()
}

fn voice_input_enabled(app: &AppHandle) -> bool {
    app.state::<SharedState>()
        .settings
        .read()
        .unwrap()
        .plugin_enabled(kotone_plugin_voice_input::ID, true)
}

/// 切换频道（地基的 `game_chat.channel_next`，阶段 3B）：薄转发到 `voice-input.channel.next`。
pub async fn channel_next(
    app: &AppHandle,
    _caller: &kotone_core::catalog::Caller,
) -> Result<Value, String> {
    if !voice_input_enabled(app) {
        return Err(VOICE_INPUT_CHANNEL_DISABLED.into());
    }
    let result = crate::plugins::plugins::call(
        app,
        VOICE_INPUT_CHANNEL_NEXT,
        &json!({}),
        kotone_core::catalog::Caller::Kotone,
    )
    .await
    .map_err(|err| {
        if err.contains(kotone_plugin::host::NOT_RUNNING) {
            format!("语音输入插件未运行，无法切换频道（{err}）")
        } else {
            err
        }
    })?;
    if result.content.get("status").and_then(Value::as_str) == Some("disabled") {
        return Err(VOICE_INPUT_CHANNEL_DISABLED.into());
    }
    Ok(result.structured_content.unwrap_or(result.content))
}

/// 切换频道要调的那个插件工具和参数（`{game}`，[`GameChat::channel_next_target`]；3C 清理前保留兼容）。
#[allow(dead_code)]
pub fn channel_next_call(
    entry: &GameChat,
    caller: &kotone_core::catalog::Caller,
) -> Result<(String, Value), String> {
    let (game, _name, tool) = entry.channel_next_target(caller)?;
    Ok((tool, json!({ "game": game })))
}

/// 程序里 `chat()`、插件经桥 `kotone/game_chat.send` 交回的回执（ADR 070 第 2 期，3C 清理前保留兼容）。
#[allow(dead_code)]
pub fn chat_receipt(outcome: &ChatOutcome, window: Option<usize>) -> Value {
    let mut value = json!({
        "ok": outcome.sent && outcome.stopped.is_none(),
        "game": { "id": outcome.game, "name": outcome.game_name },
        "channel": { "id": outcome.channel, "name": outcome.channel_name },
        "route": outcome.route.as_str(),
        "lines": outcome.lines.len(),
        "sentLines": outcome.sent_lines,
    });
    if let Some(window) = window {
        value["window"] = json!(window as u64);
    }
    if let Some(stopped) = &outcome.stopped {
        value["reason"] = json!(format!(
            "发了 {} 行，后面 {} 行没发：{stopped}",
            outcome.sent_lines,
            outcome.lines.len() - outcome.sent_lines
        ));
    }
    value
}

/// 阶段 3B 薄转发核心：保持入口权限/记录/看门狗/取消/发送音效不变，实际执行转发给 `voice-input.send`。
async fn forward_send(
    app: &AppHandle,
    from: &str,
    caller: &kotone_core::catalog::Caller,
    args: Value,
    send: bool,
    deadline: Option<Instant>,
    cancel: &CancelToken,
) -> Result<Value, String> {
    if !voice_input_enabled(app) {
        return Err(VOICE_INPUT_DISABLED.into());
    }
    if cancel.is_cancelled() {
        return Err(ChatFailure::Cancelled.to_string());
    }
    let _sending = Sending::start(cancel);
    let wait = deadline
        .map(|d| d.saturating_duration_since(Instant::now()))
        .unwrap_or(DEFAULT_DEADLINE)
        + WATCHDOG_GRACE;
    let call_fut = crate::plugins::plugins::call(
        app,
        VOICE_INPUT_SEND,
        &args,
        kotone_core::catalog::Caller::Kotone,
    );
    let cancelled = async {
        while !cancel.is_cancelled() {
            tokio::time::sleep(FORWARD_CANCEL_POLL).await;
        }
    };
    let result = tokio::select! {
        biased;
        _ = cancelled => return Err(ChatFailure::Cancelled.to_string()),
        timed = tokio::time::timeout(wait, call_fut) => match timed {
            Ok(Ok(res)) => res,
            Ok(Err(err)) => {
                if err.contains(kotone_plugin::host::NOT_RUNNING) {
                    return Err(format!("语音输入插件未运行，无法发送游戏聊天（{err}）"));
                }
                return Err(err);
            }
            Err(_) => {
                cancel.cancel();
                return Err(
                    "打字没有按时结束：模拟输入可能被安全软件或游戏拦住了，聊天框里可能已经有一部分字，请先看一眼"
                        .into(),
                );
            }
        },
    };
    if result.content.get("status").and_then(Value::as_str) == Some("disabled") {
        return Err(VOICE_INPUT_DISABLED.into());
    }
    let receipt = result.structured_content.unwrap_or(result.content);
    let ok = receipt["ok"].as_bool().unwrap_or(false);
    let sent_lines = receipt["sentLines"].as_u64().unwrap_or(0) as usize;
    let total_lines = receipt["lines"].as_u64().unwrap_or(0) as usize;
    if send && sent_lines > 0 {
        crate::foundation::bus::play_send_sound(app);
    }
    kotone_core::log::log(&format!(
        "game_chat: {from} {} route={} game={} channel={} lines={sent_lines}/{total_lines} ok={ok}",
        caller.label(),
        receipt["route"].as_str().unwrap_or("keys"),
        receipt["game"]["id"].as_str().unwrap_or("*"),
        receipt["channel"]["id"].as_str().unwrap_or("default"),
    ));
    Ok(receipt)
}

/// 自动化 Lua `chat()` 的薄转发入口（阶段 3B）：转发到 `voice-input.send`，回执全成功返回 `Ok(receipt)`，否则返回 `Err(reason)`。
pub async fn forward_automation_chat(
    app: &AppHandle,
    caller: &kotone_core::catalog::Caller,
    text: &str,
    channel: Option<&str>,
    window: Option<u64>,
    players_voice: bool,
    cancel: &CancelToken,
) -> Result<Value, String> {
    let resolved_channel = match channel.map(str::trim).filter(|c| !c.is_empty()) {
        // 兼容旧自动化脚本残留的 "chosen"：从 voice-input.channel.current 解析实际频道 id
        Some("chosen") => {
            if voice_input_enabled(app) {
                crate::plugins::plugins::call(
                    app,
                    VOICE_INPUT_CHANNEL_CURRENT,
                    &json!({}),
                    kotone_core::catalog::Caller::Kotone,
                )
                .await
                .ok()
                .and_then(|res| {
                    let body = res.structured_content.unwrap_or(res.content);
                    body["channel"].as_str().map(str::to_string)
                })
            } else {
                None
            }
        }
        Some(other) => Some(other.to_string()),
        None => None,
    };

    let mut args = json!({
        "text": text,
        "send": true,
        "asPlayer": players_voice,
    });
    if let Some(ch) = resolved_channel {
        args["channel"] = json!(ch);
    }
    if let Some(w) = window {
        args["window"] = json!(w);
    }

    let receipt = forward_send(app, "automation", caller, args, true, None, cancel).await?;
    if receipt["ok"].as_bool() == Some(true) {
        Ok(receipt)
    } else {
        Err(receipt["reason"]
            .as_str()
            .unwrap_or("发送游戏聊天失败")
            .to_string())
    }
}

/// 将 `voice-input.send` 回执转换为 `game_chat.send` 兼容返回格式（保留 `typed`/`sent`/`profile`/`receipt` 等字段）。
fn forwarded_result_json(receipt: &Value, text: &str, send: bool) -> Result<Value, String> {
    let ok = receipt["ok"].as_bool().unwrap_or(false);
    let sent_lines = receipt["sentLines"].as_u64().unwrap_or(0) as usize;
    let total_lines = receipt["lines"].as_u64().unwrap_or(0) as usize;
    if !ok && sent_lines == 0 {
        return Err(receipt["reason"]
            .as_str()
            .unwrap_or("发送游戏聊天失败")
            .to_string());
    }
    let game_id = receipt["game"]["id"].as_str().unwrap_or("*");
    let game_name = receipt["game"]["name"].as_str().unwrap_or(game_id);
    let channel_id = receipt["channel"]["id"].as_str().unwrap_or("default");
    let channel_name = receipt["channel"]["name"].as_str().unwrap_or(channel_id);
    let route = receipt["route"].as_str().unwrap_or("keys");
    let typed = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let receipt_text = if !send {
        format!(
            "已打进聊天框，未按发送键（{sent_lines}/{total_lines} 行）；只证明本机按键已执行，不证明服务器已收到"
        )
    } else {
        format!(
            "已按发送键发到{channel_name}（{sent_lines}/{total_lines} 行）；只证明本机按键已执行，不证明服务器已收到"
        )
    };
    let mut out = json!({
        "typed": typed,
        "sent": send && ok,
        "profile": game_id,
        "receipt": receipt_text,
        "route": route,
        "game": game_id,
        "gameName": game_name,
        "channel": channel_id,
        "channelName": channel_name,
        "lines": total_lines,
        "sentLines": sent_lines,
    });
    if let Some(w) = receipt.get("window").and_then(Value::as_u64) {
        out["window"] = json!(w);
    }
    if !ok {
        if let Some(reason) = receipt.get("reason").and_then(Value::as_str) {
            out["stopped"] = json!({ "reason": reason });
        }
    }
    Ok(out)
}

/// “重发”不知道发回哪个窗口、在玩的游戏也找不到窗口时的说法（卡片上照它写）。
pub const NO_WINDOW_TO_RESEND: &str =
    "不知道发回哪个窗口（游戏没开着，或者找不到它的窗口）：先打开游戏、切回游戏再点“重发”";

/// 在玩的那个游戏（[`GameChat::playing`]）的窗口：它的进程的、看得见的顶层窗口；没有在玩的、找不到窗口是 None。
fn playing_window(app: &AppHandle) -> Option<u64> {
    use kotone_core::tools::WindowObserver as _;
    let game = entry(app).playing()?;
    let own = std::process::id();
    kotone_platform_windows::window_tools::WindowsWindowObserver
        .list_windows()
        .ok()?
        .into_iter()
        .filter(|w| w.identity.pid != own && w.visible && !w.cloaked)
        .find(|w| w.process_name.as_deref().is_some_and(|p| game.matches(p)))
        .map(|w| w.identity.handle)
}

/// 插件经桥发到游戏聊天（`kotone/game_chat.send`，阶段 3B 薄转发到 `voice-input.send`）。
/// 只发回 `window` 那个窗口，没给时发回在玩的那个游戏的窗口（[`playing_window`]）；两个都没有不发（[`NO_WINDOW_TO_RESEND`]）。
pub async fn plugin_send(
    app: &AppHandle,
    plugin: &str,
    params: kotone_plugin::bridge::GameChatSendParams,
    cancel: kotone_plugin::host::CancellationToken,
) -> Value {
    let Some(window) = params.window.or_else(|| playing_window(app)) else {
        return json!({ "ok": false, "reason": NO_WINDOW_TO_RESEND });
    };
    let mut args = json!({
        "text": params.text.trim(),
        "send": true,
        "window": window,
        "asPlayer": false,
    });
    if let Some(ch) = params.channel.filter(|c| !c.is_empty()) {
        args["channel"] = json!(ch);
    }
    let stop = CancelToken::default();
    let stop_relay = stop.clone();
    let watcher = tokio::spawn(async move {
        cancel.cancelled().await;
        stop_relay.cancel();
    });
    let caller = kotone_core::catalog::Caller::plugin(plugin);
    let result = forward_send(
        app,
        &format!("plugin:{plugin}"),
        &caller,
        args,
        true,
        None,
        &stop,
    )
    .await;
    watcher.abort();
    match result {
        Ok(receipt) => receipt,
        Err(reason) => json!({ "ok": false, "reason": reason, "window": window }),
    }
}

/// [`plugin_send`] 要交给入口的那一次（3C 清理前保留兼容）。
#[allow(dead_code)]
pub fn plugin_request(
    plugin: &str,
    params: kotone_plugin::bridge::GameChatSendParams,
    playing: impl FnOnce() -> Option<u64>,
) -> Result<(ChatRequest, u64), Value> {
    let mut request = ChatRequest::new(
        params.text.trim(),
        kotone_core::catalog::Caller::Plugin {
            id: plugin.to_string(),
        },
    );
    request.channel = params
        .channel
        .filter(|c| !c.is_empty())
        .map(|id| kotone_core::output::game_chat::ChannelPick { id, for_game: None });
    let Some(window) = params.window.or_else(playing) else {
        return Err(json!({ "ok": false, "reason": NO_WINDOW_TO_RESEND }));
    };
    request.restore = Some(kotone_core::output::game_chat::RestoreFocus {
        window: kotone_core::inject::TargetWindow(window as usize),
        settle: Duration::from_millis(120),
    });
    request.strict_target = true;
    Ok((request, window))
}

/// 纯净 OS 原语 `kotone/input.send_chat` 的同步内核（不含任何游戏名、方法表、频道表，可单测）：
/// 校验参数 → 拿同一把输入锁 → 等修饰键 → 按需切回目标窗口并做 `strict_front` 校验 → 逐行在 `SendWindow` 挡键下走
/// `inject::send_sequence`（空 `open_key` / `send_key` 直接打到当前光标）。
#[allow(clippy::too_many_arguments)]
pub fn send_chat_sequence_with(
    plugin: &str,
    params: kotone_plugin::bridge::SendChatSequenceParams,
    lock: &Arc<InputLock>,
    focus: &dyn FocusBackend,
    inject: Arc<dyn Inject>,
    ports: Arc<dyn KeyPorts>,
    clock: &dyn Clock,
    cancel: CancelToken,
    note: &dyn Fn(&str, EventData),
) -> kotone_plugin::bridge::SendChatSequenceResult {
    use kotone_plugin::bridge::{send_chat_sequence_problem, SendChatSequenceResult};

    if let Some(problem) = send_chat_sequence_problem(&params) {
        return SendChatSequenceResult {
            ok: false,
            sent_lines: 0,
            window: params.restore_window,
            reason: Some(problem),
        };
    }

    let started = clock.now();
    let deadline = started
        + params
            .deadline_ms
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_DEADLINE);

    let wire = ChatTarget {
        open_chat_key: params.open_key.trim().to_string(),
        send_key: params.send_key.trim().to_string(),
        pre_open_delay_ms: params.pre_open_ms,
        pre_paste_delay_ms: params.pre_paste_ms,
        pre_send_delay_ms: params.pre_send_ms,
        prefer_clipboard_paste: params.prefer_clipboard_paste,
        ..ChatTarget::default()
    };

    let lock_wait = deadline
        .saturating_duration_since(clock.now())
        .min(INPUT_LOCK_WAIT);
    let queued = Instant::now();
    let guard = match lock.acquire(
        InputHolder::new(
            kotone_core::catalog::Caller::plugin(plugin),
            InputUse::Chat {
                lines: params.lines.len(),
            },
        ),
        queued + lock_wait,
        &|| cancel.is_cancelled(),
    ) {
        Ok(guard) => guard,
        Err(err) => {
            let failure = match err {
                LockError::Busy(busy) => ChatFailure::Busy(busy),
                LockError::Cancelled => ChatFailure::Cancelled,
                LockError::Revoked(reason) => ChatFailure::Revoked(reason),
                LockError::ProgramRunning => ChatFailure::Busy(InputBusy {
                    holder: None,
                    waited_ms: 0,
                }),
            };
            return SendChatSequenceResult {
                ok: false,
                sent_lines: 0,
                window: params.restore_window,
                reason: Some(failure.to_string()),
            };
        }
    };

    if let Err(failure) = wait_modifiers_with(focus, clock, &cancel, deadline, Duration::ZERO, note)
    {
        return SendChatSequenceResult {
            ok: false,
            sent_lines: 0,
            window: params.restore_window,
            reason: Some(failure.to_string()),
        };
    }

    let mut restored = None;
    if let Some(hwnd) = params.restore_window {
        let target = TargetWindow(hwnd as usize);
        let back = focus.restore(target);
        if back {
            clock.sleep(Duration::from_millis(120));
        }
        restored = Some((target, back));
    }

    let fg = focus.foreground_info();
    let window = fg
        .as_ref()
        .map(|f| f.window.0 as u64)
        .or(params.restore_window);
    if params.strict_target {
        if let Err(failure) = strict_front(fg.as_ref(), restored) {
            return SendChatSequenceResult {
                ok: false,
                sent_lines: 0,
                window,
                reason: Some(failure.to_string()),
            };
        }
    }

    let fg_window = fg.map(|f| f.window);
    let method = KeysMethod::new(inject, ports);
    let mut sent_lines = 0usize;
    let mut stopped: Option<ChatFailure> = None;

    for (i, line) in params.lines.iter().enumerate() {
        let estimate = estimate_line(&wire, line);
        let result = (|| {
            if cancel.is_cancelled() {
                return Err(ChatFailure::Cancelled);
            }
            if let Some(reason) = guard.revoked() {
                return Err(ChatFailure::Revoked(reason));
            }
            if i > 0 {
                wait_modifiers_with(focus, clock, &cancel, deadline, estimate, note)?;
                if fg_window.is_some() && focus.foreground_window() != fg_window {
                    return Err(ChatFailure::ForegroundChanged);
                }
            }
            if clock.now() + estimate > deadline {
                return Err(ChatFailure::TimeUp);
            }
            guard
                .lease()
                .run(|| method.send_line(line, &wire, cancel.clone()))
                .map_err(ChatFailure::Revoked)?
                .map_err(ChatFailure::Inject)?;
            Ok(())
        })();
        match result {
            Ok(()) => sent_lines += 1,
            Err(failure) => {
                stopped = Some(failure);
                break;
            }
        }
        if i + 1 < params.lines.len() {
            clock.sleep(LINE_INTERVAL);
        }
    }

    let ok = stopped.is_none() && sent_lines == params.lines.len();
    let reason = stopped.map(|failure| {
        if sent_lines > 0 {
            format!(
                "发了 {sent_lines} 行，后面 {} 行没发：{failure}",
                params.lines.len() - sent_lines
            )
        } else {
            failure.to_string()
        }
    });
    SendChatSequenceResult {
        ok,
        sent_lines,
        window,
        reason,
    }
}

/// 插件经桥调纯净 OS 原语 `kotone/input.send_chat`（只给内置插件、只在副作用有 `input` 的工具调用里）：
/// 在阻塞线程执行 [`send_chat_sequence_with`]，挂接 [`Sending`] 取消与看门狗，不查游戏名、方法表、频道表。
pub async fn plugin_send_sequence(
    app: &AppHandle,
    plugin: &str,
    params: kotone_plugin::bridge::SendChatSequenceParams,
    cancel: kotone_plugin::host::CancellationToken,
) -> kotone_plugin::bridge::SendChatSequenceResult {
    use kotone_plugin::bridge::SendChatSequenceResult;

    let stop = CancelToken::default();
    let stop_relay = stop.clone();
    let watcher = tokio::spawn(async move {
        cancel.cancelled().await;
        stop_relay.cancel();
    });
    let _sending = Sending::start(&stop);
    let lock = input_lock(app);
    let deadline_duration = params
        .deadline_ms
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_DEADLINE);
    let window_hint = params.restore_window;
    let plugin_name = plugin.to_string();
    let stop_for_task = stop.clone();

    let task = tauri::async_runtime::spawn_blocking(move || {
        send_chat_sequence_with(
            &plugin_name,
            params,
            &lock,
            &kotone_platform_windows::inject::WinFocusBackend,
            Arc::new(crate::foundation::computer::session::WindowsInject),
            Arc::new(kotone_platform_windows::inject::WindowsKeyPorts::new()),
            &RealClock,
            stop_for_task,
            &|activity, data| kotone_core::process_log::record_activity(activity, data),
        )
    });
    let wait = deadline_duration + WATCHDOG_GRACE;
    let result = match tokio::time::timeout(wait, task).await {
        Ok(Ok(res)) => res,
        Ok(Err(_)) => SendChatSequenceResult {
            ok: false,
            sent_lines: 0,
            window: window_hint,
            reason: Some("打字线程异常".into()),
        },
        Err(_) => {
            stop.cancel();
            SendChatSequenceResult {
                ok: false,
                sent_lines: 0,
                window: window_hint,
                reason: Some(
                    "打字没有按时结束：模拟输入可能被安全软件或游戏拦住了，聊天框里可能已经有一部分字，请先看一眼"
                        .into(),
                ),
            }
        }
    };
    watcher.abort();
    kotone_core::log::log(&format!(
        "input.send_chat: plugin:{plugin} ok={} sent_lines={} reason={:?}",
        result.ok, result.sent_lines, result.reason
    ));
    result
}

/// 宿主那一把输入锁（`game.act`、按键程序用）。
pub fn input_lock(app: &AppHandle) -> Arc<InputLock> {
    entry(app).lock().clone()
}

/// 工具服务的期限 → 入口的截止时间（留出送回结果的余量）。
pub fn service_deadline(deadline: Instant) -> Instant {
    deadline
        .checked_sub(SERVICE_MARGIN)
        .unwrap_or(deadline)
        .max(Instant::now())
}

/// 在阻塞线程里经入口发（3C 清理前保留兼容）。
#[allow(dead_code)]
pub async fn send(app: &AppHandle, request: ChatRequest) -> Result<ChatOutcome, ChatFailure> {
    let entry = entry(app);
    let deadline = request
        .deadline
        .unwrap_or_else(|| Instant::now() + DEFAULT_DEADLINE);
    let cancel = request.cancel.clone();
    let task = tauri::async_runtime::spawn_blocking(move || entry.send(request));
    let wait = deadline.saturating_duration_since(Instant::now()) + WATCHDOG_GRACE;
    match tokio::time::timeout(wait, task).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(ChatFailure::Inject(InjectError::new("打字线程异常"))),
        Err(_) => {
            cancel.cancel();
            Err(ChatFailure::Inject(InjectError::new(
                "打字没有按时结束：模拟输入可能被安全软件或游戏拦住了，聊天框里可能已经有一部分字，请先看一眼",
            )))
        }
    }
}

/// 回执：按键的只证明本机按键已执行（ADR 041 D6，3C 清理前保留给单测）。
#[cfg(test)]
fn receipt(outcome: &ChatOutcome, send: bool) -> String {
    let (n, total) = (outcome.sent_lines, outcome.lines.len());
    match (outcome.route, send) {
        (SendRoute::Method, _) => format!(
            "已经交给{}插件的方法发到{}（{n}/{total} 行）；只证明插件说做完了，不证明服务器已收到",
            outcome.plugin.as_deref().unwrap_or(""),
            outcome.channel_name
        ),
        (_, false) => {
            format!("已打进聊天框，未按发送键（{n}/{total} 行）；只证明本机按键已执行，不证明服务器已收到")
        }
        (SendRoute::Console, true) => format!(
            "已经由控制台发到{}（{n}/{total} 行）；只证明本机按键已执行，不证明服务器已收到",
            outcome.channel_name
        ),
        (SendRoute::Keys, true) => format!(
            "已按发送键发到{}（{n}/{total} 行）；只证明本机按键已执行，不证明服务器已收到",
            outcome.channel_name
        ),
    }
}

/// 本体用 ToolSpec 登记的工具（[`kotone_agent::body`]，ADR 039 D2）在桌面端的实现：她
/// （`BuiltinHost::body_tool`）和外部 Agent（工具服务、MCP，`foundation::catalog::invoke_until`）都走这里。
/// `caller` 是发起方（她：`agent:<对话 id>`；工具服务：`tool-service`；只写进日志）；`deadline` 是工具服务的期限。
pub async fn body_tool(
    app: &AppHandle,
    tool: &str,
    arguments: &Value,
    caller: &str,
    who: kotone_core::catalog::Caller,
    deadline: Option<Instant>,
) -> Result<kotone_core::catalog::tool::ToolResult, String> {
    match tool {
        kotone_agent::body::TOOL_GAME_CHAT => {
            let auto_send = app
                .state::<SharedState>()
                .settings
                .read()
                .unwrap()
                .assistant
                .companion
                .auto_send;
            let mut request = kotone_agent::body::chat_request(arguments, auto_send, who)?;
            request.deadline = deadline.map(service_deadline);
            send_to_game_chat(app, caller, request)
                .await
                .map(kotone_core::catalog::tool::ToolResult::content)
        }
        _ => Err(format!("本体没有 {tool} 这个工具")),
    }
}

/// 正在经 [`send_to_game_chat`] 发的（她、外部 Agent、热键、插件的一键喊话）的取消：“停下”一起停掉还没发的几行
/// （ADR 041 第 3 期，[`stop_sends`]）。语音输入（玩家自己说的话）、自动化各有自己的取消，不在这里。
fn sending() -> &'static Mutex<Vec<(u64, CancelToken)>> {
    static SENDING: OnceLock<Mutex<Vec<(u64, CancelToken)>>> = OnceLock::new();
    SENDING.get_or_init(Default::default)
}

/// 发完（不管成没成）从 [`sending`] 里拿掉。
struct Sending(u64);

impl Sending {
    fn start(cancel: &CancelToken) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        sending().lock().unwrap().push((id, cancel.clone()));
        Self(id)
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        sending().lock().unwrap().retain(|(id, _)| *id != self.0);
    }
}

/// “停下”（[`super::stop::stop_everything`]）：正在发的几行停在下一行之前（已经按下去的不撤回，也不补发）。返回停了几个。
pub fn stop_sends() -> usize {
    let list = sending().lock().unwrap();
    for (_, cancel) in list.iter() {
        cancel.cancel();
    }
    list.len()
}

/// 经薄转发壳发到游戏聊天（`game_chat.send`，阶段 3B 转发给 `voice-input.send`）。没发出去返回原因；
/// “停下”能停掉还没发的行（[`stop_sends`]）。`session` 是发起方，只写进日志。
pub async fn send_to_game_chat(
    app: &AppHandle,
    session: &str,
    request: ChatRequest,
) -> Result<Value, String> {
    let mut args = json!({
        "text": request.text,
        "send": request.send,
        "asPlayer": request.players_voice,
    });
    if let Some(ch) = request
        .channel
        .as_ref()
        .map(|c| c.id.as_str())
        .filter(|c| !c.is_empty())
    {
        args["channel"] = json!(ch);
    }
    if let Some(restore) = &request.restore {
        args["window"] = json!(restore.window.0 as u64);
    }
    if let Some(deadline) = request.deadline {
        let ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        args["deadlineMs"] = json!(ms.max(1));
    }
    let receipt = forward_send(
        app,
        session,
        &request.caller,
        args,
        request.send,
        request.deadline,
        &request.cancel,
    )
    .await?;
    forwarded_result_json(&receipt, &request.text, request.send)
}

/// 给她 / 外部 Agent 的结果（3C 清理前保留给 `record.rs` 和单测）。
#[cfg(test)]
fn result_json(outcome: &ChatOutcome, send: bool) -> Value {
    let mut value = outcome.to_json();
    value["typed"] = json!(outcome.lines.join("\n"));
    value["sent"] = json!(send && outcome.sent);
    value["profile"] = json!(outcome.game);
    value["receipt"] = json!(receipt(outcome, send));
    value
}

#[cfg(test)]
mod record;

#[cfg(test)]
mod tests {
    use super::*;

    /// “停下”停掉正在经入口发的（ADR 041 第 3 期）：发着的取消掉，发完的不在名单里。
    #[test]
    fn stop_cancels_the_sends_in_flight() {
        let first = CancelToken::default();
        let second = CancelToken::default();
        let a = Sending::start(&first);
        {
            let _b = Sending::start(&second);
        }
        assert!(stop_sends() >= 1);
        assert!(first.is_cancelled(), "还在发的停下");
        assert!(!second.is_cancelled(), "发完了的不碰");
        drop(a);
        assert!(!sending()
            .lock()
            .unwrap()
            .iter()
            .any(|(_, c)| c.is_cancelled()));
    }

    fn outcome(lines: &[&str], sent_lines: usize) -> ChatOutcome {
        ChatOutcome {
            route: SendRoute::Keys,
            plugin: None,
            game: "lol".into(),
            game_name: "League of Legends".into(),
            channel: "team".into(),
            channel_name: "队伍".into(),
            channel_fell_back: false,
            lines: lines.iter().map(|l| l.to_string()).collect(),
            sent_lines,
            sent: sent_lines == lines.len(),
            stopped: (sent_lines < lines.len()).then_some(ChatFailure::ForegroundChanged),
            waited_ms: 0,
        }
    }

    /// 以前的结果字段（`typed`、`sent`、`profile`、`receipt`）一个不少，入口的字段是加上去的（单向门）。
    #[test]
    fn the_result_keeps_the_old_fields_and_adds_the_new_ones() {
        let v = result_json(&outcome(&["我去下路"], 1), true);
        assert_eq!(v["typed"], "我去下路");
        assert_eq!(v["sent"], true);
        assert_eq!(v["profile"], "lol");
        assert_eq!(
            v["receipt"],
            "已按发送键发到队伍（1/1 行）；只证明本机按键已执行，不证明服务器已收到"
        );
        assert!(v.get("plugin").is_none());
        assert_eq!(
            (v["route"].as_str(), v["channel"].as_str()),
            (Some("keys"), Some("team"))
        );
        assert_eq!(
            (v["lines"].as_u64(), v["sentLines"].as_u64()),
            (Some(1), Some(1))
        );
        // 只打进聊天框：sent 照旧是 false（没按发送键）
        let v = result_json(&outcome(&["先别发"], 1), false);
        assert_eq!(v["sent"], false);
        assert!(v["receipt"].as_str().unwrap().starts_with("已打进聊天框"));
        // 多行发了一半：sent 是 false，stopped 说哪几行没发
        let v = result_json(&outcome(&["一", "二"], 1), true);
        assert_eq!(v["typed"], "一\n二");
        assert_eq!(v["sent"], false);
        assert_eq!(v["stopped"]["code"], "foregroundChanged");
    }

    /// 内置插件登记的发法：窗口不重复、不能是游戏自己的进程。选人阶段客户端发聊天已移除，当前没有内置插件声明客户端窗口方法。
    #[test]
    fn plugins_register_their_own_windows_and_never_a_game_window() {
        let games: Vec<String> = kotone_plugin_game_library::library::builtin_games()
            .into_iter()
            .flat_map(|g| g.process_names)
            .collect();
        let mut seen: Vec<String> = Vec::new();
        for builtin in crate::plugins::host::builtin::BUILTINS {
            let m = kotone_plugin::Manifest::from_toml(builtin.manifest).unwrap();
            for method in m.methods.iter().filter(|m| !m.windows.is_empty()) {
                for game in &method.games {
                    assert!(m.all_games().contains(game), "{} {game}", m.id);
                }
                for window in &method.windows {
                    let w = window.to_ascii_lowercase();
                    assert!(!seen.contains(&w), "{window} 登记了两次");
                    assert!(
                        !games.iter().any(|g| g.eq_ignore_ascii_case(window)),
                        "{} 登记了游戏本身的窗口 {window}",
                        m.id
                    );
                    seen.push(w);
                }
            }
        }
        assert!(seen.is_empty(), "{seen:?}");
    }

    #[test]
    fn the_service_deadline_keeps_a_margin_and_never_lies_in_the_past() {
        let now = Instant::now();
        let later = now + Duration::from_secs(5);
        assert_eq!(service_deadline(later), later - SERVICE_MARGIN);
        assert!(service_deadline(now) >= now);
    }

    // ------------------------------------------------------------ 纯净 OS 原语 `input.send_chat` 单测

    #[derive(Default)]
    struct MockInject(Mutex<Vec<kotone_core::computer::input::Input>>);
    impl Inject for MockInject {
        fn send(&self, input: &kotone_core::computer::input::Input) -> Result<(), InjectError> {
            self.0.lock().unwrap().push(input.clone());
            Ok(())
        }
        fn key_known(&self, _keys: &str) -> bool {
            true
        }
    }

    #[derive(Default)]
    struct MockPorts {
        send_windows: Mutex<usize>,
        sleeps: Mutex<Vec<u64>>,
        clip_writes: Mutex<Vec<String>>,
    }
    struct MockClip;
    impl kotone_core::inject::ClipboardTransaction for MockClip {
        fn restore(&mut self) -> Result<(), InjectError> {
            Ok(())
        }
    }
    impl KeyPorts for MockPorts {
        fn clipboard(
            &self,
            text: &str,
        ) -> Result<Box<dyn kotone_core::inject::ClipboardTransaction + '_>, InjectError> {
            self.clip_writes.lock().unwrap().push(text.to_string());
            Ok(Box::new(MockClip))
        }
        fn send_window(&self) -> Box<dyn std::any::Any> {
            *self.send_windows.lock().unwrap() += 1;
            Box::new(())
        }
        fn console_route(
            &self,
            _profile: &ChatTarget,
        ) -> Result<Box<dyn kotone_core::output::game_chat::ConsoleLine + '_>, &'static str>
        {
            Err("no console")
        }
        fn sleep_ms(&self, ms: u64) {
            self.sleeps.lock().unwrap().push(ms);
        }
    }

    struct MockFocus {
        fg: Mutex<Option<kotone_core::inject::ForegroundInfo>>,
        restore_ok: bool,
        restored: Mutex<Vec<TargetWindow>>,
    }
    impl MockFocus {
        fn with(window: usize, process: &str, own: bool) -> Self {
            Self {
                fg: Mutex::new(Some(kotone_core::inject::ForegroundInfo {
                    window: TargetWindow(window),
                    process: Some(process.into()),
                    own_process: own,
                })),
                restore_ok: true,
                restored: Mutex::new(Vec::new()),
            }
        }
    }
    impl FocusBackend for MockFocus {
        fn foreground_window(&self) -> Option<TargetWindow> {
            self.fg.lock().unwrap().as_ref().map(|f| f.window)
        }
        fn restore(&self, target: TargetWindow) -> bool {
            self.restored.lock().unwrap().push(target);
            self.restore_ok
        }
        fn foreground_info(&self) -> Option<kotone_core::inject::ForegroundInfo> {
            self.fg.lock().unwrap().clone()
        }
    }

    struct InstantClock(Mutex<Instant>);
    impl InstantClock {
        fn new() -> Self {
            Self(Mutex::new(Instant::now()))
        }
    }
    impl Clock for InstantClock {
        fn now(&self) -> Instant {
            *self.0.lock().unwrap()
        }
        fn sleep(&self, duration: Duration) {
            *self.0.lock().unwrap() += duration;
        }
    }

    #[test]
    fn send_chat_sequence_types_cursor_only_when_open_and_send_keys_are_empty() {
        use kotone_core::computer::input::Input;
        use kotone_plugin::bridge::SendChatSequenceParams;

        let lock = InputLock::new();
        let focus = MockFocus::with(77, "notepad.exe", false);
        let inject = Arc::new(MockInject::default());
        let ports = Arc::new(MockPorts::default());
        let clock = InstantClock::new();

        // Unicode 纯光标输入：不按任何键，只打字
        let res = send_chat_sequence_with(
            "voice-input",
            SendChatSequenceParams {
                lines: vec!["直接上屏".into()],
                open_key: String::new(),
                send_key: String::new(),
                pre_open_ms: 20,
                pre_paste_ms: 0,
                pre_send_ms: 50,
                prefer_clipboard_paste: false,
                restore_window: None,
                strict_target: false,
                deadline_ms: Some(5000),
            },
            &lock,
            &focus,
            inject.clone(),
            ports.clone(),
            &clock,
            CancelToken::default(),
            &|_, _| {},
        );
        assert!(res.ok, "{res:?}");
        assert_eq!(res.sent_lines, 1);
        assert_eq!(res.window, Some(77));
        assert_eq!(res.reason, None);
        assert_eq!(
            *inject.0.lock().unwrap(),
            vec![Input::Type {
                text: "直接上屏".into()
            }],
            "open_key 和 send_key 为空时不按任何键"
        );
        assert_eq!(*ports.send_windows.lock().unwrap(), 1, "每行开一次挡键窗口");
        assert!(
            ports.sleeps.lock().unwrap().is_empty(),
            "不按开/发键不额外等待"
        );

        // 剪贴板粘贴纯光标输入：只写剪贴板 + Ctrl+V，不按开框/发送键
        inject.0.lock().unwrap().clear();
        let res = send_chat_sequence_with(
            "voice-input",
            SendChatSequenceParams {
                lines: vec!["剪贴板文字".into()],
                open_key: String::new(),
                send_key: String::new(),
                pre_open_ms: 0,
                pre_paste_ms: 15,
                pre_send_ms: 0,
                prefer_clipboard_paste: true,
                restore_window: None,
                strict_target: false,
                deadline_ms: Some(5000),
            },
            &lock,
            &focus,
            inject.clone(),
            ports.clone(),
            &clock,
            CancelToken::default(),
            &|_, _| {},
        );
        assert!(res.ok, "{res:?}");
        assert_eq!(*ports.clip_writes.lock().unwrap(), vec!["剪贴板文字"]);
        assert_eq!(
            *inject.0.lock().unwrap(),
            vec![Input::KeyPress {
                keys: "Ctrl+V".into()
            }]
        );
    }

    #[test]
    fn send_chat_sequence_handles_keys_strict_target_and_cancel() {
        use kotone_core::computer::input::Input;
        use kotone_plugin::bridge::SendChatSequenceParams;

        let lock = InputLock::new();
        let inject = Arc::new(MockInject::default());
        let ports = Arc::new(MockPorts::default());
        let clock = InstantClock::new();

        // 正常多行按键 + restore_window + strict_target
        let focus = MockFocus::with(42, "app.exe", false);
        let res = send_chat_sequence_with(
            "voice-input",
            SendChatSequenceParams {
                lines: vec!["第一行".into(), "第二行".into()],
                open_key: "Enter".into(),
                send_key: "Enter".into(),
                pre_open_ms: 10,
                pre_paste_ms: 0,
                pre_send_ms: 10,
                prefer_clipboard_paste: false,
                restore_window: Some(42),
                strict_target: true,
                deadline_ms: Some(5000),
            },
            &lock,
            &focus,
            inject.clone(),
            ports.clone(),
            &clock,
            CancelToken::default(),
            &|_, _| {},
        );
        assert!(res.ok, "{res:?}");
        assert_eq!(res.sent_lines, 2);
        assert_eq!(res.window, Some(42));
        assert_eq!(*focus.restored.lock().unwrap(), vec![TargetWindow(42)]);
        assert_eq!(*ports.send_windows.lock().unwrap(), 2);
        let enter = || Input::KeyPress {
            keys: "Enter".into(),
        };
        assert_eq!(
            *inject.0.lock().unwrap(),
            vec![
                enter(),
                Input::Type {
                    text: "第一行".into()
                },
                enter(),
                enter(),
                Input::Type {
                    text: "第二行".into()
                },
                enter(),
            ]
        );

        // strict_target 拒绝 Kotone 自己的窗口
        inject.0.lock().unwrap().clear();
        let own = MockFocus::with(99, "kotone.exe", true);
        let res = send_chat_sequence_with(
            "voice-input",
            SendChatSequenceParams {
                lines: vec!["不许打自己".into()],
                strict_target: true,
                ..SendChatSequenceParams::default()
            },
            &lock,
            &own,
            inject.clone(),
            ports.clone(),
            &clock,
            CancelToken::default(),
            &|_, _| {},
        );
        assert!(!res.ok);
        assert_eq!(res.sent_lines, 0);
        assert!(res.reason.as_deref().unwrap().contains("Kotone"));
        assert!(inject.0.lock().unwrap().is_empty());

        // strict_target 拒绝桌面
        let desktop = MockFocus::with(10, "explorer.exe", false);
        let res = send_chat_sequence_with(
            "voice-input",
            SendChatSequenceParams {
                lines: vec!["不许打桌面".into()],
                strict_target: true,
                ..SendChatSequenceParams::default()
            },
            &lock,
            &desktop,
            inject.clone(),
            ports.clone(),
            &clock,
            CancelToken::default(),
            &|_, _| {},
        );
        assert!(!res.ok);
        assert!(res.reason.as_deref().unwrap().contains("桌面"));

        // 取消令牌提前置位：零按键
        let cancelled = CancelToken::default();
        cancelled.cancel();
        let res = send_chat_sequence_with(
            "voice-input",
            SendChatSequenceParams {
                lines: vec!["取消".into()],
                ..SendChatSequenceParams::default()
            },
            &lock,
            &focus,
            inject.clone(),
            ports.clone(),
            &clock,
            cancelled,
            &|_, _| {},
        );
        assert!(!res.ok);
        assert_eq!(res.sent_lines, 0);
        assert!(res.reason.as_deref().unwrap().contains("取消"));
        assert!(inject.0.lock().unwrap().is_empty());
    }
}
