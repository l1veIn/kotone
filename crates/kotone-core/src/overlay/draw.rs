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
use super::limits::{self, CallerLimits, Expiring, Rate};
use super::model::Space;
use crate::catalog::Caller;

/// 一次最多给几个图形（参数里）。受信任调用方最多 [`limits::TRUSTED_MAX_SHAPES`]，第三方按 [`limits::MAX_SHAPES_PER_CALLER`] 截断。
pub const MAX_SHAPES_PER_CALL: usize = limits::TRUSTED_MAX_SHAPES;
/// 文字最多几个字（支持多行）。
pub const MAX_TEXT_CHARS: usize = 200;
/// 文字最多几行。
pub const MAX_TEXT_LINES: usize = 6;
/// 贴图底部配字最多几个字。
pub const MAX_CAPTION_CHARS: usize = 120;
/// 贴图源路径或网址最长字符数。
pub const MAX_SRC_CHARS: usize = 2_048;
/// `key` 最多几个字。
pub const MAX_KEY_CHARS: usize = 64;
/// 不写颜色时用的（醒目的琥珀色）。
pub const DEFAULT_COLOR: &str = "#FFC53D";
/// 短文字的默认字号（逻辑像素；前端照它画，算占的地方也照它）。
pub const TEXT_PX: f64 = 20.0;
/// 文字字号上下限（逻辑像素）。
pub const MIN_TEXT_PX: f64 = 10.0;
pub const MAX_TEXT_PX: f64 = 120.0;
/// 线宽上下限（逻辑像素）。
pub const MAX_STROKE_PX: f64 = 32.0;
/// 圆角半径上限（逻辑像素）。
pub const MAX_RADIUS_PX: f64 = 128.0;

/// 贴图在矩形区域内的适配方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFit {
    /// 完整显示（不裁切，默认）。
    #[default]
    Contain,
    /// 等比铺满（超出部分裁切）。
    Cover,
    /// 拉伸填满。
    Fill,
}

/// 一个图形（参数里的写法，`space` 里的归一化坐标）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Shape {
    /// 框 / 实色遮罩：左上角 `(x, y)`，宽 `w`、高 `h`。可选 `fill`（实色填充）与 `opacity`（不透明度）。
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        fill: Option<String>,
        #[serde(default)]
        opacity: Option<f64>,
        #[serde(default)]
        stroke_width: Option<f64>,
        #[serde(default)]
        radius: Option<f64>,
    },
    /// 圆圈：圆心 `(x, y)`，半径 `r`（按那一块短的一边算）。
    Circle {
        x: f64,
        y: f64,
        r: f64,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        fill: Option<String>,
        #[serde(default)]
        opacity: Option<f64>,
        #[serde(default)]
        stroke_width: Option<f64>,
    },
    /// 箭头：从 `(x1, y1)` 指到 `(x2, y2)`。
    Arrow {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        stroke_width: Option<f64>,
    },
    /// 文字：左上角在 `(x, y)`，支持多行、自定义字号与半透明底托。
    Text {
        x: f64,
        y: f64,
        text: String,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        font_size: Option<f64>,
        #[serde(default)]
        background: Option<String>,
        #[serde(default)]
        opacity: Option<f64>,
    },
    /// 高亮：半透明填充的一块（算填充面积）。
    Highlight {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        opacity: Option<f64>,
    },
    /// 贴图（渲染在独立 `Layer::Media` 图层，支持 PNG/JPEG/WebP/GIF 动图与本机/网络图片）。
    Image {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        /// 本机图片路径或 http(s) 图片链接（由桌面端下载/校验并转为安全 `kotone-media` 协议地址）。
        src: String,
        #[serde(default)]
        fit: Option<ImageFit>,
        #[serde(default)]
        opacity: Option<f64>,
        #[serde(default)]
        radius: Option<f64>,
        #[serde(default)]
        caption: Option<String>,
    },
}

/// 一次 `overlay.draw`。
#[derive(Debug, Clone, PartialEq)]
pub struct DrawArgs {
    pub shapes: Vec<Shape>,
    pub space: Space,
    pub key: Option<String>,
    /// 调用方原始请求的 TTL（毫秒）；`None` = 未指定，`Some(0)` = 请求常驻（受信任调用方）。
    pub requested_ttl_ms: Option<u64>,
    /// 兼容旧字段：按标准上限算出的 TTL（毫秒）；常驻时为 0。
    pub ttl_ms: u64,
    /// 是否显式请求常驻显示（直到 `overlay.clear` 或全局“停下”热键）。
    pub persistent: bool,
    /// 开关模式：需要配合 `key` 使用；该 `key` 已在屏上时直接清掉，不在屏上时再画上去。
    pub toggle: bool,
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
    persistent: Option<bool>,
    #[serde(default)]
    toggle: Option<bool>,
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

fn opt_opacity(v: Option<f64>) -> Result<(), String> {
    if let Some(o) = v {
        if !o.is_finite() || !(0.0..=1.0).contains(&o) {
            return Err(format!("opacity 要在 0 到 1 之间，现在是 {o}"));
        }
    }
    Ok(())
}

fn opt_stroke(v: Option<f64>) -> Result<(), String> {
    if let Some(w) = v {
        if !w.is_finite() || !(0.0..=MAX_STROKE_PX).contains(&w) {
            return Err(format!(
                "stroke_width 要在 0 到 {MAX_STROKE_PX} 之间，现在是 {w}"
            ));
        }
    }
    Ok(())
}

fn opt_radius(v: Option<f64>) -> Result<(), String> {
    if let Some(r) = v {
        if !r.is_finite() || !(0.0..=MAX_RADIUS_PX).contains(&r) {
            return Err(format!("radius 要在 0 到 {MAX_RADIUS_PX} 之间，现在是 {r}"));
        }
    }
    Ok(())
}

fn opt_color(v: &Option<String>) -> Result<Option<String>, String> {
    match v {
        Some(c) => color(c).map(Some),
        None => Ok(None),
    }
}

impl Shape {
    fn validate(&mut self) -> Result<(), String> {
        match self {
            Shape::Rect {
                x,
                y,
                w,
                h,
                color: c,
                fill,
                opacity,
                stroke_width,
                radius,
            } => {
                unit(*x, "x")?;
                unit(*y, "y")?;
                unit(*w, "w")?;
                unit(*h, "h")?;
                if *w <= 0.0 || *h <= 0.0 {
                    return Err("w、h 要大于 0".into());
                }
                *c = opt_color(c)?;
                *fill = opt_color(fill)?;
                opt_opacity(*opacity)?;
                opt_stroke(*stroke_width)?;
                opt_radius(*radius)?;
            }
            Shape::Highlight {
                x,
                y,
                w,
                h,
                color: c,
                opacity,
            } => {
                unit(*x, "x")?;
                unit(*y, "y")?;
                unit(*w, "w")?;
                unit(*h, "h")?;
                if *w <= 0.0 || *h <= 0.0 {
                    return Err("w、h 要大于 0".into());
                }
                *c = opt_color(c)?;
                opt_opacity(*opacity)?;
            }
            Shape::Circle {
                x,
                y,
                r,
                color: c,
                fill,
                opacity,
                stroke_width,
            } => {
                unit(*x, "x")?;
                unit(*y, "y")?;
                unit(*r, "r")?;
                if *r <= 0.0 {
                    return Err("r 要大于 0".into());
                }
                *c = opt_color(c)?;
                *fill = opt_color(fill)?;
                opt_opacity(*opacity)?;
                opt_stroke(*stroke_width)?;
            }
            Shape::Arrow {
                x1,
                y1,
                x2,
                y2,
                color: c,
                stroke_width,
            } => {
                for (v, n) in [(*x1, "x1"), (*y1, "y1"), (*x2, "x2"), (*y2, "y2")] {
                    unit(v, n)?;
                }
                if x1 == x2 && y1 == y2 {
                    return Err("箭头的两头不能是同一点".into());
                }
                *c = opt_color(c)?;
                opt_stroke(*stroke_width)?;
            }
            Shape::Text {
                x,
                y,
                text,
                color: c,
                font_size,
                background,
                opacity,
            } => {
                unit(*x, "x")?;
                unit(*y, "y")?;
                let trimmed = text.trim();
                let n = trimmed.chars().count();
                let lines = trimmed.lines().count();
                if n == 0 || n > MAX_TEXT_CHARS || lines > MAX_TEXT_LINES {
                    return Err(format!(
                        "text 要 1 到 {MAX_TEXT_CHARS} 个字、最多 {MAX_TEXT_LINES} 行"
                    ));
                }
                *c = opt_color(c)?;
                if let Some(fs) = *font_size {
                    if !fs.is_finite() || !(MIN_TEXT_PX..=MAX_TEXT_PX).contains(&fs) {
                        return Err(format!(
                            "font_size 要在 {MIN_TEXT_PX} 到 {MAX_TEXT_PX} 之间，现在是 {fs}"
                        ));
                    }
                }
                *background = opt_color(background)?;
                opt_opacity(*opacity)?;
            }
            Shape::Image {
                x,
                y,
                w,
                h,
                src,
                fit: _,
                opacity,
                radius,
                caption,
            } => {
                unit(*x, "x")?;
                unit(*y, "y")?;
                unit(*w, "w")?;
                unit(*h, "h")?;
                if *w <= 0.0 || *h <= 0.0 {
                    return Err("w、h 要大于 0".into());
                }
                let s = src.trim();
                if s.is_empty() || s.chars().count() > MAX_SRC_CHARS {
                    return Err(
                        "image.src 不能为空（支持本地图片路径或 http/https 图片链接）".into(),
                    );
                }
                *src = s.to_string();
                opt_opacity(*opacity)?;
                opt_radius(*radius)?;
                if let Some(cap) = caption {
                    let t = cap.trim();
                    if t.is_empty() {
                        *caption = None;
                    } else if t.chars().count() > MAX_CAPTION_CHARS {
                        return Err(format!("image.caption 最多 {MAX_CAPTION_CHARS} 个字"));
                    } else {
                        *caption = Some(t.to_string());
                    }
                }
            }
        }
        Ok(())
    }

    fn is_filled(&self) -> bool {
        match self {
            Shape::Highlight { .. } | Shape::Image { .. } => true,
            Shape::Rect { fill, .. } | Shape::Circle { fill, .. } => fill.is_some(),
            Shape::Arrow { .. } | Shape::Text { .. } => false,
        }
    }

    fn override_color(&self) -> Option<&str> {
        match self {
            Shape::Rect { color, .. }
            | Shape::Circle { color, .. }
            | Shape::Arrow { color, .. }
            | Shape::Text { color, .. }
            | Shape::Highlight { color, .. } => color.as_deref(),
            Shape::Image { .. } => None,
        }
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
        let mut shape: Shape = serde_json::from_value(shape).map_err(|e| {
            format!(
                "第 {} 个图形写得不对（type 是 rect / circle / arrow / text / highlight / image）：{e}",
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
    let toggle = raw.toggle.unwrap_or(false);
    if toggle && key.is_none() {
        return Err("toggle = true 时必须同时提供 key（用来判断该图层当前是否已显示）".into());
    }
    let persistent = raw.persistent.unwrap_or(false);
    Ok(DrawArgs {
        shapes,
        space: raw.space.unwrap_or(Space::Screen),
        key,
        requested_ttl_ms: raw.ttl_ms,
        ttl_ms: if persistent {
            0
        } else {
            limits::ttl_ms(raw.ttl_ms)
        },
        persistent,
        toggle,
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
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        fill: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        opacity: Option<f64>,
        #[serde(rename = "strokeWidth", skip_serializing_if = "Option::is_none")]
        stroke_width: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        radius: Option<f64>,
    },
    Circle {
        cx: f64,
        cy: f64,
        r: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        fill: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        opacity: Option<f64>,
        #[serde(rename = "strokeWidth", skip_serializing_if = "Option::is_none")]
        stroke_width: Option<f64>,
    },
    Arrow {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        #[serde(rename = "strokeWidth", skip_serializing_if = "Option::is_none")]
        stroke_width: Option<f64>,
    },
    Text {
        x: f64,
        y: f64,
        text: String,
        #[serde(rename = "fontSize", skip_serializing_if = "Option::is_none")]
        font_size: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        background: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        opacity: Option<f64>,
    },
    Highlight {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        opacity: Option<f64>,
    },
    Image {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        src: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        fit: Option<ImageFit>,
        #[serde(skip_serializing_if = "Option::is_none")]
        opacity: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        radius: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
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
    /// 每个图形自己的颜色覆写（None 表示沿用整次调用的 `color`）。
    pub colors: Vec<Option<String>>,
    /// 每个图形的填充/贴图占那块屏的几分之几（和 `shapes` 一一对应）。
    pub filled: Vec<f64>,
    /// 压到避让区上没画的几个。
    pub skipped: usize,
}

/// 判断线段 `(x1, y1)-(x2, y2)` 是否与矩形相交（Liang-Barsky 精确裁剪，避免用大包围盒误伤斜向箭头）。
fn segment_intersects_rect(x1: f64, y1: f64, x2: f64, y2: f64, r: &Rect) -> bool {
    let (xmin, ymin, xmax, ymax) = (r.left as f64, r.top as f64, r.right as f64, r.bottom as f64);
    let dx = x2 - x1;
    let dy = y2 - y1;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [
        (-dx, x1 - xmin),
        (dx, xmax - x1),
        (-dy, y1 - ymin),
        (dy, ymax - y1),
    ] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return false;
                }
                if t > t0 {
                    t0 = t;
                }
            } else {
                if t < t0 {
                    return false;
                }
                if t < t1 {
                    t1 = t;
                }
            }
        }
    }
    t0 <= t1
}

/// 图形的避让区检测几何：箭头用精确线段，其余用矩形。
enum HitRegion {
    Rect(Rect),
    Segment(f64, f64, f64, f64),
}

impl HitRegion {
    fn overlaps(&self, zone: &Rect) -> bool {
        match *self {
            HitRegion::Rect(r) => zone.overlaps(&r),
            HitRegion::Segment(x1, y1, x2, y2) => segment_intersects_rect(x1, y1, x2, y2, zone),
        }
    }

    fn area_px(&self) -> f64 {
        match *self {
            HitRegion::Rect(r) => r.width().max(0) as f64 * r.height().max(0) as f64,
            HitRegion::Segment(..) => 0.0,
        }
    }
}

/// 一个图形在屏幕上占的地方（物理像素），和它换算好的样子。
fn place(shape: &Shape, frame: Rect, frames: &Frames) -> (HitRegion, Placed) {
    let (fw, fh) = (frame.width() as f64, frame.height() as f64);
    let px = |v: f64| frame.left as f64 + v * fw;
    let py = |v: f64| frame.top as f64 + v * fh;
    // 物理像素 → 相对穿透层的逻辑像素
    let lx = |p: f64| (p - frames.screen.left as f64) / frames.scale;
    let ly = |p: f64| (p - frames.screen.top as f64) / frames.scale;
    let rect = |l: f64, t: f64, r: f64, b: f64| {
        HitRegion::Rect(Rect {
            left: l.floor() as i32,
            top: t.floor() as i32,
            right: r.ceil() as i32,
            bottom: b.ceil() as i32,
        })
    };
    match shape {
        Shape::Rect {
            x,
            y,
            w,
            h,
            fill,
            opacity,
            stroke_width,
            radius,
            ..
        } => {
            let (l, t, r, b) = (px(*x), py(*y), px((x + w).min(1.0)), py((y + h).min(1.0)));
            (
                rect(l, t, r, b),
                Placed::Rect {
                    x: lx(l),
                    y: ly(t),
                    w: (r - l) / frames.scale,
                    h: (b - t) / frames.scale,
                    fill: fill.clone(),
                    opacity: *opacity,
                    stroke_width: *stroke_width,
                    radius: *radius,
                },
            )
        }
        Shape::Highlight {
            x,
            y,
            w,
            h,
            opacity,
            ..
        } => {
            let (l, t, r, b) = (px(*x), py(*y), px((x + w).min(1.0)), py((y + h).min(1.0)));
            (
                rect(l, t, r, b),
                Placed::Highlight {
                    x: lx(l),
                    y: ly(t),
                    w: (r - l) / frames.scale,
                    h: (b - t) / frames.scale,
                    opacity: *opacity,
                },
            )
        }
        Shape::Circle {
            x,
            y,
            r,
            fill,
            opacity,
            stroke_width,
            ..
        } => {
            let (cx, cy) = (px(*x), py(*y));
            let radius = r * fw.min(fh);
            (
                rect(cx - radius, cy - radius, cx + radius, cy + radius),
                Placed::Circle {
                    cx: lx(cx),
                    cy: ly(cy),
                    r: radius / frames.scale,
                    fill: fill.clone(),
                    opacity: *opacity,
                    stroke_width: *stroke_width,
                },
            )
        }
        Shape::Arrow {
            x1,
            y1,
            x2,
            y2,
            stroke_width,
            ..
        } => {
            let (ax, ay, bx, by) = (px(*x1), py(*y1), px(*x2), py(*y2));
            (
                HitRegion::Segment(ax, ay, bx, by),
                Placed::Arrow {
                    x1: lx(ax),
                    y1: ly(ay),
                    x2: lx(bx),
                    y2: ly(by),
                    stroke_width: *stroke_width,
                },
            )
        }
        Shape::Text {
            x,
            y,
            text,
            font_size,
            background,
            opacity,
            ..
        } => {
            let (l, t) = (px(*x), py(*y));
            let text = text.trim().to_string();
            let fs = font_size.unwrap_or(TEXT_PX);
            let max_line_chars = text
                .lines()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(1);
            let line_count = text.lines().count().max(1);
            let width = max_line_chars as f64 * fs * frames.scale;
            let height = fs * 1.4 * line_count as f64 * frames.scale;
            (
                rect(l, t, l + width, t + height),
                Placed::Text {
                    x: lx(l),
                    y: ly(t),
                    text,
                    font_size: *font_size,
                    background: background.clone(),
                    opacity: *opacity,
                },
            )
        }
        Shape::Image {
            x,
            y,
            w,
            h,
            src,
            fit,
            opacity,
            radius,
            caption,
        } => {
            let (l, t, r, b) = (px(*x), py(*y), px((x + w).min(1.0)), py((y + h).min(1.0)));
            (
                rect(l, t, r, b),
                Placed::Image {
                    x: lx(l),
                    y: ly(t),
                    w: (r - l) / frames.scale,
                    h: (b - t) / frames.scale,
                    src: src.clone(),
                    fit: *fit,
                    opacity: *opacity,
                    radius: *radius,
                    caption: caption.clone(),
                },
            )
        }
    }
}

/// 换算一次 `overlay.draw`（使用标准第三方上限；伙伴和玩家自动化请调 [`plan_for`]）。
pub fn plan(args: &DrawArgs, frames: &Frames, avoid: &[Rect]) -> Result<Planned, String> {
    plan_with_limits(args, frames, avoid, CallerLimits::STANDARD)
}

/// 换算一次 `overlay.draw`（按调用方分级护栏：伙伴与玩家自动化允许大面积遮挡/贴图，第三方插件保持 ≤25% 上限）。
pub fn plan_for(
    args: &DrawArgs,
    frames: &Frames,
    avoid: &[Rect],
    caller: &Caller,
) -> Result<Planned, String> {
    plan_with_limits(args, frames, avoid, CallerLimits::for_caller(caller))
}

fn plan_with_limits(
    args: &DrawArgs,
    frames: &Frames,
    avoid: &[Rect],
    policy: CallerLimits,
) -> Result<Planned, String> {
    let frame = match args.space {
        Space::Screen => frames.screen,
        Space::Game => frames
            .game
            .ok_or("前台没有游戏窗口：space = game 要游戏在前台；要按整块屏画用 space = screen")?,
    };
    let screen = frames.screen.width().max(1) as f64 * frames.screen.height().max(1) as f64;
    let mut shapes = Vec::new();
    let mut colors = Vec::new();
    let mut fills = Vec::new();
    let mut skipped = 0;
    for shape in &args.shapes {
        let (region, placed) = place(shape, frame, frames);
        if !args.allow_in_avoid_zone && avoid.iter().any(|zone| region.overlaps(zone)) {
            skipped += 1;
            continue;
        }
        fills.push(if shape.is_filled() {
            region.area_px() / screen
        } else {
            0.0
        });
        colors.push(shape.override_color().map(str::to_string));
        shapes.push(placed);
    }
    let filled: f64 = fills.iter().sum();
    if !policy.filled_area_ok(filled) {
        return Err(format!(
            "高亮/填充/贴图一次最多占屏幕的 {}%，这次是 {:.0}%：画小一点，或者用空心框（rect）",
            (policy.max_filled_area * 100.0) as u32,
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
        colors,
        filled: fills,
        skipped,
    })
}

/// 画在屏上的一个图形（给穿透层的：哪一个、什么颜色、什么时候到点；`expires_at_ms == 0` 表示常驻不自动过期）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub id: u64,
    pub color: String,
    pub expires_at_ms: u64,
    #[serde(flatten)]
    pub shape: Placed,
}

impl Mark {
    pub fn is_media(&self) -> bool {
        matches!(self.shape, Placed::Image { .. })
    }
}

/// 统一调用方归属：主会话与后台子代理同属伙伴（主会话可直接查看和清除子代理画出来的覆盖层）。
pub fn canonical_caller(caller: &Caller) -> Caller {
    match caller {
        Caller::Companion { .. } => Caller::Companion { background: false },
        other => other.clone(),
    }
}

/// 一个调用方用一个 key 画的一组。
#[derive(Debug, Clone)]
struct Drawing {
    caller: Caller,
    key: String,
    marks: Vec<Mark>,
    /// 这一组的填充/贴图占屏幕的几分之几。
    filled: f64,
    /// `None` 表示常驻显示。
    expires_at_ms: Option<u64>,
}

/// `overlay.list` 返回的在屏条目摘要。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingSummary {
    pub key: String,
    pub owner: String,
    pub count: usize,
    pub persistent: bool,
    pub remaining_ms: Option<u64>,
    pub kinds: Vec<&'static str>,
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
    /// 实际使用的 TTL（毫秒；常驻时为 0）。
    pub ttl_ms: u64,
    /// 是否常驻（需 `overlay.clear` 或全局“停下”热键清除）。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub persistent: bool,
}

/// 画板：穿透层上所有的标注与贴图。每个调用方各算各的上限，“停下”一次全清。
#[derive(Debug, Default)]
pub struct Board {
    drawings: Vec<Drawing>,
    ttl: Expiring<(Caller, String)>,
    rate: Rate<Caller>,
    next_id: u64,
}

fn placed_kind(shape: &Placed) -> &'static str {
    match shape {
        Placed::Rect { .. } => "rect",
        Placed::Circle { .. } => "circle",
        Placed::Arrow { .. } => "arrow",
        Placed::Text { .. } => "text",
        Placed::Highlight { .. } => "highlight",
        Placed::Image { .. } => "image",
    }
}

impl Board {
    /// 画一组（兼容旧签名：带有限 TTL、按调用方默认策略）。
    pub fn draw(
        &mut self,
        caller: &Caller,
        key: Option<String>,
        planned: Planned,
        color: &str,
        ttl_ms: u64,
        now: u64,
    ) -> Result<Drawn, String> {
        let ttl = if ttl_ms == 0 { None } else { Some(ttl_ms) };
        self.draw_with_ttl(caller, key, planned, color, ttl, now)
    }

    /// 画一组：`ttl = None` 表示常驻不自动过期（仅受信任调用方允许）；调用前自动先清理已过期项，避免过期标注占用配额。
    pub fn draw_with_ttl(
        &mut self,
        caller: &Caller,
        key: Option<String>,
        planned: Planned,
        color: &str,
        ttl_ms: Option<u64>,
        now: u64,
    ) -> Result<Drawn, String> {
        // 先清理已经到点的旧图形，防止尚未触发定时器的过期项误占配额。
        self.expire(now);
        let owner = canonical_caller(caller);
        let policy = CallerLimits::for_caller(&owner);
        if ttl_ms.is_none() && !policy.allow_persistent {
            return Err("当前调用方不支持常驻显示，请设置 ttl_ms".into());
        }
        if !self.rate.allow(owner.clone(), now) {
            return Err(format!(
                "画得太快了：每秒最多 {} 次，这次丢掉",
                limits::RATE_LIMIT
            ));
        }
        let key = key.unwrap_or_else(|| format!("auto-{}", self.next_id + 1));
        let others: usize = self
            .drawings
            .iter()
            .filter(|d| d.caller == owner && d.key != key)
            .map(|d| d.marks.len())
            .sum();
        let room = policy.room_for(others, planned.shapes.len());
        if room == 0 {
            return Err(format!(
                "同时在屏的图形最多 {} 个，已经满了：先 overlay.clear 清掉一些，或者等它们到点消失",
                policy.max_shapes
            ));
        }
        let truncated = planned.shapes.len() - room;
        let filled: f64 = planned.filled.iter().take(room).sum();
        let others_filled: f64 = self
            .drawings
            .iter()
            .filter(|d| d.caller == owner && d.key != key)
            .map(|d| d.filled)
            .sum();
        if filled > 0.0 && !policy.filled_area_ok(others_filled + filled) {
            return Err(format!(
                "高亮/填充/贴图同时在屏最多占屏幕的 {}%，已经有 {:.0}%、这次 {:.0}%：先 overlay.clear 清掉一些，或者用空心框（rect）",
                (policy.max_filled_area * 100.0) as u32,
                others_filled * 100.0,
                filled * 100.0
            ));
        }
        let expires_at_ms = ttl_ms.map(|ms| now.saturating_add(ms));
        let mark_expiry = expires_at_ms.unwrap_or(0);
        let marks: Vec<Mark> = planned
            .shapes
            .into_iter()
            .zip(planned.colors)
            .take(room)
            .map(|(shape, item_color)| {
                self.next_id += 1;
                Mark {
                    id: self.next_id,
                    color: item_color.unwrap_or_else(|| color.to_string()),
                    expires_at_ms: mark_expiry,
                    shape,
                }
            })
            .collect();
        let drawn = marks.len();
        self.drawings
            .retain(|d| !(d.caller == owner && d.key == key));
        self.ttl.remove(&(owner.clone(), key.clone()));
        self.drawings.push(Drawing {
            caller: owner.clone(),
            key: key.clone(),
            marks,
            filled,
            expires_at_ms,
        });
        if let Some(ms) = ttl_ms {
            self.ttl.put((owner, key.clone()), now, ms);
        }
        Ok(Drawn {
            key,
            drawn,
            truncated,
            skipped: planned.skipped,
            ttl_ms: ttl_ms.unwrap_or(0),
            persistent: ttl_ms.is_none(),
        })
    }

    /// 开关切换的「关」半边：如果 `caller` 的 `key` 当前已在屏上，立即清掉并返回清掉的图形数；否则返回 `None`。
    pub fn toggle_off(&mut self, caller: &Caller, key: &str, now: u64) -> Option<usize> {
        self.expire(now);
        let owner = canonical_caller(caller);
        let exists = self
            .drawings
            .iter()
            .any(|d| d.caller == owner && d.key == key);
        if exists {
            Some(self.clear(&owner, Some(key)))
        } else {
            None
        }
    }

    /// 清掉这个调用方自己画的：给了 `key` 只清那一组，没给全清。伙伴 / 玩家调用且带明确 `key` 时，若自己名下没有也允许清掉自动化画的同名 `key`。返回清掉了几个图形。
    pub fn clear(&mut self, caller: &Caller, key: Option<&str>) -> usize {
        let owner = canonical_caller(caller);
        let mut cleared = 0;
        let ttl = &mut self.ttl;
        self.drawings.retain(|d| {
            let hit = d.caller == owner && key.map_or(true, |k| d.key == k);
            if hit {
                cleared += d.marks.len();
                ttl.remove(&(d.caller.clone(), d.key.clone()));
            }
            !hit
        });
        if cleared == 0
            && matches!(
                owner,
                Caller::Companion { .. } | Caller::Player | Caller::Kotone
            )
        {
            if let Some(target_key) = key {
                self.drawings.retain(|d| {
                    let hit = d.key == target_key;
                    if hit {
                        cleared += d.marks.len();
                        ttl.remove(&(d.caller.clone(), d.key.clone()));
                    }
                    !hit
                });
            }
        }
        cleared
    }

    /// 列出当前在屏的覆盖层条目（伙伴/玩家可见全部，第三方与外部 Agent 仅见自己的）。
    pub fn list(&mut self, caller: &Caller, now: u64) -> Vec<DrawingSummary> {
        self.expire(now);
        let owner = canonical_caller(caller);
        let see_all = matches!(
            owner,
            Caller::Companion { .. } | Caller::Player | Caller::Kotone
        );
        self.drawings
            .iter()
            .filter(|d| see_all || d.caller == owner)
            .map(|d| {
                let mut kinds: Vec<&'static str> =
                    d.marks.iter().map(|m| placed_kind(&m.shape)).collect();
                kinds.sort_unstable();
                kinds.dedup();
                DrawingSummary {
                    key: d.key.clone(),
                    owner: d.caller.label(),
                    count: d.marks.len(),
                    persistent: d.expires_at_ms.is_none(),
                    remaining_ms: d.expires_at_ms.map(|at| at.saturating_sub(now)),
                    kinds,
                }
            })
            .collect()
    }

    /// 检查 `caller` 的某个 `key` 当前是否在屏（Luau `has_drawing(key)` 用）。
    pub fn has_key(&mut self, caller: &Caller, key: &str, now: u64) -> bool {
        self.expire(now);
        let owner = canonical_caller(caller);
        self.drawings
            .iter()
            .any(|d| d.caller == owner && d.key == key)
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

    /// 下一次到点（空或全是常驻时 None：不用排定时器）。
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

    /// 按图层拆分：`annotations`（矢量框/圆/箭头/文字/高亮）与 `media`（`Placed::Image` 贴图）。
    pub fn split_marks(&self) -> (Vec<Mark>, Vec<Mark>) {
        let mut annotations = Vec::new();
        let mut media = Vec::new();
        for mark in self.drawings.iter().flat_map(|d| d.marks.iter()) {
            if mark.is_media() {
                media.push(mark.clone());
            } else {
                annotations.push(mark.clone());
            }
        }
        (annotations, media)
    }

    /// 这个调用方同时在屏的图形数。
    pub fn count_for(&self, caller: &Caller) -> usize {
        let owner = canonical_caller(caller);
        self.drawings
            .iter()
            .filter(|d| d.caller == owner)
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

    fn plugin_caller() -> Caller {
        Caller::Plugin {
            id: "third-party".into(),
        }
    }

    fn rect_args(n: usize) -> Value {
        json!({"shapes": (0..n).map(|i| json!({"type": "rect", "x": 0.01 * i as f64, "y": 0.1, "w": 0.05, "h": 0.05})).collect::<Vec<_>>()})
    }

    fn drawn(board: &mut Board, caller: &Caller, args: &Value, now: u64) -> Result<Drawn, String> {
        let args = parse(args)?;
        let planned = plan_for(&args, &frames(None), &[], caller)?;
        let ttl =
            CallerLimits::for_caller(caller).resolve_ttl(args.requested_ttl_ms, args.persistent)?;
        board.draw_with_ttl(caller, args.key, planned, &args.color, ttl, now)
    }

    /// 参数：缺省 screen、5 秒、琥珀色；写错的说清楚（坐标出界、type 不认识、多余的参数、空的、超过一次的上限、颜色、字太长）。
    #[test]
    fn draw_arguments_are_checked() {
        let args = parse(&json!({"shapes": [
            {"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1},
            {"type": "circle", "x": 0.5, "y": 0.5, "r": 0.05},
            {"type": "arrow", "x1": 0.2, "y1": 0.2, "x2": 0.4, "y2": 0.3},
            {"type": "text", "x": 0.4, "y": 0.3, "text": "龙坑\n准备打"},
            {"type": "highlight", "x": 0.0, "y": 0.0, "w": 0.1, "h": 0.1},
            {"type": "image", "x": 0.2, "y": 0.2, "w": 0.6, "h": 0.6, "src": "https://example.com/cat.png", "fit": "contain", "caption": "猫猫护体"}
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
            json!({"shapes": [{"type": "text", "x": 0.1, "y": 0.1, "text": "长".repeat(MAX_TEXT_CHARS + 1)}]}),
            json!({"shapes": [{"type": "text", "x": 0.1, "y": 0.1, "text": "1\n2\n3\n4\n5\n6\n7"}]}),
            json!({"shapes": [{"type": "circle", "x": 0.1, "y": 0.1, "r": 0.0}]}),
            json!({"shapes": [{"type": "image", "x": 0.1, "y": 0.1, "w": 0.5, "h": 0.5, "src": "   "}]}),
            json!({"shapes": [{"type": "rect", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}], "toggle": true}),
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
            Placed::Circle { cx, cy, r, .. } => {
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
                h: 180.0 / 1.5,
                fill: None,
                opacity: None,
                stroke_width: None,
                radius: None,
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
                h: 270.0 / 1.5,
                fill: None,
                opacity: None,
                stroke_width: None,
                radius: None,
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
                y2: 720.0,
                stroke_width: None,
            }
        );
    }

    /// ADR 074 验收：第三方插件同时在屏最多 12 个图形（截断、满了拒绝）；受信任调用方（伙伴/玩家）最多 32 个；同一个 key 原地换掉。
    #[test]
    fn a_caller_keeps_at_most_twelve_shapes() {
        let mut board = Board::default();
        let plugin = plugin_caller();
        let first = drawn(&mut board, &plugin, &rect_args(8), 0).unwrap();
        assert_eq!((first.drawn, first.truncated), (8, 0));
        let second = drawn(&mut board, &plugin, &rect_args(8), 10).unwrap();
        assert_eq!(
            (second.drawn, second.truncated),
            (4, 4),
            "第三方只剩 4 个的地方：截掉 4 个"
        );
        assert_eq!(board.count_for(&plugin), 12);
        assert!(drawn(&mut board, &plugin, &rect_args(1), 20)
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
        let again = drawn(&mut board, &plugin, &keyed, 40).unwrap();
        assert_eq!(
            (again.drawn, again.truncated),
            (8, 4),
            "换掉那 8 个：再加上另一组的 4 个，正好 12"
        );
        assert_eq!(board.count_for(&plugin), 12);
        assert_eq!(board.marks().len(), 24);
    }

    /// 第三方高亮累计上限 25%；伙伴与玩家自动化放开至 100%（允许整屏护体遮罩/贴图）。
    #[test]
    fn highlights_add_up_per_caller() {
        let mut board = Board::default();
        let plugin = plugin_caller();
        let highlight = |key: &str| json!({"key": key, "shapes": [{"type": "highlight", "x": 0.0, "y": 0.0, "w": 0.4, "h": 0.4}]});
        // 第三方：一块 16%
        drawn(&mut board, &plugin, &highlight("a"), 0).unwrap();
        let err = drawn(&mut board, &plugin, &highlight("b"), 10).unwrap_err();
        assert!(err.contains("已经有 16%"), "第三方换 key 叠着画：{err}");
        drawn(&mut board, &plugin, &highlight("a"), 20).unwrap();
        assert_eq!(board.count_for(&plugin), 1, "同一个 key 原地换掉，不重复算");
        // 框不算面积
        drawn(&mut board, &plugin, &rect_args(3), 30).unwrap();
        // 伙伴可以画整屏遮罩与贴图
        let full_shield = json!({
            "key": "horror-shield",
            "persistent": true,
            "shapes": [
                {"type": "rect", "x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0, "fill": "#000000", "opacity": 0.85}
            ]
        });
        let res = drawn(&mut board, &her(), &full_shield, 40).unwrap();
        assert!(res.persistent);
        assert_eq!(res.ttl_ms, 0);
        // 清掉以后第三方又能画
        board.clear(&plugin, Some("a"));
        drawn(&mut board, &plugin, &highlight("b"), 50).unwrap();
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

    /// 新能力验收：子代理画的图主会话能查也能清；过期项在下次 draw 自动清理不占配额；toggle 与 split_marks 正常工作；斜向箭头精确避让。
    #[test]
    fn unified_companion_ownership_toggle_split_and_segment_avoid() {
        let mut board = Board::default();
        let subagent = Caller::Companion { background: true };
        let main = Caller::Companion { background: false };
        let shield = json!({
            "key": "meme-shield",
            "persistent": true,
            "shapes": [
                {"type": "image", "x": 0.15, "y": 0.1, "w": 0.7, "h": 0.8, "src": "http://kotone-media.localhost/abc", "caption": "别怕"},
                {"type": "rect", "x": 0.15, "y": 0.1, "w": 0.7, "h": 0.8}
            ]
        });
        drawn(&mut board, &subagent, &shield, 100).unwrap();
        let (ann, media) = board.split_marks();
        assert_eq!((ann.len(), media.len()), (1, 1));
        assert!(board.has_key(&main, "meme-shield", 200));
        assert_eq!(board.list(&main, 200).len(), 1);
        assert_eq!(board.toggle_off(&main, "meme-shield", 300), Some(2));
        assert!(board.is_empty());

        // 过期未定时清理的第三方图形不应阻塞下次 draw
        let plugin = plugin_caller();
        let mut short = rect_args(12);
        short["ttl_ms"] = json!(1_000);
        drawn(&mut board, &plugin, &short, 1_000).unwrap();
        assert_eq!(
            drawn(&mut board, &plugin, &rect_args(1), 2_500)
                .unwrap()
                .drawn,
            1
        );

        // 箭头从 (0.5, 0.9) 指向 (0.95, 0.5)：包围盒压到右下角小地图 (0.82..1.0, 0.72..1.0)，但线段本身不穿过它
        let minimap = Rect {
            left: 1574,
            top: 778,
            right: 1920,
            bottom: 1080,
        };
        let arrow = parse(
            &json!({"shapes": [{"type": "arrow", "x1": 0.5, "y1": 0.9, "x2": 0.95, "y2": 0.5}]}),
        )
        .unwrap();
        assert_eq!(plan(&arrow, &frames(None), &[minimap]).unwrap().skipped, 0);
    }
}
