//! 看屏幕的结果（ADR 060，`screen.*`）：窗口里的一块、一块的像素、识别出的一行字。坐标都是游戏窗口客户区的比例（0–1）。
//! 地基的电脑操作产出它们，自动化的脚本引擎（Lua 的 `find_color`、`ocr`……）直接用这几个类型。

/// 窗口客户区内的区域（0..=1 的比例）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 一块区域的像素（RGBA，逐行）。`origin` 是这块像素在窗口里实际覆盖的区域
/// （截图按像素取整，可能比请求的区域略大），用于把像素坐标换回窗口比例。
#[derive(Debug, Clone, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub origin: Region,
}

/// 一行识别结果；`rect` 是它在窗口里的位置（窗口比例），识别模型不给位置时为 None。
#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    pub text: String,
    pub rect: Option<Region>,
}
