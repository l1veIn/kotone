//! 快捷轮盘（ADR 076）：配置类型、校验与纯几何计算内核（无平台依赖，可独立单测）。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_DEADZONE_PX: f64 = 38.0;
pub const INNER_RADIUS_PX: f64 = 48.0;
pub const OUTER_RADIUS_PX: f64 = 144.0;
pub const EDGE_PADDING_PX: f64 = 16.0;
pub const BLIND_FLICK_MAX_MS: u64 = 80;
pub const BLIND_FLICK_MIN_DIST_PX: f64 = 24.0;
pub const SUBMENU_EXPAND_DIST_PX: f64 = 144.0;

pub const MIN_DEADZONE_PX: u32 = 20;
pub const MAX_DEADZONE_PX: u32 = 80;
pub const MAX_SOUND_VOLUME: u8 = 100;
pub const MAX_ASK_CHARS: usize = 200;

fn default_true() -> bool {
    true
}

fn default_sound_volume() -> u8 {
    55
}

fn default_deadzone_px() -> u32 {
    38
}

pub const DEFAULT_SLOT_COUNT: u8 = 6;

fn default_slot_count() -> u8 {
    DEFAULT_SLOT_COUNT
}

fn empty_slots(count: u8) -> Vec<RadialSlot> {
    (0..count as usize)
        .map(|i| RadialSlot {
            id: format!("slot-{}", i + 1),
            label: String::new(),
            icon: String::new(),
            action: RadialAction::Empty,
        })
        .collect()
}

fn default_global_set() -> RadialSet {
    RadialSet {
        name: "全局轮盘".into(),
        slot_count: DEFAULT_SLOT_COUNT,
        slots: empty_slots(DEFAULT_SLOT_COUNT),
    }
}

/// 轮盘全局配置（`config.json` 中的 `radialMenu`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RadialMenuConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub hotkey: String,
    #[serde(default = "default_true")]
    pub sound_enabled: bool,
    #[serde(default = "default_sound_volume")]
    pub sound_volume: u8,
    #[serde(default = "default_deadzone_px")]
    pub deadzone_px: u32,
    #[serde(default = "default_global_set")]
    pub default_set: RadialSet,
    /// 按游戏覆盖的轮盘配置（键为游戏 ID）。保留空对象序列化以便配置目录完整覆盖。
    #[serde(default)]
    pub game_sets: BTreeMap<String, RadialSet>,
}

impl Default for RadialMenuConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: String::new(),
            sound_enabled: true,
            sound_volume: default_sound_volume(),
            deadzone_px: default_deadzone_px(),
            default_set: default_global_set(),
            game_sets: BTreeMap::new(),
        }
    }
}

/// 一组轮盘扇区配置（4 / 6 / 8 个槽位）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RadialSet {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_slot_count")]
    pub slot_count: u8,
    #[serde(default)]
    pub slots: Vec<RadialSlot>,
}

impl Default for RadialSet {
    fn default() -> Self {
        Self {
            name: String::new(),
            slot_count: default_slot_count(),
            slots: Vec::new(),
        }
    }
}

/// 顶层轮盘的一个扇区槽位。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RadialSlot {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub action: RadialAction,
}

/// 顶层扇区动作：空、运行自动化、调工具、对琴音说一句话，或展开一层子轮盘。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RadialAction {
    #[default]
    Empty,
    Automation {
        id: String,
        #[serde(default)]
        args: Value,
    },
    Tool {
        name: String,
        #[serde(default)]
        args: Value,
    },
    Ask {
        text: String,
    },
    Submenu {
        title: String,
        #[serde(default = "default_slot_count")]
        slot_count: u8,
        #[serde(default)]
        slots: Vec<RadialSubSlot>,
    },
}

/// 子轮盘中的一个扇区槽位（仅允许叶子动作，结构上保证最多 1 级子菜单）。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RadialSubSlot {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub action: RadialLeafAction,
}

/// 叶子动作（无嵌套子菜单）。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RadialLeafAction {
    #[default]
    Empty,
    Automation {
        id: String,
        #[serde(default)]
        args: Value,
    },
    Tool {
        name: String,
        #[serde(default)]
        args: Value,
    },
    Ask {
        text: String,
    },
}

fn is_valid_slot_count(n: u8) -> bool {
    matches!(n, 4 | 6 | 8)
}

fn validate_leaf_action(action: &RadialLeafAction, context: &str) -> Result<(), String> {
    match action {
        RadialLeafAction::Empty => Ok(()),
        RadialLeafAction::Automation { id, .. } => {
            if id.trim().is_empty() {
                return Err(format!("{context}的自动化 ID 不能为空"));
            }
            Ok(())
        }
        RadialLeafAction::Tool { name, .. } => {
            if name.trim().is_empty() {
                return Err(format!("{context}的工具名称不能为空"));
            }
            Ok(())
        }
        RadialLeafAction::Ask { text } => {
            let len = text.trim().chars().count();
            if !(1..=MAX_ASK_CHARS).contains(&len) {
                return Err(format!(
                    "{context}的语音内容长度必须在 1 到 {MAX_ASK_CHARS} 字之间"
                ));
            }
            Ok(())
        }
    }
}

fn validate_set(set: &RadialSet, context: &str) -> Result<(), String> {
    if !is_valid_slot_count(set.slot_count) {
        return Err(format!("{context}的扇区数必须是 4、6 或 8"));
    }
    if set.slots.len() > set.slot_count as usize {
        return Err(format!(
            "{context}的槽位数量（{}）不能超过扇区数（{}）",
            set.slots.len(),
            set.slot_count
        ));
    }
    for (idx, slot) in set.slots.iter().enumerate() {
        let slot_ctx = format!("{context}第 {} 个槽位", idx + 1);
        match &slot.action {
            RadialAction::Empty => {}
            RadialAction::Automation { id, .. } => {
                if id.trim().is_empty() {
                    return Err(format!("{slot_ctx}的自动化 ID 不能为空"));
                }
            }
            RadialAction::Tool { name, .. } => {
                if name.trim().is_empty() {
                    return Err(format!("{slot_ctx}的工具名称不能为空"));
                }
            }
            RadialAction::Ask { text } => {
                let len = text.trim().chars().count();
                if !(1..=MAX_ASK_CHARS).contains(&len) {
                    return Err(format!(
                        "{slot_ctx}的语音内容长度必须在 1 到 {MAX_ASK_CHARS} 字之间"
                    ));
                }
            }
            RadialAction::Submenu {
                slot_count, slots, ..
            } => {
                if !is_valid_slot_count(*slot_count) {
                    return Err(format!("{slot_ctx}子轮盘的扇区数必须是 4、6 或 8"));
                }
                if slots.len() > *slot_count as usize {
                    return Err(format!(
                        "{slot_ctx}子轮盘的槽位数量（{}）不能超过扇区数（{}）",
                        slots.len(),
                        slot_count
                    ));
                }
                for (sub_idx, sub) in slots.iter().enumerate() {
                    let sub_ctx = format!("{slot_ctx}子轮盘第 {} 个槽位", sub_idx + 1);
                    validate_leaf_action(&sub.action, &sub_ctx)?;
                }
            }
        }
    }
    Ok(())
}

impl RadialMenuConfig {
    /// 校验轮盘配置是否合法。
    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_DEADZONE_PX..=MAX_DEADZONE_PX).contains(&self.deadzone_px) {
            return Err(format!(
                "轮盘死区半径必须在 {MIN_DEADZONE_PX} 到 {MAX_DEADZONE_PX} 像素之间"
            ));
        }
        if self.sound_volume > MAX_SOUND_VOLUME {
            return Err(format!("轮盘音效音量必须在 0 到 {MAX_SOUND_VOLUME} 之间"));
        }
        let hotkey = self.hotkey.trim();
        if !hotkey.is_empty() && crate::hotkey::parse_hotkey(hotkey).is_none() {
            return Err(format!(
                "认不出「{hotkey}」这个轮盘呼出热键：请写成 F8、Ctrl+Alt+K、Mouse4 这样"
            ));
        }
        validate_set(&self.default_set, "全局轮盘")?;
        for (game_id, set) in &self.game_sets {
            if game_id.trim().is_empty() {
                return Err("按游戏设置的轮盘配置中游戏 ID 不能为空".into());
            }
            validate_set(set, &format!("游戏 {game_id} 的轮盘"))?;
        }
        Ok(())
    }

    /// 根据当前前台游戏返回应使用的轮盘配置；未匹配或未配置时回退全局轮盘。
    pub fn active_set(&self, foreground_game: Option<&str>) -> (&RadialSet, Option<&str>) {
        if let Some(game) = foreground_game {
            if let Some((key, set)) = self.game_sets.get_key_value(game) {
                return (set, Some(key.as_str()));
            }
        }
        (&self.default_set, None)
    }

    /// 语义化增量设置单个顶层或 1 级子轮盘槽位；校验失败时不改变原配置。
    pub fn set_slot_incremental(
        &mut self,
        game_id: Option<&str>,
        slot_index: usize,
        submenu_index: Option<usize>,
        label: Option<String>,
        icon: Option<String>,
        action: RadialAction,
    ) -> Result<Value, String> {
        let mut next = self.clone();
        let target_game_id = game_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let set = match &target_game_id {
            Some(gid) => next
                .game_sets
                .entry(gid.clone())
                .or_insert_with(|| RadialSet {
                    name: gid.clone(),
                    slot_count: DEFAULT_SLOT_COUNT,
                    slots: empty_slots(DEFAULT_SLOT_COUNT),
                }),
            None => &mut next.default_set,
        };
        if slot_index >= set.slot_count as usize {
            return Err(format!(
                "槽位下标 {slot_index} 超出范围（当前轮盘共 {} 个槽位，有效范围 0..{}）",
                set.slot_count,
                set.slot_count.saturating_sub(1)
            ));
        }
        pad_root_slots(set);

        let (summary_slot_count, summary_slot) = match submenu_index {
            None => {
                let normalized_action = match action {
                    RadialAction::Submenu {
                        title,
                        slot_count,
                        slots,
                    } => {
                        if !is_valid_slot_count(slot_count) {
                            return Err(format!(
                                "子轮盘的扇区数必须是 4、6 或 8（收到 {slot_count}）"
                            ));
                        }
                        let mut next_slots = if slots.is_empty() {
                            if let RadialAction::Submenu {
                                slots: existing_slots,
                                ..
                            } = &set.slots[slot_index].action
                            {
                                let mut kept = existing_slots.clone();
                                if kept.len() > slot_count as usize {
                                    if kept
                                        .iter()
                                        .skip(slot_count as usize)
                                        .all(|s| matches!(s.action, RadialLeafAction::Empty))
                                    {
                                        kept.truncate(slot_count as usize);
                                    } else {
                                        return Err(format!(
                                            "子轮盘当前有超过 {slot_count} 个已配置的槽位，请先清空多余槽位"
                                        ));
                                    }
                                }
                                kept
                            } else {
                                Vec::new()
                            }
                        } else {
                            if slots.len() > slot_count as usize {
                                return Err(format!(
                                    "子轮盘的槽位数量（{}）不能超过扇区数（{slot_count}）",
                                    slots.len()
                                ));
                            }
                            slots
                        };
                        while next_slots.len() < slot_count as usize {
                            let sub_idx = next_slots.len();
                            next_slots.push(RadialSubSlot {
                                id: format!("sub-{slot_index}-{sub_idx}"),
                                label: String::new(),
                                icon: String::new(),
                                action: RadialLeafAction::Empty,
                            });
                        }
                        for (sub_idx, sub) in next_slots.iter_mut().enumerate() {
                            if sub.id.trim().is_empty() {
                                sub.id = format!("sub-{slot_index}-{sub_idx}");
                            }
                        }
                        RadialAction::Submenu {
                            title,
                            slot_count,
                            slots: next_slots,
                        }
                    }
                    other => other,
                };
                let existing_id = set.slots[slot_index].id.trim().to_string();
                let id = if existing_id.is_empty() {
                    format!("slot-{slot_index}")
                } else {
                    existing_id
                };
                set.slots[slot_index] = RadialSlot {
                    id,
                    label: label.unwrap_or_default(),
                    icon: icon.unwrap_or_default(),
                    action: normalized_action,
                };
                let slot_json = serde_json::to_value(&set.slots[slot_index])
                    .map_err(|e| format!("序列化槽位失败：{e}"))?;
                (set.slot_count, slot_json)
            }
            Some(sub_idx) => {
                let leaf_action = match action {
                    RadialAction::Empty => RadialLeafAction::Empty,
                    RadialAction::Automation { id, args } => {
                        RadialLeafAction::Automation { id, args }
                    }
                    RadialAction::Tool { name, args } => RadialLeafAction::Tool { name, args },
                    RadialAction::Ask { text } => RadialLeafAction::Ask { text },
                    RadialAction::Submenu { .. } => {
                        return Err("子轮盘最多只支持 1 层，不能嵌套子轮盘".into());
                    }
                };
                let RadialAction::Submenu {
                    slot_count, slots, ..
                } = &mut set.slots[slot_index].action
                else {
                    return Err(format!(
                        "第 {} 个槽位不是子轮盘，不能设置子槽位",
                        slot_index + 1
                    ));
                };
                if sub_idx >= *slot_count as usize {
                    return Err(format!(
                        "子轮盘槽位下标 {sub_idx} 超出范围（当前子轮盘共 {slot_count} 个槽位，有效范围 0..{}）",
                        slot_count.saturating_sub(1)
                    ));
                }
                while slots.len() < *slot_count as usize {
                    let idx = slots.len();
                    slots.push(RadialSubSlot {
                        id: format!("sub-{slot_index}-{idx}"),
                        label: String::new(),
                        icon: String::new(),
                        action: RadialLeafAction::Empty,
                    });
                }
                let existing_id = slots[sub_idx].id.trim().to_string();
                let id = if existing_id.is_empty() {
                    format!("sub-{slot_index}-{sub_idx}")
                } else {
                    existing_id
                };
                slots[sub_idx] = RadialSubSlot {
                    id,
                    label: label.unwrap_or_default(),
                    icon: icon.unwrap_or_default(),
                    action: leaf_action,
                };
                let slot_json = serde_json::to_value(&slots[sub_idx])
                    .map_err(|e| format!("序列化子槽位失败：{e}"))?;
                (*slot_count, slot_json)
            }
        };

        next.validate()?;
        *self = next;

        let mut out = serde_json::json!({
            "gameId": target_game_id,
            "slotIndex": slot_index,
            "submenuIndex": submenu_index,
            "slotCount": summary_slot_count,
            "slot": summary_slot,
        });
        if let Some(gid) = &target_game_id {
            out["scopeNote"] = serde_json::json!(format!(
                "该槽位仅在游戏「{gid}」前台运行时呼出可见；在桌面或游戏外按呼出热键看不到这套游戏专属按钮，配置完成后请务必提醒玩家进游戏再试。"
            ));
        }
        Ok(out)
    }

    /// 清空单个顶层或 1 级子轮盘槽位（重置为空动作与空标签/图标）；校验失败时不改变原配置。
    pub fn clear_slot_incremental(
        &mut self,
        game_id: Option<&str>,
        slot_index: usize,
        submenu_index: Option<usize>,
    ) -> Result<Value, String> {
        let mut next = self.clone();
        let target_game_id = game_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let set = match &target_game_id {
            Some(gid) => next
                .game_sets
                .get_mut(gid)
                .ok_or_else(|| format!("游戏 {gid} 还没有单独的轮盘配置"))?,
            None => &mut next.default_set,
        };
        if slot_index >= set.slot_count as usize {
            return Err(format!(
                "槽位下标 {slot_index} 超出范围（当前轮盘共 {} 个槽位，有效范围 0..{}）",
                set.slot_count,
                set.slot_count.saturating_sub(1)
            ));
        }
        pad_root_slots(set);

        let (summary_slot_count, summary_slot) = match submenu_index {
            None => {
                let existing_id = set.slots[slot_index].id.trim().to_string();
                let id = if existing_id.is_empty() {
                    format!("slot-{slot_index}")
                } else {
                    existing_id
                };
                set.slots[slot_index] = RadialSlot {
                    id,
                    label: String::new(),
                    icon: String::new(),
                    action: RadialAction::Empty,
                };
                let slot_json = serde_json::to_value(&set.slots[slot_index])
                    .map_err(|e| format!("序列化槽位失败：{e}"))?;
                (set.slot_count, slot_json)
            }
            Some(sub_idx) => {
                let RadialAction::Submenu {
                    slot_count, slots, ..
                } = &mut set.slots[slot_index].action
                else {
                    return Err(format!(
                        "第 {} 个槽位不是子轮盘，不能清空子槽位",
                        slot_index + 1
                    ));
                };
                if sub_idx >= *slot_count as usize {
                    return Err(format!(
                        "子轮盘槽位下标 {sub_idx} 超出范围（当前子轮盘共 {slot_count} 个槽位，有效范围 0..{}）",
                        slot_count.saturating_sub(1)
                    ));
                }
                while slots.len() < *slot_count as usize {
                    let idx = slots.len();
                    slots.push(RadialSubSlot {
                        id: format!("sub-{slot_index}-{idx}"),
                        label: String::new(),
                        icon: String::new(),
                        action: RadialLeafAction::Empty,
                    });
                }
                let existing_id = slots[sub_idx].id.trim().to_string();
                let id = if existing_id.is_empty() {
                    format!("sub-{slot_index}-{sub_idx}")
                } else {
                    existing_id
                };
                slots[sub_idx] = RadialSubSlot {
                    id,
                    label: String::new(),
                    icon: String::new(),
                    action: RadialLeafAction::Empty,
                };
                let slot_json = serde_json::to_value(&slots[sub_idx])
                    .map_err(|e| format!("序列化子槽位失败：{e}"))?;
                (*slot_count, slot_json)
            }
        };

        next.validate()?;
        *self = next;

        Ok(serde_json::json!({
            "gameId": target_game_id,
            "slotIndex": slot_index,
            "submenuIndex": submenu_index,
            "slotCount": summary_slot_count,
            "slot": summary_slot,
        }))
    }
}

fn pad_root_slots(set: &mut RadialSet) {
    while set.slots.len() < set.slot_count as usize {
        let idx = set.slots.len();
        set.slots.push(RadialSlot {
            id: format!("slot-{idx}"),
            label: String::new(),
            icon: String::new(),
            action: RadialAction::Empty,
        });
    }
}

/// 将轮盘中心钳制在屏幕安全范围内，避免轮盘扇区超出显示器边缘。
/// 若屏幕尺寸不足 `2 * (outer_radius + padding)`，则在该轴居中。
pub fn clamp_center(
    cursor_x: f64,
    cursor_y: f64,
    screen_w: f64,
    screen_h: f64,
    outer_radius: f64,
    padding: f64,
) -> (f64, f64) {
    let margin = (outer_radius + padding).max(0.0);
    let clamp_axis = |pos: f64, size: f64| -> f64 {
        if size <= 2.0 * margin {
            size / 2.0
        } else {
            pos.clamp(margin, size - margin)
        }
    };
    (
        clamp_axis(cursor_x, screen_w),
        clamp_axis(cursor_y, screen_h),
    )
}

/// 计算相对轮盘中心的指针角度（度）：正上方（12 点钟）为 0°，顺时针递增至 [0, 360)。
pub fn angle_from_top_deg(dx: f64, dy: f64) -> f64 {
    (dy.atan2(dx).to_degrees() + 90.0).rem_euclid(360.0)
}

/// 根据角度与扇区数计算命中的扇区下标（槽位 0 居中于正上方 0°）。
pub fn sector_for_angle(angle_deg: f64, slot_count: u8) -> usize {
    if slot_count == 0 {
        return 0;
    }
    let n = slot_count as f64;
    let sector_deg = 360.0 / n;
    let shifted = (angle_deg + sector_deg / 2.0).rem_euclid(360.0);
    let idx = (shifted / sector_deg).floor() as usize;
    idx.min(slot_count as usize - 1)
}

/// 轮盘命中测试结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadialHit {
    pub angle_deg: f64,
    pub distance_px: f64,
    pub hovered: Option<usize>,
}

/// 命中测试：距离小于 `deadzone_px` 返回 `None`（取消区）；
/// 达到或超过 `deadzone_px` 时无论拖出多远均锁定对应扇区（无限外径 Fitts 定律）。
pub fn hit_test(dx: f64, dy: f64, slot_count: u8, deadzone_px: f64) -> RadialHit {
    let distance_px = dx.hypot(dy);
    let angle_deg = if distance_px == 0.0 {
        0.0
    } else {
        angle_from_top_deg(dx, dy)
    };
    let hovered = if slot_count == 0 || distance_px < deadzone_px {
        None
    } else {
        Some(sector_for_angle(angle_deg, slot_count))
    };
    RadialHit {
        angle_deg,
        distance_px,
        hovered,
    }
}

/// 松开呼出键或键盘确认时解析最终选中的槽位：
/// 1. 有效的 `keyboard_override` 优先；
/// 2. 指针距离 >= `deadzone_px` 命中当前扇区；
/// 3. 盲甩补偿：`elapsed_ms <= BLIND_FLICK_MAX_MS` 且距离 >= `min(BLIND_FLICK_MIN_DIST_PX, deadzone_px)` 命中方向扇区；
/// 4. 其余返回 `None`（在死区内松开取消）。
pub fn resolve_release(
    dx: f64,
    dy: f64,
    elapsed_ms: u64,
    slot_count: u8,
    deadzone_px: f64,
    keyboard_override: Option<usize>,
) -> Option<usize> {
    if let Some(idx) = keyboard_override {
        if idx < slot_count as usize {
            return Some(idx);
        }
    }
    if slot_count == 0 {
        return None;
    }
    let hit = hit_test(dx, dy, slot_count, deadzone_px);
    if hit.hovered.is_some() {
        return hit.hovered;
    }
    if elapsed_ms <= BLIND_FLICK_MAX_MS
        && hit.distance_px >= BLIND_FLICK_MIN_DIST_PX.min(deadzone_px)
    {
        return Some(sector_for_angle(hit.angle_deg, slot_count));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid_and_game_agnostic() {
        let cfg = RadialMenuConfig::default();
        assert!(cfg.enabled);
        assert!(cfg.hotkey.is_empty());
        assert!(cfg.sound_enabled);
        assert_eq!(cfg.sound_volume, 55);
        assert_eq!(cfg.deadzone_px, 38);
        assert_eq!(cfg.default_set.slot_count, 6);
        assert_eq!(cfg.default_set.slots.len(), 6);
        assert!(cfg
            .default_set
            .slots
            .iter()
            .all(|s| matches!(s.action, RadialAction::Empty)));
        assert!(cfg.game_sets.is_empty());
        cfg.validate().unwrap();

        let json = serde_json::to_value(&cfg).unwrap();
        assert!(
            json.get("gameSets").is_some(),
            "gameSets 必须出现在默认 JSON 中"
        );
        let roundtrip: RadialMenuConfig = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, cfg);
    }

    #[test]
    fn edge_clamping_handles_all_four_edges_and_tiny_screens() {
        let margin = OUTER_RADIUS_PX + EDGE_PADDING_PX; // 160.0
                                                        // 左上角越界
        assert_eq!(
            clamp_center(10.0, 20.0, 1920.0, 1080.0, OUTER_RADIUS_PX, EDGE_PADDING_PX),
            (margin, margin)
        );
        // 右下角越界
        assert_eq!(
            clamp_center(
                1910.0,
                1070.0,
                1920.0,
                1080.0,
                OUTER_RADIUS_PX,
                EDGE_PADDING_PX
            ),
            (1920.0 - margin, 1080.0 - margin)
        );
        // 安全区内部不动
        assert_eq!(
            clamp_center(
                960.0,
                540.0,
                1920.0,
                1080.0,
                OUTER_RADIUS_PX,
                EDGE_PADDING_PX
            ),
            (960.0, 540.0)
        );
        // 超小屏幕：各轴居中
        assert_eq!(
            clamp_center(50.0, 40.0, 200.0, 300.0, OUTER_RADIUS_PX, EDGE_PADDING_PX),
            (100.0, 150.0)
        );
    }

    #[test]
    fn angle_from_top_and_sector_boundaries_for_4_6_8_slots() {
        // 12点钟 = 0°；3点钟 = 90°；6点钟 = 180°；9点钟 = 270°
        assert!((angle_from_top_deg(0.0, -50.0) - 0.0).abs() < 1e-6);
        assert!((angle_from_top_deg(50.0, 0.0) - 90.0).abs() < 1e-6);
        assert!((angle_from_top_deg(0.0, 50.0) - 180.0).abs() < 1e-6);
        assert!((angle_from_top_deg(-50.0, 0.0) - 270.0).abs() < 1e-6);

        // 4 扇区：每格 90°，槽位 0 覆盖 [315°, 360°) U [0°, 45°)
        assert_eq!(sector_for_angle(0.0, 4), 0);
        assert_eq!(sector_for_angle(44.9, 4), 0);
        assert_eq!(sector_for_angle(45.0, 4), 1);
        assert_eq!(sector_for_angle(134.9, 4), 1);
        assert_eq!(sector_for_angle(135.0, 4), 2);
        assert_eq!(sector_for_angle(225.0, 4), 3);
        assert_eq!(sector_for_angle(315.0, 4), 0);

        // 6 扇区：每格 60°，槽位 0 覆盖 [330°, 360°) U [0°, 30°)
        assert_eq!(sector_for_angle(0.0, 6), 0);
        assert_eq!(sector_for_angle(29.9, 6), 0);
        assert_eq!(sector_for_angle(30.0, 6), 1);
        assert_eq!(sector_for_angle(90.0, 6), 2);
        assert_eq!(sector_for_angle(180.0, 6), 3);
        assert_eq!(sector_for_angle(270.0, 6), 5);
        assert_eq!(sector_for_angle(330.0, 6), 0);

        // 8 扇区：每格 45°，槽位 0 覆盖 [337.5°, 360°) U [0°, 22.5°)
        assert_eq!(sector_for_angle(0.0, 8), 0);
        assert_eq!(sector_for_angle(22.4, 8), 0);
        assert_eq!(sector_for_angle(22.5, 8), 1);
        assert_eq!(sector_for_angle(337.5, 8), 0);
        assert_eq!(sector_for_angle(315.0, 8), 7);
    }

    #[test]
    fn hit_test_implements_deadzone_and_infinite_fitts_law_lock() {
        // 死区内不命中
        let inner = hit_test(10.0, -10.0, 6, DEFAULT_DEADZONE_PX);
        assert_eq!(inner.hovered, None);
        assert!(inner.distance_px < DEFAULT_DEADZONE_PX);

        // 恰好达到死区阈值命中
        let edge = hit_test(0.0, -38.0, 6, DEFAULT_DEADZONE_PX);
        assert_eq!(edge.hovered, Some(0));

        // 极远距离（2000px）仍然锁定扇区（Fitts 定律无限外径）
        let far = hit_test(2000.0, 0.0, 4, DEFAULT_DEADZONE_PX);
        assert_eq!(far.hovered, Some(1));
        assert_eq!(far.distance_px, 2000.0);
    }

    #[test]
    fn resolve_release_handles_blind_flick_cancel_and_keyboard_override() {
        // 死区内慢松开：取消
        assert_eq!(resolve_release(0.0, -26.0, 150, 6, 38.0, None), None);
        // 快速盲甩（<= 80ms 且 >= 24px）：即便未出 38px 死区也命中方向
        assert_eq!(resolve_release(0.0, -25.0, 60, 6, 38.0, None), Some(0));
        assert_eq!(resolve_release(25.0, 0.0, 80, 4, 38.0, None), Some(1));
        // 距离太短（< 24px）：即使很快也不触发盲甩，防误触
        assert_eq!(resolve_release(0.0, -20.0, 40, 6, 38.0, None), None);
        // 键盘数字键覆盖（即使光标在死区内）
        assert_eq!(resolve_release(0.0, 0.0, 500, 6, 38.0, Some(4)), Some(4));
        // 越界键盘覆盖忽略，回退常规指针判定
        assert_eq!(resolve_release(0.0, 0.0, 500, 6, 38.0, Some(6)), None);
    }

    #[test]
    fn active_set_picks_matching_game_or_falls_back() {
        let mut cfg = RadialMenuConfig::default();
        let game_set = RadialSet {
            name: "测试游戏轮盘".into(),
            slot_count: 4,
            slots: vec![RadialSlot {
                id: "s1".into(),
                label: "报点".into(),
                icon: "mic".into(),
                action: RadialAction::Ask {
                    text: "帮我看一眼状态".into(),
                },
            }],
        };
        cfg.game_sets.insert("demo-game".into(), game_set);

        let (set, gid) = cfg.active_set(Some("demo-game"));
        assert_eq!(gid, Some("demo-game"));
        assert_eq!(set.slot_count, 4);

        let (fallback, gid2) = cfg.active_set(Some("other-game"));
        assert_eq!(gid2, None);
        assert_eq!(fallback.slot_count, 6);

        let (none_fg, gid3) = cfg.active_set(None);
        assert_eq!(gid3, None);
        assert_eq!(none_fg.slot_count, 6);
    }

    #[test]
    fn validation_rejects_invalid_values_and_accepts_valid_submenu() {
        let mut cfg = RadialMenuConfig {
            deadzone_px: 19,
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
        cfg.deadzone_px = 81;
        assert!(cfg.validate().is_err());
        cfg.deadzone_px = 38;

        cfg.sound_volume = 101;
        assert!(cfg.validate().is_err());
        cfg.sound_volume = 55;

        cfg.hotkey = "NotAValidKey".into();
        assert!(cfg.validate().is_err());
        cfg.hotkey = "Ctrl+Alt+R".into();
        cfg.validate().unwrap();

        // 非法扇区数
        cfg.default_set.slot_count = 5;
        assert!(cfg.validate().is_err());
        cfg.default_set.slot_count = 6;

        // 槽位超过扇区数
        cfg.default_set.slots.push(RadialSlot::default());
        assert!(cfg.validate().is_err());
        cfg.default_set.slots.pop();

        // 空自动化 ID / 空工具名 / 空 Ask 或超长 Ask
        cfg.default_set.slots[0].action = RadialAction::Automation {
            id: " ".into(),
            args: Value::Null,
        };
        assert!(cfg.validate().is_err());

        cfg.default_set.slots[0].action = RadialAction::Tool {
            name: "".into(),
            args: Value::Null,
        };
        assert!(cfg.validate().is_err());

        cfg.default_set.slots[0].action = RadialAction::Ask { text: "   ".into() };
        assert!(cfg.validate().is_err());

        cfg.default_set.slots[0].action = RadialAction::Ask {
            text: "字".repeat(201),
        };
        assert!(cfg.validate().is_err());

        // 合法子菜单与序列化往返
        cfg.default_set.slots[0].action = RadialAction::Submenu {
            title: "常用指令".into(),
            slot_count: 4,
            slots: vec![
                RadialSubSlot {
                    id: "sub1".into(),
                    label: "问她".into(),
                    icon: "chat".into(),
                    action: RadialLeafAction::Ask {
                        text: "帮我看下".into(),
                    },
                },
                RadialSubSlot {
                    id: "sub2".into(),
                    label: "自动化".into(),
                    icon: "play".into(),
                    action: RadialLeafAction::Automation {
                        id: "auto-1".into(),
                        args: serde_json::json!({"x": 1}),
                    },
                },
            ],
        };
        cfg.validate().unwrap();

        let json = serde_json::to_value(&cfg).unwrap();
        let parsed: RadialMenuConfig = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, cfg);

        // 非法游戏 ID
        cfg.game_sets.insert(" ".into(), RadialSet::default());
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn incremental_set_and_clear_slot_works_for_default_and_game_sets() {
        let mut cfg = RadialMenuConfig::default();

        // 1. 设置全局轮盘第 0 格为 Ask，保留原 id ("slot-1")
        let summary = cfg
            .set_slot_incremental(
                None,
                0,
                None,
                Some("报状态".into()),
                Some("message-circle".into()),
                RadialAction::Ask {
                    text: "帮我看一眼状态".into(),
                },
            )
            .unwrap();
        assert_eq!(summary["gameId"], Value::Null);
        assert_eq!(summary["slotIndex"], 0);
        assert_eq!(summary["submenuIndex"], Value::Null);
        assert_eq!(summary["slotCount"], 6);
        assert_eq!(cfg.default_set.slots[0].id, "slot-1");
        assert_eq!(cfg.default_set.slots[0].label, "报状态");
        assert_eq!(cfg.default_set.slots[0].icon, "message-circle");

        // 2. 为新游戏创建专属轮盘并设置子轮盘
        let sub_summary = cfg
            .set_slot_incremental(
                Some("  demo-game  "),
                1,
                None,
                Some("常用命令".into()),
                Some("layers".into()),
                RadialAction::Submenu {
                    title: "常用命令".into(),
                    slot_count: 4,
                    slots: vec![RadialSubSlot {
                        id: String::new(),
                        label: "放歌".into(),
                        icon: "terminal".into(),
                        action: RadialLeafAction::Tool {
                            name: "music.player".into(),
                            args: serde_json::json!({"action": "play"}),
                        },
                    }],
                },
            )
            .unwrap();
        assert_eq!(sub_summary["gameId"], "demo-game");
        assert_eq!(sub_summary["slotCount"], 6);
        let game_set = cfg.game_sets.get("demo-game").unwrap();
        assert_eq!(game_set.name, "demo-game");
        assert_eq!(game_set.slot_count, 6);
        assert_eq!(game_set.slots.len(), 6);
        let RadialAction::Submenu { slots, .. } = &game_set.slots[1].action else {
            panic!("应为子轮盘");
        };
        assert_eq!(slots.len(), 4);
        assert_eq!(slots[0].id, "sub-1-0");

        // 3. 更新同一子轮盘标题并留空 slots → 保留已有子槽位
        cfg.set_slot_incremental(
            Some("demo-game"),
            1,
            None,
            Some("快捷组".into()),
            Some("layers".into()),
            RadialAction::Submenu {
                title: "快捷组".into(),
                slot_count: 4,
                slots: vec![],
            },
        )
        .unwrap();
        let RadialAction::Submenu { title, slots, .. } =
            &cfg.game_sets["demo-game"].slots[1].action
        else {
            panic!("应保留为子轮盘");
        };
        assert_eq!(title, "快捷组");
        assert_eq!(slots[0].label, "放歌");

        // 4. 增量修改子轮盘第 2 格
        let child_summary = cfg
            .set_slot_incremental(
                Some("demo-game"),
                1,
                Some(2),
                Some("连招".into()),
                Some("zap".into()),
                RadialAction::Automation {
                    id: "combo-1".into(),
                    args: Value::Null,
                },
            )
            .unwrap();
        assert_eq!(child_summary["submenuIndex"], 2);
        assert_eq!(child_summary["slotCount"], 4);
        let RadialAction::Submenu { slots, .. } = &cfg.game_sets["demo-game"].slots[1].action
        else {
            panic!();
        };
        assert_eq!(slots[2].id, "sub-1-2");
        assert_eq!(slots[2].label, "连招");

        // 5. 清空子槽位与顶层槽位
        cfg.clear_slot_incremental(Some("demo-game"), 1, Some(0))
            .unwrap();
        let RadialAction::Submenu { slots, .. } = &cfg.game_sets["demo-game"].slots[1].action
        else {
            panic!();
        };
        assert!(matches!(slots[0].action, RadialLeafAction::Empty));
        assert!(slots[0].label.is_empty());
        assert!(matches!(
            slots[2].action,
            RadialLeafAction::Automation { .. }
        ));

        cfg.clear_slot_incremental(None, 0, None).unwrap();
        assert!(matches!(
            cfg.default_set.slots[0].action,
            RadialAction::Empty
        ));
        assert!(cfg.default_set.slots[0].label.is_empty());
        assert_eq!(cfg.default_set.slots[0].id, "slot-1");
    }

    #[test]
    fn incremental_helpers_reject_invalid_targets_without_mutating_state() {
        let mut cfg = RadialMenuConfig::default();
        cfg.default_set.slots[0].action = RadialAction::Ask {
            text: "保留我".into(),
        };
        let before = cfg.clone();

        // 顶层下标越界
        assert!(cfg
            .set_slot_incremental(
                None,
                6,
                None,
                Some("越界".into()),
                None,
                RadialAction::Ask { text: "hi".into() },
            )
            .is_err());

        // 非子轮盘槽位写入子槽位
        assert!(cfg
            .set_slot_incremental(
                None,
                0,
                Some(0),
                Some("子槽".into()),
                None,
                RadialAction::Ask { text: "hi".into() },
            )
            .is_err());

        // 嵌套子轮盘被拒绝
        cfg.default_set.slots[1].action = RadialAction::Submenu {
            title: "一级".into(),
            slot_count: 4,
            slots: vec![],
        };
        let snapshot_with_sub = cfg.clone();
        let err = cfg
            .set_slot_incremental(
                None,
                1,
                Some(0),
                Some("嵌套".into()),
                None,
                RadialAction::Submenu {
                    title: "二级".into(),
                    slot_count: 4,
                    slots: vec![],
                },
            )
            .unwrap_err();
        assert!(err.contains("最多只支持 1 层"));
        assert_eq!(cfg, snapshot_with_sub);

        // 子槽位越界
        assert!(cfg
            .set_slot_incremental(
                None,
                1,
                Some(4),
                None,
                None,
                RadialAction::Ask { text: "hi".into() },
            )
            .is_err());
        assert_eq!(cfg, snapshot_with_sub);

        // 清空不存在的游戏配置
        assert!(cfg
            .clear_slot_incremental(Some("no-such-game"), 0, None)
            .is_err());
        assert_eq!(cfg, snapshot_with_sub);

        // 还原后校验失败（空 Ask 文本）不会污染配置
        let mut clean = before;
        assert!(clean
            .set_slot_incremental(
                None,
                0,
                None,
                None,
                None,
                RadialAction::Ask { text: "   ".into() },
            )
            .is_err());
        assert_eq!(
            clean.default_set.slots[0].action,
            RadialAction::Ask {
                text: "保留我".into()
            }
        );
    }
}
