//! 覆盖层的模型（ADR 074）：图层、坐标空间、避让区和它的设置。
//!
//! - **图层**（[`Layer`]）：穿透层（全屏透明、点击穿透、不抢焦点的那一个窗口）上按逻辑图层叠放：`danmaku`（顶部飘字）、
//!   `annotations`（矢量标注，ADR 074 第 2 期）、`media`（预留槽位，0.2.0 不实现）。哪一层有内容记在 [`Layers`]：
//!   全空时穿透层隐藏（ADR 074“无内容时真正隐藏”）。可交互的悬浮窗不在穿透层上，是覆盖层体系下单独的交互子窗。
//! - **坐标空间**（[`Space`]）：`screen` = 游戏所在显示器的归一化坐标 `[0, 1]`；`game` = 前台游戏窗口客户区（和 ADR 060
//!   `GameSession` 的取景区域同一个：客户区和它所在显示器的交集）的归一化坐标 `[0, 1]`。
//! - **避让区**（[`AvoidZone`]）：一组命名矩形 `{id, space, rect: [左, 上, 右, 下], label}`。悬浮窗贴角时让开、弹幕那条道
//!   让开（[`super::layout`]）；以后 `overlay.draw` 默认也查。
//! - **避让区存在哪**（[`OverlayConfig`]，`config.json` 的 `output.overlay`）：全局的 `avoidZones`，按游戏的
//!   `gameAvoidZones.<游戏配置 id>`。默认都没有（玩家看到的和以前一样）；空的不写进 `config.json`。界面待玩家定，现在只有
//!   数据和判断（ADR 073 配置目录做好以后登记成 `kotone.overlay.avoid_zones`；游戏插件在清单里声明默认避让区，ADR 065 / 068）。
//!   不放在顶层 `overlay`：那是 0.1.x 语音输入条的旧设置，读配置时会被挪进 `plugins.voice-input.settings`
//!   （`upgrade::old_config::park_retired_voice_input_json`）。
//! - **写坏了怎么办**：读配置时宽容——坏的那一块（形状不对、超出 0–1、id 重复、超过块数）丢掉、记日志，别的设置照常读，
//!   不会因为手改错一块避让区让整份配置恢复默认；存设置时严格——这次改到了 `output.overlay` 才查（[`check_patch`]），
//!   写坏的不收、说哪里坏。

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

/// 穿透层上的逻辑图层（从下往上叠，[`Layer::ALL`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    /// 顶部轨道飘字（原来的弹幕，ADR 061）。
    Danmaku,
    /// 矢量标注：框、圆圈、箭头、高亮、短文字（ADR 074 第 2 期）。
    Annotations,
    /// 预留槽位（无焦点贴图 / 极轻画中画）：0.2.0 不实现（玩家 2026-11-30 定），没有人往这一层放东西。
    Media,
    /// 快捷轮盘（ADR 076）：按住呼出键在屏幕指针处展开的扇区轮盘。
    RadialMenu,
}

impl Layer {
    /// 从下往上。
    pub const ALL: [Layer; 4] = [
        Layer::Danmaku,
        Layer::Annotations,
        Layer::Media,
        Layer::RadialMenu,
    ];

    fn index(self) -> usize {
        match self {
            Layer::Danmaku => 0,
            Layer::Annotations => 1,
            Layer::Media => 2,
            Layer::RadialMenu => 3,
        }
    }
}

/// 穿透层上哪几层有内容。全空时穿透层隐藏（不留一个空的透明窗口在游戏上面）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Layers {
    occupied: [bool; 4],
}

impl Layers {
    /// 记下这一层有没有内容。返回穿透层该不该显示变了没有（从空到有、从有到空）。
    pub fn set(&mut self, layer: Layer, occupied: bool) -> bool {
        let before = self.is_empty();
        self.occupied[layer.index()] = occupied;
        before != self.is_empty()
    }

    pub fn has(&self, layer: Layer) -> bool {
        self.occupied[layer.index()]
    }

    /// 哪一层都没有内容：穿透层隐藏。
    pub fn is_empty(&self) -> bool {
        !self.occupied.iter().any(|o| *o)
    }
}

/// 坐标空间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Space {
    /// 游戏所在显示器的归一化坐标（分辨率、DPI 无关）。
    Screen,
    /// 前台游戏窗口客户区的归一化坐标（ADR 060 `GameSession` 的取景区域）。
    Game,
}

/// 一块避让区。`rect` 是 `[左, 上, 右, 下]`，都在 `[0, 1]` 里，按 `space` 换算（例如英雄联盟右下角的小地图：
/// `{id: "minimap", space: "game", rect: [0.82, 0.72, 1.0, 1.0]}`）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvoidZone {
    pub id: String,
    pub space: Space,
    pub rect: [f64; 4],
    /// 给人看的名字（“小地图”），可以不写。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// 一份清单里最多几块避让区（全局的、每个游戏的各算）。
pub const MAX_AVOID_ZONES: usize = 16;
/// 避让区的 id、名字最多几个字。
pub const MAX_ZONE_TEXT: usize = 40;

impl AvoidZone {
    pub fn validate(&self) -> Result<(), String> {
        let id = self.id.trim();
        if id.is_empty() || id != self.id {
            return Err("避让区要有 id（前后不能有空格）".into());
        }
        if self.id.chars().count() > MAX_ZONE_TEXT || self.label.chars().count() > MAX_ZONE_TEXT {
            return Err(format!(
                "避让区 {} 的 id、名字最多 {MAX_ZONE_TEXT} 个字",
                self.id
            ));
        }
        let [left, top, right, bottom] = self.rect;
        let inside = |v: f64| v.is_finite() && (0.0..=1.0).contains(&v);
        if !self.rect.iter().all(|v| inside(*v)) || left >= right || top >= bottom {
            return Err(format!(
                "避让区 {} 的 rect 要写成 [左, 上, 右, 下]，都在 0 到 1 之间，左 < 右、上 < 下",
                self.id
            ));
        }
        Ok(())
    }
}

fn validate_list(zones: &[AvoidZone], whose: &str) -> Result<(), String> {
    if zones.len() > MAX_AVOID_ZONES {
        return Err(format!("{whose}的避让区最多 {MAX_AVOID_ZONES} 块"));
    }
    for (i, zone) in zones.iter().enumerate() {
        zone.validate()?;
        if zones[..i].iter().any(|z| z.id == zone.id) {
            return Err(format!("{whose}的避让区 id 重复：{}", zone.id));
        }
    }
    Ok(())
}

/// `output.overlay`：覆盖层设置（避让区、防录屏捕获、显示目标显示器）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OverlayConfig {
    /// 不管哪个游戏都避开的。
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_zones"
    )]
    pub avoid_zones: Vec<AvoidZone>,
    /// 只在这个游戏（游戏配置 id，和 `kotone.state` 里的 `game` 一样）在前台时避开的；和全局的同 id 时以这里为准。
    #[serde(
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "lenient_game_zones"
    )]
    pub game_avoid_zones: BTreeMap<String, Vec<AvoidZone>>,
    /// 防录屏模式：false（默认）= 允许 OBS / 录屏软件捕捉覆盖层与悬浮窗（琴音自己截图识别时仍会自动避开）；
    /// true = 开启防录屏（`WDA_EXCLUDEFROMCAPTURE`），不进任何录屏/直播画面。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_from_capture: bool,
    /// 覆盖层锁定显示器：空或 `"auto"` = 自动跟随当前前台窗口（默认）；`"primary"` = 始终固定在主显示器；
    /// 或具体显示器设备 ID（如 `\\.\DISPLAY1`），切换副屏聊天时不清空游戏屏上的遮罩与标注。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub monitor: String,
}

/// 读配置时：一份清单里好的留下，坏的（形状不对、[`AvoidZone::validate`] 不过、id 重复、超过 [`MAX_AVOID_ZONES`] 块）
/// 丢掉、记日志。
fn keep_good(value: Value, whose: &str) -> Vec<AvoidZone> {
    let items = match value {
        Value::Array(items) => items,
        Value::Null => return Vec::new(),
        other => {
            crate::log::log(&format!("设置：{whose}的避让区不是数组，丢掉：{other}"));
            return Vec::new();
        }
    };
    let mut kept: Vec<AvoidZone> = Vec::new();
    for item in items {
        let why = match serde_json::from_value::<AvoidZone>(item.clone()) {
            Err(error) => Some(error.to_string()),
            Ok(zone) => match zone.validate() {
                Err(error) => Some(error),
                Ok(()) if kept.iter().any(|k| k.id == zone.id) => {
                    Some(format!("id 重复：{}", zone.id))
                }
                Ok(()) if kept.len() >= MAX_AVOID_ZONES => {
                    Some(format!("最多 {MAX_AVOID_ZONES} 块"))
                }
                Ok(()) => {
                    kept.push(zone);
                    None
                }
            },
        };
        if let Some(why) = why {
            crate::log::log(&format!(
                "设置：{whose}的一块避让区写坏了，丢掉（{why}）：{item}"
            ));
        }
    }
    kept
}

fn lenient_zones<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<AvoidZone>, D::Error> {
    Ok(keep_good(Value::deserialize(d)?, "全局"))
}

fn lenient_game_zones<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, Vec<AvoidZone>>, D::Error> {
    let games = match Value::deserialize(d)? {
        Value::Object(games) => games,
        Value::Null => return Ok(BTreeMap::new()),
        other => {
            crate::log::log(&format!("设置：按游戏的避让区不是对象，丢掉：{other}"));
            return Ok(BTreeMap::new());
        }
    };
    let mut kept = BTreeMap::new();
    for (game, zones) in games {
        if game.trim().is_empty() {
            crate::log::log("设置：按游戏的避让区没写游戏配置 id，丢掉");
            continue;
        }
        let zones = keep_good(zones, &format!("游戏 {game} "));
        if !zones.is_empty() {
            kept.insert(game, zones);
        }
    }
    Ok(kept)
}

/// 读配置时整个 `output.overlay`：不是对象（写成了别的东西）就当没设、记日志；里面的照 [`keep_good`] 宽容地读。
pub fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<OverlayConfig, D::Error> {
    let value = Value::deserialize(d)?;
    if value.is_null() {
        return Ok(OverlayConfig::default());
    }
    Ok(serde_json::from_value(value).unwrap_or_else(|error| {
        crate::log::log(&format!("设置：output.overlay 写坏了，当没设（{error}）"));
        OverlayConfig::default()
    }))
}

/// 存设置时严格读的那一份（不丢东西，坏了就报错）。
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Strict {
    avoid_zones: Vec<AvoidZone>,
    game_avoid_zones: BTreeMap<String, Vec<AvoidZone>>,
    hide_from_capture: bool,
    monitor: String,
}

/// 存设置（`settings.update`、设置页）时：这次的补丁 `patch` 写到了 `output.overlay`，就严格查合并以后（`merged`）的那一份——
/// 写坏的不收、说哪里坏（读配置时是宽容的，不查就会被悄悄丢掉）；没写到就不查。写成 null = 清空，不用查。
pub fn check_patch(patch: &Value, merged: &Value) -> Result<(), String> {
    if patch.get("output").and_then(|o| o.get("overlay")).is_none() {
        return Ok(());
    }
    let value = merged
        .pointer("/output/overlay")
        .cloned()
        .unwrap_or(Value::Null);
    if value.is_null() {
        return Ok(());
    }
    let strict: Strict = serde_json::from_value(value)
        .map_err(|e| format!("覆盖层设置（output.overlay）写得不对：{e}"))?;
    OverlayConfig {
        avoid_zones: strict.avoid_zones,
        game_avoid_zones: strict.game_avoid_zones,
        hide_from_capture: strict.hide_from_capture,
        monitor: strict.monitor,
    }
    .validate()
}

impl OverlayConfig {
    /// 全是默认空值（不写进 `config.json`）。
    pub fn is_empty(&self) -> bool {
        self.avoid_zones.is_empty()
            && self.game_avoid_zones.is_empty()
            && !self.hide_from_capture
            && self.monitor.trim().is_empty()
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_list(&self.avoid_zones, "全局")?;
        for (game, zones) in &self.game_avoid_zones {
            if game.trim().is_empty() {
                return Err("按游戏的避让区要写游戏配置 id".into());
            }
            validate_list(zones, &format!("游戏 {game} "))?;
        }
        if self.monitor.chars().count() > 128 {
            return Err("覆盖层显示器标识过长".into());
        }
        Ok(())
    }

    /// 现在要避开的：全局的，加上前台游戏（`game`）的；同 id 的以游戏的为准。
    pub fn zones_for(&self, game: Option<&str>) -> Vec<&AvoidZone> {
        let own: &[AvoidZone] = game
            .and_then(|g| self.game_avoid_zones.get(g))
            .map_or(&[], Vec::as_slice);
        self.avoid_zones
            .iter()
            .filter(|z| !own.iter().any(|o| o.id == z.id))
            .chain(own)
            .collect()
    }

    /// 同 [`Self::zones_for`]，再加上游戏插件在清单里声明的默认避让区（ADR 074 / 065：`(只给哪个游戏, 避让区)`，`None` =
    /// 哪个游戏都算）。玩家设了同 id 的以玩家的为准。
    pub fn zones_with_defaults<'a>(
        &'a self,
        game: Option<&str>,
        defaults: &'a [(Option<String>, AvoidZone)],
    ) -> Vec<&'a AvoidZone> {
        let mut zones = self.zones_for(game);
        for (only, zone) in defaults {
            let here = only.is_none() || only.as_deref() == game;
            if here && !zones.iter().any(|z| z.id == zone.id) {
                zones.push(zone);
            }
        }
        zones
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(id: &str, space: Space, rect: [f64; 4]) -> AvoidZone {
        AvoidZone {
            id: id.into(),
            space,
            rect,
            label: String::new(),
        }
    }

    /// 穿透层：哪一层有内容就显示，全空就隐藏；只有从空到有、从有到空时才说“变了”。
    #[test]
    fn the_passthrough_layer_hides_when_every_layer_is_empty() {
        let mut layers = Layers::default();
        assert!(layers.is_empty());
        assert!(layers.set(Layer::Danmaku, true), "空 → 有：要显示");
        assert!(!layers.set(Layer::Annotations, true), "已经显示着");
        assert!(!layers.set(Layer::Danmaku, false), "标注还在：不隐藏");
        assert!(layers.has(Layer::Annotations) && !layers.has(Layer::Danmaku));
        assert!(layers.set(Layer::Annotations, false), "全空：隐藏");
        assert!(layers.is_empty());
        assert_eq!(
            Layer::ALL,
            [
                Layer::Danmaku,
                Layer::Annotations,
                Layer::Media,
                Layer::RadialMenu
            ]
        );
    }

    /// 默认没有避让区，空的不写进配置（玩家的 config.json 不多出东西）；ADR 的例子（小地图）读得进来。
    #[test]
    fn no_zones_by_default_and_the_minimap_example_reads() {
        let config = OverlayConfig::default();
        assert!(config.is_empty());
        assert_eq!(
            serde_json::to_value(&config).unwrap(),
            serde_json::json!({})
        );
        config.validate().unwrap();
        let config: OverlayConfig = serde_json::from_value(serde_json::json!({
            "avoidZones": [{"id": "top-bar", "space": "screen", "rect": [0.0, 0.0, 1.0, 0.05]}],
            "gameAvoidZones": {
                "lol": [{"id": "minimap", "space": "game", "rect": [0.82, 0.72, 1.0, 1.0], "label": "小地图"}]
            }
        }))
        .unwrap();
        config.validate().unwrap();
        assert_eq!(config.game_avoid_zones["lol"][0].space, Space::Game);
        assert_eq!(config.game_avoid_zones["lol"][0].label, "小地图");
        let json = serde_json::to_value(&config).unwrap();
        assert_eq!(json["avoidZones"][0]["space"], "screen");
        assert!(json["avoidZones"][0].get("label").is_none());
    }

    /// 前台是哪个游戏就加上它的；同 id 的以游戏的为准；别的游戏的不算。
    #[test]
    fn zones_for_adds_the_foreground_game_s_own() {
        let config = OverlayConfig {
            avoid_zones: vec![
                zone("top-bar", Space::Screen, [0.0, 0.0, 1.0, 0.05]),
                zone("minimap", Space::Screen, [0.8, 0.7, 1.0, 1.0]),
            ],
            game_avoid_zones: BTreeMap::from([
                (
                    "lol".to_string(),
                    vec![zone("minimap", Space::Game, [0.82, 0.72, 1.0, 1.0])],
                ),
                (
                    "cs2".to_string(),
                    vec![zone("radar", Space::Game, [0.0, 0.0, 0.2, 0.3])],
                ),
            ]),
            ..Default::default()
        };
        let ids = |game| {
            config
                .zones_for(game)
                .iter()
                .map(|z| (z.id.clone(), z.space))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(None),
            [
                ("top-bar".to_string(), Space::Screen),
                ("minimap".to_string(), Space::Screen)
            ]
        );
        assert_eq!(
            ids(Some("lol")),
            [
                ("top-bar".to_string(), Space::Screen),
                ("minimap".to_string(), Space::Game)
            ]
        );
        assert_eq!(ids(Some("dota2")), ids(None));
    }

    /// 游戏插件清单里声明的默认避让区（ADR 065 第 3 期）：只给它那个游戏的只在那个游戏前台时算；玩家设了同 id 的以玩家的为准。
    #[test]
    fn plugin_defaults_join_unless_the_player_set_the_same_id() {
        let config = OverlayConfig {
            avoid_zones: vec![zone("top-bar", Space::Screen, [0.0, 0.0, 1.0, 0.05])],
            game_avoid_zones: BTreeMap::from([(
                "lol".to_string(),
                vec![zone("lol.minimap", Space::Game, [0.8, 0.7, 1.0, 1.0])],
            )]),
            ..Default::default()
        };
        let defaults = vec![
            (
                Some("lol".to_string()),
                zone("lol.minimap", Space::Game, [0.82, 0.72, 1.0, 1.0]),
            ),
            (
                Some("farmsim".to_string()),
                zone("farm.minimap", Space::Game, [0.82, 0.72, 1.0, 1.0]),
            ),
            (
                None,
                zone("farm.banner", Space::Screen, [0.0, 0.9, 1.0, 1.0]),
            ),
        ];
        let zones = |game| {
            config
                .zones_with_defaults(game, &defaults)
                .iter()
                .map(|z| (z.id.clone(), z.rect[0]))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            zones(Some("farmsim")),
            [
                ("top-bar".to_string(), 0.0),
                ("farm.minimap".to_string(), 0.82),
                ("farm.banner".to_string(), 0.0),
            ]
        );
        // 玩家给英雄联盟设了同 id 的：用玩家的
        assert_eq!(
            zones(Some("lol")),
            [
                ("top-bar".to_string(), 0.0),
                ("lol.minimap".to_string(), 0.8),
                ("farm.banner".to_string(), 0.0),
            ]
        );
        assert_eq!(
            zones(None),
            [
                ("top-bar".to_string(), 0.0),
                ("farm.banner".to_string(), 0.0)
            ]
        );
        // 没有默认的：和 zones_for 一样
        assert_eq!(
            config.zones_with_defaults(Some("lol"), &[]),
            config.zones_for(Some("lol"))
        );
    }

    /// 手改 config.json 写坏了：读的时候坏的那几块丢掉，好的留下；整份不是对象也只当没设（不会让别的设置跟着恢复默认）。
    #[test]
    fn bad_zones_are_dropped_when_read() {
        let config: OverlayConfig = serde_json::from_value(serde_json::json!({
            "avoidZones": [
                {"id": "ok", "space": "screen", "rect": [0.0, 0.0, 1.0, 0.05]},
                {"id": "flipped", "space": "screen", "rect": [0.9, 0.0, 0.1, 1.0]},
                {"id": "ok", "space": "game", "rect": [0.0, 0.0, 0.5, 0.5]},
                {"id": "no-space", "rect": [0.0, 0.0, 0.5, 0.5]},
                "不是一块",
                {"id": "nan", "space": "moon", "rect": [0.0, 0.0, 0.5, 0.5]}
            ],
            "gameAvoidZones": {
                "lol": [{"id": "minimap", "space": "game", "rect": [0.82, 0.72, 1.0, 1.0]}, 5],
                "cs2": [{"id": "radar", "space": "game", "rect": [2.0, 0.0, 3.0, 1.0]}],
                " ": [{"id": "x", "space": "game", "rect": [0.0, 0.0, 0.5, 0.5]}],
                "dota2": "不是数组"
            }
        }))
        .unwrap();
        config.validate().unwrap();
        assert_eq!(config.avoid_zones.len(), 1);
        assert_eq!(
            config.avoid_zones[0].space,
            Space::Screen,
            "重复的 id 留先来的"
        );
        assert_eq!(
            config.game_avoid_zones.keys().collect::<Vec<_>>(),
            ["lol"],
            "整份坏了的游戏不留空清单"
        );
        assert_eq!(config.game_avoid_zones["lol"].len(), 1);
        let many: OverlayConfig = serde_json::from_value(serde_json::json!({
            "avoidZones": (0..20).map(|i| serde_json::json!(
                {"id": format!("z{i}"), "space": "screen", "rect": [0.0, 0.0, 0.1, 0.1]}
            )).collect::<Vec<_>>()
        }))
        .unwrap();
        assert_eq!(many.avoid_zones.len(), MAX_AVOID_ZONES);
        let weird: OverlayConfig =
            serde_json::from_value(serde_json::json!({"avoidZones": 3, "gameAvoidZones": []}))
                .unwrap();
        assert!(weird.is_empty());
        #[derive(serde::Deserialize)]
        struct Holder {
            #[serde(deserialize_with = "lenient")]
            overlay: OverlayConfig,
        }
        for broken in [
            serde_json::json!("坏"),
            serde_json::json!(null),
            serde_json::json!([1]),
        ] {
            let holder: Holder =
                serde_json::from_value(serde_json::json!({ "overlay": broken })).unwrap();
            assert!(holder.overlay.is_empty());
        }
    }

    /// 存设置时：补丁写到了 `output.overlay` 才严格查（写坏的不收、不悄悄丢）；没写到不查；写成 null 是清空。
    #[test]
    fn a_patch_touching_the_zones_is_checked_strictly() {
        let good = serde_json::json!({"output": {"overlay": {"avoidZones": [
            {"id": "top", "space": "screen", "rect": [0.0, 0.0, 1.0, 0.05]}
        ]}}});
        check_patch(&good, &good).unwrap();
        for bad in [
            serde_json::json!({"avoidZones": [{"id": "top", "space": "screen", "rect": [0.5, 0.0, 0.1, 0.05]}]}),
            serde_json::json!({"avoidZones": [{"id": "top", "space": "moon", "rect": [0.0, 0.0, 1.0, 0.05]}]}),
            serde_json::json!({"gameAvoidZones": {"lol": "不是数组"}}),
            serde_json::json!("坏"),
        ] {
            let patch = serde_json::json!({"output": {"overlay": bad}});
            assert!(check_patch(&patch, &patch).is_err(), "{bad}");
        }
        // 这次没改避让区：合并结果里有什么都不查
        let other = serde_json::json!({"output": {"danmaku": {"fontSize": 40}}});
        let merged = serde_json::json!({"output": {"overlay": "坏", "danmaku": {"fontSize": 40}}});
        check_patch(&other, &merged).unwrap();
        // 清空
        let clear = serde_json::json!({"output": {"overlay": null}});
        check_patch(&clear, &clear).unwrap();
    }

    /// 写坏了的避让区存不进去：超出 0–1、左右颠倒、不是数、没有 id、id 重复、太多块、游戏 id 空。
    #[test]
    fn bad_zones_cannot_be_saved() {
        let ok = zone("a", Space::Screen, [0.1, 0.1, 0.2, 0.2]);
        ok.validate().unwrap();
        for rect in [
            [-0.1, 0.0, 0.5, 0.5],
            [0.0, 0.0, 1.1, 0.5],
            [0.5, 0.0, 0.5, 0.5],
            [0.6, 0.0, 0.5, 0.5],
            [0.0, 0.5, 0.5, 0.4],
            [f64::NAN, 0.0, 0.5, 0.5],
        ] {
            assert!(zone("a", Space::Game, rect).validate().is_err(), "{rect:?}");
        }
        for id in ["", " a", "a "] {
            assert!(zone(id, Space::Game, ok.rect).validate().is_err(), "{id:?}");
        }
        let long = "长".repeat(MAX_ZONE_TEXT + 1);
        assert!(zone(&long, Space::Game, ok.rect).validate().is_err());
        let twice = OverlayConfig {
            avoid_zones: vec![ok.clone(), ok.clone()],
            ..Default::default()
        };
        assert!(twice.validate().unwrap_err().contains("重复"));
        let many = OverlayConfig {
            avoid_zones: (0..=MAX_AVOID_ZONES)
                .map(|i| zone(&format!("z{i}"), Space::Screen, ok.rect))
                .collect(),
            ..Default::default()
        };
        assert!(many.validate().is_err());
        let blank_game = OverlayConfig {
            game_avoid_zones: BTreeMap::from([(" ".to_string(), vec![ok.clone()])]),
            ..Default::default()
        };
        assert!(blank_game.validate().is_err());
        let bad_in_game = OverlayConfig {
            game_avoid_zones: BTreeMap::from([(
                "lol".to_string(),
                vec![zone("m", Space::Game, [0.9, 0.0, 0.1, 1.0])],
            )]),
            ..Default::default()
        };
        assert!(bad_in_game.validate().is_err());
    }
}
