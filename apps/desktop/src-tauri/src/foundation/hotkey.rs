//! 全局热键（Tauri 壳）：后端选择/回退/状态暴露（docs/development.md §3.6、§5.1）
//!
//! 端口在 core（`HotkeySource`）；两种实现：
//! - **LL 钩子**（kotone-platform-windows，Windows 默认）：WH_KEYBOARD_LL + WH_MOUSE_LL，
//!   解决 RegisterHotKey 在 LOL 等游戏前台不投递事件的问题；
//! - **RegisterHotKey**（tauri-plugin-global-shortcut，本文件 `PluginHotkeySource`）：
//!   依赖 AppHandle 故留在壳内；LL 钩子安装失败时回退，也是非 Windows 唯一实现。
//!
//! 对上层（TauriEmitter / IPC）签名不变：register/unregister/set_cancel_enabled/status。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use kotone_core::hotkey::{
    parse_hotkey, HookEvent, HotkeySource, KeyGate, HK_ASSISTANT, HK_AUTOMATION_STOP,
    HK_CHANNEL_CYCLE, HK_PP_CYCLE, HK_PP_TOGGLE, HK_RESEND_LAST, HK_RUNTIME_TOGGLE,
};
use kotone_core::hotkey_bindings::{legacy_by_id, CMD_CALL, CMD_TALK};
use kotone_core::hotkey_commands::{split_command, Edge};
use kotone_core::hotkey_options::{nth_id, split_nth, VoiceKeyMode};
use kotone_core::settings::HotkeyBackend;
use kotone_stt::hearing::orchestrator::Orchestrator;

pub use kotone_core::hotkey::HotkeyMode;

// 登记什么、谁先拿到键都照「设置 → 热键」那张表算（ADR 040）
use kotone_core::hotkey_table::{HintAt, Planned, HK_RECORD};

/// 当前生效的热键后端
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveBackend {
    None,
    /// WH_KEYBOARD_LL + WH_MOUSE_LL 低级键鼠钩子
    LlHook,
    /// RegisterHotKey（tauri-plugin-global-shortcut）
    Plugin,
}

fn uses_mouse_button(key: &str) -> bool {
    parse_hotkey(key).is_some_and(|spec| spec.is_mouse_button())
}

impl ActiveBackend {
    pub fn label(&self) -> &'static str {
        match self {
            ActiveBackend::None => "none",
            ActiveBackend::LlHook => "llhook",
            ActiveBackend::Plugin => "register",
        }
    }
}

/// 单个具名辅助热键的注册状态（设置页展示；未配置 / 未生效字段为 null）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedHotkeyStatus {
    /// 具名热键稳定 id（见 core HK_* 常量）
    pub id: String,
    /// 已生效组合；未配置 / 未生效为 null
    pub key: Option<String>,
    /// 最近一次失败信息（如与录制/其他具名热键冲突；成功/未配置为 null）
    pub error: Option<String>,
}

/// 热键注册状态（设置页展示用）：注册失败时暴露错误原因与当前后端
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyStatus {
    /// 当前是否处于已注册状态
    pub registered: bool,
    /// 当前注册的热键（未注册为 null）
    pub key: Option<String>,
    /// 最近一次注册失败信息（成功后清空）
    pub error: Option<String>,
    /// 当前生效后端：llhook / register / none
    pub backend: String,
    /// 具名辅助热键状态（含未配置项；按声明顺序稳定输出）
    pub named: Vec<NamedHotkeyStatus>,
}

/// 录入/启动前的输入环境自检结果。
///
/// `available=true` 表示 Win32 已接受探测输入，可以继续进入热键录入；
/// `hook_verified=false` 只表示合成事件未能闭环确认，随后仍由真实物理按键兜底验证，
/// 不能据此把正常环境误报为安全软件拦截。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputEnvironmentCheck {
    pub available: bool,
    pub hook_verified: bool,
    pub observed: usize,
    pub expected: usize,
    pub detail: Option<String>,
}

/// RegisterHotKey 热键源（tauri-plugin-global-shortcut）：依赖 AppHandle，留在壳内。
/// Esc 取消走「会话激活期间临时注册 Escape」策略（LL 钩子后端则内建处理）。
pub struct PluginHotkeySource {
    app: AppHandle,
    orch: Arc<Orchestrator>,
    current: Mutex<Option<Shortcut>>,
    /// 会话激活期间临时注册的 Esc 取消键
    cancel: Mutex<Option<Shortcut>>,
    /// 已注册的具名辅助热键：id → 全局快捷键
    named: Mutex<HashMap<String, Shortcut>>,
}

impl PluginHotkeySource {
    pub fn new(app: &AppHandle, orch: Arc<Orchestrator>) -> Self {
        Self {
            app: app.clone(),
            orch,
            current: Mutex::new(None),
            cancel: Mutex::new(None),
            named: Mutex::new(HashMap::new()),
        }
    }
}

impl HotkeySource for PluginHotkeySource {
    fn register(&self, key: &str, mode: HotkeyMode) -> Result<(), String> {
        self.unregister();
        let shortcut: Shortcut = key
            .parse()
            .map_err(|e| format!("无法解析热键「{key}」: {e}"))?;

        let orch = self.orch.clone();
        self.app
            .global_shortcut()
            .on_shortcut(shortcut, move |app, _sc, event| {
                kotone_core::log::log(&format!(
                    "hotkey fired: mode={mode:?} state={:?}",
                    event.state()
                ));
                let orch = orch.clone();
                match mode {
                    HotkeyMode::Hold => {
                        let pressed = event.state() == ShortcutState::Pressed;
                        dispatch_runtime_hotkey(
                            app,
                            &orch,
                            if pressed {
                                HookEvent::HoldPressed
                            } else {
                                HookEvent::HoldReleased
                            },
                        );
                    }
                    HotkeyMode::Toggle => {
                        if event.state() == ShortcutState::Pressed {
                            dispatch_runtime_hotkey(app, &orch, HookEvent::Toggle);
                        }
                    }
                }
            })
            .map_err(|e| {
                format!("注册热键「{key}」失败: {e}（键位可能被其他程序或其他 Kotone 实例占用）")
            })?;

        *self.current.lock().unwrap() = Some(shortcut);
        Ok(())
    }

    fn unregister(&self) {
        if let Some(sc) = self.current.lock().unwrap().take() {
            if let Err(e) = self.app.global_shortcut().unregister(sc) {
                kotone_core::log::log(&format!("注销热键失败: {e}"));
            }
        }
        self.clear_named_hotkeys();
    }

    /// 注册/更新/注销一个具名辅助热键（RegisterHotKey 后端）：同 id 幂等
    fn set_named_hotkey(&self, id: &str, combo: Option<&str>) -> Result<(), String> {
        self.set_named_hotkey_mode(id, combo, HotkeyMode::Toggle)
    }

    fn set_named_hotkey_mode(
        &self,
        id: &str,
        combo: Option<&str>,
        mode: HotkeyMode,
    ) -> Result<(), String> {
        if let Some(sc) = self.named.lock().unwrap().remove(id) {
            if let Err(e) = self.app.global_shortcut().unregister(sc) {
                kotone_core::log::log(&format!("注销具名热键失败: {e}"));
            }
        }
        let Some(combo) = combo.filter(|k| !k.trim().is_empty()) else {
            return Ok(());
        };
        let shortcut: Shortcut = combo
            .parse()
            .map_err(|e| format!("无法解析具名热键「{combo}」: {e}"))?;
        let orch = self.orch.clone();
        let id_owned = id.to_string();
        self.app
            .global_shortcut()
            .on_shortcut(shortcut, move |app, _sc, event| {
                if mode == HotkeyMode::Hold {
                    dispatch_runtime_hotkey(
                        app,
                        &orch,
                        HookEvent::NamedHold {
                            id: id_owned.clone(),
                            pressed: event.state() == ShortcutState::Pressed,
                        },
                    );
                } else if event.state() == ShortcutState::Pressed {
                    route_named_hotkey(app, &orch, &id_owned);
                }
            })
            .map_err(|e| format!("注册具名热键「{combo}」失败: {e}（键位可能被其他程序占用）"))?;
        self.named.lock().unwrap().insert(id.to_string(), shortcut);
        Ok(())
    }

    /// 注销全部具名热键（主热键与 Esc 取消不受影响）
    fn clear_named_hotkeys(&self) {
        let mut named = self.named.lock().unwrap();
        for (_, sc) in named.drain() {
            if let Err(e) = self.app.global_shortcut().unregister(sc) {
                kotone_core::log::log(&format!("注销具名热键失败: {e}"));
            }
        }
    }

    /// 会话激活期间临时注册 Esc 全局取消键；会话结束注销。
    /// 注册失败不致命（仍可通过悬浮窗/热键取消），仅记录日志。
    fn set_cancel_active(&self, active: bool) {
        let mut guard = self.cancel.lock().unwrap();
        match (active, guard.is_some()) {
            (true, false) => {
                let shortcut: Shortcut = match "Escape".parse() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let orch = self.orch.clone();
                let registered =
                    self.app
                        .global_shortcut()
                        .on_shortcut(shortcut, move |app, _sc, event| {
                            if event.state() == ShortcutState::Pressed {
                                let orch = orch.clone();
                                dispatch_runtime_hotkey(app, &orch, HookEvent::Cancel);
                            }
                        });
                match registered {
                    Ok(()) => *guard = Some(shortcut),
                    Err(e) => kotone_core::log::log(&format!("注册 Esc 取消键失败（不致命）: {e}")),
                }
            }
            (false, true) => {
                if let Some(sc) = guard.take() {
                    if let Err(e) = self.app.global_shortcut().unregister(sc) {
                        kotone_core::log::log(&format!("注销 Esc 取消键失败: {e}"));
                    }
                }
            }
            _ => {}
        }
    }
}

/// LL 钩子事件 → orchestrator（spawn 进 Tauri 的 tokio runtime）
#[cfg(windows)]
fn make_llhook_sink(
    app: AppHandle,
    orch: Arc<Orchestrator>,
) -> kotone_platform_windows::hotkey_ll::HookSink {
    Box::new(move |ev| {
        let orch = orch.clone();
        match ev {
            HookEvent::NamedHotkey { id } => route_named_hotkey(&app, &orch, &id),
            // 诊断事件（修饰键失配）：consumer 已记日志，业务不处理
            HookEvent::MainKeyMissed { .. } | HookEvent::NamedKeyMissed { .. } => {}
            event => dispatch_runtime_hotkey(&app, &orch, event),
        }
    })
}

/// 具名热键 id → 动作（id 由 core HK_* 常量声明；增量 = 加一个 arm）。
/// 两个后端（LL 钩子 sink 与 RegisterHotKey 回调）共用同一路由。
fn route_named_hotkey(app: &AppHandle, orch: &Arc<Orchestrator>, id: &str) {
    // 每个具名热键都留一行日志：热键「配置了但按下没反应」时，
    // 这行决定问题在输入链路（无日志）还是在业务侧（有日志没效果）。
    kotone_core::log::log(&format!("named hotkey fired: {id}"));
    // 应用级热键需要 AppHandle 才能加载 / 卸下本地识别，故与其它热键分开走：
    // 它不依赖“听”就绪没有。
    if id == HK_AUTOMATION_STOP {
        // 「停下」：自动化、琴音正在做的事、她派出的子会话和正在念的话一起停（ADR 028）。
        super::stop::stop_everything(app, "停下热键");
        return;
    }
    if id == HK_RUNTIME_TOGGLE {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            match super::hearing::toggle(&app).await {
                Ok(status) => {
                    kotone_core::log::log(&format!("hearing toggle hotkey: -> {}", status.phase))
                }
                Err(e) => kotone_core::log::log(&format!("hearing toggle hotkey: {e}")),
            }
        });
        return;
    }
    // 自己加的、不用听的（运行自动化……，ADR 040 第 3 期）：“听”没就绪也照样按
    if super::hotkey_run::is_custom(id) && !super::hotkey_run::needs_listening(app, id) {
        super::hotkey_run::press(app, id);
        return;
    }
    // 插件登记的调工具的命令（英雄联盟的一键喊话，ADR 041 第 3 期）：同样随应用登记、不用听
    if super::hotkey_run::press_command(app, id) {
        return;
    }
    dispatch_runtime_hotkey(app, orch, HookEvent::NamedHotkey { id: id.to_string() });
}

/// 主键位上的“说话”交给接在“听一句”后面的插件（第 4 步删主键位以后，说话和别的命令一样走具名热键）。
async fn hearing_main(orch: &Orchestrator, edge: Edge, ticket: u64) {
    if let Some((_, command)) = split_command(CMD_TALK) {
        orch.hearing_command(command, edge, Some(ticket)).await;
    }
}

/// 登记 id → 接在“听一句”后面那个插件的命令 id（`channel-cycle` → `voice-input.channel-cycle` → `channel-cycle`；
/// 第 2 个键起带 `~<n>`：`record~2` → `talk~2`，插件自己拆，ADR 054）；不是它的命令为 None。
fn hearing_command_of(orch: &Orchestrator, id: &str) -> Option<String> {
    hearing_command_for(orch.hearing_owner(), id)
}

fn hearing_command_for(owner: Option<&str>, id: &str) -> Option<String> {
    let (base, nth) = split_nth(id);
    let full = legacy_by_id(base).map_or(base, |legacy| legacy.command);
    let (source, command) = split_command(full)?;
    (Some(source) == owner).then(|| nth_id(command, nth))
}

/// 呼叫键（第 `nth` 个）按下 / 松开（ADR 054）：照这个键的方式。
/// - 通话中按下 = 挂断（ADR 033 D1），这一下的松开不再算；
/// - 她正在说时按下：先停下她，再开始听（ADR 029 §五）；
/// - 自动：按下照说一句就走，按着不判停，按了 `holdMs` 以上松开就交给她；按住说话：松开交给她；
///   录音笔再按一下才结束；说一句就走、一直听说完自动结束（正在听时按 = 说完了）；一直听接通通话。
async fn call_key(app: &AppHandle, orch: &Arc<Orchestrator>, nth: usize, edge: Edge, ticket: u64) {
    let (mode, timeout, hold_ms) = {
        let state = app.state::<crate::SharedState>();
        let settings = state.settings.read().unwrap();
        (
            settings
                .voice_key_mode(CMD_CALL, nth)
                .unwrap_or(VoiceKeyMode::OneShot),
            settings.assistant.wake.no_speech_timeout_ms,
            settings.hold_ms(),
        )
    };
    if edge == Edge::Release {
        match mode {
            VoiceKeyMode::Auto => {
                orch.call_assistant_release(Some(ticket), Some(hold_ms))
                    .await
            }
            VoiceKeyMode::Hold => orch.call_assistant_release(Some(ticket), None).await,
            _ => {}
        }
        return;
    }
    if crate::companion::call::active() {
        crate::companion::call::hang_up_by_key(app).await;
        return;
    }
    crate::companion::assistant::interrupt_before_call(app).await;
    match mode {
        VoiceKeyMode::Auto => orch.call_assistant_auto_press(Some(ticket), timeout).await,
        VoiceKeyMode::Hold => orch.call_assistant_hold_press(Some(ticket)).await,
        VoiceKeyMode::Dictation => orch.call_assistant_dictation(Some(ticket)).await,
        VoiceKeyMode::OneShot => orch.call_assistant(Some(ticket), timeout).await,
        VoiceKeyMode::Continuous => {
            orch.call_assistant(Some(ticket), timeout).await;
            // 选了一直听就接通（ADR 033）：这句说完以后一直在听，直到挂断
            crate::companion::call::start_for(app, true);
        }
    }
}

/// “听”没就绪时按了要听的热键（钩子已经放行，键照常传给游戏，D8）：按下那一下照登记计划在悬浮窗或气泡提示
/// 怎么启动；松开、不用提示的键什么都不做。要“听一句”的热键都这样（ADR 040 实施记录，主会话定的第 2 条）。
fn not_ready_press(app: &AppHandle, event: &HookEvent) {
    let id = match event {
        HookEvent::HoldPressed | HookEvent::Toggle => MAIN_ID,
        HookEvent::NamedHold { id, pressed: true } | HookEvent::NamedHotkey { id } => id.as_str(),
        _ => return,
    };
    let Some(at) = app.state::<HotkeyManager>().hint_at(id) else {
        return;
    };
    super::hearing::not_ready_hint(
        app,
        if at == HintAt::Overlay {
            super::hearing::HintKind::VoiceInput
        } else {
            super::hearing::HintKind::Call
        },
    );
}

/// 事件到达时记录“听”的入场与核心票据；加载 / 卸下、取消和重注册后拒绝旧输入。“听”没就绪时只提示（ADR 056：
/// 热键一直登记着，就绪只在这里和钩子里看）。
fn dispatch_runtime_hotkey(app: &AppHandle, orch: &Arc<Orchestrator>, event: HookEvent) {
    let Some(hearing) = app.try_state::<super::hearing::HearingManager>() else {
        return;
    };
    if event == HookEvent::Cancel {
        // Esc invalidates queued presses immediately. Keep admission paused until
        // cancel reaches the core, so a newer press cannot overtake that cancel.
        // This path never waits for the edge queue or an AI request to finish.
        let pause = hearing.pause_inputs();
        orch.invalidate_hotkey_inputs();
        let orch = orch.clone();
        tauri::async_runtime::spawn(async move {
            let _pause = pause;
            orch.cancel().await;
        });
        return;
    }
    // 和钩子读同一个原子量：钩子放行的这里只提示，钩子吞了的这里才交给会话
    if !super::hearing::ready_cached() {
        not_ready_press(app, &event);
        return;
    }
    let Some(runtime_ticket) = hearing.input_ticket() else {
        return;
    };
    let ticket = HotkeyInputTicket {
        runtime: runtime_ticket,
        core: orch.hotkey_input_ticket(),
    };
    // Press/release must reach the core in physical order. Spawning each edge
    // separately can schedule release first, leaving a short press recording.
    // Other actions (especially Esc) stay independent so they can cancel input.
    // 具名的按住热键（ADR 054）：呼叫键选了自动 / 按住说话、说话的第 2 个键起；按下 / 松开在 core 里按
    // `hold_input` 排队（松开等按下开好麦）
    let app = app.clone();
    let orch = orch.clone();
    tauri::async_runtime::spawn(async move {
        if !app
            .state::<super::hearing::HearingManager>()
            .accepts_input(ticket.runtime)
        {
            return;
        }
        match event {
            HookEvent::NamedHold { id, pressed } => {
                let edge = if pressed { Edge::Press } else { Edge::Release };
                let (base, nth) = split_nth(&id);
                if base == HK_ASSISTANT {
                    call_key(&app, &orch, nth, edge, ticket.core).await;
                } else if let Some(command) = hearing_command_of(&orch, &id) {
                    orch.hearing_command(&command, edge, Some(ticket.core))
                        .await;
                } else {
                    kotone_core::log::log(&format!("未知的按住热键: {id}"));
                }
            }
            // 主键位上的是“说话”（插件登记的按住命令）：按住还是按一下由插件照交互模式决定（ADR 040 D1）
            HookEvent::HoldPressed | HookEvent::Toggle => {
                hearing_main(&orch, Edge::Press, ticket.core).await
            }
            HookEvent::HoldReleased => hearing_main(&orch, Edge::Release, ticket.core).await,
            HookEvent::Cancel => unreachable!("cancel bypasses queued input"),
            HookEvent::NamedHotkey { id } => match id.as_str() {
                // 呼叫键（按一下的方式：说一句就走、录音笔、一直听；第 2 个键起是 `assistant~<n>`）
                other if split_nth(other).0 == HK_ASSISTANT => {
                    call_key(&app, &orch, split_nth(other).1, Edge::Press, ticket.core).await
                }
                // 自己加的、要听的（快捷指令：替你跟她说一句，不经过语音识别，ADR 040 第 3 期）
                other if super::hotkey_run::is_custom(other) => {
                    super::hotkey_run::press(&app, other)
                }
                // 插件登记的命令：接在“听一句”后面的那个插件的，经本体转给它（ADR 040 D1）
                other => match hearing_command_of(&orch, other) {
                    Some(command) => {
                        orch.hearing_command(&command, Edge::Press, Some(ticket.core))
                            .await
                    }
                    None => kotone_core::log::log(&format!("未知具名热键: {id}")),
                },
            },
            HookEvent::MainKeyMissed { .. } | HookEvent::NamedKeyMissed { .. } => {}
        }
    });
}

#[derive(Clone, Copy)]
struct HotkeyInputTicket {
    runtime: u64,
    core: u64,
}

/// `hotkeys.status` 的 `named[]` 和设置页按 id 查状态的顺序（第 1 期起的 id；“说话”占主键位，状态在 `key` 里）。
/// 登记计划里不在这里的（插件新加的命令、自己加的 `custom.<id>`）接在后面。第 3 期以前快捷指令的
/// `quick-message-1`…`8` 固定在这里，现在每条用自己的 id（ADR 040 第 3 期，`docs/tool-service.md`）。
const KNOWN_NAMED_HOTKEYS: &[&str] = &[
    HK_ASSISTANT,
    HK_CHANNEL_CYCLE,
    HK_RESEND_LAST,
    HK_PP_TOGGLE,
    HK_PP_CYCLE,
    HK_RUNTIME_TOGGLE,
    HK_AUTOMATION_STOP,
];

/// “说话”占的主键位（登记计划里的 id）。第 2 期第 4 步真机跑完以后删掉主键位，说话改成具名按住。
const MAIN_ID: &str = HK_RECORD;

/// 一条要落到后端的具名热键。
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    id: String,
    combo: String,
    mode: HotkeyMode,
    /// 什么时候管用（ADR 054）：门关着时键原样放行，只有低层钩子做得到。
    gate: KeyGate,
    /// 登记计划里的错误（撞了 Esc、被前面的占了……）：有就不登记，记进状态。
    error: Option<String>,
}

fn entry(planned: &Planned) -> Entry {
    Entry {
        id: planned.id.clone(),
        combo: planned.combo.clone(),
        mode: if planned.hold {
            HotkeyMode::Hold
        } else {
            HotkeyMode::Toggle
        },
        gate: planned.when.gate(),
        error: planned.error.clone(),
    }
}

/// 登记计划（表的顺序 = 谁先拿到键；冲突、Esc、插件关着都在里面算好，ADR 040 D6）。
fn plan_from(settings: &kotone_core::settings::Settings) -> Vec<Planned> {
    super::hotkey_table_cmd::registration_plan(settings)
}

/// 要“听”的具名热键（不含说话：它占主键位）：一直登记着，“听”没就绪时钩子放行（ADR 056）。
fn runtime_entries(plan: &[Planned]) -> Vec<Entry> {
    plan.iter()
        .filter(|p| !p.always && p.id != MAIN_ID)
        .map(entry)
        .collect()
}

/// 不用“听”的（停下热键、加载 / 卸下本地识别、运行自动化……）：“听”没就绪也吞、也照常按。
fn app_entries(plan: &[Planned]) -> Vec<Entry> {
    plan.iter().filter(|p| p.always).map(entry).collect()
}

/// 说话（主键位）要不要“听”：计划里有它、而且不是不用听的那种。要听的主键在低层钩子上标“要听”（没就绪时放行）。
fn main_needs_hearing(main: Option<&Planned>) -> bool {
    main.is_some_and(|p| !p.always)
}

/// 这个键现在落不落到后端（ADR 056：热键一直登记着）。低层钩子放得了行：一直登记，要听的标上“要听”，“听”没就绪时
/// 钩子放行、按了只提示；RegisterHotKey 吞键、放行不了：要听的键在“听”没就绪时先不登记（键照常给游戏，就绪了
/// [`HotkeyManager::hearing_ready_changed`] 再登记）。不用听的一直登记。
fn registers_now(backend: ActiveBackend, needs_hearing: bool, hearing_ready: bool) -> bool {
    backend == ActiveBackend::LlHook || !needs_hearing || hearing_ready
}

/// 后端上实际登记了什么（[`HotkeyManager::status`] 照它和“听”就绪没有报状态）。
#[derive(Debug, Clone, Default)]
struct Registered {
    backend: Option<ActiveBackend>,
    key: Option<String>,
    error: Option<String>,
    named: HashMap<String, Option<String>>,
    named_errors: HashMap<String, Option<String>>,
    app_named: HashMap<String, Option<String>>,
    app_errors: HashMap<String, Option<String>>,
}

/// 注册状态，`hearing_ready` 是“听”就绪没有。要听的键一直登记着（ADR 056），但没就绪时钩子放行、按了只提示：
/// 对玩家来说还没生效。所以没就绪时照以前“识别没在跑”的样子报（主键、要听的具名热键没有键、后端 none），
/// 设置页照旧显示“启动本地语音识别后生效”；不用听的（停下……）照常报。
fn status_from(registered: &Registered, hearing_ready: bool) -> HotkeyStatus {
    let backend = registered.backend.unwrap_or(ActiveBackend::None);
    let key = registered.key.clone().filter(|_| hearing_ready);
    let named = &registered.named;
    let errors = &registered.named_errors;
    let app_named = &registered.app_named;
    let app_errors = &registered.app_errors;
    // 状态顺序照旧（设置页按 id 查）；计划里新加、不在旧清单里的接在后面（没就绪时要听的不列）
    let mut ids: Vec<String> = KNOWN_NAMED_HOTKEYS
        .iter()
        .map(|id| id.to_string())
        .collect();
    let listed = named.keys().filter(|_| hearing_ready);
    for id in listed.chain(app_named.keys()) {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    let named_status = ids
        .into_iter()
        .map(|id| {
            // 应用级热键单独存放（不随“听”变），状态合并输出给设置页
            let (key, error) = if app_named.contains_key(&id) {
                (
                    app_named.get(&id).cloned().flatten(),
                    app_errors.get(&id).cloned().flatten(),
                )
            } else if hearing_ready {
                (
                    named.get(&id).cloned().flatten(),
                    errors.get(&id).cloned().flatten(),
                )
            } else {
                (None, None)
            };
            NamedHotkeyStatus { key, error, id }
        })
        .collect();
    let backend = if hearing_ready {
        backend
    } else {
        ActiveBackend::None
    };
    HotkeyStatus {
        registered: backend != ActiveBackend::None,
        key,
        error: registered.error.clone(),
        backend: backend.label().to_string(),
        named: named_status,
    }
}

/// “听”没就绪时按了会提示的：(登记 id, 键, 在哪提示)。被前面的占了键的不提示（也没登记）。测试用（登记用带门的那个）。
#[cfg(test)]
fn hint_entries(plan: &[Planned]) -> Vec<(String, String, HintAt)> {
    hint_entries_gated(plan)
        .into_iter()
        .map(|(id, combo, at, _)| (id, combo, at))
        .collect()
}

/// 同上，带门（只在游戏里管用的键，不在游戏里时钩子不报，也就不提示）。
fn hint_entries_gated(plan: &[Planned]) -> Vec<(String, String, HintAt, KeyGate)> {
    plan.iter()
        .filter(|p| !p.always && p.error.is_none())
        .filter_map(|p| {
            p.hint
                .map(|at| (p.id.clone(), p.combo.clone(), at, p.when.gate()))
        })
        .collect()
}

/// 运行期具名热键清单（状态顺序；没登记的键为空）：测试用。
#[cfg(test)]
fn named_list_from(
    settings: &kotone_core::settings::Settings,
) -> Vec<(String, String, HotkeyMode)> {
    let plan = plan_from(settings);
    let runtime = runtime_entries(&plan);
    let always: Vec<&str> = [HK_RUNTIME_TOGGLE, HK_AUTOMATION_STOP].to_vec();
    let mut list: Vec<(String, String, HotkeyMode)> = KNOWN_NAMED_HOTKEYS
        .iter()
        .filter(|id| !always.contains(id))
        .map(|id| match runtime.iter().find(|e| e.id == *id) {
            Some(e) => (e.id.clone(), e.combo.clone(), e.mode),
            None => (id.to_string(), String::new(), HotkeyMode::Toggle),
        })
        .collect();
    for e in runtime
        .iter()
        .filter(|e| !KNOWN_NAMED_HOTKEYS.contains(&e.id.as_str()))
    {
        list.push((e.id.clone(), e.combo.clone(), e.mode));
    }
    list
}

/// 测试用：运行期具名热键（id, 组合）。
#[cfg(test)]
pub(crate) fn named_list_for_tests(
    settings: &kotone_core::settings::Settings,
) -> Vec<(String, String)> {
    named_list_from(settings)
        .into_iter()
        .map(|(id, combo, _)| (id, combo))
        .collect()
}

/// 热键管理器：后端选择/回退 + 状态暴露；对上层签名不变
pub struct HotkeyManager {
    /// RegisterHotKey 热键源（回退路径 + 非 Windows）
    plugin: PluginHotkeySource,
    /// LL 钩子热键源（Windows 默认）
    #[cfg(windows)]
    llhook: kotone_platform_windows::hotkey_ll::LlHookSource,
    /// 当前生效后端
    backend: Mutex<ActiveBackend>,
    /// 当前注册的热键名（两个后端通用）
    registered_key: Mutex<Option<String>>,
    /// 最近一次注册失败信息（设置页提示「可能被其他程序/实例占用」）
    last_error: Mutex<Option<String>>,
    /// 已生效的具名辅助热键：id → 已注册组合（空串 = 未配置）
    named: Mutex<HashMap<String, Option<String>>>,
    /// 具名热键最近一次失败信息：id → 错误（冲突/注册失败；成功/未配置为 None）
    named_errors: Mutex<HashMap<String, Option<String>>>,
    /// 应用级具名热键（runtime 未运行也生效）：id → 已生效组合
    app_named: Mutex<HashMap<String, Option<String>>>,
    /// 应用级具名热键的失败信息（冲突/钩子与插件都注册失败）
    app_named_errors: Mutex<HashMap<String, Option<String>>>,
    /// 应用级具名热键的门（ADR 054：只在游戏里管用的键）：id → 门；重新落回后端时用。
    app_gates: Mutex<HashMap<String, KeyGate>>,
    /// “听”没就绪时按了在哪提示：登记 id → 在哪（要听的键才有；登记时照计划算好）
    hint_targets: Mutex<HashMap<String, HintAt>>,
}

impl HotkeyManager {
    pub fn new(app: &AppHandle, orch: Arc<Orchestrator>) -> Self {
        Self {
            plugin: PluginHotkeySource::new(app, orch.clone()),
            #[cfg(windows)]
            llhook: kotone_platform_windows::hotkey_ll::LlHookSource::new(make_llhook_sink(
                app.clone(),
                orch,
            )),
            backend: Mutex::new(ActiveBackend::None),
            registered_key: Mutex::new(None),
            last_error: Mutex::new(None),
            named: Mutex::new(HashMap::new()),
            named_errors: Mutex::new(HashMap::new()),
            app_named: Mutex::new(HashMap::new()),
            app_named_errors: Mutex::new(HashMap::new()),
            app_gates: Mutex::new(HashMap::new()),
            hint_targets: Mutex::new(HashMap::new()),
        }
    }

    /// “听”没就绪时按了这个登记 id 在哪提示（不用提示的为 None）。
    fn hint_at(&self, id: &str) -> Option<HintAt> {
        self.hint_targets.lock().unwrap().get(id).copied()
    }

    /// “听”的就绪变了（`hearing::snapshot_and_emit`）：低层钩子自己读原子量，不用动；RegisterHotKey 后端放行
    /// 不了键，没就绪时不登记要听的键，就绪了再登记（和以前“启动以后才登记”一样，键在没就绪时照常给游戏）。
    pub fn hearing_ready_changed(&self, app: &AppHandle) {
        if *self.backend.lock().unwrap() != ActiveBackend::Plugin {
            return;
        }
        // 推送状态的地方可能正拿着配置锁（迁移模型目录……）：放到后台，等它放开再登记
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let (Some(state), Some(hearing), Some(hotkeys)) = (
                app.try_state::<crate::SharedState>(),
                app.try_state::<super::hearing::HearingManager>(),
                app.try_state::<HotkeyManager>(),
            ) else {
                return;
            };
            let _configuration = hearing.configuration_guard();
            let settings = state.settings.read().unwrap().clone();
            if let Err(e) = hotkeys.register_with_settings(
                &app,
                &settings.hotkey.key,
                kotone_core::hotkey_options::effective_hotkey_mode(&settings),
                &settings,
            ) {
                kotone_core::log::log(&format!("“听”就绪变了，重新登记热键失败: {e}"));
            }
        });
    }

    /// 用显式配置注册热键。设置事务在内存发布 next 之前调用此方法，避免注册过程
    /// 再从 SharedState 读到 old，导致主热键与频道/重发热键来自不同配置版本。
    ///
    /// 登记什么照登记计划（`hotkey_table::registration_plan`，ADR 040）：“说话”占主键位（`mode` 是它的交互模式），
    /// 其余要听的是具名热键。`key` 是旧参数（就是 `hotkey.key`，热键表里说话那条的镜像），以计划为准。
    ///
    /// 和“听”就绪没有无关（ADR 056：热键一直登记着）：低层钩子上要听的键都标上“要听”，没就绪时钩子放行、事件照发
    /// （按了只提示）。RegisterHotKey 后端放行不了，没就绪时先不登记要听的键（[`Self::hearing_ready_changed`] 再补）。
    pub fn register_with_settings(
        &self,
        app: &AppHandle,
        key: &str,
        mode: HotkeyMode,
        settings: &kotone_core::settings::Settings,
    ) -> Result<(), String> {
        self.unregister(app)?;
        let _ = key;
        // 主键按住还是按一下：调用方给的是 `effective_hotkey_mode`（说话的第一个键写了方式时已经照它）
        let plan = plan_from(settings);
        // 语音输入插件关着（ADR 038）：计划里没有说话，主键空着，呼叫键这些具名热键照常；
        // 钩子照样跑（主键停用、全部放行，会话中的 Esc 取消照常）。说话的键被前面的占了、撞了 Esc 时也不登记。
        let main = plan.iter().find(|p| p.id == MAIN_ID);
        let main_error = main.and_then(|p| p.error.clone());
        let key = main
            .filter(|p| p.error.is_none())
            .map(|p| p.combo.clone())
            .unwrap_or_default();
        let voice_on = !key.is_empty();
        let named = runtime_entries(&plan);
        let pref = settings.hotkey_backend;
        // 没就绪时按了在哪提示（主键 = 说话，在悬浮窗；呼叫键、快捷指令在气泡）
        *self.hint_targets.lock().unwrap() = hint_entries_gated(&plan)
            .into_iter()
            .map(|(id, _, at, _)| (id, at))
            .collect();
        let main_needs_hearing = main_needs_hearing(main);
        // 这一次登记照同一份“听”就绪没有（RegisterHotKey 后端：要听的键没就绪时先不登记）
        let hearing_ready = super::hearing::ready_cached();

        // 说话的第一个键带了方式 / 什么时候管用（ADR 054）
        let main_gate = main.map_or(KeyGate::Always, |p| p.when.gate());

        #[cfg(windows)]
        let requires_llhook = plan
            .iter()
            .any(|p| p.error.is_none() && (uses_mouse_button(&p.combo) || !p.when.is_always()));

        #[cfg(windows)]
        if pref != HotkeyBackend::Register || requires_llhook {
            if requires_llhook && pref == HotkeyBackend::Register {
                kotone_core::log::log(
                    "鼠标侧键、只在游戏里管用的键不受 RegisterHotKey 支持，已强制使用低层键鼠钩子",
                );
            }
            let registered = if voice_on {
                self.llhook
                    .register(&key, mode)
                    .and_then(|()| self.llhook.set_main_gate(main_gate))
                    .map(|()| self.llhook.set_main_needs_hearing(main_needs_hearing))
            } else {
                self.llhook.register_without_main()
            };
            match registered {
                Ok(()) => {
                    kotone_core::log::log(&format!(
                        "hotkey backend=llhook registered ok: {key} ({mode:?})"
                    ));
                    *self.backend.lock().unwrap() = ActiveBackend::LlHook;
                    *self.registered_key.lock().unwrap() = voice_on.then(|| key.clone());
                    *self.last_error.lock().unwrap() = main_error;
                    self.apply_named(&named, hearing_ready);
                    return Ok(());
                }
                Err(e) => {
                    if requires_llhook {
                        let msg = format!(
                            "鼠标侧键、只在游戏里管用的热键需要低层键鼠钩子，但钩子注册失败：{e}。\
                             请将 Kotone 加入安全软件信任区后重试"
                        );
                        kotone_core::log::log(&format!("hotkey register FAILED: {msg}"));
                        *self.last_error.lock().unwrap() = Some(msg.clone());
                        return Err(msg);
                    }
                    kotone_core::log::log(&format!("llhook 后端不可用，回退 RegisterHotKey: {e}"));
                }
            }
        }

        // RegisterHotKey 吞键、放行不了：“听”没就绪时要听的主键先不登记（键照常给游戏，就绪了再登记）
        let main_now =
            voice_on && registers_now(ActiveBackend::Plugin, main_needs_hearing, hearing_ready);
        let registered = if main_now {
            self.plugin
                .register(&key, mode)
                .and_then(|()| self.plugin.set_main_gate(main_gate))
        } else {
            self.plugin.unregister();
            Ok(())
        };
        match registered {
            Ok(()) => {
                kotone_core::log::log(&format!(
                    "hotkey backend=register registered ok: {key} ({mode:?})"
                ));
                *self.backend.lock().unwrap() = ActiveBackend::Plugin;
                *self.registered_key.lock().unwrap() = main_now.then(|| key.clone());
                *self.last_error.lock().unwrap() = main_error;
                self.apply_named(&named, hearing_ready);
                Ok(())
            }
            Err(msg) => {
                kotone_core::log::log(&format!("hotkey register FAILED: {msg}"));
                *self.last_error.lock().unwrap() = Some(msg.clone());
                Err(msg)
            }
        }
    }

    /// 注销当前热键（两个后端都停；重新登记前调）。应用级热键不在此列：末尾重新落回后端。
    pub fn unregister(&self, _app: &AppHandle) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.llhook.unregister();
            self.llhook.clear_named_hotkeys();
        }
        self.plugin.unregister();
        *self.backend.lock().unwrap() = ActiveBackend::None;
        *self.registered_key.lock().unwrap() = None;
        self.named.lock().unwrap().clear();
        self.named_errors.lock().unwrap().clear();
        self.reapply_app_named();
        Ok(())
    }

    // ---------- 应用级具名热键（runtime 未运行也生效） ----------

    /// 不用听的热键（登记计划里 `always` 的：停下热键、加载 / 卸下本地识别）。与要听的具名热键不同，
    /// 它由设置事务直接驱动，不参与 `apply_named` 的清单重放。
    ///
    /// 注册失败不回滚配置（与具名热键一致）：错误记入状态由设置页展示，
    /// 用户可据此换键，而不是连保存都做不到。
    pub fn apply_app_hotkeys(&self, settings: &kotone_core::settings::Settings) {
        let entries = app_entries(&plan_from(settings));
        let mut applied: HashMap<String, Option<String>> = HashMap::new();
        let mut errors: HashMap<String, Option<String>> = HashMap::new();
        // 不再登记的（清掉了键、被前面的占了）先摘掉
        let previous: Vec<String> = self.app_named.lock().unwrap().keys().cloned().collect();
        for id in previous {
            if !entries.iter().any(|e| e.id == id && e.error.is_none()) {
                self.clear_app_hotkey(&id);
            }
        }
        for e in entries {
            if let Some(error) = e.error {
                kotone_core::log::log(&format!("app hotkey {} 没登记：{error}", e.id));
                self.clear_app_hotkey(&e.id);
                applied.insert(e.id.clone(), None);
                errors.insert(e.id, Some(error));
                continue;
            }
            self.app_gates.lock().unwrap().insert(e.id.clone(), e.gate);
            match self.register_app_hotkey(&e.id, &e.combo) {
                Ok(()) => {
                    applied.insert(e.id.clone(), Some(e.combo));
                    errors.insert(e.id, None);
                }
                Err(err) => {
                    kotone_core::log::log(&format!("app hotkey {} register FAILED: {err}", e.id));
                    applied.insert(e.id.clone(), None);
                    errors.insert(e.id, Some(err));
                }
            }
        }
        *self.app_named.lock().unwrap() = applied;
        *self.app_named_errors.lock().unwrap() = errors;
    }

    /// 注册单个应用级热键：优先低层钩子（游戏前台也能收到——本热键的主要用途
    /// 正是「在游戏里启动 / 停止 Kotone」），钩子不可用时回退 RegisterHotKey。
    /// 和别的热键撞不撞在登记计划里算过了（ADR 040 D6），这里只管落到后端。
    fn register_app_hotkey(&self, id: &str, combo: &str) -> Result<(), String> {
        let gate = self
            .app_gates
            .lock()
            .unwrap()
            .get(id)
            .copied()
            .unwrap_or_default();
        #[cfg(windows)]
        {
            match self.llhook.ensure_hook_ready() {
                Ok(()) => match self.llhook.set_named_hotkey_gated(
                    id,
                    Some(combo),
                    HotkeyMode::Toggle,
                    gate,
                ) {
                    Ok(()) => {
                        // 摘掉插件后端可能残留的同 id 注册，避免同一键在两个后端各触发一次
                        let _ = self.plugin.set_named_hotkey(id, None);
                        kotone_core::log::log(&format!(
                            "app hotkey {id} registered on llhook: {combo}"
                        ));
                        return Ok(());
                    }
                    Err(e) => kotone_core::log::log(&format!(
                        "app hotkey {id} llhook failed: {e}；回退 RegisterHotKey"
                    )),
                },
                Err(e) => kotone_core::log::log(&format!(
                    "llhook 不可用（{e}），应用级热键回退 RegisterHotKey"
                )),
            }
            // 回退路径先把钩子侧的残留摘干净（双后端同时命中 = 触发两次 = 白按）
            let _ = self.llhook.set_named_hotkey(id, None);
        }
        self.plugin
            .set_named_hotkey_gated(id, Some(combo), HotkeyMode::Toggle, gate)
            .map_err(|e| format!("注册热键「{combo}」失败: {e}（键位可能被其他程序占用）"))
    }

    /// 从两个后端都摘掉一个应用级热键（不关心它当初落在哪个后端）
    fn clear_app_hotkey(&self, id: &str) {
        #[cfg(windows)]
        let _ = self.llhook.set_named_hotkey(id, None);
        let _ = self.plugin.set_named_hotkey(id, None);
    }

    /// 把已生效的应用级热键重新落到后端：清空具名热键 / 注销主热键之后调用
    /// （`clear_named_hotkeys` 会把它们一并清掉）。
    fn reapply_app_named(&self) {
        let combos: Vec<(String, String)> = self
            .app_named
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(id, combo)| combo.as_ref().map(|c| (id.clone(), c.clone())))
            .collect();
        if combos.is_empty() {
            return;
        }
        for (id, combo) in combos {
            if let Err(e) = self.register_app_hotkey(&id, &combo) {
                kotone_core::log::log(&format!("app hotkey {id} re-register FAILED: {e}"));
                self.app_named.lock().unwrap().insert(id.clone(), None);
                self.app_named_errors.lock().unwrap().insert(id, Some(e));
            }
        }
    }

    /// 落下全部运行期具名热键（主热键注册成功后按当前生效后端应用）。谁先拿到键、撞没撞 Esc 在登记计划里
    /// 算好了（声明顺序 = 表的顺序，ADR 040 D6）：计划里有错误的不登记，错误记入对应 id（设置页展示）。
    /// 这些都是要听的键：落不落、标不标“要听”照 [`registers_now`]（`hearing_ready` 是这一次登记看到的就绪）。
    fn apply_named(&self, named: &[Entry], hearing_ready: bool) {
        let backend = *self.backend.lock().unwrap();
        let mut applied: HashMap<String, Option<String>> = HashMap::new();
        let mut errors: HashMap<String, Option<String>> = HashMap::new();
        // 先清空后端全部具名热键，再按新清单重放（幂等重注册）
        {
            #[cfg(windows)]
            {
                if backend == ActiveBackend::LlHook {
                    self.llhook.clear_named_hotkeys();
                } else {
                    self.plugin.clear_named_hotkeys();
                }
            }
            #[cfg(not(windows))]
            self.plugin.clear_named_hotkeys();
        }
        for e in named {
            if let Some(error) = &e.error {
                kotone_core::log::log(&format!("named hotkey {} 没登记：{error}", e.id));
                applied.insert(e.id.clone(), None);
                errors.insert(e.id.clone(), Some(error.clone()));
                continue;
            }
            // RegisterHotKey 吞键、放行不了：“听”没就绪时要听的键先不登记（就绪了 hearing_ready_changed 再登记）
            if !registers_now(backend, true, hearing_ready) {
                applied.insert(e.id.clone(), None);
                errors.insert(e.id.clone(), None);
                continue;
            }
            let res = {
                #[cfg(windows)]
                {
                    if backend == ActiveBackend::LlHook {
                        // 要听的键（ADR 056）：“听”没就绪时钩子放行、事件照发
                        self.llhook
                            .set_named_hotkey_gated(&e.id, Some(&e.combo), e.mode, e.gate)
                            .map(|()| self.llhook.set_needs_hearing(&e.id, true))
                    } else {
                        self.plugin
                            .set_named_hotkey_gated(&e.id, Some(&e.combo), e.mode, e.gate)
                    }
                }
                #[cfg(not(windows))]
                {
                    let _ = backend;
                    self.plugin
                        .set_named_hotkey_gated(&e.id, Some(&e.combo), e.mode, e.gate)
                }
            };
            match res {
                Ok(()) => {
                    kotone_core::log::log(&format!(
                        "named hotkey {} registered: {}",
                        e.id, e.combo
                    ));
                    applied.insert(e.id.clone(), Some(e.combo.clone()));
                    errors.insert(e.id.clone(), None);
                }
                Err(err) => {
                    kotone_core::log::log(&format!("named hotkey {} register FAILED: {err}", e.id));
                    applied.insert(e.id.clone(), None);
                    errors.insert(e.id.clone(), Some(err));
                }
            }
        }
        *self.named.lock().unwrap() = applied;
        *self.named_errors.lock().unwrap() = errors;
        // 上面的 clear_named_hotkeys 会把应用级热键一并清掉，这里补回去
        self.reapply_app_named();
    }

    /// 会话激活期间的 Esc 取消：按当前生效后端路由
    pub fn set_cancel_enabled(&self, _app: &AppHandle, enabled: bool) {
        #[cfg(windows)]
        if *self.backend.lock().unwrap() == ActiveBackend::LlHook {
            self.llhook.set_cancel_active(enabled);
            return;
        }
        self.plugin.set_cancel_active(enabled);
    }

    /// 注册状态快照（设置页热键分区展示注册失败原因与当前后端）
    pub fn status(&self) -> HotkeyStatus {
        self.status_with(super::hearing::ready_cached())
    }

    /// 注册状态，`hearing_ready` 是“听”就绪没有（照 [`status_from`] 报）。
    fn status_with(&self, hearing_ready: bool) -> HotkeyStatus {
        let registered = Registered {
            backend: Some(*self.backend.lock().unwrap()),
            key: self.registered_key.lock().unwrap().clone(),
            error: self.last_error.lock().unwrap().clone(),
            ..Default::default()
        };
        let registered = {
            let named = self.named.lock().unwrap();
            let errors = self.named_errors.lock().unwrap();
            let app_named = self.app_named.lock().unwrap();
            let app_errors = self.app_named_errors.lock().unwrap();
            Registered {
                named: named.clone(),
                named_errors: errors.clone(),
                app_named: app_named.clone(),
                app_errors: app_errors.clone(),
                ..registered
            }
        };
        status_from(&registered, hearing_ready)
    }

    /// 真正落在后端的（不管“听”就绪没有）：诊断和测试用。
    pub fn registered_backend(&self) -> &'static str {
        self.backend.lock().unwrap().label()
    }

    /// 独立输入环境自检：可由首启向导等流程主动调用，不要求用户先点击热键录入。
    ///
    /// 明确的 hook 安装失败或 SendInput 少发事件返回 `available=false`，供前端提前
    /// 提示 360/火绒信任区；合成事件未回环属于不确定结果，不能硬拦，真实物理键
    /// 会在 capture 阶段继续验证。
    pub fn check_input_environment(&self) -> InputEnvironmentCheck {
        #[cfg(windows)]
        {
            use kotone_platform_windows::hotkey_ll::ProbeOutcome;

            let result = match self
                .llhook
                .probe_available(std::time::Duration::from_millis(750))
            {
                Ok(ProbeOutcome::Verified) => InputEnvironmentCheck {
                    available: true,
                    hook_verified: true,
                    observed: 2,
                    expected: 2,
                    detail: None,
                },
                Ok(ProbeOutcome::Inconclusive { observed, expected }) => InputEnvironmentCheck {
                    available: true,
                    hook_verified: false,
                    observed,
                    expected,
                    detail: Some(format!(
                        "SendInput 已发出，但低级键盘钩子只收到 {observed}/{expected} 个探测事件；\
                             将在实际录入按键时继续验证"
                    )),
                },
                Err(detail) => InputEnvironmentCheck {
                    available: false,
                    hook_verified: false,
                    observed: 0,
                    expected: 2,
                    detail: Some(detail),
                },
            };
            kotone_core::log::log(&format!(
                "input environment preflight: available={} hook_verified={} observed={}/{} detail={}",
                result.available,
                result.hook_verified,
                result.observed,
                result.expected,
                result.detail.as_deref().unwrap_or("none")
            ));
            result
        }
        #[cfg(not(windows))]
        InputEnvironmentCheck {
            available: false,
            hook_verified: false,
            observed: 0,
            expected: 0,
            detail: Some("当前平台暂不支持低级键盘钩子与 SendInput 自检".into()),
        }
    }

    /// 开始热键捕获（设置页「点击录入」）：LL 钩子捕获下一个键盘组合或鼠标侧键，
    /// 结果经 `kotone://hotkey-capture` 事件推送（{combo} / {cancelled} / {timeout}）。
    /// 捕获期间正常热键匹配暂停（matcher 吞掉录入主键、不产生会话事件）。
    pub fn start_capture(&self, app: AppHandle) -> Result<(), String> {
        #[cfg(windows)]
        {
            use kotone_platform_windows::hotkey_ll::CaptureResult;
            let cb = Box::new(move |result: CaptureResult| {
                let payload = match result {
                    CaptureResult::Captured(spec) => {
                        serde_json::json!({ "combo": spec.combo_name() })
                    }
                    CaptureResult::Cancelled => serde_json::json!({ "cancelled": true }),
                    CaptureResult::Timeout => serde_json::json!({ "timeout": true }),
                };
                if let Err(e) = app.emit("kotone://hotkey-capture", payload) {
                    kotone_core::log::log(&format!("hotkey-capture 事件推送失败: {e}"));
                }
            });
            self.llhook
                .capture_next(cb, std::time::Duration::from_secs(10))
                .map_err(|detail| {
                    format!(
                        "低级键鼠钩子自检未通过，暂时无法录入热键。\
                         可能是 360、火绒等安全软件拦截了输入钩子或模拟输入；\
                         请将 Kotone 加入信任区后重试。检测详情：{detail}"
                    )
                })
        }
        #[cfg(not(windows))]
        Err("当前平台不支持热键录入捕获".into())
    }

    /// 取消进行中的热键捕获（设置页关闭/重新点击的兜底）
    pub fn cancel_capture(&self) {
        #[cfg(windows)]
        self.llhook.cancel_capture();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_button_in_any_hotkey_requires_llhook() {
        assert!(uses_mouse_button("Mouse4"));
        assert!(uses_mouse_button("Ctrl+Mouse5"));
        assert!(uses_mouse_button("XButton1"));
        assert!(!uses_mouse_button("Shift+F9") && !uses_mouse_button(""));
    }

    /// 几条快捷指令（跟她说一句），id 是 `q0`、`q1`……，键 Ctrl+F1……
    fn quick_messages(count: usize) -> Vec<kotone_core::assistant::QuickMessage> {
        (0..count)
            .map(|i| kotone_core::assistant::QuickMessage {
                id: format!("q{i}"),
                text: "集合".into(),
                hotkey: format!("Ctrl+F{}", i + 1),
                ..Default::default()
            })
            .collect()
    }

    /// 计划里要登记的每个具名热键都在状态清单里：设置页按 id 查注册状态，
    /// 漏一个就会出现「配置了但看不到状态」的静默失效（自己加的接在后面，id 是 `custom.<id>`）。
    /// 识别没跑也登记的正好是停下、启停识别和不用听的自己加的（运行自动化）。
    #[test]
    fn every_planned_hotkey_has_a_status_slot() {
        let mut settings = kotone_core::settings::Settings {
            channel_cycle_hotkey: "Shift+CapsLock".into(),
            resend_last_hotkey: "Alt+F6".into(),
            toggle_post_processing_hotkey: "Alt+F7".into(),
            cycle_post_processing_hotkey: "Alt+F8".into(),
            runtime_toggle_hotkey: "Ctrl+Alt+K".into(),
            ..Default::default()
        };
        settings.assistant.companion.quick_messages = quick_messages(8);
        settings.assistant.companion.quick_messages[7].automation_id = "auto-1".into();
        let plan = plan_from(&settings);
        for p in &plan {
            assert!(p.error.is_none(), "{} {:?}", p.id, p.error);
            assert!(
                p.id == MAIN_ID
                    || KNOWN_NAMED_HOTKEYS.contains(&p.id.as_str())
                    || crate::foundation::hotkey_run::is_custom(&p.id),
                "{} 不在状态清单里",
                p.id
            );
        }
        let app: Vec<String> = app_entries(&plan).into_iter().map(|e| e.id).collect();
        assert_eq!(
            app,
            vec![HK_AUTOMATION_STOP, HK_RUNTIME_TOGGLE, "custom.q7"]
        );
        assert_eq!(
            runtime_entries(&plan).len(),
            KNOWN_NAMED_HOTKEYS.len() - 2 + 7,
            "不含两个应用级；7 条跟她说一句要听（没就绪时放行）"
        );
    }

    #[test]
    fn voice_input_only_users_register_no_call_or_old_reminder_key() {
        use kotone_core::settings::LegacyUpgrade;

        // 0.1.x 升级、还没启用她：没有呼叫键，旧提醒助手的键也不登记了（ADR 052）
        let mut settings = kotone_core::settings::Settings::default();
        settings.ui.legacy_upgrade = LegacyUpgrade::Dismissed;
        settings.assistant.hotkey = "F9".into();
        let named = named_list_from(&settings);
        assert!(named.iter().all(|(_, key, _)| key != "F9"));
        assert!(named.iter().all(|(id, _, _)| id != "legacy-reminder"));
        assert!(app_entries(&plan_from(&settings)).is_empty());
        // 启用了她：呼叫键就是 assistant.hotkey；新装是自动，按下、松开都要（ADR 054）
        settings.ui.legacy_upgrade = LegacyUpgrade::NotNeeded;
        settings.set_binding(kotone_core::hotkey_bindings::CMD_CALL, "F10");
        settings.sync_hotkey_mirrors();
        assert_eq!(
            named_list_from(&settings)[0],
            (HK_ASSISTANT.to_string(), "F10".into(), HotkeyMode::Hold)
        );
    }

    /// “听”没就绪时按了要“听一句”的热键会提示（钩子放行、键照常给游戏）：呼叫键在气泡、语音输入的在悬浮窗
    /// （ADR 040 实施记录，主会话定的第 2 条：切换频道这些也一样）。被前面的热键占了键的不提示。
    #[test]
    fn hints_watch_every_listening_key_except_ones_that_lost_their_key() {
        let mut settings = kotone_core::settings::Settings::default();
        settings.hotkey.key = "CapsLock".into();
        settings.assistant.hotkey = "Ctrl+F9".into();
        settings.channel_cycle_hotkey = "Shift+CapsLock".into();
        assert_eq!(
            hint_entries(&plan_from(&settings)),
            vec![
                (
                    "assistant".to_string(),
                    "Ctrl+F9".to_string(),
                    HintAt::Bubble
                ),
                (
                    "record".to_string(),
                    "CapsLock".to_string(),
                    HintAt::Overlay
                ),
                (
                    "channel-cycle".to_string(),
                    "Shift+CapsLock".to_string(),
                    HintAt::Overlay
                ),
            ]
        );
        // 停下热键和说话同一个键：停下在表里靠前，说话没拿到键，也不盯
        settings.automation_stop_hotkey = "CapsLock".into();
        let ids: Vec<String> = hint_entries(&plan_from(&settings))
            .into_iter()
            .map(|(id, _, _)| id)
            .collect();
        assert_eq!(ids, vec!["assistant", "channel-cycle"]);
        // 0.1.x 用户还没启用琴音：没有呼叫键
        settings.automation_stop_hotkey = String::new();
        settings.ui.legacy_upgrade = kotone_core::settings::LegacyUpgrade::Dismissed;
        let ids: Vec<String> = hint_entries(&plan_from(&settings))
            .into_iter()
            .map(|(id, _, _)| id)
            .collect();
        assert_eq!(ids, vec!["record", "channel-cycle"]);
        settings.hotkey.key = String::new();
        settings.channel_cycle_hotkey = String::new();
        assert!(hint_entries(&plan_from(&settings)).is_empty());
    }

    /// 呼叫键按住还是按一下只看她自己的方式（ADR 054）：新装的自动、按住说话要按下和松开；说一句就走、录音笔、
    /// 一直听只要按下。说话键的交互方式（旧的“对讲机”）不影响它。
    #[test]
    fn the_call_key_registers_by_her_own_way_not_the_talk_mode() {
        use kotone_core::assistant::CallMode;
        use kotone_stt::hearing::interaction::InteractionMode;
        let mut settings = kotone_core::settings::Settings {
            interaction_mode: Some(InteractionMode::PushToTalk),
            ..Default::default()
        };
        let call = |settings: &kotone_core::settings::Settings| {
            named_list_from(settings)
                .into_iter()
                .find(|(id, _, _)| id == HK_ASSISTANT)
                .map(|(_, key, mode)| (key, mode))
        };
        let key = kotone_core::assistant::DEFAULT_CALL_HOTKEY.to_string();
        assert_eq!(
            call(&settings),
            Some((key.clone(), HotkeyMode::Hold)),
            "新装是自动"
        );
        for (mode, want) in [
            (CallMode::Hold, HotkeyMode::Hold),
            (CallMode::OneShot, HotkeyMode::Toggle),
            (CallMode::Dictation, HotkeyMode::Toggle),
            (CallMode::Call, HotkeyMode::Toggle),
        ] {
            settings.assistant.call_mode = mode;
            assert_eq!(call(&settings), Some((key.clone(), want)), "{mode:?}");
        }
        settings.interaction_mode = Some(InteractionMode::Dictation);
        assert_eq!(call(&settings), Some((key, HotkeyMode::Toggle)));
    }

    /// 第二个呼叫键（侧键按住、只在游戏里）：登记 id `assistant~2`，按住，带门；说话的第二个键交给插件时带 `~2`。
    #[test]
    fn a_second_call_key_registers_with_its_own_way_and_gate() {
        use kotone_core::hotkey_options::{KeyWhen, VoiceKeyMode};
        let mut settings = kotone_core::settings::Settings::default();
        settings.assistant.call_mode = kotone_core::assistant::CallMode::OneShot;
        settings.add_command_binding(CMD_CALL, "Mouse5", Some(VoiceKeyMode::Hold), &KeyWhen::Game);
        settings.sync_hotkey_mirrors();
        let plan = plan_from(&settings);
        let entries = runtime_entries(&plan);
        let second = entries.iter().find(|e| e.id == "assistant~2").unwrap();
        assert_eq!(second.combo, "Mouse5");
        assert_eq!(second.mode, HotkeyMode::Hold);
        assert_eq!(second.gate, KeyGate::AnyGame);
        let first = entries.iter().find(|e| e.id == HK_ASSISTANT).unwrap();
        assert_eq!(
            (first.mode, first.gate),
            (HotkeyMode::Toggle, KeyGate::Always)
        );
        // “听”没就绪时的提示也带门
        assert!(hint_entries_gated(&plan)
            .iter()
            .any(|(id, _, _, gate)| id == "assistant~2" && *gate == KeyGate::AnyGame));
        assert_eq!(
            hearing_command_for(Some("voice-input"), "record~2").as_deref(),
            Some("talk~2")
        );
    }

    /// 英雄联盟的一键喊话预设（ADR 041 第 3 期）：绑了键就登记、不用听（“听”没就绪也能按、不只看不吞），登记 id 是命令名；
    /// 不交给“听一句”的插件。
    #[test]
    fn lol_shout_presets_register_with_the_app() {
        let mut settings = kotone_core::settings::Settings::default();
        settings.set_binding("lol.shout-enemy-flash", "F19");
        settings.sync_hotkey_mirrors();
        let plan = plan_from(&settings);
        let shout = plan
            .iter()
            .find(|p| p.id == "lol.shout-enemy-flash")
            .expect("绑了键就登记");
        assert!(shout.error.is_none(), "{:?}", shout.error);
        assert!(shout.always && shout.hint.is_none());
        assert!(app_entries(&plan)
            .iter()
            .any(|e| e.id == "lol.shout-enemy-flash"));
        assert!(!runtime_entries(&plan)
            .iter()
            .any(|e| e.id == "lol.shout-enemy-flash"));
        assert!(hint_entries(&plan)
            .iter()
            .all(|(id, _, _)| !id.contains("lol.")));
        assert_eq!(
            hearing_command_for(Some("voice-input"), "lol.shout-enemy-flash").as_deref(),
            None
        );
    }

    /// 插件登记的命令按下时交给接在“听一句”后面的那个插件（ADR 040 D1）；不是它的不转。
    #[test]
    fn plugin_commands_go_to_the_plugin_after_hearing() {
        let owner = Some("voice-input");
        assert_eq!(
            hearing_command_for(owner, HK_CHANNEL_CYCLE).as_deref(),
            Some("channel-cycle")
        );
        assert_eq!(
            hearing_command_for(owner, HK_PP_CYCLE).as_deref(),
            Some("post-process-cycle")
        );
        assert_eq!(
            hearing_command_for(owner, "voice-input.resend-last").as_deref(),
            Some("resend-last")
        );
        assert_eq!(
            hearing_command_for(None, HK_CHANNEL_CYCLE).as_deref(),
            None,
            "没接语音输入"
        );
        assert_eq!(
            hearing_command_for(owner, HK_ASSISTANT).as_deref(),
            None,
            "本体的不转"
        );
        assert_eq!(hearing_command_for(owner, "music.next").as_deref(), None);
    }

    /// 热键一直登记着（ADR 056）：本地模型没加载时登记的也是同一套键——要听的（说话、呼叫键、语音输入的命令、
    /// 快捷指令）进主键位和具名热键并标上“要听”（钩子在没就绪时放行，按了提示），不用听的（停下……）随应用登记。
    /// 登记计划不看“听”就绪没有：不管加载没加载，算出来的都一样。真正随就绪变的是“落不落到后端”
    /// （[`registers_now`]）：低层钩子上没就绪也全都落下、要听的标“要听”；RegisterHotKey 上要听的等就绪了才落。
    #[test]
    fn hotkeys_are_registered_whether_or_not_the_local_model_is_loaded() {
        let mut settings = kotone_core::settings::Settings::default();
        settings.hotkey.key = "CapsLock".into();
        settings.assistant.hotkey = "Ctrl+F9".into();
        settings.automation_stop_hotkey = "F10".into();
        settings.assistant.companion.quick_messages = quick_messages(1);
        assert!(
            !kotone_stt::hearing::asr_is_remote(&settings),
            "默认是本地识别"
        );
        let plan = plan_from(&settings);
        let main = plan.iter().find(|p| p.id == MAIN_ID).expect("说话占主键位");
        assert_eq!(main.combo, "CapsLock");
        assert!(!main.always, "说话要听：没就绪时钩子放行");
        let named: Vec<String> = runtime_entries(&plan).into_iter().map(|e| e.id).collect();
        assert!(named.contains(&HK_ASSISTANT.to_string()), "{named:?}");
        assert!(
            named.iter().any(|id| id == "custom.q0"),
            "快捷指令也一直登记：{named:?}"
        );
        let app: Vec<String> = app_entries(&plan).into_iter().map(|e| e.id).collect();
        assert!(app.contains(&HK_AUTOMATION_STOP.to_string()));
        // 没就绪时按了提示的正是要听的那几个（说话在悬浮窗，呼叫键、快捷指令在气泡）
        let hints = hint_entries(&plan);
        assert!(hints.contains(&("record".into(), "CapsLock".into(), HintAt::Overlay)));
        assert!(hints.contains(&("assistant".into(), "Ctrl+F9".into(), HintAt::Bubble)));
        assert!(hints
            .iter()
            .any(|(id, _, at)| id == "custom.q0" && *at == HintAt::Bubble));
        // 就绪了算出来的还是这一套（计划本来就不看就绪）
        assert_eq!(plan_from(&settings), plan);

        // 没就绪、低层钩子（默认后端）：说话和要听的具名热键照样落到钩子上，并且标成“要听”（钩子放行、按了提示）
        let not_ready = false;
        assert!(main_needs_hearing(Some(main)), "说话在钩子上标“要听”");
        assert!(registers_now(
            ActiveBackend::LlHook,
            main_needs_hearing(Some(main)),
            not_ready
        ));
        for e in runtime_entries(&plan) {
            assert!(
                registers_now(ActiveBackend::LlHook, true, not_ready),
                "{} 没就绪也在钩子上",
                e.id
            );
        }
        // 没就绪、RegisterHotKey 后备：要听的先不登记（它吞键、放行不了），不用听的照常；就绪了要听的才登记
        assert!(!registers_now(
            ActiveBackend::Plugin,
            main_needs_hearing(Some(main)),
            not_ready
        ));
        assert!(!registers_now(ActiveBackend::Plugin, true, not_ready));
        for e in app_entries(&plan) {
            let always = plan.iter().find(|p| p.id == e.id).unwrap().always;
            assert!(
                registers_now(ActiveBackend::Plugin, !always, not_ready),
                "{} 不用听，一直登记",
                e.id
            );
        }
        assert!(registers_now(ActiveBackend::Plugin, true, true));
        assert!(registers_now(
            ActiveBackend::Plugin,
            main_needs_hearing(Some(main)),
            true
        ));
    }

    /// 落不落到后端的四种情况（ADR 056）：钩子上一直落；RegisterHotKey 上要听的等就绪，不用听的一直落。
    /// 主键位只有计划里有说话、而且它要听时才标“要听”。
    #[test]
    fn listening_keys_land_on_the_hook_always_and_on_register_hotkey_only_when_ready() {
        for ready in [false, true] {
            assert!(registers_now(ActiveBackend::LlHook, true, ready));
            assert!(registers_now(ActiveBackend::LlHook, false, ready));
            assert!(registers_now(ActiveBackend::Plugin, false, ready));
            assert_eq!(registers_now(ActiveBackend::Plugin, true, ready), ready);
        }
        assert!(!main_needs_hearing(None), "没有说话：主键位空着");
        let mut settings = kotone_core::settings::Settings::default();
        settings.hotkey.key = "CapsLock".into();
        let plan = plan_from(&settings);
        assert!(main_needs_hearing(plan.iter().find(|p| p.id == MAIN_ID)));
    }

    /// 后端上登记了说话、呼叫键、一条快捷指令（要听的）和停下（不用听的），其中切换频道撞了键。
    fn registered_sample() -> Registered {
        let named: HashMap<String, Option<String>> = [
            (HK_ASSISTANT.to_string(), Some("Ctrl+F9".to_string())),
            (HK_CHANNEL_CYCLE.to_string(), None),
            ("custom.q0".to_string(), Some("Ctrl+F1".to_string())),
        ]
        .into_iter()
        .collect();
        let named_errors: HashMap<String, Option<String>> = [
            (HK_ASSISTANT.to_string(), None),
            (
                HK_CHANNEL_CYCLE.to_string(),
                Some("被呼叫键占了".to_string()),
            ),
            ("custom.q0".to_string(), None),
        ]
        .into_iter()
        .collect();
        Registered {
            backend: Some(ActiveBackend::LlHook),
            key: Some("CapsLock".into()),
            error: None,
            named,
            named_errors,
            app_named: [(HK_AUTOMATION_STOP.to_string(), Some("F10".to_string()))]
                .into_iter()
                .collect(),
            app_errors: HashMap::new(),
        }
    }

    fn named_status<'a>(status: &'a HotkeyStatus, id: &str) -> Option<&'a NamedHotkeyStatus> {
        status.named.iter().find(|n| n.id == id)
    }

    /// “听”就绪：登记了什么就报什么（主键、要听的具名热键、错误、后端、不在旧清单里的自己加的接在后面）。
    #[test]
    fn hotkey_status_when_ready_shows_everything_registered() {
        let status = status_from(&registered_sample(), true);
        assert!(status.registered);
        assert_eq!(status.key.as_deref(), Some("CapsLock"));
        assert_eq!(status.backend, "llhook");
        let call = named_status(&status, HK_ASSISTANT).unwrap();
        assert_eq!(call.key.as_deref(), Some("Ctrl+F9"));
        assert_eq!(call.error, None);
        let channel = named_status(&status, HK_CHANNEL_CYCLE).unwrap();
        assert_eq!(channel.key, None);
        assert_eq!(channel.error.as_deref(), Some("被呼叫键占了"));
        assert_eq!(
            named_status(&status, "custom.q0").unwrap().key.as_deref(),
            Some("Ctrl+F1")
        );
        assert_eq!(
            named_status(&status, HK_AUTOMATION_STOP)
                .unwrap()
                .key
                .as_deref(),
            Some("F10")
        );
        // 顺序：旧清单在前，新加的接在后面
        let ids: Vec<&str> = status.named.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(&ids[..KNOWN_NAMED_HOTKEYS.len()], KNOWN_NAMED_HOTKEYS);
        assert_eq!(ids.last(), Some(&"custom.q0"));
    }

    /// “听”没就绪：要听的键虽然登记着（钩子放行），对玩家还没生效——主键、要听的具名热键报成没键、没错误，
    /// 自己加的要听的不列，后端报 none；不用听的（停下）照常报。
    #[test]
    fn hotkey_status_when_not_ready_hides_the_listening_keys_only() {
        let status = status_from(&registered_sample(), false);
        assert!(!status.registered);
        assert_eq!(status.key, None);
        assert_eq!(status.backend, "none");
        for id in [HK_ASSISTANT, HK_CHANNEL_CYCLE] {
            let named = named_status(&status, id).unwrap();
            assert_eq!(
                (named.key.as_deref(), named.error.as_deref()),
                (None, None),
                "{id}"
            );
        }
        assert!(named_status(&status, "custom.q0").is_none());
        assert_eq!(
            named_status(&status, HK_AUTOMATION_STOP)
                .unwrap()
                .key
                .as_deref(),
            Some("F10"),
            "不用听的照常报"
        );
        // 旧清单里的 id 一个不少（设置页按 id 查）
        let ids: Vec<&str> = status.named.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, KNOWN_NAMED_HOTKEYS);
        // 注册失败的原因不随“听”藏起来
        let mut failed = registered_sample();
        failed.error = Some("被占用".into());
        assert_eq!(status_from(&failed, false).error.as_deref(), Some("被占用"));
    }

    /// 宿主登记的每一个热键都在「设置 → 热键」那张表里、参与冲突检查（ADR 040 D2、D6）：
    /// 加了新热键忘了进表就失败。
    #[test]
    fn every_registered_hotkey_is_in_the_hotkey_table() {
        use kotone_core::hotkey_table::{bindings, PluginInfo, Sources};
        let mut settings = kotone_core::settings::Settings::default();
        settings.assistant.companion.quick_messages = quick_messages(8);
        let manifest = kotone_plugin_voice_input::plugin::manifest();
        let plugins = [PluginInfo {
            id: &manifest.id,
            name: &manifest.name,
            enabled: true,
            commands: &manifest.commands,
        }];
        let ids: Vec<String> = bindings(&Sources {
            settings: &settings,
            profiles: &[],
            plugins: &plugins,
            custom: None,
        })
        .into_iter()
        .map(|b| b.id)
        .collect();
        // 表里的行按命令名，状态按第 1 期的 id：对照表接得上
        for id in KNOWN_NAMED_HOTKEYS.iter().chain([&HK_RECORD]) {
            let row = legacy_by_id(id).map_or(id.to_string(), |legacy| legacy.command.to_string());
            assert!(ids.contains(&row), "{id} 不在热键表里");
        }
        // 自己加的：登记 id 就是表里的行 id
        for p in plan_from(&settings) {
            if crate::foundation::hotkey_run::is_custom(&p.id) {
                assert!(ids.contains(&p.id), "{} 不在热键表里", p.id);
            }
        }
    }
}
