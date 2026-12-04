//! 悬浮窗摆在哪（纯计算，物理像素；ADR 043 D6）。
//!
//! - **没拖过**：贴着设置里的角（`output.bubble.corner` + `offsetY`），让开避让区（覆盖层，ADR 074：
//!   `kotone_core::overlay::layout::stack`）。
//! - **拖过**：照记下的位置（`output.bubble.position`，[`FloatingPosition`]）：窗口的哪个角贴在工作区里的哪一点，
//!   按工作区的比例记，所以换一块屏幕、换分辨率照样用（[`remember`] / [`at`]）。拖到哪里就在哪里，不让避让区（玩家自己放的）。
//!
//! 两种都照 [mini-yifan/dsh-orb-cordis](https://github.com/mini-yifan/dsh-orb-cordis)（MIT，`packages/helper/src/geometry.ts`
//! 的 `FloatingPlacement`）：窗口变大变小（气泡 ↔ 小窗、卡片变高）时贴着的那个角不动，从它往屏幕里长
//! （`expandDirection` / `ballOriginFromWindow`）；松手时整个拉回工作区里（`clampedBallOrigin`）。它“松手贴边收成细条”
//! 和“悬停展开”不照搬：后者在游戏里会抢焦点（2026-11-22 调研第四节）。

use kotone_core::output::settings::{BubbleConfig, BubbleCorner, FloatingPosition};

use kotone_core::overlay::layout::{self, Corner, Rect};

/// 设置里的角 → 摆位用的角。
pub fn corner_of(corner: BubbleCorner) -> Corner {
    match corner {
        BubbleCorner::BottomRight => Corner::BottomRight,
        BubbleCorner::BottomLeft => Corner::BottomLeft,
        BubbleCorner::TopRight => Corner::TopRight,
        BubbleCorner::TopLeft => Corner::TopLeft,
    }
}

fn width(r: &Rect) -> i64 {
    (r.right - r.left).max(1) as i64
}

fn height(r: &Rect) -> i64 {
    (r.bottom - r.top).max(1) as i64
}

/// 窗口摆在哪（`size` 大，物理像素）：拖过（`position`）就照记下的位置（[`at`]），不让避让区——玩家自己放的；没拖过贴着
/// 工作区 `area` 的 `corner`（离边 `margin`），让开避让区 `avoid`（[`layout::stack`]）。
pub fn position(
    position: Option<FloatingPosition>,
    area: Rect,
    size: (i32, i32),
    corner: BubbleCorner,
    margin: (i32, i32),
    gap: i32,
    avoid: &[Rect],
) -> Rect {
    match position {
        Some(position) => at(position, area, size),
        None => layout::stack(area, corner_of(corner), size, margin, gap, avoid),
    }
}

/// 拖完松手：窗口 `rect` 的中心在工作区 `area` 的哪一块，就贴着哪个角（以后从这个角往屏幕里长）；记下这个角在工作区里的
/// 位置（万分之一，四舍五入）。
pub fn remember(rect: Rect, area: Rect) -> FloatingPosition {
    let right = rect.left + rect.right > area.left + area.right;
    let bottom = rect.top + rect.bottom > area.top + area.bottom;
    let corner = match (right, bottom) {
        (true, true) => BubbleCorner::BottomRight,
        (false, true) => BubbleCorner::BottomLeft,
        (true, false) => BubbleCorner::TopRight,
        (false, false) => BubbleCorner::TopLeft,
    };
    let x = if right { rect.right } else { rect.left };
    let y = if bottom { rect.bottom } else { rect.top };
    let scale = FloatingPosition::SCALE as i64;
    let part = |at: i32, start: i32, size: i64| -> u32 {
        let offset = (at - start) as i64;
        ((offset * scale + size / 2) / size).clamp(0, scale) as u32
    };
    FloatingPosition {
        corner,
        x: part(x, area.left, width(&area)),
        y: part(y, area.top, height(&area)),
    }
}

/// 照记下的位置摆一个 `size` 大的窗口：`position.corner` 那个角贴在记下的那一点，往另外三边长；出了工作区就整个拉回来
/// （屏幕比窗口还小时贴着左上）。
pub fn at(position: FloatingPosition, area: Rect, size: (i32, i32)) -> Rect {
    let scale = FloatingPosition::SCALE as i64;
    let x = position.x.min(FloatingPosition::SCALE) as i64;
    let y = position.y.min(FloatingPosition::SCALE) as i64;
    let ax = area.left + ((x * width(&area) + scale / 2) / scale) as i32;
    let ay = area.top + ((y * height(&area) + scale / 2) / scale) as i32;
    let corner = corner_of(position.corner);
    let right = matches!(corner, Corner::TopRight | Corner::BottomRight);
    let bottom = matches!(corner, Corner::BottomLeft | Corner::BottomRight);
    let left = if right { ax - size.0 } else { ax };
    let top = if bottom { ay - size.1 } else { ay };
    let left = left.clamp(area.left, (area.right - size.0).max(area.left));
    let top = top.clamp(area.top, (area.bottom - size.1).max(area.top));
    Rect::at(left, top, size)
}

/// 窗口里挡鼠标的那几块（物理像素，相对窗口左上角）：界面报的几块（头像、气泡 / 聊天小窗，逻辑像素、相对整块内容的左上角，
/// 已经带上了阴影那一圈）按缩放换成物理像素，裁到窗口 `size` 里，空的不要。窗口就是整块内容那么大，所以“相对内容”就是
/// “相对窗口”。别的地方（聊天小窗旁边、头像上面那一条）是透明的，窗口只留这几块（`SetWindowRgn`），点得到下面的游戏。
/// 没报（旧界面、界面还没量）或者一块都没有 → `None`：整个窗口都挡（原来的样子）。
pub fn hit_rects(boxes: &[[f64; 4]], scale: f64, size: (i32, i32)) -> Option<Vec<Rect>> {
    let px = |logical: f64| (logical * scale).round() as i32;
    let rects: Vec<Rect> = boxes
        .iter()
        .filter(|b| b.iter().all(|v| v.is_finite()))
        .map(|&[x, y, w, h]| Rect {
            left: px(x).clamp(0, size.0),
            top: px(y).clamp(0, size.1),
            right: px(x + w).clamp(0, size.0),
            bottom: px(y + h).clamp(0, size.1),
        })
        .filter(|r| r.right > r.left && r.bottom > r.top)
        .collect();
    (!rects.is_empty()).then_some(rects)
}

/// 页面四周留给阴影的一圈（逻辑像素，`Floating.svelte` 的 `.root` padding；挡鼠标的几块也各往外多留这么多，`HIT_PAD`）。
const PAGE_PAD: f64 = 8.0;
/// 头像那一列（逻辑像素）：头像 56，加上上边两个角里小窗和头像之间的 8（下边两个角小窗压着头像，更窄）。
const AVATAR_SPAN: f64 = 64.0;
/// 小窗最窄、最矮也给这么多（逻辑像素）：屏幕小得离谱时也画得出标题、一截列表和输入框。
const MINI_FLOOR: (f64, f64) = (240.0, 160.0);

/// 聊天小窗的大小（逻辑像素）：（宽，最高）。照设置（`output.bubble.miniWidth`、`miniMaxHeightPercent`，2026-11-28 玩家：
/// “大小交给用户调整”），再夹到这块屏的工作区 `area`（逻辑宽、高）放得下：小窗连同头像、页面四周的阴影那一圈、离边的
/// `margin`（没拖过时还有 `offsetY`）不超出工作区。最高给的是小窗自己（标题、列表、输入框）的高，页面再加上下各 8。
pub fn mini_size(area: (f64, f64), config: &BubbleConfig, margin: f64) -> (u32, u32) {
    let offset = if config.position.is_some() {
        0.0
    } else {
        config.offset_y as f64
    };
    let room_width = area.0 - 2.0 * (margin + PAGE_PAD) - AVATAR_SPAN;
    let room_height = area.1 - 2.0 * (margin + PAGE_PAD) - offset;
    let width = (config.mini_width as f64).min(room_width).max(MINI_FLOOR.0);
    let height = (area.1 * config.mini_max_height_percent as f64 / 100.0)
        .min(room_height)
        .max(MINI_FLOOR.1);
    (width.floor() as u32, height.floor() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-25 真机那块屏：3840 × 2160、任务栏 72 高（物理像素）。
    const BIG: Rect = Rect {
        left: 0,
        top: 0,
        right: 3840,
        bottom: 2088,
    };
    /// 右边的第二块屏：1920 × 1080、任务栏 48 高，左边接着第一块。
    const SECOND: Rect = Rect {
        left: 3840,
        top: 0,
        right: 5760,
        bottom: 1032,
    };

    fn near(a: i32, b: i32) -> bool {
        (a - b).abs() <= 1
    }

    /// 拖到哪里，下次就从哪里出现：同一块屏上记下再摆回来，四个方向都落在原处（差不到 1 个像素）。
    #[test]
    fn a_dragged_window_comes_back_where_it_was_left() {
        let size = (560, 150);
        for (left, top, corner) in [
            (3000, 1500, BubbleCorner::BottomRight),
            (200, 1700, BubbleCorner::BottomLeft),
            (3100, 120, BubbleCorner::TopRight),
            (40, 30, BubbleCorner::TopLeft),
        ] {
            let rect = Rect::at(left, top, size);
            let p = remember(rect, BIG);
            assert_eq!(p.corner, corner, "{rect:?}");
            let back = at(p, BIG, size);
            assert!(
                near(back.left, rect.left) && near(back.top, rect.top),
                "{rect:?} → {p:?} → {back:?}"
            );
        }
    }

    /// 气泡变成小窗（更高、更宽）：贴着的那个角不动，从它往屏幕里长。
    #[test]
    fn growing_keeps_the_anchored_corner_still() {
        let bubble = Rect::at(2900, 1400, (540, 140));
        let p = remember(bubble, BIG);
        assert_eq!(p.corner, BubbleCorner::BottomRight);
        let mini = at(p, BIG, (600, 700));
        assert!(near(mini.right, bubble.right) && near(mini.bottom, bubble.bottom));
        assert!(mini.top < bubble.top && mini.left < bubble.left);
        // 左上角贴着的：往右下长
        let top_left = Rect::at(100, 90, (540, 140));
        let p = remember(top_left, BIG);
        let mini = at(p, BIG, (600, 700));
        assert!(near(mini.left, top_left.left) && near(mini.top, top_left.top));
    }

    /// 换一块屏（大小、位置都不一样）：落在那块屏工作区里同样比例的地方，贴着同一个角；窗口大小照那块屏的缩放给。
    #[test]
    fn the_remembered_place_carries_over_to_another_monitor() {
        // 在大屏上拖到右下、离右边 10%、离下边 20% 的地方
        let rect = Rect::at(3456 - 540, 1670 - 140, (540, 140));
        let p = remember(rect, BIG);
        assert_eq!(p.corner, BubbleCorner::BottomRight);
        assert_eq!((p.x, p.y), (9000, 7998));
        // 游戏在第二块屏（缩放 100%：窗口 360 × 93）
        let size = (360, 93);
        let there = at(p, SECOND, size);
        assert_eq!(there.right, 3840 + 1728, "离右边 10%");
        assert!(near(there.bottom, 825), "离下边 20%：{there:?}");
        assert_eq!((there.right - there.left, there.bottom - there.top), size);
    }

    /// 出了工作区就拉回来：窗口比记下时大、记下的点在边上、屏幕比窗口还小。
    #[test]
    fn never_leaves_the_work_area() {
        let p = FloatingPosition {
            corner: BubbleCorner::TopRight,
            x: 10_000,
            y: 9_900,
        };
        let r = at(p, BIG, (800, 900));
        assert_eq!(r.right, BIG.right);
        assert_eq!(r.bottom, BIG.bottom, "往下长出了工作区：拉回来");
        let tiny = Rect {
            left: 0,
            top: 0,
            right: 300,
            bottom: 200,
        };
        let r = at(p, tiny, (800, 900));
        assert_eq!((r.left, r.top), (0, 0));
        // 设置里写坏了的值（大过万分之一万）按边上算
        let wild = FloatingPosition {
            corner: BubbleCorner::BottomLeft,
            x: 60_000,
            y: 60_000,
        };
        let r = at(wild, SECOND, (360, 93));
        assert_eq!((r.right, r.bottom), (SECOND.right, SECOND.bottom));
    }

    /// 没拖过：贴着设置里的角、让开避让区（右下角的小地图）；拖过：照玩家放的位置，避让区再挡也不挪（ADR 074 第 1 期审查）。
    #[test]
    fn a_dragged_window_ignores_the_avoid_zones() {
        let size = (540, 140);
        let minimap = Rect {
            left: 3149,
            top: 1503,
            right: 3840,
            bottom: 2088,
        };
        let corner = position(
            None,
            BIG,
            size,
            BubbleCorner::BottomRight,
            (24, 24),
            18,
            &[],
        );
        assert_eq!(
            (corner.right, corner.bottom),
            (BIG.right - 24, BIG.bottom - 24)
        );
        let stepped = position(
            None,
            BIG,
            size,
            BubbleCorner::BottomRight,
            (24, 24),
            18,
            &[minimap],
        );
        assert_eq!(stepped.bottom, minimap.top - 18, "让到小地图上面");
        assert_eq!(stepped.right, corner.right);
        let dragged = remember(Rect::at(3200, 1800, size), BIG);
        let placed = position(
            Some(dragged),
            BIG,
            size,
            BubbleCorner::BottomRight,
            (24, 24),
            18,
            &[minimap],
        );
        assert_eq!(placed, at(dragged, BIG, size), "拖过：照记下的位置");
        assert!(
            placed.left < minimap.right
                && minimap.left < placed.right
                && placed.top < minimap.bottom
                && minimap.top < placed.bottom,
            "就算压着小地图也不挪"
        );
    }

    /// 英雄联盟插件清单声明的小地图（ADR 074，第 4 步 8d-3）：宿主交给覆盖层的默认避让区（`plugins::host::avoid_zones` 合的
    /// 就是这一份）里有它——只给 lol、按游戏窗口算；英雄联盟在前台时贴右下角的悬浮窗让到它上面，别的游戏在前台时不算它。
    #[test]
    fn the_lol_minimap_from_the_manifest_moves_the_floating_window() {
        use kotone_core::overlay::model::{OverlayConfig, Space};
        let defaults = crate::automation::bundled::tests::builtin_host().avoid_zones();
        let (game, zone) = defaults
            .iter()
            .find(|(_, z)| z.id == "lol.minimap")
            .expect("英雄联盟清单里的小地图");
        assert_eq!(game.as_deref(), Some("lol"));
        assert_eq!(zone.space, Space::Game);
        assert_eq!(zone.rect, [0.82, 0.72, 1.0, 1.0]);
        assert_eq!(zone.label, "小地图");

        // 玩家没设避让区；英雄联盟无边框全屏占满 3840 × 2160 那块屏
        let config = OverlayConfig::default();
        let screen = Rect {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 2160,
        };
        let size = (540, 140);
        let place = |avoid: &[Rect]| {
            position(
                None,
                BIG,
                size,
                BubbleCorner::BottomRight,
                (24, 24),
                18,
                avoid,
            )
        };
        let rects = layout::avoid_rects(
            &config.zones_with_defaults(Some("lol"), &defaults),
            screen,
            Some(screen),
        );
        assert_eq!(rects.len(), 1, "{rects:?}");
        let minimap = rects[0];
        assert_eq!((minimap.right, minimap.bottom), (3840, 2160));
        assert!(
            near(minimap.left, 3149) && near(minimap.top, 1555),
            "{minimap:?}"
        );
        let stepped = place(&rects);
        assert_eq!(stepped.bottom, minimap.top - 18, "让到小地图上面");
        assert_eq!(stepped.right, BIG.right - 24);
        assert!(
            !(stepped.left < minimap.right
                && minimap.left < stepped.right
                && stepped.top < minimap.bottom
                && minimap.top < stepped.bottom)
        );

        // CS2 在前台：英雄联盟的小地图不算，照旧贴角
        let cs2 = layout::avoid_rects(
            &config.zones_with_defaults(Some("cs2"), &defaults),
            screen,
            Some(screen),
        );
        assert!(cs2.is_empty(), "{cs2:?}");
        assert_eq!(place(&cs2), place(&[]));
        assert_eq!(place(&[]).bottom, BIG.bottom - 24);
    }

    /// 挡鼠标的几块：聊天小窗（高）+ 右下角的头像，150% 缩放；头像上面那一条不在里面（点得到下面的游戏）；出了窗口的裁掉，
    /// 空的、坏的不要；一块都没有就是整个窗口。
    #[test]
    fn only_the_avatar_and_the_box_beside_it_take_the_mouse() {
        // 整块 448 × 420（逻辑）：小窗 [0, 0, 376, 420]，头像 [368, 340, 80, 80]（都带着阴影那 8 px）
        let size = (672, 630);
        let rects = hit_rects(
            &[[0.0, 0.0, 376.0, 420.0], [368.0, 340.0, 80.0, 80.0]],
            1.5,
            size,
        )
        .unwrap();
        assert_eq!(
            rects,
            [Rect::at(0, 0, (564, 630)), Rect::at(552, 510, (120, 120))]
        );
        let strip = (600, 200);
        assert!(
            !rects.iter().any(|r| r.left <= strip.0
                && strip.0 < r.right
                && r.top <= strip.1
                && strip.1 < r.bottom),
            "头像上面那一条不挡"
        );
        // 出了窗口的裁掉；宽或高是 0 的、不是数的不要
        let rects = hit_rects(
            &[
                [-8.0, -8.0, 500.0, 40.0],
                [10.0, 10.0, 0.0, 30.0],
                [f64::NAN, 0.0, 1.0, 1.0],
            ],
            1.0,
            (448, 420),
        )
        .unwrap();
        assert_eq!(rects, [Rect::at(0, 0, (448, 32))]);
        assert_eq!(hit_rects(&[], 1.0, size), None);
        assert_eq!(hit_rects(&[[0.0, 0.0, 0.0, 0.0]], 1.0, size), None);
    }

    /// 小窗大小：缺省就是原来的样子（宽 360、最高工作区的 75%）；设得再大，连同头像、阴影、离边的距离也不超出工作区。
    #[test]
    fn mini_size_follows_settings_but_stays_inside_the_work_area() {
        let config = BubbleConfig::default();
        // 1080p、任务栏 48：最高 1032 × 75% = 774，加上下 8 和离边 16 也放得下
        assert_eq!(mini_size((1920.0, 1032.0), &config, 16.0), (360, 774));
        // 4K 150%：逻辑 2560 × 1392
        assert_eq!(mini_size((2560.0, 1392.0), &config, 16.0), (360, 1044));
        // 设到 95%、离边挪开 360（让开小地图）的小笔记本（1366 × 728）：夹到 728 - 2 × 24 - 360 = 320
        let tall = BubbleConfig {
            mini_max_height_percent: 95,
            offset_y: 360,
            ..BubbleConfig::default()
        };
        assert_eq!(mini_size((1366.0, 728.0), &tall, 16.0), (360, 320));
        // 拖过了：不再算 offsetY，728 × 95% = 691 比 728 - 48 = 680 高，夹到 680
        let dragged = BubbleConfig {
            position: Some(FloatingPosition {
                corner: BubbleCorner::BottomRight,
                x: 5_000,
                y: 5_000,
            }),
            ..tall
        };
        assert_eq!(mini_size((1366.0, 728.0), &dragged, 16.0), (360, 680));
        // 很宽的小窗放不下：600 - 48 - 64 = 488
        let wide = BubbleConfig {
            mini_width: 640,
            ..BubbleConfig::default()
        };
        assert_eq!(mini_size((600.0, 800.0), &wide, 16.0), (488, 600));
        // 屏幕小得离谱也给一个能画的大小
        assert_eq!(mini_size((200.0, 150.0), &tall, 16.0), (240, 160));
    }
}
