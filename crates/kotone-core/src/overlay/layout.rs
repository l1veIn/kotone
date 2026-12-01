//! 覆盖层的摆位（ADR 074，纯计算，物理像素）：贴角、让开挡着的几块（原来 `foundation/screen_corner.rs` 里的
//! [`stack`] / [`clear`]，那时挡着的是语音输入的输入条；输入条删掉以后（ADR 056）挡着的是避让区）、避让区换算成屏幕上的
//! 一块（[`resolve`]）、弹幕那条道让开避让区（[`lane_top`]）。
//!
//! - **怎么让**（[`stack`]、[`clear`]）：先贴着角放；和挡着的哪一块叠上了（隔不到 `gap` 也算），就跳到它外面（底下的角往上跳，
//!   上面的角往下跳），再看，直到谁都不叠。不在同一列的不碍事；屏幕太小放不下时停在工作区另一头（还叠着，但不出屏幕）。
//!   照 Steam 覆盖层：游戏自己的界面占着那个角时，通知离开角落让出来（`ISteamUtils::SetOverlayNotificationInset`，
//!   <https://partner.steamgames.com/doc/api/ISteamUtils>）——来来去去的东西让着常驻在那儿的东西。
//! - **没有避让区时**和以前一模一样：悬浮窗贴着角，弹幕在设置的高度。

use super::model::{AvoidZone, Space};

/// 同一列里两块之间至少隔多少（逻辑像素）。
pub const GAP: f64 = 12.0;

/// 屏幕上的一块（物理像素；右、下不含）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn at(left: i32, top: i32, (width, height): (i32, i32)) -> Self {
        Self {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    fn grown(&self, by: i32) -> Self {
        Self {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }

    pub fn overlaps(&self, other: &Rect) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    fn moved_to(&self, top: i32) -> Self {
        Self {
            top,
            bottom: top + self.height(),
            ..*self
        }
    }
}

/// 窗口贴着哪个角。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub fn right(self) -> bool {
        matches!(self, Corner::TopRight | Corner::BottomRight)
    }

    pub fn bottom(self) -> bool {
        matches!(self, Corner::BottomLeft | Corner::BottomRight)
    }
}

/// 摆一个 `size` 大的窗口：贴着工作区 `area` 的 `corner`（离左右边 `margin.0`、离上下边 `margin.1`），
/// 再让开 `avoid`（挡着的几块：避让区，见 [`clear`]）。
pub fn stack(
    area: Rect,
    corner: Corner,
    size: (i32, i32),
    margin: (i32, i32),
    gap: i32,
    avoid: &[Rect],
) -> Rect {
    let left = if corner.right() {
        area.right - size.0 - margin.0
    } else {
        area.left + margin.0
    };
    let top = if corner.bottom() {
        area.bottom - size.1 - margin.1
    } else {
        area.top + margin.1
    };
    clear(Rect::at(left, top, size), corner.bottom(), area, gap, avoid)
}

/// 让开：`rect` 和 `avoid` 里的哪块叠上了（隔不到 `gap` 也算），就跳到它外面（`upward`：跳到它上面，
/// 否则跳到它下面），直到谁都不叠；跳到工作区另一头还放不下就停在那头。谁都不叠时原样返回。
pub fn clear(rect: Rect, upward: bool, area: Rect, gap: i32, avoid: &[Rect]) -> Rect {
    let taken: Vec<Rect> = avoid.iter().map(|r| r.grown(gap)).collect();
    let mut rect = rect;
    // 每跳一次都整个越过一块、不往回跳，所以最多跳 avoid.len() 次
    for _ in 0..taken.len() {
        let Some(hit) = taken.iter().find(|t| t.overlaps(&rect)) else {
            break;
        };
        rect = rect.moved_to(if upward {
            hit.top - rect.height()
        } else {
            hit.bottom
        });
    }
    let lowest = (area.bottom - rect.height()).max(area.top);
    rect.moved_to(rect.top.clamp(area.top, lowest))
}

/// 一块避让区在屏幕上的位置（物理像素）：`screen` 空间按显示器 `screen` 换算，`game` 空间按前台游戏窗口的取景区域 `game`
/// 换算（没有前台游戏时 None：这块现在不用避开）。
pub fn resolve(zone: &AvoidZone, screen: Rect, game: Option<Rect>) -> Option<Rect> {
    let frame = match zone.space {
        Space::Screen => screen,
        Space::Game => game?,
    };
    let x = |v: f64| frame.left + (v.clamp(0.0, 1.0) * frame.width() as f64).round() as i32;
    let y = |v: f64| frame.top + (v.clamp(0.0, 1.0) * frame.height() as f64).round() as i32;
    let [left, top, right, bottom] = zone.rect;
    let rect = Rect {
        left: x(left),
        top: y(top),
        right: x(right),
        bottom: y(bottom),
    };
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

/// 现在要避开的几块（物理像素）：[`resolve`] 每一块，用不上的（`game` 空间但没有前台游戏）不算。
pub fn avoid_rects(zones: &[&AvoidZone], screen: Rect, game: Option<Rect>) -> Vec<Rect> {
    zones
        .iter()
        .filter_map(|zone| resolve(zone, screen, game))
        .collect()
}

/// 弹幕那条道（和显示器 `screen` 一样宽、上边在 `top`、高 `height`，物理像素）让开避让区：和哪块叠上了（隔不到 `gap`
/// 也算）就挪到它下面，直到谁都不叠；放不下时停在屏幕里。谁都不叠（包括没有避让区）时原样返回 `top`。
pub fn lane_top(screen: Rect, top: i32, height: i32, gap: i32, avoid: &[Rect]) -> i32 {
    let lane = Rect {
        left: screen.left,
        top,
        right: screen.right,
        bottom: top + height.max(1),
    };
    if !avoid.iter().any(|a| a.grown(gap).overlaps(&lane)) {
        return top;
    }
    clear(lane, false, screen, gap, avoid).top
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-25 真机那块屏：3840 × 2160、缩放 150%、任务栏 72 高（`message_popup_real.py` 打出来的窗口位置）。
    const AREA: Rect = Rect {
        left: 0,
        top: 0,
        right: 3840,
        bottom: 2088,
    };
    const S: f64 = 1.5;

    fn px(logical: f64) -> i32 {
        (logical * S).round() as i32
    }

    /// 角上挡着的一块（原来是选了“右下角”预设的输入条：离边 24；现在是避让区）。
    fn obstacle_bottom_right(size: (f64, f64)) -> Rect {
        let (w, h) = (px(size.0), px(size.1));
        Rect::at(
            AREA.right - w - px(24.0),
            AREA.bottom - h - px(24.0),
            (w, h),
        )
    }
    const CAPSULE: (f64, f64) = (520.0, 64.0);
    const CARD: (f64, f64) = (480.0, 120.0);

    /// 悬浮窗（`foundation/overlay/floating/mod.rs`：离边 16，再加玩家设的上下偏移）；气泡一行 360 × 96、小窗 400 × 520。
    fn floating(corner: Corner, size: (f64, f64), offset: f64, avoid: &[Rect]) -> Rect {
        stack(
            AREA,
            corner,
            (px(size.0), px(size.1)),
            (px(16.0), px(16.0 + offset)),
            px(GAP),
            avoid,
        )
    }
    const BUBBLE: (f64, f64) = (360.0, 96.0);
    const MINI: (f64, f64) = (400.0, 520.0);

    fn apart(a: &Rect, b: &Rect) {
        assert!(!a.overlaps(b), "{a:?} 和 {b:?} 叠上了");
    }

    /// 以前 `screen_corner.rs` 的 `the_bottom_right_corner_is_one_column`（挡着的从输入条换成避让区）：角上有挡着的一块时
    /// 悬浮窗（气泡或小窗）在它上面，左右还贴着角；没有挡着的就贴着角。
    #[test]
    fn the_bottom_right_corner_is_one_column() {
        for block in [CAPSULE, CARD] {
            let block = obstacle_bottom_right(block);
            for size in [BUBBLE, MINI] {
                let f = floating(Corner::BottomRight, size, 0.0, &[block]);
                apart(&f, &block);
                assert_eq!(
                    f.bottom,
                    block.top - px(GAP),
                    "悬浮窗在挡着的那块上面：{f:?} {block:?}"
                );
                assert_eq!(f.right, AREA.right - px(16.0), "左右还贴着角");
            }
        }
        let alone = floating(Corner::BottomRight, BUBBLE, 0.0, &[]);
        assert_eq!(
            (alone.right, alone.bottom),
            (AREA.right - px(16.0), AREA.bottom - px(16.0))
        );
    }

    /// 不在同一列的不碍事：底部正中的一块、屏幕中间的一块；悬浮窗在左下角时右下角的那块也不碍事。
    #[test]
    fn windows_elsewhere_do_not_push() {
        let alone = floating(Corner::BottomRight, BUBBLE, 0.0, &[]);
        let (w, h) = (px(CAPSULE.0), px(CAPSULE.1));
        let bottom_middle = Rect::at((AREA.right - w) / 2, AREA.bottom - h - px(48.0), (w, h));
        let middle = Rect::at(1600, 900, (w, h));
        assert_eq!(
            floating(Corner::BottomRight, BUBBLE, 0.0, &[bottom_middle, middle]),
            alone
        );
        let block = obstacle_bottom_right(CAPSULE);
        let left = floating(Corner::BottomLeft, BUBBLE, 0.0, &[]);
        assert_eq!(floating(Corner::BottomLeft, BUBBLE, 0.0, &[block]), left);
        // 贴着角的一块（离边 10）照样让开
        let at_corner = Rect::at(AREA.right - w - 10, AREA.bottom - h - 10, (w, h));
        apart(
            &floating(Corner::BottomRight, BUBBLE, 0.0, &[at_corner]),
            &at_corner,
        );
    }

    /// 上面的角往下排：右上角有挡着的一块时，悬浮窗在它下面。玩家设的偏移照旧算。
    #[test]
    fn top_corners_stack_downward_and_offsets_still_count() {
        let (w, h) = (px(CARD.0), px(CARD.1));
        let top_right = Rect::at(AREA.right - w - px(24.0), AREA.top + px(24.0), (w, h));
        let f = floating(Corner::TopRight, BUBBLE, 0.0, &[top_right]);
        apart(&f, &top_right);
        assert_eq!(f.top, top_right.bottom + px(GAP));
        // 偏移够大、本来就不叠：不挪
        let far = floating(Corner::TopRight, BUBBLE, 200.0, &[top_right]);
        assert_eq!(far.top, AREA.top + px(216.0));
    }

    /// 叠上了就挪出去（`clear`）；已经在外面的不动。
    #[test]
    fn an_overlapping_window_is_pushed_out() {
        let at_corner = floating(Corner::BottomRight, BUBBLE, 0.0, &[]);
        let block = obstacle_bottom_right(CAPSULE);
        let moved = clear(at_corner, true, AREA, px(GAP), &[block]);
        apart(&moved, &block);
        assert_eq!(moved.bottom, block.top - px(GAP));
        assert_eq!((moved.left, moved.right), (at_corner.left, at_corner.right));
        // 已经在外面的不动
        assert_eq!(clear(moved, true, AREA, px(GAP), &[block]), moved);
        assert_eq!(clear(moved, true, AREA, px(GAP), &[]), moved);
    }

    /// 屏幕放不下时停在工作区里（叠着也不出屏幕）。
    #[test]
    fn never_leaves_the_work_area() {
        let small = Rect {
            left: 0,
            top: 0,
            right: 800,
            bottom: 300,
        };
        let tall = Rect::at(400, 40, (380, 250));
        let r = stack(
            small,
            Corner::BottomRight,
            (300, 120),
            (12, 12),
            12,
            &[tall],
        );
        assert_eq!(r.top, small.top);
        assert!(r.bottom <= small.bottom);
    }

    fn zone(space: Space, rect: [f64; 4]) -> AvoidZone {
        AvoidZone {
            id: "minimap".into(),
            space,
            rect,
            label: "小地图".into(),
        }
    }

    /// 1920 × 1080 的屏，任务栏 48 高（无边框全屏的游戏盖住整块屏，任务栏那条在工作区外）。
    const SCREEN: Rect = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    const WORK: Rect = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1032,
    };

    /// ADR 074“怎么验收”第一条：悬浮窗和右下角小地图避让区重叠时自动挪开。英雄联盟无边框全屏（游戏取景区域 = 整块屏），
    /// 小地图 `{space: game, rect: [0.82, 0.72, 1.0, 1.0]}`：贴右下角的气泡、小窗都挪到小地图上面，左右还贴着角；
    /// 同一块写成 `screen` 空间也一样。游戏是窗口化的（取景区域小一些）时按游戏窗口换算。
    #[test]
    fn the_floating_window_steps_out_of_the_minimap() {
        let minimap = zone(Space::Game, [0.82, 0.72, 1.0, 1.0]);
        let place = |size: (i32, i32), avoid: &[Rect]| {
            stack(WORK, Corner::BottomRight, size, (16, 16), 12, avoid)
        };
        let game = Some(SCREEN);
        let avoid = avoid_rects(&[&minimap], SCREEN, game);
        assert_eq!(
            avoid,
            [Rect {
                left: 1574,
                top: 778,
                right: 1920,
                bottom: 1080
            }]
        );
        for size in [(376, 112), (448, 540)] {
            let before = place(size, &[]);
            assert!(before.overlaps(&avoid[0]), "没有避让区时挡着小地图");
            let after = place(size, &avoid);
            apart(&after, &avoid[0]);
            assert_eq!(after.bottom, avoid[0].top - 12, "挪到小地图上面");
            assert_eq!(after.right, before.right, "左右还贴着角");
        }
        let as_screen = zone(Space::Screen, minimap.rect);
        assert_eq!(avoid_rects(&[&as_screen], SCREEN, None), avoid);
        // 窗口化的游戏（1280 × 720，左上角在 (320, 180)）：小地图在游戏窗口的右下角
        let windowed = Rect::at(320, 180, (1280, 720));
        assert_eq!(
            resolve(&minimap, SCREEN, Some(windowed)),
            Some(Rect {
                left: 1370,
                top: 698,
                right: 1600,
                bottom: 900
            })
        );
    }

    /// 没有前台游戏时 `game` 空间的避让区用不上；没有避让区时摆位和以前一样。
    #[test]
    fn game_zones_need_a_game_and_no_zones_change_nothing() {
        let minimap = zone(Space::Game, [0.82, 0.72, 1.0, 1.0]);
        assert_eq!(resolve(&minimap, SCREEN, None), None);
        assert!(avoid_rects(&[&minimap], SCREEN, None).is_empty());
        let size = (376, 112);
        assert_eq!(
            stack(WORK, Corner::BottomRight, size, (16, 16), 12, &[]),
            Rect::at(1920 - 376 - 16, 1032 - 112 - 16, size)
        );
        // 第二块屏（在右边）：按那块屏换算
        let second = Rect::at(1920, 0, (2560, 1440));
        let top_bar = zone(Space::Screen, [0.0, 0.0, 1.0, 0.05]);
        assert_eq!(
            resolve(&top_bar, second, None),
            Some(Rect::at(1920, 0, (2560, 72)))
        );
    }

    /// 弹幕那条道：没有避让区、或者没叠上时高度不变；和屏幕上边的一条（比如游戏顶上的比分条）叠上了就挪到它下面；
    /// 放不下时停在屏幕里。
    #[test]
    fn the_danmaku_lane_steps_below_a_zone() {
        // 离上边 120（150% 缩放 = 180 物理像素）、字号 32（一条约 1.4 倍高）
        let (top, height) = (180, 67);
        assert_eq!(lane_top(SCREEN, top, height, 18, &[]), top);
        let minimap = avoid_rects(
            &[&zone(Space::Game, [0.82, 0.72, 1.0, 1.0])],
            SCREEN,
            Some(SCREEN),
        );
        assert_eq!(
            lane_top(SCREEN, top, height, 18, &minimap),
            top,
            "小地图在下面，不碍事"
        );
        let scoreboard = avoid_rects(&[&zone(Space::Screen, [0.3, 0.0, 0.7, 0.2])], SCREEN, None);
        assert_eq!(scoreboard[0].bottom, 216);
        assert_eq!(lane_top(SCREEN, top, height, 18, &scoreboard), 216 + 18);
        // 整块屏都挡着：停在屏幕里
        let all = avoid_rects(&[&zone(Space::Screen, [0.0, 0.0, 1.0, 1.0])], SCREEN, None);
        let moved = lane_top(SCREEN, top, height, 18, &all);
        assert!(moved >= SCREEN.top && moved + height <= SCREEN.bottom);
    }
}
