//! 覆盖层（ADR 074，地基·输出）：屏幕上盖在游戏上面的视觉输出的纯逻辑。桌面那一半（窗口、显示器、显隐）在
//! `apps/desktop/src-tauri/src/foundation/overlay/`。
//!
//! 和听觉通道只有一个说话队列（ADR 061）对称：弹幕、悬浮窗、以后的屏幕标注共用同一套东西——
//!
//! - [`model`]：图层（穿透层上的 `danmaku` / `annotations` / 预留的 `media`，[`model::Layers`] 判断穿透层该不该显示）、
//!   两种坐标空间（`screen` / `game`）、避让区和它的设置（`output.overlay.*`，[`model::OverlayConfig`]）；
//! - [`layout`]：摆位（贴角、让开挡着的几块，原来 `foundation/screen_corner.rs` 的那一段）、避让区换算成屏幕上的一块、
//!   弹幕那条道让开避让区；
//! - [`limits`]：TTL、每个调用方同时在屏的图形数、填充面积、频率上限（屏幕标注用）；
//! - [`draw`]：屏幕标注（ADR 074 第 2 期，`overlay.draw` / `overlay.clear`）：参数、换算（`screen` / `game` 坐标）、避让区、
//!   画板（每个调用方画了什么、TTL、上限，“停下”一次全清）。
//!
//! `overlay.media`（覆盖层播视频 / 画中画）只留协议槽位（[`model::Layer::Media`]、名字 [`MEDIA`]），0.2.0 不实现
//! （玩家 2026-11-30 定）：目录里不登记，谁都调不到。
//!
//! 这里不碰窗口、不读系统：显示器、游戏窗口的位置由桌面那一半量好传进来，便于测试。

pub mod draw;
pub mod layout;
pub mod limits;
pub mod model;

/// 预留的 `overlay.media`（不实现、不登记）。
pub const MEDIA: &str = "overlay.media";

pub use model::{AvoidZone, Layer, Layers, OverlayConfig, Space};
