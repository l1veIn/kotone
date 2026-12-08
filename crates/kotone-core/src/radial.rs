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

fn default_slot_count() -> u8 {
    6
}

fn default_global_set() -> RadialSet {
    let slots = (0..6)
        .map(|i| RadialSlot {
            id: format!("slot-{}", i + 1),
            label: String::new(),
            icon: String::new(),
            action: RadialAction::Empty,
        })
        .collect();
    RadialSet {
        name: "全局轮盘".into(),
        slot_count: 6,
        slots,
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

fn validate_leaf_action(
    action: &RadialLeafAction,
    context: &str,
) -> Result<(), String> {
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
                slot_count,
                slots,
                ..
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
            return Err(format!(
                "轮盘音效音量必须在 0 到 {MAX_SOUND_VOLUME} 之间"
            ));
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
    if elapsed_ms <= BLIND_FLICK_MAX_MS && hit.distance_px >= BLIND_FLICK_MIN_DIST_PX.min(deadzone_px)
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
        assert!(json.get("gameSets").is_some(), "gameSets 必须出现在默认 JSON 中");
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
            clamp_center(1910.0, 1070.0, 1920.0, 1080.0, OUTER_RADIUS_PX, EDGE_PADDING_PX),
            (1920.0 - margin, 1080.0 - margin)
        );
        // 安全区内部不动
        assert_eq!(
            clamp_center(960.0, 540.0, 1920.0, 1080.0, OUTER_RADIUS_PX, EDGE_PADDING_PX),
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
        let mut cfg = RadialMenuConfig::default();
        cfg.deadzone_px = 19;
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

        cfg.default_set.slots[0].action = RadialAction::Ask {
            text: "   ".into(),
        };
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
}
