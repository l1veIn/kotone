//! 自动化的桌面执行器（docs/adr/013-automation-domain-model.md、ADR 045、演进计划 §12）。
//!
//! - 自动化只剩程序（ADR 045 D1）：执行记录由 core 的 [`AutomationScheduler`] 管（存盘、延迟、取消、错过不补、
//!   名额）；本模块是它的 [`ProgramLauncher`]：到点（或立即）启动一段 Luau 程序，结束时回报 `finish_program`。
//!   提醒也是程序（“晚一会儿开始、只说一句”，D3）。
//! - 每个程序在自己的线程里由 `kotone_script::run` 执行；宿主 [`DesktopHost`] 把白名单函数接到
//!   真实能力：按键、打字、鼠标、看屏幕交给地基·电脑操作那一份（`foundation/computer`，ADR 060：和她的
//!   `game.act` 同一个 `GameSession`、同一处发 `SendInput`、同一条截屏路），`ocr()` 用陪玩选定的 OCR 模型；`say` 排地基唯一的说话队列、`danmaku` 出弹幕（`foundation/output`，ADR 061），`card` / `line` 走推送那条路（卡片），`ask_player` 问玩家，
//!   `ask` 交给她（D2）。宿主不替程序加“成功了”的提示：要通知就在程序里写，不写就安静。
//! - **用不用游戏窗口看程序里写了什么**（D4，[`kotone_script::library::ProgramUses`]）。用到的只对下指令时的游戏窗口生效：安排执行时
//!   前台要是允许自动化输入的游戏、记下这个窗口（[`RunTarget`]）；到点时窗口已关闭、她在操作游戏就不启动；
//!   运行中按键、截图前先确认它在前台，不在就暂停等待；窗口关闭则结束；占名额（D5）、挡她操作游戏。
//!   没用到的不看前台、不绑窗口，不会因为窗口没了失败或被停，不挡她操作游戏；窗口函数在这种执行里一调用就报错。
//! - **按住的键一定会松开**：`key_down` 记账，程序结束（正常、出错、取消、超限）时全部 `key_up`。
//! - 停下（停止自动化热键、托盘、说“停下”、不带 id 的 `automation.stop`，D6）：运行中的全停；等待中的只取消
//!   绑了游戏窗口的，等待中的提醒留着。应用退出只停止运行中的程序，等待中的留到下次启动（过期则记为错过）。
//! - **程序里调工具**（ADR 046，[`ToolRules`]）：能调的范围、权限、插件开关和热键同一张表、同一份目录；要问的由玩家在
//!   「自动化」页确认一次（[`automation_confirm`]、“允许并保存”，只有 Kotone 窗口能写）。安排时查一遍：等你确认的、
//!   调不了的不运行（▶ 和热键说原因、她拿到错误、游戏事件和定时只记日志）；运行中每次 `tool()` 再判一次
//!   （[`program::DesktopHost`]）。对外的定义不带确认的原文，带每个工具现在的状态（`tools[]`、`needsConfirm`）。

pub(crate) mod bundled;
mod card_order;
mod commands;
pub(crate) mod config;
mod dispatch;
pub(crate) mod grants;
pub(crate) mod host_tools;
mod hotkeys;
pub(crate) mod live;
mod on_event;
mod on_when;
mod program;
mod saved;
mod tool_rules;
mod upgrade;

pub use commands::*;
use dispatch::instance_runs;
pub(crate) use dispatch::run_saved_from_page;
#[cfg(test)]
pub(crate) use dispatch::{initiators_checked, initiators_of, when_action};
#[cfg(test)]
use dispatch::{needs_countdown, prepare, run_target, Cause};
pub use dispatch::{
    run_on_event, run_on_when, run_running, run_saved, run_saved_by_hotkey, schedule_reminder,
    start, start_schedules, ProgramRequest,
};
// 热键碰到自动化的那两处（地基只调这两个函数，不碰自动化的 crate）
pub(crate) use hotkeys::{
    check_manual_binding, hotkeys_to_automations_in, manual_off_reason, saved_hotkey_state,
};
pub use live::{LaunchesClosed, Programs};
pub use on_event::start as start_triggers;
pub use on_when::start as start_state_triggers;
#[cfg(test)]
pub(crate) use program::program_chat_for_test;
#[cfg(test)]
pub use saved::automation_json;
#[cfg(test)]
pub(crate) use saved::follow_switches;
pub(crate) use saved::{config_parts, config_switches, plugin_removed};
pub use saved::{delete, forget_confirmations, get, list_saved, save, saved_list, set_instance};
use saved::{hotkeys_follow, images_dir, switches_follow, MAX_IMAGE_SIDE};
use tool_rules::Confirmed;
pub(crate) use tool_rules::{ToolRules, ToolState};
pub(crate) use upgrade::upgrade_library;
pub use upgrade::upgrade_on_start;
#[cfg(test)]
pub(crate) use upgrade::{gone_event_notes, retired_events};

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_core::catalog::Caller;
use kotone_core::input_lock::{InputLock, ProgramPresence};
use kotone_core::settings::Settings;
use kotone_core::tools::{WindowIdentity, WindowObserver};
use kotone_platform_windows::window_tools::WindowsWindowObserver;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::runs::{ProgramReport, Run, RunStatus, RunTarget};
use kotone_script::schedule::{AutomationScheduler, ProgramLauncher, MAX_RUNNING_PROGRAMS};
use kotone_script::{Cancel, Limits, Outcome, ScriptHost};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::foundation::computer::session::GameSession;
use program::DesktopHost;

/// 工具 `automation.runs` 最多返回的条数。
const MAX_LISTED_RUNS: usize = 50;

pub struct AutomationManager {
    /// 运行中的程序（[`live::Programs`]）。
    programs: Arc<Programs>,
    /// 已保存的自动化（`~/.kotone/automations.json`）。
    library: Result<Arc<AutomationLibrary>, String>,
}

impl AutomationManager {
    pub fn open() -> Self {
        let library =
            AutomationLibrary::open(kotone_core::settings::kotone_dir().join("automations.json"))
                .map(Arc::new);
        match &library {
            Ok(library) => {
                let _ = shared_library().set(library.clone());
            }
            Err(e) => kotone_core::log::log(&format!("automation library unavailable: {e}")),
        }
        Self {
            programs: Arc::default(),
            library,
        }
    }
}

pub(crate) fn library(app: &AppHandle) -> Result<Arc<AutomationLibrary>, String> {
    app.state::<AutomationManager>().library.clone()
}

/// 进程里那一份自动化库（[`AutomationManager::open`] 打开时记下）：热键表算“这个键按了做得成做不成”时只有设置在手
/// （`hotkey_bind::state`），从这里查自动化。还没打开（测试）时是 None。
fn shared_library() -> &'static std::sync::OnceLock<Arc<AutomationLibrary>> {
    static LIBRARY: std::sync::OnceLock<Arc<AutomationLibrary>> = std::sync::OnceLock::new();
    &LIBRARY
}

/// 已保存的自动化（进程里那一份库；还没打开时 None）。
pub(crate) fn saved_get(id: &str) -> Option<Automation> {
    shared_library().get().and_then(|library| library.get(id))
}

/// 热键表里有没有键指向这条自动化（升级时算“在用的”，[`kotone_script::library::AutomationLibrary::retire_builtins`]）。三种写法都认：运行一条自动化（`automation: id`，
/// ADR 063）；以前调工具的 `saved.<id>`；以前调 `automation.run` 带 `args.id`（这两种自定义热键的表单认不出来，热键原样留着，
/// 按下照样跑这一条）。
pub(crate) fn bound_to_a_hotkey(settings: &Settings, id: &str) -> bool {
    settings.hotkeys.bindings.iter().any(|binding| {
        let direct = binding
            .0
            .get(kotone_core::hotkey_custom::AUTOMATION_FIELD)
            .and_then(Value::as_str)
            == Some(id);
        let by_tool = match binding.tool() {
            Some("automation.run") => {
                binding
                    .args()
                    .and_then(|a| a.get("id"))
                    .and_then(Value::as_str)
                    == Some(id)
            }
            Some(tool) => tool.strip_prefix("saved.") == Some(id),
            None => false,
        };
        direct || by_tool
    })
}

/// 调度器的程序执行端口。
pub struct Launcher {
    pub app: AppHandle,
}

impl ProgramLauncher for Launcher {
    fn launch(&self, run: &Run) -> Result<(), String> {
        launch(&self.app, run)
    }

    fn stop(&self, run_id: &str, reason: &str) {
        let manager = self.app.state::<AutomationManager>();
        if manager.programs.stop_one(run_id, reason) {
            kotone_core::log::log(&format!("automation {run_id}: stop ({reason})"));
        }
    }
}

fn scheduler(app: &AppHandle) -> Result<Arc<AutomationScheduler>, String> {
    app.try_state::<crate::companion::assistant::AssistantRuntime>()
        .ok_or("自动化调度器尚未就绪")?
        .scheduler
        .clone()
}

/// 执行记录的对外形状（工具、界面与事件）。`with_source = false` 时省略程序源码。触发它的游戏事件对外只露
/// `type` 和 `game`（ADR 045 D8：整份事件只在 `ask()` 交给她时附上）。
pub fn run_json(run: &Run, with_source: bool) -> Value {
    let mut value = serde_json::to_value(run).unwrap_or(Value::Null);
    if let Some(action) = value.get_mut("action").and_then(Value::as_object_mut) {
        if !with_source {
            action.remove("source");
        }
        if let Some(event) = action.get_mut("event") {
            *event = json!({"type": event["type"], "game": event["game"]});
        }
        // 发起方随执行记录存盘（第二批审查后），不对外
        action.remove("initiators");
    }
    value
}

/// 等待中、运行中与最近的执行记录（含提醒）。
pub fn list(app: &AppHandle) -> Result<Value, String> {
    let runs = scheduler(app)?.runs();
    let running = runs
        .iter()
        .filter(|r| r.bound_to_window() && r.status == RunStatus::Running)
        .count();
    let pending = runs
        .iter()
        .filter(|r| r.status == RunStatus::Pending)
        .count();
    Ok(json!({
        "running": running,
        "pending": pending,
        "maxRunning": MAX_RUNNING_PROGRAMS,
        "runs": runs.iter().take(MAX_LISTED_RUNS).map(|r| run_json(r, true)).collect::<Vec<_>>(),
    }))
}

/// 程序和她操作游戏（`game.act`）互斥，由输入锁保证（ADR 060 第 2 期；以前两边各查各的）：绑了游戏窗口的程序在跑时
/// 登记在锁上，`game.act` 马上失败（说法和以前一样）；她正在操作游戏时不启动。不用窗口的（正在说一句、在等 `ask` 交给她的）
/// 不登记：它们不按键，不该挡她操作游戏（ADR 045 D4）。登记的是“这段程序算谁”（`owner`）：程序自己 `tool("game.act")` 不被
/// 自己挡（ADR 060 第 3 期）。
fn occupy(
    lock: &Arc<InputLock>,
    bound: bool,
    owner: Caller,
) -> Result<Option<ProgramPresence>, String> {
    if !bound {
        return Ok(None);
    }
    lock.start_program(owner)
        .map(Some)
        .map_err(|_| "正在替你操作游戏，自动化没有启动（不能同时按键）".into())
}

/// 绑了窗口的执行到点时：她没在操作游戏（[`occupy`]）、窗口还在、这个游戏允许自动化输入。返回窗口会话和在锁上的登记。
fn bind_window(
    app: &AppHandle,
    target: &RunTarget,
    owner: Caller,
) -> Result<(GameSession, ProgramPresence), String> {
    let presence = occupy(
        &crate::foundation::game_chat::input_lock(app),
        true,
        owner.clone(),
    )?
    .expect("绑了窗口的一定登记");
    let identity = WindowIdentity {
        handle: target.handle,
        pid: target.pid,
        process_started_at: target.process_started_at,
    };
    let window = WindowsWindowObserver
        .inspect(&identity)
        .map_err(|_| format!("游戏窗口已关闭（{}），自动化没有启动", target.label))?;
    crate::foundation::computer::input_allowed(&owner, window.process_name.as_deref())?;
    Ok((GameSession::new(identity), presence))
}

/// 调度器到点（或立即）调用：绑了窗口的先确认窗口还在（[`bind_window`]），不绑的直接开始；然后在新线程里运行程序。
fn launch(app: &AppHandle, run: &Run) -> Result<(), String> {
    let program = run.program();
    let (session, presence) = match &program.target {
        Some(target) => {
            let (session, presence) = bind_window(app, target, program::program_caller(app, run))?;
            (Some(session), Some(Arc::new(presence)))
        }
        None => (None, None),
    };
    let id = run.id.clone();
    let cancel = Cancel::default();
    let released = Arc::new(AtomicBool::new(false));
    let host = Arc::new(DesktopHost::new(
        app.clone(),
        session,
        presence.clone(),
        cancel.clone(),
        run,
    ));
    let session = host.session();
    let programs = app.state::<AutomationManager>().programs.clone();
    // 停下正在做时，要操作游戏的不开始（ADR 062）
    programs.start(
        id.clone(),
        live::Live {
            cancel: cancel.clone(),
            end_reason: None,
            _presence: presence,
            session: session.clone(),
            released: released.clone(),
        },
    )?;
    let thread_app = app.clone();
    let thread_id = id.clone();
    let code = program.source.clone();
    let args = program.args.clone();
    let panic_app = app.clone();
    let panic_id = id.clone();
    let end = live::RunEnd {
        programs: programs.clone(),
        id: id.clone(),
        session,
        released,
        // 程序线程 panic：执行记录补一条“出错”（不然一直是“运行中”）
        on_panic: Some(Box::new(move || {
            if let Ok(scheduler) = scheduler(&panic_app) {
                let _ = scheduler.finish_program(
                    &panic_id,
                    RunStatus::Failed,
                    Some("程序线程出错".into()),
                    None,
                );
            }
        })),
    };
    let spawned = std::thread::Builder::new()
        .name(format!("kotone-automation-{id}"))
        .spawn(move || {
            // 收尾（松开按着的键、从运行中拿掉）在 `end` 丢掉时做，线程 panic 也做
            let end = end;
            let report = kotone_script::run_with_args(
                &code,
                &args,
                host.clone() as Arc<dyn ScriptHost>,
                Limits::default(),
                cancel,
            );
            end.release();
            kotone_core::log::log(&format!(
                "automation {thread_id}: {:?} keys={} {}ms",
                report.outcome, report.keys, report.duration_ms
            ));
            // 读停止原因时只短暂持有自己的锁，回报调度器时不持有（ProgramLauncher 的约定）；
            // 记录写完才从运行中拿掉（`end` 丢掉时），应用退出时据此等待“键已松开、记录已写”。
            let end_reason = end.programs.end_reason(&thread_id);
            let gone = host.window_gone();
            let (status, message, outcome) = match &report.outcome {
                Outcome::Finished => (RunStatus::Finished, None, "finished"),
                Outcome::Cancelled => (
                    RunStatus::Cancelled,
                    end_reason.or_else(|| gone.then(|| "游戏窗口已关闭".to_string())),
                    "stopped",
                ),
                Outcome::LimitReached(m) => (RunStatus::Failed, Some(m.clone()), "limit"),
                Outcome::Error(m) => (RunStatus::Failed, Some(m.clone()), "error"),
            };
            let summary = ProgramReport {
                outcome: outcome.into(),
                keys: u32::try_from(report.keys).unwrap_or(u32::MAX),
                duration_ms: report.duration_ms,
                log: report.log,
            };
            if let Ok(scheduler) = scheduler(&thread_app) {
                let discarded = status == RunStatus::Finished
                    && !report.acted
                    && scheduler.discard_if_event_noop(&thread_id).unwrap_or(false);
                if !discarded {
                    if let Err(e) =
                        scheduler.finish_program(&thread_id, status, message, Some(summary))
                    {
                        kotone_core::log::log(&format!(
                            "automation {thread_id}: record failed: {e}"
                        ));
                    }
                }
            }
        });
    if let Err(e) = spawned {
        // 线程没起来：闭包连同 `end` 一起丢掉了（已从运行中拿掉）
        programs.remove(&id);
        return Err(format!("无法启动自动化线程：{e}"));
    }
    Ok(())
}

/// 取消 / 停止一条执行（`id`，提醒也可以）；`id = None` 是停下（ADR 045 D6）：运行中的全停，等待中的只取消
/// 绑了游戏窗口的（等待中的提醒留着，单条在「自动化」页取消）。返回涉及的条数。
pub fn stop(app: &AppHandle, id: Option<&str>, reason: &str) -> usize {
    let Ok(scheduler) = scheduler(app) else {
        return 0;
    };
    let result = match id {
        Some(id) => scheduler.cancel_with_reason(id, reason).map(usize::from),
        None => scheduler.stop_programs(reason),
    };
    match result {
        Ok(n) => {
            if n > 0 {
                kotone_core::log::log(&format!("automation: stopped {n} ({reason})"));
            }
            n
        }
        Err(e) => {
            kotone_core::log::log(&format!("automation: stop failed: {e}"));
            0
        }
    }
}

/// 运行中的程序（“停下”关门、置位取消、等它们松键用，ADR 062；还没建好时 None）。
pub fn programs(app: &AppHandle) -> Option<Arc<Programs>> {
    app.try_state::<AutomationManager>()
        .map(|manager| manager.programs.clone())
}

/// 接到调度器上：程序执行端口与结束事件。
pub fn attach(app: &AppHandle) {
    let Ok(scheduler) = scheduler(app) else {
        return;
    };
    let handle = app.clone();
    scheduler.set_on_finished(Arc::new(move |run: &Run| {
        crate::foundation::bus::publish_kotone("automation.finished", run_json(run, false));
        crate::companion::agent::on_run_finished(&handle, run);
    }));
    scheduler.set_launcher(Arc::new(Launcher { app: app.clone() }));
}

/// 应用退出等程序线程收尾（松开按住的键、写结束记录）的最长时间。
const SHUTDOWN_WAIT: Duration = Duration::from_millis(1_500);

/// 应用退出：只停止运行中的程序，等待中的留给下次启动（过期则记为错过）。
/// 进程在本函数返回后就会结束，所以要等各线程松开按住的键、写完记录（有上限）。
pub fn shutdown(app: &AppHandle) {
    let Some(manager) = app.try_state::<AutomationManager>() else {
        return;
    };
    let count = manager.programs.cancel_all("Kotone 退出");
    if count == 0 {
        return;
    }
    let deadline = Instant::now() + SHUTDOWN_WAIT;
    while manager.programs.len() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = manager.programs.len();
    kotone_core::log::log(&format!(
        "automation: stopped {count} at exit, {left} did not finish in time"
    ));
}

#[cfg(test)]
mod builtin_tests;
#[cfg(test)]
mod computer_record;
#[cfg(test)]
mod game_voice_tests;
#[cfg(test)]
mod initiator_tests;
#[cfg(test)]
mod interpreter_tests;
#[cfg(test)]
mod lol_shout_tests;
#[cfg(test)]
mod lol_tests;
#[cfg(all(test, windows))]
mod migrated_tests;
#[cfg(test)]
mod music_tests;
#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
#[cfg(test)]
mod upgrade_chain_tests;
#[cfg(test)]
mod voice_input_tests;
