//! 电脑操作登记进能力目录的原语（ADR 060 那张表）：`input.key` / `input.type` / `input.click` / `input.move` /
//! `input.scroll`（各带按下 / 松开）和 `screen.find` / `screen.ocr` / `screen.color_at`。`screen.capture`、`game.look`、
//! `game.act` 早就在目录里（工具服务、交给宿主的那几条），不在这里。
//!
//! 这一期**出口都关着**（[`Route::Computer`]）：自动化 Lua 的内置函数是它们的简写（[`Capability::lua`]），`game.act` 在里面
//! 用；不新开给她、外部 Agent、插件桥，程序里 `tool("input.key")` 也调不了——新开会改变她和外部 Agent 能做的事（ADR 没写），
//! 插件借原语是 ADR 065 的事。参数照 Lua 函数的写：坐标是游戏窗口客户区的比例（0–1）。

use serde_json::{json, Value};

use super::input::{MAX_CLICK_COUNT, MAX_SCROLL_CLICKS, MAX_TYPE_TEXT_CHARS};
use crate::catalog::{Capability, Exits, Route};

pub const INPUT_KEY: &str = "input.key";
pub const INPUT_TYPE: &str = "input.type";
pub const INPUT_CLICK: &str = "input.click";
pub const INPUT_MOVE: &str = "input.move";
pub const INPUT_SCROLL: &str = "input.scroll";
pub const SCREEN_FIND: &str = "screen.find";
pub const SCREEN_OCR: &str = "screen.ocr";
pub const SCREEN_COLOR_AT: &str = "screen.color_at";

fn ratio(description: &str) -> Value {
    json!({"type": "number", "minimum": 0, "maximum": 1, "description": description})
}

fn region() -> Value {
    json!({
        "type": "object",
        "description": "游戏窗口里的一块（客户区比例）",
        "required": ["x", "y", "w", "h"],
        "additionalProperties": false,
        "properties": {
            "x": ratio("左边"), "y": ratio("上边"), "w": ratio("宽"), "h": ratio("高")
        }
    })
}

fn object(required: &[&str], properties: Value) -> Value {
    json!({"type": "object", "required": required, "additionalProperties": false, "properties": properties})
}

fn button() -> Value {
    json!({"type": "string", "enum": ["left", "right", "middle"], "default": "left"})
}

fn primitive(name: &str, description: &str, input: Value, side_effects: &[&str]) -> Capability {
    Capability::new(name, description, input, side_effects, Route::Computer).exits(Exits::NONE)
}

/// 目录里电脑操作的原语（外壳合成目录时接上）。
pub fn capabilities() -> Vec<Capability> {
    let game = &["sends-game-input"];
    let look = &["captures-screen"];
    vec![
        primitive(
            INPUT_KEY,
            "往绑定的游戏窗口按键：按一下、按下或松开（组合键如 Ctrl+S）。按下没松开的，结束时统一松开。",
            object(
                &["keys"],
                json!({
                    "keys": {"type": "string", "minLength": 1, "description": "键名，如 Q、Space、Ctrl+S"},
                    "action": {"type": "string", "enum": ["press", "down", "up"], "default": "press"}
                }),
            ),
            game,
        )
        .lua(&["key", "key_down", "key_up"]),
        primitive(
            INPUT_TYPE,
            "往绑定的游戏窗口打一段字（不含换行）。",
            object(
                &["text"],
                json!({"text": {"type": "string", "minLength": 1, "maxLength": MAX_TYPE_TEXT_CHARS}}),
            ),
            game,
        )
        .lua(&["type_text"]),
        primitive(
            INPUT_CLICK,
            "鼠标：移到游戏窗口里的一点再点（1–3 下），或在当前位置按下 / 松开一个键。",
            object(
                &[],
                json!({
                    "x": ratio("横向位置"),
                    "y": ratio("纵向位置"),
                    "button": button(),
                    "count": {"type": "integer", "minimum": 1, "maximum": MAX_CLICK_COUNT, "default": 1},
                    "action": {"type": "string", "enum": ["click", "down", "up"], "default": "click"}
                }),
            ),
            game,
        )
        .lua(&["click", "mouse_down", "mouse_up"]),
        primitive(
            INPUT_MOVE,
            "鼠标移到游戏窗口里的一点。",
            object(
                &["x", "y"],
                json!({"x": ratio("横向位置"), "y": ratio("纵向位置")}),
            ),
            game,
        )
        .lua(&["mouse_move"]),
        primitive(
            INPUT_SCROLL,
            "滚轮：正数向上，负数向下。",
            object(
                &["clicks"],
                json!({"clicks": {"type": "integer", "minimum": -MAX_SCROLL_CLICKS, "maximum": MAX_SCROLL_CLICKS, "not": {"const": 0}}}),
            ),
            game,
        )
        .lua(&["scroll"]),
        primitive(
            SCREEN_FIND,
            "在游戏窗口的一块里找文字、颜色或图片，返回位置（客户区比例）；找不到返回空。",
            object(
                &["region"],
                json!({
                    "region": region(),
                    "text": {"type": "string", "description": "要找的文字（先识别这一块）"},
                    "color": {"type": "string", "description": "要找的颜色 #RRGGBB"},
                    "image": {"type": "string", "description": "要找的模板图片（自动化 image 类型的参数）"},
                    "variation": {"type": "integer", "minimum": 0, "maximum": 255, "default": 0}
                }),
            ),
            look,
        )
        .data_egress("backend-dependent")
        .lua(&["find_text", "find_color", "find_image"]),
        primitive(
            SCREEN_OCR,
            "识别游戏窗口一块里的文字（每行带位置，客户区比例）。",
            object(&["region"], json!({"region": region()})),
            look,
        )
        .data_egress("backend-dependent")
        .lua(&["ocr"]),
        primitive(
            SCREEN_COLOR_AT,
            "读游戏窗口里一点的颜色；Lua 的 brightness 读一块的平均亮度，也算在这里。",
            object(
                &["x", "y"],
                json!({"x": ratio("横向位置"), "y": ratio("纵向位置")}),
            ),
            look,
        )
        .lua(&["color_at", "brightness"]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{CapabilityCatalog, Effect};

    /// ADR 060 那张表：按键鼠标动游戏、看屏幕只读；每个 Lua 函数只是一个能力的简写；这一期出口都关着。
    #[test]
    fn the_primitives_are_registered_and_closed_this_phase() {
        let caps = capabilities();
        let catalog = CapabilityCatalog::new(caps.clone()).unwrap();
        let mut lua = std::collections::BTreeSet::new();
        for cap in &caps {
            assert_eq!(cap.exits, Exits::NONE, "{}", cap.name);
            assert_eq!(cap.route, Route::Computer, "{}", cap.name);
            let expected = if cap.name.starts_with("input.") {
                Effect::Game
            } else {
                Effect::Read
            };
            assert_eq!(cap.effect, expected, "{}", cap.name);
            assert!(!cap.lua.is_empty(), "{}", cap.name);
            for function in &cap.lua {
                assert!(lua.insert(function.clone()), "{function} 简写了两个能力");
            }
        }
        for name in [
            INPUT_KEY,
            INPUT_TYPE,
            INPUT_CLICK,
            INPUT_MOVE,
            INPUT_SCROLL,
            SCREEN_FIND,
            SCREEN_OCR,
            SCREEN_COLOR_AT,
        ] {
            assert!(catalog.get(name).is_some(), "{name}");
        }
    }
}
