//! 覆盖层快捷轮盘图层（ADR 076）：纯显示状态管理与穿透层事件广播。
//!
//! 严禁在此目录内引用上层业务模块；热键追踪与动作分发在 `foundation::radial_menu`。

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use kotone_core::overlay::Layer;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

/// 穿透层快捷轮盘状态广播事件。
pub const EVENT: &str = "kotone://radial-menu";

const CONFIRM_FLASH_MS: u64 = 140;

/// 广播给穿透层的轮盘当前帧。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadialFrame {
    pub open: bool,
    pub revision: u64,
    pub center_x: f64,
    pub center_y: f64,
    pub deadzone_px: f64,
    pub slot_count: u8,
    pub set_name: String,
    pub game_id: Option<String>,
    pub submenu_title: Option<String>,
    pub cursor_angle_deg: f64,
    pub cursor_distance_px: f64,
    pub hovered_slot: Option<usize>,
    pub confirmed_slot: Option<usize>,
    pub sound_enabled: bool,
    pub sound_volume: u8,
    pub slots: Vec<RadialSlotView>,
}

/// 单个轮盘扇区的渲染视图。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadialSlotView {
    pub index: usize,
    pub id: String,
    pub label: String,
    pub icon: String,
    /// `"empty" | "automation" | "tool" | "ask" | "submenu"`
    pub kind: String,
    pub subtitle: String,
    pub available: bool,
    pub blocked_reason: Option<String>,
}

#[derive(Default)]
struct RadialState {
    generation: u64,
    revision: u64,
    layer_active: bool,
    frame: RadialFrame,
}

fn store() -> &'static Mutex<RadialState> {
    static STORE: OnceLock<Mutex<RadialState>> = OnceLock::new();
    STORE.get_or_init(Default::default)
}

fn emit_frame(app: &AppHandle, frame: &RadialFrame) {
    let _ = app.emit_to(super::PASSTHROUGH, EVENT, frame);
}

/// 展示或更新快捷轮盘帧，确保穿透层 `RadialMenu` 图层激活。
pub fn show_frame(app: &AppHandle, mut frame: RadialFrame) {
    if let Some(window) = app.get_webview_window(super::PASSTHROUGH) {
        let _ = window.set_ignore_cursor_events(true);
    }
    let emitted = {
        let mut guard = store().lock().unwrap();
        guard.generation += 1;
        guard.revision += 1;
        frame.revision = guard.revision;
        guard.layer_active = true;
        guard.frame = frame;
        guard.frame.clone()
    };
    super::set_layer(app, Layer::RadialMenu, true);
    emit_frame(app, &emitted);
}

/// 收起快捷轮盘。若带 `confirmed_slot`，保留 140ms 确认动效后再关闭图层；否则立即隐藏。
pub fn hide(app: &AppHandle, confirmed_slot: Option<usize>) {
    let (emitted, flash_gen) = {
        let mut guard = store().lock().unwrap();
        guard.generation += 1;
        let gen = guard.generation;
        guard.revision += 1;
        if confirmed_slot.is_some() {
            guard.frame.open = false;
            guard.frame.revision = guard.revision;
            guard.frame.confirmed_slot = confirmed_slot;
            (guard.frame.clone(), Some(gen))
        } else {
            guard.layer_active = false;
            guard.frame = RadialFrame {
                revision: guard.revision,
                ..Default::default()
            };
            (guard.frame.clone(), None)
        }
    };
    emit_frame(app, &emitted);
    if let Some(gen) = flash_gen {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(CONFIRM_FLASH_MS)).await;
            let should_hide = {
                let mut guard = store().lock().unwrap();
                if guard.generation == gen {
                    guard.layer_active = false;
                    guard.revision += 1;
                    guard.frame = RadialFrame {
                        revision: guard.revision,
                        ..Default::default()
                    };
                    true
                } else {
                    false
                }
            };
            if should_hide {
                super::set_layer(&app, Layer::RadialMenu, false);
            }
        });
    } else {
        super::set_layer(app, Layer::RadialMenu, false);
    }
}

/// 清理轮盘临时状态（“停下” / 独占全屏时调用）。若原本处于打开或激活态返回 `true`。
pub fn clear_transient(app: &AppHandle) -> bool {
    let closed = {
        let mut guard = store().lock().unwrap();
        if !guard.frame.open && !guard.layer_active {
            return false;
        }
        guard.generation += 1;
        guard.revision += 1;
        guard.layer_active = false;
        guard.frame = RadialFrame {
            revision: guard.revision,
            ..Default::default()
        };
        guard.frame.clone()
    };
    emit_frame(app, &closed);
    super::set_layer(app, Layer::RadialMenu, false);
    true
}

/// 获取当前快捷轮盘状态快照（穿透层页面初始化拉取用）。
#[tauri::command]
pub fn get_radial_menu_state() -> RadialFrame {
    store().lock().unwrap().frame.clone()
}

#[cfg(test)]
impl RadialState {
    fn reset_for_test() {
        *store().lock().unwrap() = RadialState::default();
    }
}

#[cfg(test)]
pub(crate) fn set_open_for_test(frame: RadialFrame) {
    let mut guard = store().lock().unwrap();
    guard.generation += 1;
    guard.revision += 1;
    guard.layer_active = true;
    guard.frame = frame;
    guard.frame.revision = guard.revision;
}

#[cfg(test)]
pub(crate) fn clear_state_for_test() -> bool {
    let mut guard = store().lock().unwrap();
    if !guard.frame.open && !guard.layer_active {
        return false;
    }
    guard.generation += 1;
    guard.revision += 1;
    guard.layer_active = false;
    guard.frame = RadialFrame {
        revision: guard.revision,
        ..Default::default()
    };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radial_state_open_and_clear_transient_cycle() {
        RadialState::reset_for_test();
        assert!(!clear_state_for_test());
        set_open_for_test(RadialFrame {
            open: true,
            slot_count: 6,
            set_name: "全局轮盘".into(),
            ..Default::default()
        });
        assert!(get_radial_menu_state().open);
        assert!(clear_state_for_test());
        let after = get_radial_menu_state();
        assert!(!after.open);
        assert!(!clear_state_for_test());
    }
}
