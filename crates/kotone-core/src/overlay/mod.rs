//! 覆盖层（ADR 074，地基·输出）：屏幕上盖在游戏上面的视觉输出的纯逻辑。桌面那一半（窗口、显示器、显隐）在
//! `apps/desktop/src-tauri/src/foundation/overlay/`。
//!
//! 和听觉通道只有一个说话队列（ADR 061）对称：弹幕、悬浮窗、以后的屏幕标注共用同一套东西——
//!
//! - [`model`]：图层（穿透层上的 `danmaku` / `annotations` / 预留的 `media`，[`model::Layers`] 判断穿透层该不该显示）、
//!   两种坐标空间（`screen` / `game`）、避让区和它的设置（`output.overlay.*`，[`model::OverlayConfig`]）；
//! - [`layout`]：摆位（贴角、让开挡着的几块，原来 `foundation/screen_corner.rs` 的那一段）、避让区换算成屏幕上的一块、
//!   弹幕那条道让开避让区；
//! - [`limits`]：TTL、每个调用方同时在屏的图形数、填充面积、频率上限（屏幕标注 `overlay.draw` 用，ADR 074 第 2 期接上）。
//!
//! 这里不碰窗口、不读系统：显示器、游戏窗口的位置由桌面那一半量好传进来，便于测试。

pub mod layout;
pub mod limits;
pub mod model;

pub use model::{AvoidZone, Layer, Layers, OverlayConfig, Space};
