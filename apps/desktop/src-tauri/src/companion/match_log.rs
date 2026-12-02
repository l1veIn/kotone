//! 一段时间的记录（ADR 069 第 3 期）：她的 `memory.match_log{game, since, until?}`（对局复盘叫她以后读这一局）和给程序数条数的
//! `companion.activity{since, until}`（游戏库自带的对局复盘先看这局有没有记录，没有就不叫她）。怎么拼在
//! `kotone_agent::match_log`（纯函数），这里只把对话存储、执行记录、游戏记忆交进去。

use serde_json::Value;
use tauri::{AppHandle, Manager};

use kotone_agent::match_log::{self, Line, Span};

use crate::SharedState;

fn name(app: &AppHandle) -> String {
    let settings = app.state::<SharedState>().settings.read().unwrap().clone();
    let n = settings.agent.identity.name.trim();
    if n.is_empty() {
        "琴音".to_string()
    } else {
        n.to_string()
    }
}

fn runs(app: &AppHandle) -> Vec<kotone_script::runs::Run> {
    app.try_state::<crate::companion::assistant::AssistantRuntime>()
        .and_then(|runtime| runtime.scheduler.as_ref().ok().map(|s| s.runs()))
        .unwrap_or_default()
}

fn lines(app: &AppHandle, span: Span) -> Vec<Line> {
    let store = crate::companion::agent::conversation_store(app).ok();
    match_log::lines(store.as_deref(), &runs(app), &name(app), span)
}

fn clock(ms: u64) -> String {
    kotone_core::agent::local_hh_mm(ms)
}

/// `memory.match_log`：这段时间的记录（最多 3 万字）和这个游戏现在的记忆。
pub fn read(app: &AppHandle, arguments: &Value) -> Result<Value, String> {
    let game = arguments
        .get("game")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .ok_or("game 要写游戏 id（事件里的 game）")?;
    let span = Span::from_args(arguments, kotone_ai::agent::now_ms())?;
    let lines = lines(app, span);
    let memory = crate::companion::agent::workspace().game_memory(game);
    Ok(match_log::match_log(
        game,
        span,
        &lines,
        memory.as_deref(),
        clock,
    ))
}

/// `companion.activity`：这段时间对话里几条、执行几次（只数条数）。`automation`：调用方是哪条自动化（[`count`]）。
pub fn activity(app: &AppHandle, since: u64, until: u64, automation: Option<&str>) -> Value {
    let store = crate::companion::agent::conversation_store(app).ok();
    count(
        store.as_deref(),
        &runs(app),
        &name(app),
        Span::new(since, until),
        automation,
    )
}

/// [`activity`] 拿到对话存储和执行记录以后：调用方这条自动化自己的执行记录、和触发它的同一件事触发的别的自动化不算
/// （[`match_log::without_own_runs`]）。
pub(crate) fn count(
    store: Option<&kotone_ai::agent::store::ConversationStore>,
    runs: &[kotone_script::runs::Run],
    name: &str,
    span: Span,
    automation: Option<&str>,
) -> Value {
    let runs = match automation {
        Some(id) => match_log::without_own_runs(runs, id),
        None => runs.to_vec(),
    };
    match_log::activity(&match_log::lines(store, &runs, name, span))
}
