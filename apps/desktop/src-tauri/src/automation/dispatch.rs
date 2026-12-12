//! 自动化的调度分发：前台窗口目标、发起方传递、手动/热键/事件/状态条件/定时/提醒触发。

use std::time::Duration;

use kotone_core::bus::Event;
use kotone_core::catalog::Caller;
use kotone_core::hotkey_hold::ThisKey;
use kotone_core::output::DeliveryKind;
use kotone_core::tools::{WindowInfo, WindowObserver};
use kotone_platform_windows::window_tools::WindowsWindowObserver;
use kotone_script::library::{self, validate_args, Automation, ProgramUses};
use kotone_script::runs::{ProgramAction, Run, RunStatus, RunTarget};
use kotone_script::schedule::MAX_SOURCE_CHARS;
use kotone_script::triggers::WhenCause;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::saved::{saved_list, store_arg_images};
use super::tool_rules::{Confirmed, ToolRules};
use super::{bundled, grants, library, program, scheduler};

fn target_label(window: &WindowInfo) -> String {
    match &window.process_name {
        Some(process) => format!("{} ({process})", window.title),
        None => window.title.clone(),
    }
}

/// 当前前台窗口作为目标（不能是 Kotone 自己）。
pub(crate) fn foreground_target_info() -> Result<(RunTarget, WindowInfo), String> {
    let window = WindowsWindowObserver
        .foreground_window()
        .map_err(|e| format!("找不到前台窗口：{e}"))?
        .ok_or("当前没有前台窗口：请先切到游戏再启动自动化")?;
    if window.identity.pid == std::process::id() {
        return Err("前台是 Kotone 自己的窗口：请先切到游戏再启动自动化".into());
    }
    let target = RunTarget {
        handle: window.identity.handle,
        pid: window.identity.pid,
        process_started_at: window.identity.process_started_at,
        label: target_label(&window),
    };
    Ok((target, window))
}

/// 要安排的一段程序（临时写的，或来自已保存的自动化）。
pub struct ProgramRequest<'a> {
    pub name: &'a str,
    pub source: &'a str,
    pub automation_id: Option<String>,
    pub args: serde_json::Map<String, Value>,
}

/// 查程序（长度、语法），交回要跑的那份：去掉末尾的空白和开头那一行前面的空格，**开头的空行留着**——插件带的自动化在程序前面
/// 补了和说明一样多的空行（ADR 067 第 2 期审查），报错的行号要和插件文件里的对得上。
pub(super) fn check_source(source: &str) -> Result<&str, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_SOURCE_CHARS {
        return Err(format!("自动化内容为空或超过 {MAX_SOURCE_CHARS} 字"));
    }
    let kept = source
        .trim_end()
        .trim_start_matches(|c: char| c.is_whitespace() && c != '\n');
    kotone_script::check_syntax(kept).map_err(|e| format!("自动化语法错误：{e}"))?;
    Ok(kept)
}

fn scheduled_json(run: &Run, target: Option<&str>) -> Value {
    json!({
        "status": if run.status == RunStatus::Running { "started" } else { "scheduled" },
        "id": run.id,
        "target": target,
        "dueAtUnixMs": run.due_at_ms,
    })
}

/// 安排一段程序；`due_at_ms` 不晚于现在就立即启动。程序里用到游戏窗口（[`ProgramUses`]，ADR 045 D4）时目标是
/// **现在**的前台窗口（要是允许自动化输入的游戏）；没用到的不看前台、不绑窗口（返回的 `target` 为 null）。
///
/// 临时程序（她和外部 Agent 的 `automation.run {source}`）只能调不用确认的工具（ADR 046 D3）。
pub fn start(
    app: &AppHandle,
    caller: &Caller,
    request: ProgramRequest<'_>,
    due_at_ms: u64,
) -> Result<Value, String> {
    schedule(app, caller, request, None, Cause::default(), due_at_ms)
}

/// [`start`]，带上保存的自动化对这份程序的确认（`confirmed`，临时程序是 None）和触发它的游戏事件（按事件触发的执行：
/// 随执行记录保存，`ask()` 交给她时附上，ADR 045 D8）。程序里调的工具先查一遍（[`ToolRules::check`]）：等你确认的、
/// 调不了的不安排，原因交给发起方。
/// 这一次是怎么来的（随执行记录存）：游戏事件触发的带事件，状态条件触发的带条件（ADR 075 第 3 期），热键触发的带这个键；
/// 手动、定时、她调的都没有。
#[derive(Default)]
pub(crate) struct Cause {
    pub event: Option<Event>,
    pub when: Option<WhenCause>,
    pub hotkey: Option<ThisKey>,
    /// 怎么发起的（[`kotone_script::runs::StartedFrom`]：只有插件页面上刚点的那一次是 `PageClick`，[`run_saved_from_page`]）。
    pub started: kotone_script::runs::StartedFrom,
    /// 发起方（收尾小修 11e，[`ProgramAction::initiators`]）：[`schedule`] 照谁调的算（[`initiators_of`]）。
    pub initiators: Vec<Caller>,
}

impl Cause {
    /// 热键触发的这一次（[`run_saved_by_hotkey`]）：带着这个键；不是页面上点的。
    pub(crate) fn hotkey(key: ThisKey) -> Self {
        Self {
            hotkey: Some(key),
            ..Self::default()
        }
    }

    /// 玩家刚在插件页面上点了、页面跑的这一次（[`run_saved_from_page`]）。
    pub(crate) fn page_click() -> Self {
        Self {
            started: kotone_script::runs::StartedFrom::PageClick,
            ..Self::default()
        }
    }
}

fn schedule(
    app: &AppHandle,
    caller: &Caller,
    request: ProgramRequest<'_>,
    confirmed: Option<&Confirmed>,
    mut cause: Cause,
    due_at_ms: u64,
) -> Result<Value, String> {
    // 这条程序自己算谁（临时程序还没有执行记录 id，先用占位的；谁写的照实）
    let program = program::caller_of(app, request.automation_id.as_deref(), "new-run", caller);
    // 发起方（收尾小修 11e）：她、外部 Agent 跑的记下来；程序里再跑别的，接着带外面那次的。发起方那一行现在就不让的第二档
    // 输出：不排，原因直接交回给调的那一个（她、外部 Agent 看到“你那一行……”）
    cause.initiators = initiators_checked(
        caller,
        || scheduler(app).map(|s| s.runs()).unwrap_or_default(),
        &kotone_core::permissions::store::table(),
        request.source,
    )?;
    let kotone_own = grants::kotone_own(&program);
    let action = prepare(
        request,
        confirmed,
        cause,
        &program,
        kotone_own,
        ToolRules::now(app),
        &kotone_core::permissions::store::table(),
        foreground_target_info,
    )?;
    let label = action.target.as_ref().map(|t| t.label.clone());
    let run = scheduler(app)?.schedule_program(caller, action, due_at_ms)?;
    Ok(scheduled_json(&run, label.as_deref()))
}

/// 安排之前的那几道（[`schedule`] 和状态条件触发的 [`when_action`] 共用；不依赖 AppHandle）：程序先检查；程序里调的工具照
/// `rules`（这条程序的作者那一行）查一遍（等你确认的、调不了的不排）；插件带的自动化自己按键要授权（`table`，ADR 067 第 3 期）；
/// 用到游戏窗口的绑前台（`foreground`，前台要是允许自动化输入的游戏）。排得上的给要交给调度器的那一份。
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    request: ProgramRequest<'_>,
    confirmed: Option<&Confirmed>,
    cause: Cause,
    program: &Caller,
    kotone_own: bool,
    rules: ToolRules,
    table: &kotone_core::permissions::Table,
    foreground: impl FnOnce() -> Result<(RunTarget, WindowInfo), String>,
) -> Result<ProgramAction, String> {
    let Cause {
        event,
        when,
        hotkey,
        started,
        initiators,
    } = cause;
    let source = check_source(request.source)?;
    if !library::tools_called(source)?.is_empty() {
        rules
            .for_caller_in(program, table)
            .check(source, confirmed)?;
    }
    // 插件带的自动化自己按键、点鼠标：第三方要玩家确认过（ADR 067 第 3 期）
    grants::input_allowed(table, program, source)?;
    let players_voice = program::players_voice(
        kotone_own && grants::speaks_as_player(program),
        hotkey.is_some(),
    );
    let target = run_target(source, players_voice, foreground, |process| {
        crate::foundation::computer::input_allowed(program, process)
    })?;
    Ok(ProgramAction {
        name: request.name.to_string(),
        source: source.to_string(),
        automation_id: request.automation_id,
        args: request.args,
        target,
        event,
        hotkey,
        when,
        started,
        initiators,
    })
}

/// [`schedule`] 安排前那一道（不依赖 AppHandle，第二批审查后抽出来、测试直接调）：算出这一次的发起方（[`initiators_of`]），
/// 发起方那一行现在就不让的第二档输出直接拒（[`grants::initiators_allow`]）。`running` 只在调的是一段程序（程序里再
/// `automation.run`）时才去拿（第二批审查：以前每次安排都把全部执行记录复制一份）；没有发起方的直接放行。
pub(crate) fn initiators_checked(
    caller: &Caller,
    running: impl FnOnce() -> Vec<kotone_script::runs::Run>,
    table: &kotone_core::permissions::Table,
    source: &str,
) -> Result<Vec<Caller>, String> {
    let initiators = match caller {
        Caller::Automation { .. } => initiators_of(caller, &running()),
        _ => initiators_of(caller, &[]),
    };
    if initiators.is_empty() {
        return Ok(initiators);
    }
    grants::initiators_allow(table, caller, &initiators, source)?;
    Ok(initiators)
}

/// 这一次运行的发起方（收尾小修 11e，玩家 2026-12-05 定的 #3，锚点原则 7；[`ProgramAction::initiators`]）：
///
/// - 伙伴（前台、后台的事）、外部 Agent 调 `automation.run`（她的 `saved.*` 也走这里）：就是它；
/// - 一段程序里 `tool("automation.run")`（`caller` 是那段程序 [`Caller::Automation`]）：接着带正在跑的那段程序的发起方——
///   `running` 里还在跑、是这条自动化（临时程序认执行记录 id）的那几次，发起方合在一起（同一条同时跑着几次时都算上，只会更严）；
/// - 玩家（热键、页面上点的、「自动化」页 ▶）、地基（事件、定时、状态条件）、旧的直接调工具的热键：没有。
pub(crate) fn initiators_of(caller: &Caller, running: &[kotone_script::runs::Run]) -> Vec<Caller> {
    match caller {
        Caller::Companion { .. } | Caller::ExternalAgent { .. } => vec![caller.clone()],
        Caller::Automation { id, .. } if id != kotone_core::catalog::HOTKEY_AUTOMATION => {
            let mut out: Vec<Caller> = Vec::new();
            for run in running {
                if run.status != kotone_script::runs::RunStatus::Running {
                    continue;
                }
                let program = run.program();
                let same = match &program.automation_id {
                    Some(saved) => saved == id,
                    None => run.id == *id,
                };
                if !same {
                    continue;
                }
                for who in &program.initiators {
                    if !out.contains(who) {
                        out.push(who.clone());
                    }
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

/// 这次运行绑哪个窗口：
/// - 玩家自己的语音输入（`players_voice`，[`program::players_voice`]）用到窗口的只有 `chat()` 的不绑、不看前台
///   （`chat()` 照 0.1 语音输入的规矩发，前台是什么窗就往哪发，ADR 070 第 2 期）；
/// - 同时用到 `chat()` 与 `tool("game-voice.say")` 的多模式自动化（同传「我的发言同传」）：尝试绑定前台允许的游戏窗口，
///   前台没有游戏时按 `None` 放行（语音模式可直接走 `game-voice.say`，若运行时真调了 `chat()` 仍由 `require_window()` 拦截）；
/// - 别的照 [`window_target`]。
pub(super) fn run_target(
    source: &str,
    players_voice: bool,
    foreground: impl FnOnce() -> Result<(RunTarget, WindowInfo), String>,
    input_allowed: impl FnOnce(Option<&str>) -> Result<(), String>,
) -> Result<Option<RunTarget>, String> {
    if players_voice && ProgramUses::window_only_for_chat(source) {
        return Ok(None);
    }
    let best_effort_for_voice = ProgramUses::window_only_for_chat(source)
        && library::tools_called(source).is_ok_and(|tools| {
            tools
                .iter()
                .any(|t| t == kotone_plugin_game_voice::TOOL_SAY)
        });
    match window_target(source, foreground, input_allowed) {
        Ok(target) => Ok(target),
        Err(_) if best_effort_for_voice => Ok(None),
        Err(err) => Err(err),
    }
}

/// 用到游戏窗口的程序（[`ProgramUses::of`]：窗口函数、`tool("game.act")`）安排时绑前台窗口：前台要是允许自动化输入的游戏
/// （权限表里这个游戏的“允许自动化输入”，ADR 014 第 5 步、ADR 059；到点执行时还会再查一次）。不用的不绑。
pub(super) fn window_target(
    source: &str,
    foreground: impl FnOnce() -> Result<(RunTarget, WindowInfo), String>,
    input_allowed: impl FnOnce(Option<&str>) -> Result<(), String>,
) -> Result<Option<RunTarget>, String> {
    if !ProgramUses::of(source).window {
        return Ok(None);
    }
    let (target, window) = foreground()?;
    input_allowed(window.process_name.as_deref())?;
    Ok(Some(target))
}

/// 运行一个已保存的自动化：校验入参 → 算延迟（声明了 `delay_seconds` 的晚这么多秒开始，和 `due_at_ms` 相加，
/// 合计不超过 7 天由调度器查，ADR 045 D7）→ 按程序里写了什么决定绑不绑窗口（[`start`]）。
pub fn run_saved(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    args: &serde_json::Map<String, Value>,
    due_at_ms: u64,
) -> Result<Value, String> {
    run_saved_on(app, caller, id, args, Cause::default(), due_at_ms)
}

/// [`run_saved`]，玩家刚（3 秒内）在这个插件的页面上点了、页面跑它自带的这一条（[`grants::page_run`]）：记
/// `StartedFrom::PageClick`（里面的 `ask()` 替玩家说，[`program::asks_for_player`]）。
pub(crate) fn run_saved_from_page(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    args: &serde_json::Map<String, Value>,
) -> Result<Value, String> {
    run_saved_on(app, caller, id, args, Cause::page_click(), 0)
}

/// [`run_saved`]，由热键触发：这一次带着“这个键”（ADR 063：程序里 `wait_release()` / `held()` / `pressed()`）。
pub fn run_saved_by_hotkey(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    args: &serde_json::Map<String, Value>,
    due_at_ms: u64,
    key: ThisKey,
) -> Result<Value, String> {
    run_saved_on(app, caller, id, args, Cause::hotkey(key), due_at_ms)
}

/// 热键上一次的那条执行（`id`）还在跑（[`kotone_script::runs::still_running`]：带延迟还在等着的不算，找不到的不算）。
pub fn run_running(app: &AppHandle, id: &str) -> bool {
    let status = scheduler(app)
        .ok()
        .and_then(|scheduler| scheduler.get(id))
        .map(|run| run.status);
    kotone_script::runs::still_running(status)
}

fn run_saved_on(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    args: &serde_json::Map<String, Value>,
    cause: Cause,
    due_at_ms: u64,
) -> Result<Value, String> {
    let automation = library(app)?
        .get(id)
        .ok_or_else(|| format!("找不到自动化 {id}"))?;
    instance_runs(&automation)?;
    // 热键和轮盘不携带游戏事件。登记后程序也可能因插件更新变为仅由事件触发。
    if cause.hotkey.is_some() {
        super::check_manual_binding(&automation)?;
    }
    let args = match (&automation.instance, &cause.event) {
        // 插件带的自动化由事件触发（ADR 067 第 2 期审查）：参数（玩家调的值）加上事件 data 的全部字段，同名的以参数为准
        (Some(_), Some(event)) => library::instance_event_args(&automation.params, event)?,
        _ => validate_args(
            &automation.params,
            &store_arg_images(&automation.params, args)?,
        )?,
    };
    let due = due_at_ms.saturating_add(library::delay_ms(&automation.params, &args));
    schedule(
        app,
        caller,
        ProgramRequest {
            name: &automation.name,
            source: automation.action.source(),
            automation_id: Some(automation.id.clone()),
            args,
        },
        Some(&automation.confirmed),
        cause,
        due,
    )
}

/// 插件带的自动化（实例，ADR 067 第 2 期）现在跑不跑得了：关着的、插件关着的、第三方插件要等授权的（第 3 期）一律不跑——不管是
/// 触发、定时、热键、▶ 还是她、外部 Agent 调的。普通自动化总是 Ok。
pub(super) fn instance_runs(automation: &Automation) -> Result<(), String> {
    let Some(instance) = &automation.instance else {
        return Ok(());
    };
    if let Some(code) = &instance.blocked {
        return Err(bundled::Blocked::reason(code, &instance.plugin_name));
    }
    if !instance.enabled {
        return Err(format!(
            "「{}」关着：先在「自动化」页或插件的设置里打开它",
            automation.name
        ));
    }
    Ok(())
}

/// ▶ 要不要先倒数（让玩家切到游戏）：只有用到游戏窗口的才要（ADR 045 D9）。
pub(super) fn needs_countdown(automation: &Automation) -> bool {
    automation.action.uses().window
}

/// 游戏事件触发时 `mode`（single / restart / queued）管不管这个自动化：只管用到游戏窗口的；不用窗口的每次触发都跑
/// （和以前的播报一样，ADR 045 D8）。
pub(super) fn mode_applies(automation: &Automation) -> bool {
    automation.action.uses().window
}

/// 这个自动化还没结束的程序执行。
fn open_program_runs(app: &AppHandle, id: &str) -> Vec<String> {
    let Ok(scheduler) = scheduler(app) else {
        return Vec::new();
    };
    scheduler
        .runs()
        .into_iter()
        .filter(|r| r.status.is_open())
        .filter(|r| {
            matches!(&r.action, kotone_script::runs::RunAction::Program(p)
                if p.automation_id.as_deref() == Some(id))
        })
        .map(|r| r.id)
        .collect()
}

/// 游戏事件触发（ADR 036 D6、ADR 045 D8）：和事件 `data` 字段同名的参数自动填上（事件是函数的输入，
/// [`library::event_args`]）；事件随执行记录保存（程序里的 `ask()` 连同事件一起交给她）。用到游戏窗口的程序还在跑时
/// 按 `mode` 处理；不用窗口的每次触发都跑。
pub fn run_on_event(app: &AppHandle, fire: &kotone_script::triggers::Fire) {
    use kotone_script::triggers::RunMode;
    let Some(automation) = library(app).ok().and_then(|l| l.get(&fire.automation)) else {
        return;
    };
    let id = automation.id.clone();
    kotone_core::log::log(&format!(
        "automation {id}: 游戏事件 {} 触发（{}）",
        fire.event.kind,
        fire.event.game_id()
    ));
    let args = library::event_args(&automation.params, &fire.event);
    let event = fire.event.clone();
    let mode = automation.on.as_ref().map(|t| t.mode()).unwrap_or_default();
    let running = if mode_applies(&automation) {
        open_program_runs(app, &id)
    } else {
        Vec::new()
    };
    if !running.is_empty() {
        match mode {
            RunMode::Single => {
                kotone_core::log::log(&format!("automation {id}: 还在跑，这次不管（single）"));
                return;
            }
            RunMode::Restart => {
                if let Ok(scheduler) = scheduler(app) {
                    for run in &running {
                        let _ = scheduler.cancel_with_reason(run, "游戏事件重新触发");
                    }
                }
            }
            RunMode::Queued => {
                // 跑完一个再跑下一个（最多等 30 分钟，和单次程序的上限一样）
                let app = app.clone();
                let _ = std::thread::Builder::new()
                    .name("kotone-automation-queued".into())
                    .spawn(move || {
                        let deadline = std::time::Instant::now() + Duration::from_secs(1800);
                        while !open_program_runs(&app, &id).is_empty() {
                            if std::time::Instant::now() >= deadline {
                                return;
                            }
                            std::thread::sleep(Duration::from_secs(1));
                        }
                        run_event_now(&app, &id, &args, event);
                    });
                return;
            }
        }
    }
    run_event_now(app, &id, &args, event);
}

fn run_event_now(app: &AppHandle, id: &str, args: &serde_json::Map<String, Value>, event: Event) {
    let now = kotone_core::clock::now_ms();
    // 事件来了由地基启动（发起方是 Kotone；自动化自己是谁写的看定义）
    let cause = Cause {
        event: Some(event),
        ..Cause::default()
    };
    if let Err(e) = run_saved_on(app, &Caller::Kotone, id, args, cause, now) {
        kotone_core::log::log(&format!("automation {id}: 游戏事件触发的运行失败：{e}"));
    }
}

/// 状态条件触发（`on.when`，ADR 075 第 3 期）：条件刚成立（满 `for_secs`）时运行一次，和游戏事件触发同样的几道（[`when_action`]：
/// 插件带的实例跑不跑得了、程序里的工具要不要你确认、插件按键的授权、窗口）；执行记录里带着是哪个命名空间的哪条条件
/// （[`ProgramAction::when`]）。用到游戏窗口的程序还在跑时这次不管（single，和事件触发的默认一样）；不用窗口的每次都跑。
pub fn run_on_when(app: &AppHandle, fire: &kotone_script::triggers::WhenFire) {
    let Some(automation) = library(app).ok().and_then(|l| l.get(&fire.automation)) else {
        return;
    };
    let id = automation.id.clone();
    kotone_core::log::log(&format!(
        "automation {id}: 状态条件触发（{}：{}{}）",
        fire.cause.state,
        fire.cause.when,
        if fire.cause.for_secs > 0 {
            format!("，满 {} 秒", fire.cause.for_secs)
        } else {
            String::new()
        }
    ));
    if mode_applies(&automation) && !open_program_runs(app, &id).is_empty() {
        kotone_core::log::log(&format!("automation {id}: 还在跑，这次不管（single）"));
        return;
    }
    let scheduled = when_action(
        &automation,
        fire,
        ToolRules::now(app),
        &kotone_core::permissions::store::table(),
        foreground_target_info,
    )
    .and_then(|(action, delay)| {
        let due = kotone_core::clock::now_ms().saturating_add(delay);
        // 状态变了由地基启动（发起方是 Kotone；自动化自己是谁写的看定义）
        scheduler(app)?.schedule_program(&Caller::Kotone, action, due)
    });
    if let Err(e) = scheduled {
        kotone_core::log::log(&format!("automation {id}: 状态条件触发的运行失败：{e}"));
    }
}

/// 状态条件触发的这一次要排的执行和要晚多少毫秒开始（不依赖 AppHandle：[`run_on_when`] 和测试共用）：插件带的实例关着、插件
/// 关着、第三方插件要等授权的不排（[`instance_runs`]）；参数照缺省值（状态条件不带数据）；然后和别的运行同样的几道（[`prepare`]：
/// 程序里要你确认的工具没确认不排、插件按键要授权、用到窗口的绑前台）。排得上的带着 `when`（执行记录里看得出是哪个条件）。
pub(crate) fn when_action(
    automation: &Automation,
    fire: &kotone_script::triggers::WhenFire,
    rules: ToolRules,
    table: &kotone_core::permissions::Table,
    foreground: impl FnOnce() -> Result<(RunTarget, WindowInfo), String>,
) -> Result<(ProgramAction, u64), String> {
    instance_runs(automation)?;
    let args = validate_args(&automation.params, &serde_json::Map::new())?;
    let delay = library::delay_ms(&automation.params, &args);
    let program = Caller::automation(&automation.id, program::author_of(automation));
    let action = prepare(
        ProgramRequest {
            name: &automation.name,
            source: automation.action.source(),
            automation_id: Some(automation.id.clone()),
            args,
        },
        Some(&automation.confirmed),
        Cause {
            when: Some(fire.cause.clone()),
            ..Cause::default()
        },
        &program,
        // 状态条件触发的不是热键触发的：不会是玩家自己的语音输入
        false,
        rules,
        table,
        foreground,
    )?;
    Ok((action, delay))
}

/// 定时运行的自动化（类似 crontab）：每 20 秒看一次上次检查以来有没有到点的；
/// Kotone 没开时错过的不补（与调度器“错过不补”一致）。
pub fn start_schedules(app: &AppHandle) {
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-automation-schedule".into())
        .spawn(move || {
            let mut last = kotone_core::clock::now_ms();
            loop {
                std::thread::sleep(Duration::from_secs(20));
                let now = kotone_core::clock::now_ms();
                for automation in saved_list(&app) {
                    let Some(schedule) = automation.schedule.as_ref().filter(|s| s.enabled) else {
                        continue;
                    };
                    let Ok(cron) = kotone_script::schedule::cron::Cron::parse(&schedule.cron)
                    else {
                        continue;
                    };
                    if !kotone_script::schedule::cron::due_between(&cron, last, now) {
                        continue;
                    }
                    kotone_core::log::log(&format!(
                        "automation {}: scheduled run ({})",
                        automation.id, schedule.cron
                    ));
                    if let Err(e) =
                        run_saved(&app, &Caller::Kotone, &automation.id, &schedule.args, now)
                    {
                        kotone_core::log::log(&format!(
                            "automation {}: scheduled run failed: {e}",
                            automation.id
                        ));
                    }
                }
                last = now;
            }
        });
}

/// 她的提醒工具：“晚一会儿开始、只说一句”的程序（core 的 `schedule_reminder`，ADR 045 D3），不绑游戏窗口：
/// Kotone 自己在前台时也能安排，到点时游戏关了照样提醒。`delivery` 为空时用助手的默认方式。
pub fn schedule_reminder(
    app: &AppHandle,
    caller: &Caller,
    conversation: Option<&str>,
    text: String,
    delivery: Vec<DeliveryKind>,
    delay_seconds: u64,
) -> Result<Value, String> {
    let delivery = if delivery.is_empty() {
        app.state::<crate::SharedState>()
            .settings
            .read()
            .unwrap()
            .output
            .default_delivery
            .clone()
    } else {
        delivery
    };
    let due = kotone_core::clock::now_ms() + delay_seconds.saturating_mul(1_000);
    let run = scheduler(app)?.schedule_reminder(caller, conversation, &text, &delivery, due)?;
    Ok(scheduled_json(&run, None))
}
