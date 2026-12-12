//! 快捷轮盘运行时追踪与动作分发（ADR 076）：
//!
//! - 热键按下：捕获前景显示器与指针坐标、按外径钳制轮盘中心、构建槽位权限视图、激活覆盖层 `RadialMenu` 图层，
//!   启动 60fps 追踪循环（支持 Esc 取消、数字键 `1`–`8` 确认/下钻、80ms 快速盲甩、距离/悬停 260ms 展开 1 级子轮盘）。
//! - 热键松开：按 Fitts 定律与盲甩补偿解析最终命中槽位，收起轮盘并分派 `Automation` / `Tool` / `Ask`。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use kotone_agent::catalog::Catalog;
use kotone_core::hotkey_bindings::Binding;
use kotone_core::hotkey_custom::CustomState;
use kotone_core::hotkey_hold::{Press, ThisKey};
use kotone_core::overlay::layout::Rect;
use kotone_core::radial::{
    clamp_center, hit_test, resolve_release, RadialAction, RadialLeafAction, RadialMenuConfig,
    RadialSet, RadialSlot, RadialSubSlot, DEFAULT_SLOT_COUNT, EDGE_PADDING_PX, MAX_ASK_CHARS,
    OUTER_RADIUS_PX, SUBMENU_EXPAND_DIST_PX,
};
use kotone_core::settings::Settings;
use kotone_tools::host::HostError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

use super::catalog::{parse, HostResult};
use super::overlay::radial::{RadialFrame, RadialSlotView};

const TRACK_INTERVAL_MS: u64 = 16;
const SUBMENU_HOVER_MS: u64 = 260;

/// 可绑定到轮盘槽位的工具条目（供前端设置页下拉选择）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadialBindableTool {
    pub name: String,
    pub title: String,
    pub state: String,
    pub reason: Option<String>,
}

type AutomationLookup<'a> = &'a dyn Fn(&str) -> Option<String>;
type OwnedAutomationLookup = Box<dyn Fn(&str) -> Option<String>>;

/// 轮盘当前展开层级（顶层或 1 级子轮盘）。
#[derive(Debug, Clone, PartialEq)]
enum LevelState {
    Root,
    Submenu {
        root_index: usize,
        title: String,
        slot_count: u8,
        slots: Vec<RadialSubSlot>,
    },
}

/// 单次按住轮盘会话的纯状态机（可独立单测）。
#[derive(Debug, Clone)]
struct SessionViewState {
    set_name: String,
    game_id: Option<String>,
    deadzone_px: f64,
    sound_enabled: bool,
    sound_volume: u8,
    center_lx: f64,
    center_ly: f64,
    root_set: RadialSet,
    root_views: Vec<RadialSlotView>,
    submenu_views: Option<Vec<RadialSlotView>>,
    level: LevelState,
    cursor_angle_deg: f64,
    cursor_distance_px: f64,
    hovered_slot: Option<usize>,
}

impl SessionViewState {
    fn current_slot_count(&self) -> u8 {
        match &self.level {
            LevelState::Root => self.root_set.slot_count,
            LevelState::Submenu { slot_count, .. } => *slot_count,
        }
    }

    fn current_submenu_title(&self) -> Option<String> {
        match &self.level {
            LevelState::Root => None,
            LevelState::Submenu { title, .. } => Some(title.clone()),
        }
    }

    fn current_views(&self) -> &[RadialSlotView] {
        self.submenu_views.as_deref().unwrap_or(&self.root_views)
    }

    fn enter_submenu(
        &mut self,
        root_index: usize,
        settings: &Settings,
        catalog: &Catalog,
        lookup_automation: Option<AutomationLookup<'_>>,
        new_center: (f64, f64),
    ) -> bool {
        if !matches!(self.level, LevelState::Root) {
            return false;
        }
        let Some(slot) = self.root_set.slots.get(root_index) else {
            return false;
        };
        let RadialAction::Submenu {
            title,
            slot_count,
            slots,
        } = &slot.action
        else {
            return false;
        };
        let sub_views =
            build_submenu_views(settings, catalog, *slot_count, slots, lookup_automation);
        self.submenu_views = Some(sub_views);
        self.level = LevelState::Submenu {
            root_index,
            title: title.clone(),
            slot_count: *slot_count,
            slots: slots.clone(),
        };
        self.center_lx = new_center.0;
        self.center_ly = new_center.1;
        self.cursor_angle_deg = 0.0;
        self.cursor_distance_px = 0.0;
        self.hovered_slot = None;
        true
    }

    fn leaf_action_at(&self, index: usize) -> Option<RadialLeafAction> {
        match &self.level {
            LevelState::Root => self
                .root_set
                .slots
                .get(index)
                .and_then(|s| match &s.action {
                    RadialAction::Empty => Some(RadialLeafAction::Empty),
                    RadialAction::Automation { id, args } => Some(RadialLeafAction::Automation {
                        id: id.clone(),
                        args: args.clone(),
                    }),
                    RadialAction::Tool { name, args } => Some(RadialLeafAction::Tool {
                        name: name.clone(),
                        args: args.clone(),
                    }),
                    RadialAction::Ask { text } => {
                        Some(RadialLeafAction::Ask { text: text.clone() })
                    }
                    RadialAction::Submenu { .. } => None,
                }),
            LevelState::Submenu { slots, .. } => slots.get(index).map(|s| s.action.clone()),
        }
    }

    fn to_frame(&self) -> RadialFrame {
        RadialFrame {
            open: true,
            revision: 0,
            center_x: self.center_lx,
            center_y: self.center_ly,
            deadzone_px: self.deadzone_px,
            slot_count: self.current_slot_count(),
            set_name: self.set_name.clone(),
            game_id: self.game_id.clone(),
            submenu_title: self.current_submenu_title(),
            cursor_angle_deg: self.cursor_angle_deg,
            cursor_distance_px: self.cursor_distance_px,
            hovered_slot: self.hovered_slot,
            confirmed_slot: None,
            sound_enabled: self.sound_enabled,
            sound_volume: self.sound_volume,
            slots: self.current_views().to_vec(),
        }
    }
}

struct ActiveSession {
    generation: u64,
    started_at: Instant,
    monitor_rect: Rect,
    monitor_scale: f64,
    view: SessionViewState,
    hover_candidate: Option<(usize, Instant)>,
    cancelled: bool,
    keyboard_triggered: bool,
}

#[derive(Default)]
struct Tracker {
    next_generation: u64,
    active: Option<ActiveSession>,
}

fn tracker() -> &'static Mutex<Tracker> {
    static TRACKER: OnceLock<Mutex<Tracker>> = OnceLock::new();
    TRACKER.get_or_init(Default::default)
}

fn settings_snapshot(app: &AppHandle) -> Settings {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone()
}

fn short_label(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let mut out: String = trimmed.chars().take(max_chars).collect();
    if trimmed.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn binding_for_automation(id: &str, args: &Value) -> Binding {
    let mut obj = Map::new();
    obj.insert("automation".into(), Value::String(id.to_string()));
    if let Value::Object(map) = args {
        obj.insert("args".into(), Value::Object(map.clone()));
    }
    Binding(Value::Object(obj))
}

fn automation_availability(
    settings: &Settings,
    catalog: &Catalog,
    id: &str,
    args: &Value,
) -> (bool, Option<String>) {
    let state = super::hotkey_bind::state(settings, catalog, &binding_for_automation(id, args));
    if state == CustomState::Off {
        if let Some(reason) = crate::automation::manual_off_reason(id) {
            return (false, Some(reason));
        }
    }
    state_to_availability(state)
}

fn binding_for_tool(name: &str, args: &Value) -> Binding {
    let mut obj = Map::new();
    obj.insert("tool".into(), Value::String(name.to_string()));
    if !args.is_null() {
        obj.insert("args".into(), args.clone());
    }
    Binding(Value::Object(obj))
}

fn state_to_availability(state: CustomState) -> (bool, Option<String>) {
    match state {
        CustomState::Ready => (true, None),
        CustomState::Off => (
            false,
            Some("相关插件已关闭（可在左侧栏「插件」中开启）".into()),
        ),
        CustomState::NeedsConfirm(reason) => (
            false,
            Some(format!(
                "{reason}：快捷轮盘上无法每次询问，请前往「设置 → 权限」改为允许"
            )),
        ),
        CustomState::Blocked(reason) | CustomState::NeedsAllow(reason) => (false, Some(reason)),
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_leaf_slot(
    index: usize,
    id: &str,
    label: &str,
    icon: &str,
    action: &RadialLeafAction,
    settings: &Settings,
    catalog: &Catalog,
    lookup_automation: Option<AutomationLookup<'_>>,
) -> RadialSlotView {
    match action {
        RadialLeafAction::Empty => RadialSlotView {
            index,
            id: id.to_string(),
            label: label.to_string(),
            icon: icon.to_string(),
            kind: "empty".into(),
            subtitle: String::new(),
            available: false,
            blocked_reason: None,
        },
        RadialLeafAction::Ask { text } => {
            let trimmed = text.trim();
            let resolved_label = if label.trim().is_empty() {
                short_label(trimmed, 12)
            } else {
                label.to_string()
            };
            RadialSlotView {
                index,
                id: id.to_string(),
                label: resolved_label,
                icon: icon.to_string(),
                kind: "ask".into(),
                subtitle: short_label(trimmed, 28),
                available: !trimmed.is_empty(),
                blocked_reason: trimmed
                    .is_empty()
                    .then(|| "未填写要对琴音说的话".to_string()),
            }
        }
        RadialLeafAction::Automation { id: auto_id, args } => {
            let trimmed_id = auto_id.trim();
            let auto_name = match lookup_automation {
                Some(lookup) => lookup(trimmed_id),
                None => crate::automation::saved_get(trimmed_id).map(|a| a.name),
            };
            let resolved_label = if !label.trim().is_empty() {
                label.to_string()
            } else {
                auto_name.clone().unwrap_or_else(|| trimmed_id.to_string())
            };
            let (available, blocked_reason) = if trimmed_id.is_empty() {
                (false, Some("未指定自动化 ID".to_string()))
            } else if lookup_automation.is_some() && auto_name.is_none() {
                (false, Some(format!("找不到自动化 {trimmed_id}")))
            } else {
                automation_availability(settings, catalog, trimmed_id, args)
            };
            RadialSlotView {
                index,
                id: id.to_string(),
                label: resolved_label,
                icon: icon.to_string(),
                kind: "automation".into(),
                subtitle: auto_name.unwrap_or_else(|| format!("自动化 {trimmed_id}")),
                available,
                blocked_reason,
            }
        }
        RadialLeafAction::Tool { name, args } => {
            let trimmed_name = name.trim();
            let tool_title = catalog
                .get(trimmed_name)
                .map(|entry| super::hotkey_bind::title_of(&entry.description))
                .filter(|t| !t.is_empty());
            let resolved_label = if !label.trim().is_empty() {
                label.to_string()
            } else {
                tool_title
                    .clone()
                    .unwrap_or_else(|| trimmed_name.to_string())
            };
            let (available, blocked_reason) = if trimmed_name.is_empty() {
                (false, Some("未指定工具名称".to_string()))
            } else {
                let state = super::hotkey_bind::state(
                    settings,
                    catalog,
                    &binding_for_tool(trimmed_name, args),
                );
                state_to_availability(state)
            };
            RadialSlotView {
                index,
                id: id.to_string(),
                label: resolved_label,
                icon: icon.to_string(),
                kind: "tool".into(),
                subtitle: tool_title.unwrap_or_else(|| trimmed_name.to_string()),
                available,
                blocked_reason,
            }
        }
    }
}

fn build_root_views(
    settings: &Settings,
    catalog: &Catalog,
    set: &RadialSet,
    lookup_automation: Option<AutomationLookup<'_>>,
) -> Vec<RadialSlotView> {
    (0..set.slot_count as usize)
        .map(|index| {
            let Some(slot) = set.slots.get(index) else {
                return RadialSlotView {
                    index,
                    id: format!("slot-{}", index + 1),
                    kind: "empty".into(),
                    ..Default::default()
                };
            };
            evaluate_root_slot(index, slot, settings, catalog, lookup_automation)
        })
        .collect()
}

fn evaluate_root_slot(
    index: usize,
    slot: &RadialSlot,
    settings: &Settings,
    catalog: &Catalog,
    lookup_automation: Option<AutomationLookup<'_>>,
) -> RadialSlotView {
    match &slot.action {
        RadialAction::Empty => evaluate_leaf_slot(
            index,
            &slot.id,
            &slot.label,
            &slot.icon,
            &RadialLeafAction::Empty,
            settings,
            catalog,
            lookup_automation,
        ),
        RadialAction::Automation { id, args } => evaluate_leaf_slot(
            index,
            &slot.id,
            &slot.label,
            &slot.icon,
            &RadialLeafAction::Automation {
                id: id.clone(),
                args: args.clone(),
            },
            settings,
            catalog,
            lookup_automation,
        ),
        RadialAction::Tool { name, args } => evaluate_leaf_slot(
            index,
            &slot.id,
            &slot.label,
            &slot.icon,
            &RadialLeafAction::Tool {
                name: name.clone(),
                args: args.clone(),
            },
            settings,
            catalog,
            lookup_automation,
        ),
        RadialAction::Ask { text } => evaluate_leaf_slot(
            index,
            &slot.id,
            &slot.label,
            &slot.icon,
            &RadialLeafAction::Ask { text: text.clone() },
            settings,
            catalog,
            lookup_automation,
        ),
        RadialAction::Submenu { title, slots, .. } => {
            let resolved_label = if slot.label.trim().is_empty() {
                if title.trim().is_empty() {
                    format!("子轮盘 {}", index + 1)
                } else {
                    title.clone()
                }
            } else {
                slot.label.clone()
            };
            let active_count = slots
                .iter()
                .filter(|s| !matches!(s.action, RadialLeafAction::Empty))
                .count();
            RadialSlotView {
                index,
                id: slot.id.clone(),
                label: resolved_label,
                icon: slot.icon.clone(),
                kind: "submenu".into(),
                subtitle: format!("{active_count} 项操作"),
                available: true,
                blocked_reason: None,
            }
        }
    }
}

fn build_submenu_views(
    settings: &Settings,
    catalog: &Catalog,
    slot_count: u8,
    slots: &[RadialSubSlot],
    lookup_automation: Option<AutomationLookup<'_>>,
) -> Vec<RadialSlotView> {
    (0..slot_count as usize)
        .map(|index| {
            let Some(slot) = slots.get(index) else {
                return RadialSlotView {
                    index,
                    id: format!("sub-{}", index + 1),
                    kind: "empty".into(),
                    ..Default::default()
                };
            };
            evaluate_leaf_slot(
                index,
                &slot.id,
                &slot.label,
                &slot.icon,
                &slot.action,
                settings,
                catalog,
                lookup_automation,
            )
        })
        .collect()
}

fn make_automation_lookup(app: &AppHandle) -> Option<OwnedAutomationLookup> {
    let lib = crate::automation::library(app).ok()?;
    Some(Box::new(move |id: &str| lib.get(id).map(|a| a.name)))
}

#[cfg(windows)]
fn cursor_screen_px() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

#[cfg(not(windows))]
fn cursor_screen_px() -> Option<(i32, i32)> {
    None
}

#[cfg(windows)]
fn is_vk_down(vk: i32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { GetAsyncKeyState(vk) < 0 }
}

#[cfg(not(windows))]
fn is_vk_down(_vk: i32) -> bool {
    false
}

fn cursor_logical_in_monitor(rect: Rect, scale: f64) -> (f64, f64) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    if let Some((px, py)) = cursor_screen_px() {
        (
            (px as f64 - rect.left as f64) / scale,
            (py as f64 - rect.top as f64) / scale,
        )
    } else {
        (
            (rect.width() as f64 / scale) / 2.0,
            (rect.height() as f64 / scale) / 2.0,
        )
    }
}

fn resolve_monitor(app: &AppHandle) -> (Rect, f64) {
    if let Some(win) = app.get_webview_window(super::overlay::PASSTHROUGH) {
        if let Ok(Some(m)) = super::overlay::cover_foreground_monitor(&win) {
            return (m.rect, m.scale);
        }
    }
    if let Some(m) = super::overlay::monitor::foreground_nearest() {
        return (m.rect, m.scale);
    }
    (Rect::at(0, 0, (1920, 1080)), 1.0)
}

/// 呼出热键按下 / 松开边沿入口（由 `foundation::hotkey::route_named_hold` 调入）。
pub(crate) fn on_hotkey_edge(app: &AppHandle, pressed: bool) {
    if pressed {
        on_press(app);
    } else {
        on_release(app);
    }
}

fn on_press(app: &AppHandle) {
    if super::overlay::exclusive_fullscreen() {
        kotone_core::log::log("radial menu: 独占全屏下暂不呼出轮盘");
        return;
    }
    let settings = settings_snapshot(app);
    let radial_cfg: &RadialMenuConfig = &settings.radial_menu;
    if !radial_cfg.enabled {
        return;
    }

    {
        let guard = tracker().lock().unwrap();
        if guard.active.is_some() {
            return;
        }
    }

    let fg = kotone_core::known_games::foreground();
    let (active_set, game_id) = radial_cfg.active_set(fg.as_deref());
    let (monitor_rect, monitor_scale) = resolve_monitor(app);
    let scale = if monitor_scale > 0.0 {
        monitor_scale
    } else {
        1.0
    };
    let screen_lw = (monitor_rect.width() as f64) / scale;
    let screen_lh = (monitor_rect.height() as f64) / scale;
    let (cursor_lx, cursor_ly) = cursor_logical_in_monitor(monitor_rect, scale);
    let (center_lx, center_ly) = clamp_center(
        cursor_lx,
        cursor_ly,
        screen_lw,
        screen_lh,
        OUTER_RADIUS_PX,
        EDGE_PADDING_PX,
    );

    let catalog = super::hotkey_bind::catalog(&settings);
    let lookup = make_automation_lookup(app);
    let root_views = build_root_views(&settings, &catalog, active_set, lookup.as_deref());

    let view = SessionViewState {
        set_name: active_set.name.clone(),
        game_id: game_id.map(str::to_string),
        deadzone_px: f64::from(radial_cfg.deadzone_px),
        sound_enabled: radial_cfg.sound_enabled,
        sound_volume: radial_cfg.sound_volume,
        center_lx,
        center_ly,
        root_set: active_set.clone(),
        root_views,
        submenu_views: None,
        level: LevelState::Root,
        cursor_angle_deg: 0.0,
        cursor_distance_px: 0.0,
        hovered_slot: None,
    };
    let initial_frame = view.to_frame();

    let generation = {
        let mut guard = tracker().lock().unwrap();
        guard.next_generation += 1;
        let gen = guard.next_generation;
        guard.active = Some(ActiveSession {
            generation: gen,
            started_at: Instant::now(),
            monitor_rect,
            monitor_scale: scale,
            view,
            hover_candidate: None,
            cancelled: false,
            keyboard_triggered: false,
        });
        gen
    };

    super::overlay::radial::show_frame(app, initial_frame);
    spawn_tracking_loop(app.clone(), generation);
}

fn spawn_tracking_loop(app: AppHandle, generation: u64) {
    tauri::async_runtime::spawn(async move {
        let mut prev_digits = [false; 8];
        loop {
            tokio::time::sleep(Duration::from_millis(TRACK_INTERVAL_MS)).await;

            // 若外部（如“停下”/独占全屏）已清理图层，停止追踪
            if super::overlay::exclusive_fullscreen()
                || !super::overlay::radial::get_radial_menu_state().open
            {
                let mut guard = tracker().lock().unwrap();
                if guard
                    .active
                    .as_ref()
                    .is_some_and(|s| s.generation == generation)
                {
                    guard.active = None;
                }
                super::overlay::radial::clear_transient(&app);
                break;
            }

            // Esc 取消
            if is_vk_down(kotone_core::hotkey::VK_ESCAPE as i32) {
                let mut guard = tracker().lock().unwrap();
                if let Some(session) = guard.active.as_mut() {
                    if session.generation == generation {
                        session.cancelled = true;
                        guard.active = None;
                    }
                }
                drop(guard);
                super::overlay::radial::hide(&app, None);
                break;
            }

            // 扫描数字键 1..=8（0x31..=0x38）上升沿
            let mut pressed_digit: Option<usize> = None;
            for (i, slot) in prev_digits.iter_mut().enumerate() {
                let down = is_vk_down(0x31 + i as i32);
                if down && !*slot && pressed_digit.is_none() {
                    pressed_digit = Some(i);
                }
                *slot = down;
            }

            enum LoopAction {
                Continue,
                Emit(RadialFrame),
                TriggerLeaf {
                    idx: usize,
                    action: RadialLeafAction,
                },
            }

            let step = {
                let mut guard = tracker().lock().unwrap();
                let Some(session) = guard.active.as_mut() else {
                    break;
                };
                if session.generation != generation
                    || session.cancelled
                    || session.keyboard_triggered
                {
                    break;
                }

                let slot_count = session.view.current_slot_count();
                let (cx, cy) =
                    cursor_logical_in_monitor(session.monitor_rect, session.monitor_scale);

                // 数字键直选 / 展开子轮盘
                if let Some(idx) = pressed_digit {
                    if idx < slot_count as usize {
                        if matches!(session.view.level, LevelState::Root)
                            && matches!(
                                session.view.root_set.slots.get(idx).map(|s| &s.action),
                                Some(RadialAction::Submenu { .. })
                            )
                        {
                            let settings = settings_snapshot(&app);
                            let catalog = super::hotkey_bind::catalog(&settings);
                            let lookup = make_automation_lookup(&app);
                            let screen_lw =
                                (session.monitor_rect.width() as f64) / session.monitor_scale;
                            let screen_lh =
                                (session.monitor_rect.height() as f64) / session.monitor_scale;
                            let new_center = clamp_center(
                                cx,
                                cy,
                                screen_lw,
                                screen_lh,
                                OUTER_RADIUS_PX,
                                EDGE_PADDING_PX,
                            );
                            session.view.enter_submenu(
                                idx,
                                &settings,
                                &catalog,
                                lookup.as_deref(),
                                new_center,
                            );
                            session.hover_candidate = None;
                            LoopAction::Emit(session.view.to_frame())
                        } else if let Some(action) = session.view.leaf_action_at(idx) {
                            if !matches!(action, RadialLeafAction::Empty) {
                                session.keyboard_triggered = true;
                                guard.active = None;
                                LoopAction::TriggerLeaf { idx, action }
                            } else {
                                LoopAction::Continue
                            }
                        } else {
                            LoopAction::Continue
                        }
                    } else {
                        LoopAction::Continue
                    }
                } else {
                    let dx = cx - session.view.center_lx;
                    let dy = cy - session.view.center_ly;
                    let hit = hit_test(dx, dy, slot_count, session.view.deadzone_px);

                    // 顶层悬停子菜单：拖动超过外径或连续悬停 >= 260ms 时展开 1 级子轮盘
                    let mut expanded = false;
                    if matches!(session.view.level, LevelState::Root) {
                        if let Some(h) = hit.hovered {
                            if matches!(
                                session.view.root_set.slots.get(h).map(|s| &s.action),
                                Some(RadialAction::Submenu { .. })
                            ) {
                                let now = Instant::now();
                                let elapsed_ok = match session.hover_candidate {
                                    Some((prev_idx, since)) if prev_idx == h => {
                                        now.duration_since(since)
                                            >= Duration::from_millis(SUBMENU_HOVER_MS)
                                    }
                                    _ => {
                                        session.hover_candidate = Some((h, now));
                                        false
                                    }
                                };
                                if hit.distance_px >= SUBMENU_EXPAND_DIST_PX || elapsed_ok {
                                    let settings = settings_snapshot(&app);
                                    let catalog = super::hotkey_bind::catalog(&settings);
                                    let lookup = make_automation_lookup(&app);
                                    let screen_lw = (session.monitor_rect.width() as f64)
                                        / session.monitor_scale;
                                    let screen_lh = (session.monitor_rect.height() as f64)
                                        / session.monitor_scale;
                                    let new_center = clamp_center(
                                        cx,
                                        cy,
                                        screen_lw,
                                        screen_lh,
                                        OUTER_RADIUS_PX,
                                        EDGE_PADDING_PX,
                                    );
                                    expanded = session.view.enter_submenu(
                                        h,
                                        &settings,
                                        &catalog,
                                        lookup.as_deref(),
                                        new_center,
                                    );
                                    session.hover_candidate = None;
                                }
                            } else {
                                session.hover_candidate = None;
                            }
                        } else {
                            session.hover_candidate = None;
                        }
                    }

                    if expanded {
                        LoopAction::Emit(session.view.to_frame())
                    } else {
                        let changed = hit.hovered != session.view.hovered_slot
                            || (hit.angle_deg - session.view.cursor_angle_deg).abs() >= 0.5
                            || (hit.distance_px - session.view.cursor_distance_px).abs() >= 1.0;
                        if changed {
                            session.view.cursor_angle_deg = hit.angle_deg;
                            session.view.cursor_distance_px = hit.distance_px;
                            session.view.hovered_slot = hit.hovered;
                            LoopAction::Emit(session.view.to_frame())
                        } else {
                            LoopAction::Continue
                        }
                    }
                }
            };

            match step {
                LoopAction::Continue => {}
                LoopAction::Emit(frame) => {
                    super::overlay::radial::show_frame(&app, frame);
                }
                LoopAction::TriggerLeaf { idx, action } => {
                    super::overlay::radial::hide(&app, Some(idx));
                    dispatch_leaf_action(&app, action);
                    break;
                }
            }
        }
    });
}

fn on_release(app: &AppHandle) {
    let Some(session) = tracker().lock().unwrap().active.take() else {
        return;
    };
    if session.cancelled || session.keyboard_triggered {
        return;
    }
    if !super::overlay::radial::get_radial_menu_state().open {
        return;
    }
    let (cx, cy) = cursor_logical_in_monitor(session.monitor_rect, session.monitor_scale);
    let dx = cx - session.view.center_lx;
    let dy = cy - session.view.center_ly;
    let elapsed_ms = session.started_at.elapsed().as_millis() as u64;
    let slot_count = session.view.current_slot_count();

    let resolved = resolve_release(
        dx,
        dy,
        elapsed_ms,
        slot_count,
        session.view.deadzone_px,
        None,
    );

    let confirmed_leaf = resolved.and_then(|idx| {
        session
            .view
            .leaf_action_at(idx)
            .filter(|a| !matches!(a, RadialLeafAction::Empty))
            .map(|action| (idx, action))
    });

    super::overlay::radial::hide(app, confirmed_leaf.as_ref().map(|(idx, _)| *idx));
    if let Some((_, action)) = confirmed_leaf {
        dispatch_leaf_action(app, action);
    }
}

fn dispatch_leaf_action(app: &AppHandle, action: RadialLeafAction) {
    match action {
        RadialLeafAction::Empty => {}
        RadialLeafAction::Ask { text } => {
            crate::companion::companion::say(app, text);
        }
        RadialLeafAction::Automation { id, args } => {
            let settings = settings_snapshot(app);
            let catalog = super::hotkey_bind::catalog(&settings);
            let (available, blocked) = automation_availability(&settings, &catalog, &id, &args);
            if !available {
                let reason = blocked.unwrap_or_else(|| "当前权限或插件状态不允许运行".into());
                crate::companion::companion::tell_keyed(
                    app,
                    "radial:error",
                    format!("快捷轮盘运行自动化「{id}」没成：{reason}"),
                );
                return;
            }
            let args_map = args.as_object().cloned().unwrap_or_default();
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                match crate::automation::run_saved_by_hotkey(
                    &app,
                    &kotone_core::catalog::Caller::Player,
                    &id,
                    &args_map,
                    kotone_core::clock::now_ms(),
                    ThisKey::pressed_now(Press::Tap),
                ) {
                    Ok(_) => kotone_core::log::log(&format!("radial menu: automation {id} ok")),
                    Err(err) => {
                        kotone_core::log::log(&format!(
                            "radial menu: automation {id} failed: {err}"
                        ));
                        crate::companion::companion::tell_keyed(
                            &app,
                            "radial:error",
                            format!("快捷轮盘运行自动化「{id}」没成：{err}"),
                        );
                    }
                }
            });
        }
        RadialLeafAction::Tool { name, args } => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let settings = settings_snapshot(&app);
                let catalog = super::hotkey_bind::catalog(&settings);
                let binding = binding_for_tool(&name, &args);
                let (available, blocked) =
                    state_to_availability(super::hotkey_bind::state(&settings, &catalog, &binding));
                if !available {
                    let reason = blocked.unwrap_or_else(|| "当前权限或插件状态不允许调用".into());
                    crate::companion::companion::tell_keyed(
                        &app,
                        "radial:error",
                        format!("快捷轮盘调用「{name}」没成：{reason}"),
                    );
                    return;
                }
                let Some(entry) = catalog.get(&name) else {
                    crate::companion::companion::tell_keyed(
                        &app,
                        "radial:error",
                        format!("快捷轮盘调用「{name}」没成：找不到工具 {name}"),
                    );
                    return;
                };
                match super::catalog::call(&app, entry, args, super::catalog::By::Hotkey).await {
                    Ok(reply) => {
                        let line = tool_reply_summary(&reply.content)
                            .unwrap_or_else(|| format!("{name} 做完了"));
                        kotone_core::log::log(&format!("radial menu: tool {name} ok: {line}"));
                        let _ = super::output::deliver::deliver(
                            &app,
                            format!("{name}：{line}"),
                            vec![kotone_core::output::DeliveryKind::Danmaku],
                            super::output::deliver::By::kotone(),
                        )
                        .await;
                    }
                    Err(err) => {
                        kotone_core::log::log(&format!("radial menu: tool {name} failed: {err}"));
                        crate::companion::companion::tell_keyed(
                            &app,
                            "radial:error",
                            format!("快捷轮盘调用「{name}」没成：{err}"),
                        );
                    }
                }
            });
        }
    }
}

fn tool_reply_summary(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.as_str(),
        Value::Object(object) => ["text", "note", "message", "summary", "receipt"]
            .iter()
            .find_map(|k| object.get(*k).and_then(Value::as_str))?,
        _ => return None,
    };
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(short_label(line, 60))
}

fn bindable_tools_from(settings: &Settings, catalog: &Catalog) -> Vec<RadialBindableTool> {
    let mut out: Vec<RadialBindableTool> = catalog
        .entries()
        .iter()
        .filter(|entry| {
            entry.bindable()
                && !crate::plugins::host::builtin::KEPT_FOR_OLD_HOTKEYS
                    .contains(&entry.name.as_str())
        })
        .map(|entry| {
            let state =
                super::hotkey_bind::state(settings, catalog, &Binding(json!({"tool": entry.name})));
            let (state_code, reason) = match state {
                CustomState::Ready => ("ready".into(), None),
                CustomState::Off => ("off".into(), Some("相关插件已关闭".into())),
                CustomState::NeedsConfirm(r) => ("needsConfirm".into(), Some(r)),
                CustomState::NeedsAllow(r) => ("needsAllow".into(), Some(r)),
                CustomState::Blocked(r) => ("blocked".into(), Some(r)),
            };
            let title = {
                let t = super::hotkey_bind::title_of(&entry.description);
                if t.is_empty() {
                    entry.name.clone()
                } else {
                    t
                }
            };
            RadialBindableTool {
                name: entry.name.clone(),
                title,
                state: state_code,
                reason,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 列出可绑定到快捷轮盘扇区的工具及当前权限状态。
#[tauri::command]
pub fn list_radial_bindable_tools(app: AppHandle) -> Vec<RadialBindableTool> {
    let settings = settings_snapshot(&app);
    let catalog = super::hotkey_bind::catalog(&settings);
    bindable_tools_from(&settings, &catalog)
}

// ---------- 工具服务委托实现：radial.list / radial.set_slot / radial.clear_slot ----------

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RadialListArgs {
    #[serde(default)]
    game_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetSlotArgs {
    #[serde(default)]
    game_id: Option<String>,
    slot_index: usize,
    #[serde(default)]
    submenu_index: Option<usize>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    action: SetSlotActionArgs,
}

fn default_submenu_slot_count() -> u8 {
    DEFAULT_SLOT_COUNT
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum SetSlotActionArgs {
    Automation {
        id: String,
        #[serde(default)]
        args: Option<Value>,
    },
    Tool {
        name: String,
        #[serde(default)]
        args: Option<Value>,
    },
    Ask {
        text: String,
    },
    Submenu {
        #[serde(default)]
        title: Option<String>,
        #[serde(default = "default_submenu_slot_count", rename = "slotCount")]
        slot_count: u8,
        #[serde(default)]
        slots: Vec<SetSubSlotArgs>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetSubSlotArgs {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    action: SetSubSlotActionArgs,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum SetSubSlotActionArgs {
    Empty,
    Automation {
        id: String,
        #[serde(default)]
        args: Option<Value>,
    },
    Tool {
        name: String,
        #[serde(default)]
        args: Option<Value>,
    },
    Ask {
        text: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClearSlotArgs {
    #[serde(default)]
    game_id: Option<String>,
    slot_index: usize,
    #[serde(default)]
    submenu_index: Option<usize>,
}

fn trim_non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn normalize_action_args(args: Option<Value>) -> Result<Value, HostError> {
    match args {
        None | Some(Value::Null) => Ok(Value::Null),
        Some(v @ Value::Object(_)) => Ok(v),
        Some(_) => Err(HostError::InvalidArguments("action.args 必须是对象".into())),
    }
}

fn resolve_leaf_spec(
    explicit_label: Option<String>,
    explicit_icon: Option<String>,
    action: SetSubSlotActionArgs,
    settings: &Settings,
    catalog: &Catalog,
    lookup_automation: &dyn Fn(&str) -> Option<String>,
) -> Result<(String, String, RadialLeafAction), HostError> {
    match action {
        SetSubSlotActionArgs::Empty => Ok((
            explicit_label.unwrap_or_default(),
            explicit_icon.unwrap_or_default(),
            RadialLeafAction::Empty,
        )),
        SetSubSlotActionArgs::Automation { id, args } => {
            let trimmed_id = id.trim().to_string();
            if trimmed_id.is_empty() {
                return Err(HostError::InvalidArguments("自动化 ID 不能为空".into()));
            }
            let auto_name = lookup_automation(&trimmed_id).ok_or_else(|| {
                HostError::InvalidArguments(format!(
                    "找不到自动化「{trimmed_id}」（可用 automation.list 查看）"
                ))
            })?;
            let normalized_args = normalize_action_args(args)?;
            let label = explicit_label.unwrap_or(auto_name);
            let icon = explicit_icon.unwrap_or_else(|| "zap".to_string());
            Ok((
                label,
                icon,
                RadialLeafAction::Automation {
                    id: trimmed_id,
                    args: normalized_args,
                },
            ))
        }
        SetSubSlotActionArgs::Tool { name, args } => {
            let trimmed_name = name.trim().to_string();
            if trimmed_name.is_empty() {
                return Err(HostError::InvalidArguments("工具名称不能为空".into()));
            }
            let Some(entry) = catalog.get(&trimmed_name) else {
                if let Some(reason) = super::hotkey_bind::sources_off(settings, &trimmed_name) {
                    return Err(HostError::InvalidArguments(reason));
                }
                if let Some((plugin_name, false)) =
                    super::hotkey_bind::owner_of(settings, &trimmed_name)
                {
                    return Err(HostError::InvalidArguments(format!(
                        "工具「{trimmed_name}」所属插件「{plugin_name}」已关闭"
                    )));
                }
                return Err(HostError::InvalidArguments(format!(
                    "找不到工具「{trimmed_name}」"
                )));
            };
            if crate::plugins::host::builtin::KEPT_FOR_OLD_HOTKEYS.contains(&trimmed_name.as_str())
            {
                return Err(HostError::InvalidArguments(format!(
                    "工具「{trimmed_name}」仅保留用于兼容旧热键，不能绑定到快捷轮盘；请先用 automation.list 查找对应自带自动化（如「喊对面战绩」「喊我方战绩」「喊开黑情况」「喊对面闪现」），按 action.type = \"automation\" 绑定"
                )));
            }
            if entry.not_for_programs || !entry.bindable() {
                return Err(HostError::InvalidArguments(format!(
                    "工具「{trimmed_name}」不能绑定到快捷轮盘"
                )));
            }
            let normalized_args = normalize_action_args(args)?;
            let title = super::hotkey_bind::title_of(&entry.description);
            let fallback_label = if title.is_empty() {
                trimmed_name.clone()
            } else {
                title
            };
            let label = explicit_label.unwrap_or(fallback_label);
            let icon = explicit_icon.unwrap_or_else(|| "terminal".to_string());
            Ok((
                label,
                icon,
                RadialLeafAction::Tool {
                    name: trimmed_name,
                    args: normalized_args,
                },
            ))
        }
        SetSubSlotActionArgs::Ask { text } => {
            let trimmed = text.trim().to_string();
            let char_len = trimmed.chars().count();
            if !(1..=MAX_ASK_CHARS).contains(&char_len) {
                return Err(HostError::InvalidArguments(format!(
                    "语音内容长度必须在 1 到 {MAX_ASK_CHARS} 字之间"
                )));
            }
            let label = explicit_label.unwrap_or_else(|| short_label(&trimmed, 12));
            let icon = explicit_icon.unwrap_or_else(|| "message-circle".to_string());
            Ok((label, icon, RadialLeafAction::Ask { text: trimmed }))
        }
    }
}

fn leaf_to_root_action(action: RadialLeafAction) -> RadialAction {
    match action {
        RadialLeafAction::Empty => RadialAction::Empty,
        RadialLeafAction::Automation { id, args } => RadialAction::Automation { id, args },
        RadialLeafAction::Tool { name, args } => RadialAction::Tool { name, args },
        RadialLeafAction::Ask { text } => RadialAction::Ask { text },
    }
}

fn list_radial_config(cfg: &RadialMenuConfig, game_id: Option<&str>) -> HostResult {
    let Some(gid) = trim_non_empty(game_id) else {
        return serde_json::to_value(cfg)
            .map_err(|e| HostError::Failed(format!("序列化轮盘配置失败：{e}")));
    };
    let mut filtered = std::collections::BTreeMap::new();
    if let Some(set) = cfg.game_sets.get(&gid) {
        filtered.insert(gid.clone(), set.clone());
    }
    Ok(json!({
        "enabled": cfg.enabled,
        "hotkey": cfg.hotkey,
        "soundEnabled": cfg.sound_enabled,
        "soundVolume": cfg.sound_volume,
        "deadzonePx": cfg.deadzone_px,
        "defaultSet": cfg.default_set,
        "gameSets": filtered,
        "gameId": gid,
        "hasGameSet": cfg.game_sets.contains_key(&gid),
    }))
}

fn apply_set_slot(
    cfg: &mut RadialMenuConfig,
    args: Value,
    settings: &Settings,
    catalog: &Catalog,
    lookup_automation: &dyn Fn(&str) -> Option<String>,
) -> HostResult {
    let parsed: SetSlotArgs = parse(kotone_tools::catalog::TOOL_RADIAL_SET_SLOT, args)?;
    let explicit_label = trim_non_empty(parsed.label.as_deref());
    let explicit_icon = trim_non_empty(parsed.icon.as_deref());

    let (resolved_label, resolved_icon, resolved_action) = match parsed.action {
        SetSlotActionArgs::Automation { id, args } => {
            let (label, icon, leaf) = resolve_leaf_spec(
                explicit_label,
                explicit_icon,
                SetSubSlotActionArgs::Automation { id, args },
                settings,
                catalog,
                lookup_automation,
            )?;
            (label, icon, leaf_to_root_action(leaf))
        }
        SetSlotActionArgs::Tool { name, args } => {
            let (label, icon, leaf) = resolve_leaf_spec(
                explicit_label,
                explicit_icon,
                SetSubSlotActionArgs::Tool { name, args },
                settings,
                catalog,
                lookup_automation,
            )?;
            (label, icon, leaf_to_root_action(leaf))
        }
        SetSlotActionArgs::Ask { text } => {
            let (label, icon, leaf) = resolve_leaf_spec(
                explicit_label,
                explicit_icon,
                SetSubSlotActionArgs::Ask { text },
                settings,
                catalog,
                lookup_automation,
            )?;
            (label, icon, leaf_to_root_action(leaf))
        }
        SetSlotActionArgs::Submenu {
            title,
            slot_count,
            slots,
        } => {
            if parsed.submenu_index.is_some() {
                return Err(HostError::InvalidArguments(
                    "子轮盘最多只支持 1 层，不能嵌套子轮盘".into(),
                ));
            }
            if !matches!(slot_count, 4 | 6 | 8) {
                return Err(HostError::InvalidArguments(format!(
                    "子轮盘的扇区数必须是 4、6 或 8（收到 {slot_count}）"
                )));
            }
            if slots.len() > slot_count as usize {
                return Err(HostError::InvalidArguments(format!(
                    "子轮盘的槽位数量（{}）不能超过扇区数（{slot_count}）",
                    slots.len()
                )));
            }
            let trimmed_title = trim_non_empty(title.as_deref());
            let label = explicit_label
                .or_else(|| trimmed_title.clone())
                .unwrap_or_else(|| format!("子轮盘 {}", parsed.slot_index + 1));
            let resolved_title = trimmed_title.unwrap_or_else(|| label.clone());
            let icon = explicit_icon.unwrap_or_else(|| "layers".to_string());

            let mut resolved_slots = Vec::with_capacity(slots.len());
            for (sub_idx, sub) in slots.into_iter().enumerate() {
                let sub_id = trim_non_empty(sub.id.as_deref())
                    .unwrap_or_else(|| format!("sub-{}-{sub_idx}", parsed.slot_index));
                let (sub_label, sub_icon, sub_action) = resolve_leaf_spec(
                    trim_non_empty(sub.label.as_deref()),
                    trim_non_empty(sub.icon.as_deref()),
                    sub.action,
                    settings,
                    catalog,
                    lookup_automation,
                )?;
                resolved_slots.push(RadialSubSlot {
                    id: sub_id,
                    label: sub_label,
                    icon: sub_icon,
                    action: sub_action,
                });
            }

            (
                label,
                icon,
                RadialAction::Submenu {
                    title: resolved_title,
                    slot_count,
                    slots: resolved_slots,
                },
            )
        }
    };

    cfg.set_slot_incremental(
        parsed.game_id.as_deref(),
        parsed.slot_index,
        parsed.submenu_index,
        Some(resolved_label),
        Some(resolved_icon),
        resolved_action,
    )
    .map_err(HostError::InvalidArguments)
}

fn apply_clear_slot(cfg: &mut RadialMenuConfig, args: Value) -> HostResult {
    let parsed: ClearSlotArgs = parse(kotone_tools::catalog::TOOL_RADIAL_CLEAR_SLOT, args)?;
    cfg.clear_slot_incremental(
        parsed.game_id.as_deref(),
        parsed.slot_index,
        parsed.submenu_index,
    )
    .map_err(HostError::InvalidArguments)
}

fn persist_radial_menu(app: &AppHandle, next: &RadialMenuConfig) -> Result<(), HostError> {
    let next_value = serde_json::to_value(next)
        .map_err(|e| HostError::Failed(format!("序列化轮盘配置失败：{e}")))?;
    super::settings_cmd::update_settings_from_backend(app, json!({"radialMenu": next_value}))
        .map_err(|e| {
            if e.starts_with("配置项不合法") {
                HostError::InvalidArguments(e)
            } else {
                HostError::Failed(e)
            }
        })?;
    Ok(())
}

/// 工具服务 `radial.list`：查看快捷轮盘全局与按游戏配置（可选 `gameId` 过滤）。
pub(crate) fn invoke_list(app: &AppHandle, args: Value) -> HostResult {
    let parsed: RadialListArgs = if args.is_null() {
        RadialListArgs::default()
    } else {
        parse(kotone_tools::catalog::TOOL_RADIAL_LIST, args)?
    };
    let cfg = settings_snapshot(app).radial_menu;
    list_radial_config(&cfg, parsed.game_id.as_deref())
}

/// 工具服务 `radial.set_slot`：增量设置单个顶层或子轮盘槽位并原子落盘。
pub(crate) fn invoke_set_slot(app: &AppHandle, args: Value) -> HostResult {
    let settings = settings_snapshot(app);
    let catalog = super::hotkey_bind::catalog(&settings);
    let lib = crate::automation::library(app).map_err(HostError::Failed)?;
    let lookup = |id: &str| lib.get(id).map(|a| a.name);
    let mut next = settings.radial_menu.clone();
    let summary = apply_set_slot(&mut next, args, &settings, &catalog, &lookup)?;
    persist_radial_menu(app, &next)?;
    Ok(summary)
}

/// 工具服务 `radial.clear_slot`：清空单个顶层或子轮盘槽位并原子落盘。
pub(crate) fn invoke_clear_slot(app: &AppHandle, args: Value) -> HostResult {
    let mut next = settings_snapshot(app).radial_menu;
    let summary = apply_clear_slot(&mut next, args)?;
    persist_radial_menu(app, &next)?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::agent::Rule;
    use kotone_core::radial::RadialSubSlot;

    #[test]
    fn slot_permission_evaluation_reflects_ask_deny_and_plugin_off() {
        let mut settings = Settings::default();
        // 开启一个带工具的内置插件（如 game_chat 或 music）并测试不同权限规则
        settings
            .agent
            .permissions
            .rules
            .insert("game_chat.send".into(), Rule::Ask);
        settings
            .agent
            .permissions
            .rules
            .insert("automation.run".into(), Rule::Deny);
        let catalog = super::super::hotkey_bind::catalog(&settings);
        let lookup = |id: &str| Some(format!("标题:{id}"));

        let set = RadialSet {
            name: "测试盘".into(),
            slot_count: 6,
            slots: vec![
                RadialSlot {
                    id: "s1".into(),
                    label: String::new(),
                    icon: "chat".into(),
                    action: RadialAction::Ask {
                        text: "帮我看看对面技能".into(),
                    },
                },
                RadialSlot {
                    id: "s2".into(),
                    label: "发消息".into(),
                    icon: "send".into(),
                    action: RadialAction::Tool {
                        name: "game_chat.send".into(),
                        args: json!({"text": "gg"}),
                    },
                },
                RadialSlot {
                    id: "s3".into(),
                    label: "自动".into(),
                    icon: "play".into(),
                    action: RadialAction::Automation {
                        id: "auto-demo".into(),
                        args: Value::Null,
                    },
                },
                RadialSlot {
                    id: "s4".into(),
                    label: "音乐".into(),
                    icon: "music".into(),
                    action: RadialAction::Tool {
                        name: "music.player".into(),
                        args: json!({"action": "status"}),
                    },
                },
            ],
        };

        let views = build_root_views(&settings, &catalog, &set, Some(&lookup));
        assert_eq!(views.len(), 6);
        assert!(views[0].available);
        assert_eq!(views[0].kind, "ask");
        assert_eq!(views[0].label, "帮我看看对面技能");

        // game_chat.send 设为 Ask → 轮盘上不可用（不能弹窗确认）
        assert!(!views[1].available);
        assert_eq!(views[1].kind, "tool");
        assert!(views[1]
            .blocked_reason
            .as_deref()
            .is_some_and(|r| r.contains("设置 → 权限")));

        // automation.run 设为 Deny → 轮盘上不可用
        assert!(!views[2].available);
        assert_eq!(views[2].kind, "automation");
        assert!(views[2].blocked_reason.is_some());

        // music.player 关闭插件 → Off
        let mut off_settings = settings.clone();
        off_settings
            .plugins
            .entry("music".into())
            .or_default()
            .enabled = Some(false);
        let off_catalog = super::super::hotkey_bind::catalog(&off_settings);
        let off_views = build_root_views(&off_settings, &off_catalog, &set, Some(&lookup));
        assert!(!off_views[3].available);
        assert!(off_views[3]
            .blocked_reason
            .as_deref()
            .is_some_and(|r| r.contains("插件已关闭")));

        // 找不到自动化 → 不可用
        let missing = |_: &str| None;
        let missing_views = build_root_views(&settings, &catalog, &set, Some(&missing));
        assert!(!missing_views[2].available);
        assert!(missing_views[2]
            .blocked_reason
            .as_deref()
            .is_some_and(|r| r.contains("找不到自动化")));
    }

    #[test]
    fn submenu_drill_down_updates_level_slots_and_center() {
        let settings = Settings::default();
        let catalog = super::super::hotkey_bind::catalog(&settings);
        let lookup = |id: &str| Some(format!("自动:{id}"));
        let set = RadialSet {
            name: "主盘".into(),
            slot_count: 4,
            slots: vec![
                RadialSlot {
                    id: "sub".into(),
                    label: "快捷提问".into(),
                    icon: "folder".into(),
                    action: RadialAction::Submenu {
                        title: "快捷提问".into(),
                        slot_count: 4,
                        slots: vec![
                            RadialSubSlot {
                                id: "a1".into(),
                                label: "查状态".into(),
                                icon: "eye".into(),
                                action: RadialLeafAction::Ask {
                                    text: "现在情况怎么样".into(),
                                },
                            },
                            RadialSubSlot {
                                id: "a2".into(),
                                label: "".into(),
                                icon: "play".into(),
                                action: RadialLeafAction::Automation {
                                    id: "macro-1".into(),
                                    args: Value::Null,
                                },
                            },
                        ],
                    },
                },
                RadialSlot {
                    id: "top-ask".into(),
                    label: "问她".into(),
                    icon: "mic".into(),
                    action: RadialAction::Ask {
                        text: "在吗".into(),
                    },
                },
            ],
        };

        let root_views = build_root_views(&settings, &catalog, &set, Some(&lookup));
        assert_eq!(root_views.len(), 4);
        assert_eq!(root_views[0].kind, "submenu");
        assert_eq!(root_views[0].subtitle, "2 项操作");

        let mut session = SessionViewState {
            set_name: set.name.clone(),
            game_id: None,
            deadzone_px: 38.0,
            sound_enabled: true,
            sound_volume: 55,
            center_lx: 500.0,
            center_ly: 500.0,
            root_set: set,
            root_views,
            submenu_views: None,
            level: LevelState::Root,
            cursor_angle_deg: 0.0,
            cursor_distance_px: 0.0,
            hovered_slot: None,
        };

        // 顶层 slot 0 是子菜单，不产生叶子动作
        assert!(session.leaf_action_at(0).is_none());
        assert!(matches!(
            session.leaf_action_at(1),
            Some(RadialLeafAction::Ask { .. })
        ));

        // 下钻进 slot 0 的子菜单
        assert!(session.enter_submenu(0, &settings, &catalog, Some(&lookup), (500.0, 320.0)));
        // 已在子菜单层：不能再套一层
        assert!(!session.enter_submenu(0, &settings, &catalog, Some(&lookup), (500.0, 320.0)));

        let frame = session.to_frame();
        assert_eq!(frame.submenu_title.as_deref(), Some("快捷提问"));
        assert_eq!(frame.center_x, 500.0);
        assert_eq!(frame.center_y, 320.0);
        assert_eq!(frame.slot_count, 4);
        assert_eq!(frame.slots.len(), 4);
        assert_eq!(frame.slots[0].kind, "ask");
        assert_eq!(frame.slots[1].kind, "automation");
        assert_eq!(frame.slots[1].label, "自动:macro-1");
        assert_eq!(frame.slots[2].kind, "empty");

        assert!(matches!(
            session.leaf_action_at(0),
            Some(RadialLeafAction::Ask { ref text }) if text == "现在情况怎么样"
        ));
    }

    #[test]
    fn bindable_tools_list_includes_permission_states() {
        let mut settings = Settings::default();
        settings
            .agent
            .permissions
            .rules
            .insert("game_chat.send".into(), Rule::Deny);
        let catalog = super::super::hotkey_bind::catalog(&settings);
        let tools = bindable_tools_from(&settings, &catalog);
        assert!(!tools.is_empty());
        let chat = tools.iter().find(|t| t.name == "game_chat.send").unwrap();
        assert_eq!(chat.state, "blocked");
        assert!(chat.reason.is_some());
    }

    #[test]
    fn legacy_hotkey_only_tools_like_lol_shout_cannot_bind_to_radial_menu() {
        let mut settings = Settings::default();
        settings.plugins.entry("lol".into()).or_default().enabled = Some(true);
        let catalog = super::super::hotkey_bind::catalog(&settings);
        let tools = bindable_tools_from(&settings, &catalog);
        assert!(
            !tools.iter().any(|t| t.name == "lol.shout"),
            "lol.shout 不应出现在轮盘可绑定工具列表中"
        );
        let mut cfg = settings.radial_menu.clone();
        let err = apply_set_slot(
            &mut cfg,
            json!({
                "slotIndex": 0,
                "action": { "type": "tool", "name": "lol.shout", "args": { "what": "records", "side": "enemy" } }
            }),
            &settings,
            &catalog,
            &|_| None,
        )
        .unwrap_err();
        let msg = format!("{err:?}");
        assert!(
            msg.contains("automation.list") && msg.contains("automation"),
            "应提示改用自带自动化绑定：{msg}"
        );
    }

    #[test]
    fn radial_tools_list_set_and_clear_slot_validate_and_update_incrementally() {
        let mut settings = Settings::default();
        settings.plugins.entry("music".into()).or_default().enabled = Some(true);
        let catalog = super::super::hotkey_bind::catalog(&settings);
        let lookup = |id: &str| match id {
            "auto-1" | "demo.auto-ping" => Some(format!("名称:{id}")),
            _ => None,
        };
        let mut cfg = settings.radial_menu.clone();

        // 1. radial.set_slot (automation) 自动补全 label 和默认 icon "zap"
        let res = apply_set_slot(
            &mut cfg,
            json!({
                "slotIndex": 0,
                "action": { "type": "automation", "id": "demo.auto-ping" }
            }),
            &settings,
            &catalog,
            &lookup,
        )
        .unwrap();
        assert_eq!(res["slotIndex"], 0);
        assert_eq!(cfg.default_set.slots[0].label, "名称:demo.auto-ping");
        assert_eq!(cfg.default_set.slots[0].icon, "zap");

        // 2. radial.set_slot (tool) 自动补全 label 和默认 icon "terminal"，验证 bindable
        apply_set_slot(
            &mut cfg,
            json!({
                "gameId": "demo-game",
                "slotIndex": 1,
                "action": { "type": "tool", "name": "music.player", "args": { "action": "pause" } }
            }),
            &settings,
            &catalog,
            &lookup,
        )
        .unwrap();
        assert_eq!(cfg.game_sets["demo-game"].slots[1].icon, "terminal");
        assert!(!cfg.game_sets["demo-game"].slots[1].label.is_empty());

        // 3. radial.set_slot (ask) 派生短 label 和默认 icon "message-circle"
        apply_set_slot(
            &mut cfg,
            json!({
                "gameId": "demo-game",
                "slotIndex": 2,
                "action": { "type": "ask", "text": "帮我看一下对面关键技能冷却好了没" }
            }),
            &settings,
            &catalog,
            &lookup,
        )
        .unwrap();
        assert_eq!(cfg.game_sets["demo-game"].slots[2].icon, "message-circle");
        assert!(cfg.game_sets["demo-game"].slots[2].label.ends_with('…'));

        // 4. radial.set_slot (submenu) + 修改子槽位 + 保留已有子槽位
        apply_set_slot(
            &mut cfg,
            json!({
                "slotIndex": 3,
                "action": {
                    "type": "submenu",
                    "title": "快捷操作",
                    "slotCount": 4,
                    "slots": [
                        { "action": { "type": "automation", "id": "auto-1" } }
                    ]
                }
            }),
            &settings,
            &catalog,
            &lookup,
        )
        .unwrap();
        assert_eq!(cfg.default_set.slots[3].icon, "layers");
        assert_eq!(cfg.default_set.slots[3].label, "快捷操作");

        apply_set_slot(
            &mut cfg,
            json!({
                "slotIndex": 3,
                "submenuIndex": 1,
                "label": "报状态",
                "action": { "type": "ask", "text": "现在局势怎么样" }
            }),
            &settings,
            &catalog,
            &lookup,
        )
        .unwrap();
        let RadialAction::Submenu { slots, .. } = &cfg.default_set.slots[3].action else {
            panic!();
        };
        assert_eq!(slots[0].label, "名称:auto-1");
        assert_eq!(slots[1].label, "报状态");

        // 5. radial.list 过滤与全量
        let full_list = list_radial_config(&cfg, None).unwrap();
        assert!(full_list["gameSets"]["demo-game"].is_object());
        let filtered_list = list_radial_config(&cfg, Some("demo-game")).unwrap();
        assert_eq!(filtered_list["hasGameSet"], true);
        assert!(filtered_list["gameSets"]["demo-game"].is_object());
        let missing_list = list_radial_config(&cfg, Some("unknown-game")).unwrap();
        assert_eq!(missing_list["hasGameSet"], false);
        assert!(missing_list["gameSets"].as_object().unwrap().is_empty());

        // 6. radial.clear_slot 清空子槽位与顶层槽位
        apply_clear_slot(&mut cfg, json!({ "slotIndex": 3, "submenuIndex": 0 })).unwrap();
        let RadialAction::Submenu { slots, .. } = &cfg.default_set.slots[3].action else {
            panic!();
        };
        assert!(matches!(slots[0].action, RadialLeafAction::Empty));
        assert!(matches!(slots[1].action, RadialLeafAction::Ask { .. }));

        apply_clear_slot(&mut cfg, json!({ "gameId": "demo-game", "slotIndex": 1 })).unwrap();
        assert!(matches!(
            cfg.game_sets["demo-game"].slots[1].action,
            RadialAction::Empty
        ));
    }

    #[test]
    fn radial_tools_reject_unknown_fields_missing_targets_and_untrainable_tools() {
        let settings = Settings::default();
        let catalog = super::super::hotkey_bind::catalog(&settings);
        let lookup = |_: &str| None;
        let mut cfg = settings.radial_menu.clone();

        // deny_unknown_fields
        assert!(matches!(
            apply_set_slot(
                &mut cfg,
                json!({
                    "slotIndex": 0,
                    "extraField": true,
                    "action": { "type": "ask", "text": "hello" }
                }),
                &settings,
                &catalog,
                &lookup,
            ),
            Err(HostError::InvalidArguments(_))
        ));

        // 不存在的自动化
        assert!(matches!(
            apply_set_slot(
                &mut cfg,
                json!({
                    "slotIndex": 0,
                    "action": { "type": "automation", "id": "missing-auto" }
                }),
                &settings,
                &catalog,
                &lookup,
            ),
            Err(HostError::InvalidArguments(_))
        ));

        // 不可绑定工具 (say / state.schema)
        for bad_tool in ["say", "state.schema", "no.such.tool"] {
            assert!(
                matches!(
                    apply_set_slot(
                        &mut cfg,
                        json!({
                            "slotIndex": 0,
                            "action": { "type": "tool", "name": bad_tool }
                        }),
                        &settings,
                        &catalog,
                        &lookup,
                    ),
                    Err(HostError::InvalidArguments(_))
                ),
                "工具 {bad_tool} 应被拒绝"
            );
        }

        // 空 Ask
        assert!(matches!(
            apply_set_slot(
                &mut cfg,
                json!({
                    "slotIndex": 0,
                    "action": { "type": "ask", "text": "   " }
                }),
                &settings,
                &catalog,
                &lookup,
            ),
            Err(HostError::InvalidArguments(_))
        ));

        // radial.clear_slot 未知字段
        assert!(matches!(
            apply_clear_slot(&mut cfg, json!({ "slotIndex": 0, "unknown": 1 })),
            Err(HostError::InvalidArguments(_))
        ));
    }
}
