//! 屏幕标注（ADR 074 第 2 期，`overlay.draw` / `overlay.clear`）：参数怎么读（[`parse`]）、怎么换算成穿透层上的位置
//! （[`plan`]）、画板（[`Board`]：每个调用方画了什么、TTL、上限）。纯计算，时间用毫秒传进来，显示器和游戏窗口的位置由桌面
//! 那一半量好传进来。
//!
//! - **图形**（[`Shape`]）：`rect` 框、`circle` 圆圈、`arrow` 箭头、`text` 短文字、`highlight` 高亮（半透明填充）。坐标都是
//!   `space` 里的归一化坐标 `[0, 1]`：`screen` = 游戏所在显示器，`game` = 前台游戏窗口的取景区域（ADR 060 `GameSession`
//!   的同一块：`game.look` 看到某个按钮在 `(0.82, 0.91)`，就按同一坐标画）。圆的半径按那一块短的一边算。
//! - **TTL**：`ttl_ms` 不写 5 秒、最多 30 秒（[`super::limits::ttl_ms`]），到点自动拿掉；同一个调用方同一个 `key` 再画是原地
//!   换掉（重新计时）。
//! - **上限**（[`super::limits`]）：每个调用方同时在屏最多 12 个图形（超了的截断，一个都放不下就拒绝）；每个调用方同时在屏的
//!   高亮（非透明填充）加起来最多占那块屏的四分之一（换 key 叠着画也算在一起，超了拒绝）；每个调用方每秒最多 20 次（超了丢掉）。
//! - **避让区**（ADR 074“显式指定坐标的 `overlay.draw` 默认也检查避让区”）：标注是调用方指定的位置，不挪；压到避让区上的
//!   那几个图形不画（结果里写 `skipped`），全压着就拒绝。调用方写 `allow_in_avoid_zone = true` 才画在避让区里（例如真要圈小
//!   地图上的龙坑）。
//! - **`overlay.clear`**：清掉这个调用方自己画的（按 `key`，或者全部）；“停下”（ADR 062）经 [`Board::clear_all`] 一次全清。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::layout::Rect;
use super::limits::{self, Expiring, Rate};
use super::model::Space;
use crate::catalog::Caller;

/// 一次最多给几个图形（参数里）。每个调用方同时在屏的上限是 [`limits::MAX_SHAPES_PER_CALLER`]。
pub const MAX_SHAPES_PER_CALL: usize = limits::MAX_SHAPES_PER_CALLER;
/// 短文字最多几个字。
pub const MAX_TEXT_CHARS: usize = 40;
/// `key` 最多几个字。
pub const MAX_KEY_CHARS: usize = 64;
/// 不写颜色时用的（醒目的琥珀色）。
pub const DEFAULT_COLOR: &str = "#FFC53D";
/// 短文字的字号（逻辑像素；前端照它画，算占的地方也照它）。
pub const TEXT_PX: f64 = 20.0;

/// 一个图形（参数里的写法，`space` 里的归一化坐标）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Shape {
    /// 框：左上角 `(x, y)`，宽 `w`、高 `h`。
    Rect { x: f64, y: f64, w: f64, h: f64 },
    /// 圆圈：圆心 `(x, y)`，半径 `r`（按那一块短的一边算）。
    Circle { x: f64, y: f64, r: f64 },
    /// 箭头：从 `(x1, y1)` 指到 `(x2, y2)`。
    Arrow { x1: f64, y1: f64, x2: f64, y2: f64 },
    /// 短文字：左上角在 `(x, y)`。
    Text { x: f64, y: f64, text: String },
    /// 高亮：半透明填充的一块（算填充面积）。
    Highlight { x: f64, y: f64, w: f64, h: f64 },
}

/// 一次 `overlay.draw`。
#[derive(Debug, Clone, PartialEq)]
pub struct DrawArgs {
    pub shapes: Vec<Shape>,
    pub space: Space,
    pub key: Option<String>,
    /// 实际用的 TTL（毫秒，[`limits::ttl_ms`] 算过）。
    pub ttl_ms: u64,
    pub color: String,
    pub allow_in_avoid_zone: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawArgs {
    shapes: Vec<Value>,
    #[serde(default)]
    space: Option<Space>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    ttl_ms: Option<u64>,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    allow_in_avoid_zone: Option<bool>,
}

fn unit(v: f64, what: &str) -> Result<(), String> {
    if v.is_finite() && (0.0..=1.0).contains(&v) {
        Ok(())
    } else {
        Err(format!("{what} 要在 0 到 1 之间（归一化坐标），现在是 {v}"))
    }
}

impl Shape {
    fn validate(&self) -> Result<(), String> {
        match self {
            Shape::Rect { x, y, w, h } | Shape::Highlight { x, y, w, h } => {
                unit(*x, "x")?;
                unit(*y, "y")?;
                unit(*w, "w")?;
                unit(*h, "h")?;
                if *w <= 0.0 || *h <= 0.0 {
                    return Err("w、h 要大于 0".into());
                }
            }
            Shape::Circle { x, y, r } => {
                unit(*x, "x")?;
                unit(*y, "y")?;
                unit(*r, "r")?;
                if *r <= 0.0 {
                    return Err("r 要大于 0".into());
                }
            }
            Shape::Arrow { x1, y1, x2, y2 } => {
                for (v, n) in [(x1, "x1"), (y1, "y1"), (x2, "x2"), (y2, "y2")] {
                    unit(*v, n)?;
                }
                if x1 == x2 && y1 == y2 {
                    return Err("箭头的两头不能是同一点".into());
                }
            }
            Shape::Text { x, y, text } => {
                unit(*x, "x")?;
                unit(*y, "y")?;
                let n = text.trim().chars().count();
                if n == 0 || n > MAX_TEXT_CHARS || text.contains('\n') {
                    return Err(format!("text 要 1 到 {MAX_TEXT_CHARS} 个字、一行"));
                }
            }
        }
        Ok(())
    }
}

/// 颜色：`#RRGGBB`。
fn color(text: &str) -> Result<String, String> {
    let ok = text.len() == 7
        && text.starts_with('#')
        && text[1..].bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| text.to_ascii_uppercase())
        .ok_or_else(|| format!("color 要写成 #RRGGBB，现在是 {text}"))
}

/// 读 `overlay.draw` 的参数（伙伴、自动化 `draw{…}` 同一份）：写错的说清楚哪里错。
pub fn parse(args: &Value) -> Result<DrawArgs, String> {
    let raw: RawArgs = serde_json::from_value(args.clone())
        .map_err(|e| format!("overlay.draw 的参数不对：{e}"))?;
    if raw.shapes.is_empty() {
        return Err("shapes 至少要有一个图形".into());
    }
    if raw.shapes.len() > MAX_SHAPES_PER_CALL {
        return Err(format!(
            "一次最多画 {MAX_SHAPES_PER_CALL} 个图形，现在是 {}",
            raw.shapes.len()
        ));
    }
    let mut shapes = Vec::with_capacity(raw.shapes.len());
    for (i, shape) in raw.shapes.into_iter().enumerate() {
        let shape: Shape = serde_json::from_value(shape).map_err(|e| {
            format!(
                "第 {} 个图形写得不对（type 是 rect / circle / arrow / text / highlight）：{e}",
                i + 1
            )
        })?;
        shape
            .validate()
            .map_err(|e| format!("第 {} 个图形：{e}", i + 1))?;
        shapes.push(shape);
    }
    let key = match raw.key.map(|k| k.trim().to_string()) {
        Some(k) if k.is_empty() || k.chars().count() > MAX_KEY_CHARS => {
            return Err(format!("key 要 1 到 {MAX_KEY_CHARS} 个字"))
        }
        other => other,
    };
    Ok(DrawArgs {
        shapes,
        space: raw.space.unwrap_or(Space::Screen),
        key,
        ttl_ms: limits::ttl_ms(raw.ttl_ms),
        color: color(raw.color.as_deref().unwrap_or(DEFAULT_COLOR))?,
        allow_in_avoid_zone: raw.allow_in_avoid_zone.unwrap_or(false),
    })
}

/// 读 `overlay.clear` 的参数：`{key?}`。
pub fn parse_clear(args: &Value) -> Result<Option<String>, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Raw {
        #[serde(default)]
        key: Option<String>,
    }
    let raw: Raw = serde_json::from_value(if args.is_null() {
        Value::Object(Default::default())
    } else {
        args.clone()
    })
    .map_err(|e| format!("overlay.clear 的参数不对：{e}"))?;
    Ok(raw
        .key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty()))
}

/// 画在穿透层上的一个图形（逻辑像素，相对穿透层的左上角，也就是那块屏的左上角）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Placed {
    Rect { x: f64, y: f64, w: f64, h: f64 },
    Circle { cx: f64, cy: f64, r: f64 },
    Arrow { x1: f64, y1: f64, x2: f64, y2: f64 },
    Text { x: f64, y: f64, text: String },
    Highlight { x: f64, y: f64, w: f64, h: f64 },
}

/// 换算用的几块（物理像素）：穿透层铺的那块屏、`game` 空间用的游戏取景区域（没有前台游戏时 None）、那块屏的缩放。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frames {
    pub screen: Rect,
    pub game: Option<Rect>,
    pub scale: f64,
}

/// 换算好、过了避让区和面积检查的一次。
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub shapes: Vec<Placed>,
    /// 每个图形的填充占那块屏的几分之几（和 `shapes` 一一对应；只有高亮不是 0）。
    pub filled: Vec<f64>,
    /// 压到避让区上没画的几个。
    pub skipped: usize,
}

/// 一个图形在屏幕上占的地方（物理像素），和它换算好的样子。
fn place(shape: &Shape, frame: Rect, frames: &Frames) -> (Rect, Placed) {
    let (fw, fh) = (frame.width() as f64, frame.height() as f64);
    let px = |v: f64| frame.left as f64 + v * fw;
    let py = |v: f64| frame.top as f64 + v * fh;
    // 物理像素 → 相对穿透层的逻辑像素
    let lx = |p: f64| (p - frames.screen.left as f64) / frames.scale;
    let ly = |p: f64| (p - frames.screen.top as f64) / frames.scale;
    let rect = |l: f64, t: f64, r: f64, b: f64| Rect {
        left: l.floor() as i32,
        top: t.floor() as i32,
        right: r.ceil() as i32,
        bottom: b.ceil() as i32,
    };
    match shape {
        Shape::Rect { x, y, w, h } | Shape::Highlight { x, y, w, h } => {
            let (l, t, r, b) = (px(*x), py(*y), px((x + w).min(1.0)), py((y + h).min(1.0)));
            let placed = (lx(l), ly(t), (r - l) / frames.scale, (b - t) / frames.scale);
            let shape = match shape {
                Shape::Rect { .. } => Placed::Rect {
                    x: placed.0,
                    y: placed.1,
                    w: placed.2,
                    h: placed.3,
                },
                _ => Placed::Highlight {
                    x: placed.0,
                    y: placed.1,
                    w: placed.2,
                    h: placed.3,
                },
            };
            (rect(l, t, r, b), shape)
        }
        Shape::Circle { x, y, r } => {
            let (cx, cy) = (px(*x), py(*y));
            let radius = r * fw.min(fh);
            (
                rect(cx - radius, cy - radius, cx + radius, cy + radius),
                Placed::Circle {
                    cx: lx(cx),
                    cy: ly(cy),
                    r: radius / frames.scale,
                },
            )
        }
        Shape::Arrow { x1, y1, x2, y2 } => {
            let (ax, ay, bx, by) = (px(*x1), py(*y1), px(*x2), py(*y2));
            (
                rect(ax.min(bx), ay.min(by), ax.max(bx) + 1.0, ay.max(by) + 1.0),
                Placed::Arrow {
                    x1: lx(ax),
                    y1: ly(ay),
                    x2: lx(bx),
                    y2: ly(by),
                },
            )
        }
        Shape::Text { x, y, text } => {
            let (l, t) = (px(*x), py(*y));
            let text = text.trim().to_string();
            let width = text.chars().count() as f64 * TEXT_PX * frames.scale;
            let height = TEXT_PX * 1.4 * frames.scale;
            (
                rect(l, t, l + width, t + height),
                Placed::Text {
                    x: lx(l),
                    y: ly(t),
                    text,
                },
            )
        }
    }
}

/// 换算一次 `overlay.draw`：按 `space` 换算到穿透层上；压到避让区（`avoid`，物理像素）上的不画（调用方说可以画在避让区里
/// 的除外）；高亮的填充面积超过那块屏的 [`limits::MAX_FILLED_AREA`] 就拒绝。
pub fn plan(args: &DrawArgs, frames: &Frames, avoid: &[Rect]) -> Result<Planned, String> {
    let frame = match args.space {
        Space::Screen => frames.screen,
        Space::Game => frames
            .game
            .ok_or("前台没有游戏窗口：space = game 要游戏在前台；要按整块屏画用 space = screen")?,
    };
    let screen = frames.screen.width().max(1) as f64 * frames.screen.height().max(1) as f64;
    let mut shapes = Vec::new();
    let mut fills = Vec::new();
    let mut skipped = 0;
    for shape in &args.shapes {
        let (area, placed) = place(shape, frame, frames);
        if !args.allow_in_avoid_zone && avoid.iter().any(|zone| zone.overlaps(&area)) {
            skipped += 1;
            continue;
        }
        fills.push(match shape {
            Shape::Highlight { .. } => {
                area.width().max(0) as f64 * area.height().max(0) as f64 / screen
            }
            _ => 0.0,
        });
        shapes.push(placed);
    }
    let filled: f64 = fills.iter().sum();
    if !limits::filled_area_ok(filled) {
        return Err(format!(
            "高亮（填充）一次最多占屏幕的 {}%，这次是 {:.0}%：画小一点，或者用框（rect）",
            (limits::MAX_FILLED_AREA * 100.0) as u32,
            filled * 100.0
        ));
    }
    if shapes.is_empty() {
        return Err(
            "要画的都压在避让区上（例如小地图），没画；真要画在那里写 allow_in_avoid_zone = true"
                .into(),
        );
    }
    Ok(Planned {
        shapes,
        filled: fills,
        skipped,
    })
}

/// 画在屏上的一个图形（给穿透层的：哪一个、什么颜色、什么时候到点）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub id: u64,
    pub color: String,
    pub expires_at_ms: u64,
    #[serde(flatten)]
    pub shape: Placed,
}

/// 一个调用方用一个 key 画的一组。
#[derive(Debug, Clone)]
struct Drawing {
    caller: Caller,
    key: String,
    marks: Vec<Mark>,
    /// 这一组的高亮占屏幕的几分之几。
    filled: f64,
}

/// 画了以后的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Drawn {
    /// 这一组的 key（没给时起一个），`overlay.clear {key}` 用它。
    pub key: String,
    /// 画上了几个。
    pub drawn: usize,
    /// 超过每个调用方同时在屏的上限、截掉了几个。
    pub truncated: usize,
    /// 压到避让区上没画的几个。
    pub skipped: usize,
    pub ttl_ms: u64,
}

/// 画板：穿透层上所有的标注。每个调用方各算各的上限，“停下”一次全清。
#[derive(Debug, Default)]
pub struct Board {
    drawings: Vec<Drawing>,
    ttl: Expiring<(Caller, String)>,
    rate: Rate<Caller>,
    next_id: u64,
}

impl Board {
    /// 画一组：同一个调用方同一个 `key` 的原地换掉（重新计时）；超过每个调用方的上限的截掉，一个都放不下就拒绝；这一秒画得
    /// 太多就丢掉。
    pub fn draw(
        &mut self,
        caller: &Caller,
        key: Option<String>,
        planned: Planned,
        color: &str,
        ttl_ms: u64,
        now: u64,
    ) -> Result<Drawn, String> {
        if !self.rate.allow(caller.clone(), now) {
            return Err(format!(
                "画得太快了：每秒最多 {} 次，这次丢掉",
                limits::RATE_LIMIT
            ));
        }
        let key = key.unwrap_or_else(|| format!("auto-{}", self.next_id + 1));
        let others: usize = self
            .drawings
            .iter()
            .filter(|d| d.caller == *caller && d.key != key)
            .map(|d| d.marks.len())
            .sum();
        let room = limits::room_for(others, planned.shapes.len());
        if room == 0 {
            return Err(format!(
                "同时在屏的标注最多 {} 个，已经满了：先 overlay.clear 清掉一些，或者等它们到点消失",
                limits::MAX_SHAPES_PER_CALLER
            ));
        }
        let truncated = planned.shapes.len() - room;
        // 高亮按调用方累计：同时在屏的（同一个 key 那组要被换掉，不算）加上这次留下的
        let filled: f64 = planned.filled.iter().take(room).sum();
        let others_filled: f64 = self
            .drawings
            .iter()
            .filter(|d| d.caller == *caller && d.key != key)
            .map(|d| d.filled)
            .sum();
        if filled > 0.0 && !limits::filled_area_ok(others_filled + filled) {
            return Err(format!(
                "高亮（填充）同时在屏最多占屏幕的 {}%，已经有 {:.0}%、这次 {:.0}%：先 overlay.clear 清掉一些，或者用框（rect）",
                (limits::MAX_FILLED_AREA * 100.0) as u32,
                others_filled * 100.0,
                filled * 100.0
            ));
        }
        let expires_at_ms = now.saturating_add(ttl_ms);
        let marks: Vec<Mark> = planned
            .shapes
            .into_iter()
            .take(room)
            .map(|shape| {
                self.next_id += 1;
                Mark {
                    id: self.next_id,
                    color: color.to_string(),
                    expires_at_ms,
                    shape,
                }
            })
            .collect();
        let drawn = marks.len();
        self.drawings
            .retain(|d| !(d.caller == *caller && d.key == key));
        self.drawings.push(Drawing {
            caller: caller.clone(),
            key: key.clone(),
            marks,
            filled,
        });
        self.ttl.put((caller.clone(), key.clone()), now, ttl_ms);
        Ok(Drawn {
            key,
            drawn,
            truncated,
            skipped: planned.skipped,
            ttl_ms,
        })
    }

    /// 清掉这个调用方自己画的：给了 `key` 只清那一组，没给全清。返回清掉了几个图形。
    pub fn clear(&mut self, caller: &Caller, key: Option<&str>) -> usize {
        let mut cleared = 0;
        let ttl = &mut self.ttl;
        self.drawings.retain(|d| {
            let hit = d.caller == *caller && key.map_or(true, |k| d.key == k);
            if hit {
                cleared += d.marks.len();
                ttl.remove(&(d.caller.clone(), d.key.clone()));
            }
            !hit
        });
        cleared
    }

    /// 全清（“停下”，ADR 062 第 1 件）。返回清掉了几个图形。
    pub fn clear_all(&mut self) -> usize {
        self.ttl.clear();
        std::mem::take(&mut self.drawings)
            .iter()
            .map(|d| d.marks.len())
            .sum()
    }

    /// 到点的拿掉。返回有没有拿掉的（要重画）。
    pub fn expire(&mut self, now: u64) -> bool {
        let gone = self.ttl.expire(now);
        if gone.is_empty() {
            return false;
        }
        self.drawings
            .retain(|d| !gone.iter().any(|(c, k)| *c == d.caller && *k == d.key));
        true
    }

    /// 下一次到点（空的时候 None：不用排定时器）。
    pub fn next_deadline(&self) -> Option<u64> {
        self.ttl.next_deadline()
    }

    /// 屏上所有的图形（先画的在下面）。
    pub fn marks(&self) -> Vec<Mark> {
        self.drawings
            .iter()
            .flat_map(|d| d.marks.iter().cloned())
            .collect()
    }

    /// 这个调用方同时在屏的图形数。
    pub fn count_for(&self, caller: &Caller) -> usize {
        self.drawings
            .iter()
            .filter(|d| d.caller == *caller)
            .map(|d| d.marks.len())
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.drawings.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 1920 × 1080、缩放 150% 的屏（逻辑 1280 × 720）。
    const SCREEN: Rect = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    fn frames(game: Option<Rect>) -> Frames {
        Frames {
            screen: SCREEN,
            game,
            scale: 1.5,
        }
    }

    fn her() -> Caller {
        Caller::companion()
    }

    fn rect_args(n: usize) -> Value {
        json!({"shapes": (0..n).map(|i| json!({"type": "rect", "x": 0.01 * i as f64, "y": 0.1, "w": 0.05, "h": 0.05})).collect::<Vec<_>>()})
    }

    fn drawn(board: &mut Board, caller: &Caller, args: &Value, now: u64) -> Result<Drawn, String> {
        let args = parse(args)?;
        let planned = plan(&args, &frames(None), &[])?;
        board.draw(caller, args.key, planned, &args.color, args.ttl_ms, now)
    }

    /// 参数：缺省 screen、5 秒、琥珀色；写错的说清楚（坐标出界、type 不认识、多余的参数、空的、超过一次的上限、颜色、字太长）。
    #[test]
    fn draw_arguments_are_checked() {
        let args = parse(&json!({"shapes": [
            {"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1},
            {"type": "circle", "x": 0.5, "y": 0.5, "r": 0.05},
            {"type": "arrow", "x1": 0.2, "y1": 0.2, "x2": 0.4, "y2": 0.3},
            {"type": "text", "x": 0.4, "y": 0.3, "text": "龙坑"},
            {"type": "highlight", "x": 0.0, "y": 0.0, "w": 0.1, "h": 0.1}
        ]}))
        .unwrap();
        assert_eq!(args.space, Space::Screen);
        assert_eq!(args.ttl_ms, 5_000);
        assert_eq!(args.color, DEFAULT_COLOR);
        assert!(!args.allow_in_avoid_zone && args.key.is_none());
        let args = parse(&json!({"shapes": [{"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}],
            "space": "game", "key": " boss ", "ttl_ms": 90000, "color": "#00ff00", "allow_in_avoid_zone": true}))
        .unwrap();
        assert_eq!(
            (
                args.space,
                args.key.as_deref(),
                args.ttl_ms,
                args.color.as_str(),
                args.allow_in_avoid_zone
            ),
            (Space::Game, Some("boss"), 30_000, "#00FF00", true)
        );
        for bad in [
            json!({"shapes": []}),
            json!({}),
            json!({"shapes": [{"type": "rect", "x": 1.2, "y": 0.1, "w": 0.2, "h": 0.1}]}),
            json!({"shapes": [{"type": "rect", "x": 0.1, "y": 0.1, "w": 0.0, "h": 0.1}]}),
            json!({"shapes": [{"type": "star", "x": 0.1, "y": 0.1}]}),
            json!({"shapes": [{"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1, "fill": true}]}),
            json!({"shapes": [{"type": "arrow", "x1": 0.1, "y1": 0.1, "x2": 0.1, "y2": 0.1}]}),
            json!({"shapes": [{"type": "text", "x": 0.1, "y": 0.1, "text": "长".repeat(41)}]}),
            json!({"shapes": [{"type": "text", "x": 0.1, "y": 0.1, "text": "两\n行"}]}),
            json!({"shapes": [{"type": "circle", "x": 0.1, "y": 0.1, "r": 0.0}]}),
            json!({"shapes": [{"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}], "color": "red"}),
            json!({"shapes": [{"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}], "space": "window"}),
            json!({"shapes": [{"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}], "key": ""}),
            json!({"shapes": [{"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}], "media": "x.mp4"}),
            rect_args(MAX_SHAPES_PER_CALL + 1),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
        assert_eq!(parse_clear(&json!({})).unwrap(), None);
        assert_eq!(parse_clear(&Value::Null).unwrap(), None);
        assert_eq!(
            parse_clear(&json!({"key": "boss"})).unwrap().as_deref(),
            Some("boss")
        );
        assert!(parse_clear(&json!({"all": true})).is_err());
    }

    /// ADR 074 验收：`game` 坐标照 ADR 060 的取景区域换算——窗口化的游戏（1280 × 720，左上角在 (320, 180)）里 `game.look`
    /// 看到的 (0.82, 0.91) 画在屏幕物理像素 (1369.6, 835.2)，穿透层上（缩放 150%）是逻辑 (913.07, 556.8)；`screen` 按整块屏。
    #[test]
    fn game_coordinates_follow_the_game_view() {
        let game = Rect::at(320, 180, (1280, 720));
        let args = parse(&json!({"space": "game", "shapes": [
            {"type": "circle", "x": 0.82, "y": 0.91, "r": 0.05},
            {"type": "rect", "x": 0.5, "y": 0.5, "w": 0.25, "h": 0.25}
        ]}))
        .unwrap();
        let planned = plan(&args, &frames(Some(game)), &[]).unwrap();
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        match &planned.shapes[0] {
            Placed::Circle { cx, cy, r } => {
                assert!(
                    near(*cx, 1369.6 / 1.5) && near(*cy, 835.2 / 1.5),
                    "{cx} {cy}"
                );
                assert!(near(*r, 0.05 * 720.0 / 1.5), "按短的一边：{r}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            planned.shapes[1],
            Placed::Rect {
                x: 960.0 / 1.5,
                y: 540.0 / 1.5,
                w: 320.0 / 1.5,
                h: 180.0 / 1.5
            }
        );
        // 同一组坐标按 screen 换算
        let mut on_screen = args.clone();
        on_screen.space = Space::Screen;
        let planned = plan(&on_screen, &frames(None), &[]).unwrap();
        assert_eq!(
            planned.shapes[1],
            Placed::Rect {
                x: 960.0 / 1.5,
                y: 540.0 / 1.5,
                w: 480.0 / 1.5,
                h: 270.0 / 1.5
            }
        );
        // 没有前台游戏：game 空间画不了，说清楚
        assert!(plan(&args, &frames(None), &[])
            .unwrap_err()
            .contains("space = screen"));
        // 第二块屏（在右边）：相对穿透层（那块屏的左上角）
        let second = Frames {
            screen: Rect::at(1920, 0, (2560, 1440)),
            game: None,
            scale: 1.0,
        };
        let arrow = parse(
            &json!({"shapes": [{"type": "arrow", "x1": 0.0, "y1": 0.0, "x2": 0.5, "y2": 0.5}]}),
        )
        .unwrap();
        assert_eq!(
            plan(&arrow, &second, &[]).unwrap().shapes[0],
            Placed::Arrow {
                x1: 0.0,
                y1: 0.0,
                x2: 1280.0,
                y2: 720.0
            }
        );
    }

    /// ADR 074 验收：单个调用方同时在屏超过 12 个图形时截断，满了拒绝；别的调用方不受影响；同一个 key 是原地换掉（不重复算）。
    #[test]
    fn a_caller_keeps_at_most_twelve_shapes() {
        let mut board = Board::default();
        let first = drawn(&mut board, &her(), &rect_args(8), 0).unwrap();
        assert_eq!((first.drawn, first.truncated), (8, 0));
        let second = drawn(&mut board, &her(), &rect_args(8), 10).unwrap();
        assert_eq!(
            (second.drawn, second.truncated),
            (4, 4),
            "只剩 4 个的地方：截掉 4 个"
        );
        assert_eq!(board.count_for(&her()), 12);
        assert!(drawn(&mut board, &her(), &rect_args(1), 20)
            .unwrap_err()
            .contains("满了"));
        let program = Caller::Automation {
            id: "a-1".into(),
            author: crate::catalog::caller::Author::Player,
        };
        assert_eq!(
            drawn(&mut board, &program, &rect_args(12), 30)
                .unwrap()
                .drawn,
            12
        );
        // 同一个 key 原地换掉：不算两份
        let mut keyed = rect_args(12);
        keyed["key"] = json!(first.key);
        let again = drawn(&mut board, &her(), &keyed, 40).unwrap();
        assert_eq!(
            (again.drawn, again.truncated),
            (8, 4),
            "换掉那 8 个：再加上另一组的 4 个，正好 12"
        );
        assert_eq!(board.count_for(&her()), 12);
        assert_eq!(board.marks().len(), 24);
    }

    /// ADR 074 审查后：高亮按调用方累计——换 key 叠着画、分几次画，加起来超过四分之一屏就拒绝；同一个 key 原地换掉的不重复算；
    /// 别的调用方各算各的；清掉以后又能画。
    #[test]
    fn highlights_add_up_per_caller() {
        let mut board = Board::default();
        let highlight = |key: &str| json!({"key": key, "shapes": [{"type": "highlight", "x": 0.0, "y": 0.0, "w": 0.4, "h": 0.4}]});
        // 一块 16%
        drawn(&mut board, &her(), &highlight("a"), 0).unwrap();
        let err = drawn(&mut board, &her(), &highlight("b"), 10).unwrap_err();
        assert!(err.contains("已经有 16%"), "换 key 叠着画：{err}");
        drawn(&mut board, &her(), &highlight("a"), 20).unwrap();
        assert_eq!(board.count_for(&her()), 1, "同一个 key 原地换掉，不重复算");
        // 框不算面积
        drawn(&mut board, &her(), &rect_args(3), 30).unwrap();
        // 别的调用方各算各的
        drawn(&mut board, &Caller::Player, &highlight("b"), 40).unwrap();
        // 清掉以后又能画
        board.clear(&her(), Some("a"));
        drawn(&mut board, &her(), &highlight("b"), 50).unwrap();
    }

    /// ADR 074 验收：一次画的高亮（填充）超过屏幕的四分之一就拒绝；框（只有边）不算面积。
    #[test]
    fn too_much_fill_is_refused() {
        let fill = |w: f64, h: f64, kind: &str| {
            parse(&json!({"shapes": [{"type": kind, "x": 0.0, "y": 0.0, "w": w, "h": h}]})).unwrap()
        };
        plan(&fill(0.5, 0.5, "highlight"), &frames(None), &[]).unwrap();
        let err = plan(&fill(0.6, 0.6, "highlight"), &frames(None), &[]).unwrap_err();
        assert!(err.contains("25%"), "{err}");
        plan(&fill(1.0, 1.0, "rect"), &frames(None), &[]).unwrap();
        // 几块加起来算
        let two = parse(&json!({"shapes": [
            {"type": "highlight", "x": 0.0, "y": 0.0, "w": 0.4, "h": 0.4},
            {"type": "highlight", "x": 0.5, "y": 0.5, "w": 0.4, "h": 0.4}
        ]}))
        .unwrap();
        assert!(plan(&two, &frames(None), &[]).is_err());
    }

    /// ADR 074 验收：TTL 到期自动移除（到点那一刻）；同一个 key 再画重新计时；没东西时不用排定时器。
    #[test]
    fn marks_go_away_when_their_ttl_runs_out() {
        let mut board = Board::default();
        let mut args = rect_args(1);
        args["ttl_ms"] = json!(2_000);
        args["key"] = json!("box");
        drawn(&mut board, &her(), &args, 1_000).unwrap();
        drawn(&mut board, &her(), &rect_args(2), 1_000).unwrap();
        assert_eq!(board.marks()[0].expires_at_ms, 3_000);
        assert_eq!(board.next_deadline(), Some(3_000));
        assert!(!board.expire(2_999));
        assert!(board.expire(3_000));
        assert_eq!(board.marks().len(), 2, "只拿掉到点的那一组");
        assert!(board.expire(6_000));
        assert!(board.is_empty());
        assert_eq!(board.next_deadline(), None);
        // 原地更新重新计时
        drawn(&mut board, &her(), &args, 10_000).unwrap();
        drawn(&mut board, &her(), &args, 11_500).unwrap();
        assert!(!board.expire(12_000));
        assert!(board.expire(13_500));
    }

    /// overlay.clear：只清自己画的（按 key、或者全部）；“停下”一次全清。
    #[test]
    fn clear_takes_only_the_caller_s_own_and_the_stop_takes_all() {
        let mut board = Board::default();
        let program = Caller::Automation {
            id: "a-1".into(),
            author: crate::catalog::caller::Author::Player,
        };
        let mut boss = rect_args(2);
        boss["key"] = json!("boss");
        drawn(&mut board, &her(), &boss, 0).unwrap();
        drawn(&mut board, &her(), &rect_args(1), 0).unwrap();
        drawn(&mut board, &program, &boss, 0).unwrap();
        assert_eq!(board.clear(&her(), Some("boss")), 2);
        assert_eq!(board.count_for(&program), 2, "别人的同名 key 不动");
        assert_eq!(board.clear(&her(), None), 1);
        assert_eq!(board.clear(&her(), None), 0);
        assert_eq!(board.clear_all(), 2);
        assert!(board.is_empty());
        assert_eq!(board.next_deadline(), None, "清掉的不再排到点");
    }

    /// 频率：每个调用方每秒最多 20 次，超了丢掉；别的调用方照常。
    #[test]
    fn drawing_too_fast_is_dropped() {
        let mut board = Board::default();
        let mut one = rect_args(1);
        one["key"] = json!("k");
        for i in 0..20 {
            drawn(&mut board, &her(), &one, i).unwrap();
        }
        assert!(drawn(&mut board, &her(), &one, 500)
            .unwrap_err()
            .contains("太快"));
        drawn(&mut board, &Caller::Player, &one, 500).unwrap();
        drawn(&mut board, &her(), &one, 1_000).unwrap();
    }

    /// 避让区：标注不挪；压到避让区上的不画（skipped），全压着就拒绝；`allow_in_avoid_zone` 才画在里面。
    #[test]
    fn marks_over_an_avoid_zone_are_skipped_unless_allowed() {
        let minimap = Rect {
            left: 1574,
            top: 778,
            right: 1920,
            bottom: 1080,
        };
        let both = parse(&json!({"shapes": [
            {"type": "circle", "x": 0.9, "y": 0.85, "r": 0.03},
            {"type": "rect", "x": 0.1, "y": 0.1, "w": 0.1, "h": 0.1}
        ]}))
        .unwrap();
        let planned = plan(&both, &frames(None), &[minimap]).unwrap();
        assert_eq!((planned.shapes.len(), planned.skipped), (1, 1));
        assert!(
            matches!(planned.shapes[0], Placed::Rect { .. }),
            "没挪，只是没画"
        );
        let only = parse(&json!({"shapes": [{"type": "circle", "x": 0.9, "y": 0.85, "r": 0.03}]}))
            .unwrap();
        assert!(plan(&only, &frames(None), &[minimap])
            .unwrap_err()
            .contains("allow_in_avoid_zone"));
        let mut allowed = only.clone();
        allowed.allow_in_avoid_zone = true;
        assert_eq!(
            plan(&allowed, &frames(None), &[minimap]).unwrap().skipped,
            0
        );
    }

    /// 给穿透层的样子：每个图形带 id、颜色、到点的时间，形状的字段摊平（`kind` + 坐标）。
    #[test]
    fn marks_serialize_flat_for_the_page() {
        let mut board = Board::default();
        let args = parse(&json!({"shapes": [{"type": "text", "x": 0.0, "y": 0.0, "text": " 龙坑 "}], "color": "#ff0000"})).unwrap();
        let planned = plan(&args, &frames(None), &[]).unwrap();
        board
            .draw(&her(), None, planned, &args.color, args.ttl_ms, 100)
            .unwrap();
        assert_eq!(
            serde_json::to_value(board.marks()).unwrap(),
            json!([{"id": 1, "color": "#FF0000", "expiresAtMs": 5_100, "kind": "text", "x": 0.0, "y": 0.0, "text": "龙坑"}])
        );
    }
}
