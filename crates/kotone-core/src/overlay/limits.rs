//! 覆盖层的上限（ADR 074“第三方插件归档”）：TTL、每个调用方同时在屏的图形数、单次非透明填充面积、频率。屏幕标注
//! （`overlay.draw`）在 ADR 074 第 2 期接上；这里只有纯计算，时间用毫秒传进来，便于测试。
//!
//! - **TTL**（[`ttl_ms`]、[`Expiring`]）：不写默认 [`DEFAULT_TTL_MS`]（5 秒），最多 [`MAX_TTL_MS`]（30 秒）；到点自动拿掉。
//! - **每个调用方同时在屏最多 [`MAX_SHAPES_PER_CALLER`] 个图形**（[`room_for`]）：超了的截断。
//! - **单次非透明填充最多占屏幕的 [`MAX_FILLED_AREA`]**（[`filled_area_ok`]）：防止插件糊死屏幕，超了拒绝。
//! - **频率**（[`Rate`]）：每个调用方每秒最多 [`RATE_LIMIT`] 次，和事件、卡片一样（ADR 057 的 `bus::RATE_LIMIT`），超了的丢掉、记日志。

use std::collections::HashMap;
use std::hash::Hash;

use crate::catalog::caller::{Author, Caller};

/// 不写 TTL 时留多久（毫秒）。
pub const DEFAULT_TTL_MS: u64 = 5_000;
/// 第三方调用方 TTL 最长多久（毫秒）。
pub const MAX_TTL_MS: u64 = 30_000;
/// 第三方调用方同时在屏最多几个图形。
pub const MAX_SHAPES_PER_CALLER: usize = 12;
/// 第三方调用方单次非透明填充最多占屏幕的几分之几。
pub const MAX_FILLED_AREA: f64 = 0.25;
/// 伙伴 / 玩家本人 / 玩家自写自动化同时在屏最多几个图形。
pub const TRUSTED_MAX_SHAPES: usize = 32;
/// 伙伴 / 玩家本人 / 玩家自写自动化允许的最大填充/贴图占比（100%，允许梗图挡屏、整屏护体罩等）。
pub const TRUSTED_MAX_FILLED_AREA: f64 = 1.0;
/// 伙伴 / 玩家本人 / 玩家自写自动化有限 TTL 的上限（1 小时；常驻请用 persistent = true 或 ttl_ms = 0）。
pub const TRUSTED_MAX_TTL_MS: u64 = 3_600_000;
/// 每个调用方每秒最多几次（和事件、卡片一样）。
pub const RATE_LIMIT: usize = crate::bus::RATE_LIMIT;

/// 按调用方分级后的覆盖层护栏：
/// - 伙伴（琴音）、玩家本人、玩家自己的自动化：允许大面积遮挡（最高 100%）与常驻显示（按“停下”热键可随时一键清屏）；
/// - 第三方插件、插件自带自动化、外部 Agent：保持严格防骚扰上限（≤25% 面积、≤30 秒、≤12 图形）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CallerLimits {
    pub max_shapes: usize,
    pub max_filled_area: f64,
    pub max_ttl_ms: u64,
    pub allow_persistent: bool,
}

impl CallerLimits {
    pub const STANDARD: Self = Self {
        max_shapes: MAX_SHAPES_PER_CALLER,
        max_filled_area: MAX_FILLED_AREA,
        max_ttl_ms: MAX_TTL_MS,
        allow_persistent: false,
    };

    pub const TRUSTED: Self = Self {
        max_shapes: TRUSTED_MAX_SHAPES,
        max_filled_area: TRUSTED_MAX_FILLED_AREA,
        max_ttl_ms: TRUSTED_MAX_TTL_MS,
        allow_persistent: true,
    };

    pub fn for_caller(caller: &Caller) -> Self {
        match caller {
            Caller::Companion { .. }
            | Caller::Player
            | Caller::Kotone
            | Caller::Automation {
                author: Author::Player | Author::Companion,
                ..
            } => Self::TRUSTED,
            Caller::Plugin { .. }
            | Caller::Automation {
                author: Author::Plugin { .. } | Author::ExternalAgent { .. },
                ..
            }
            | Caller::ExternalAgent { .. } => Self::STANDARD,
        }
    }

    pub fn room_for(&self, on_screen: usize, incoming: usize) -> usize {
        incoming.min(self.max_shapes.saturating_sub(on_screen))
    }

    pub fn filled_area_ok(&self, fraction: f64) -> bool {
        fraction.is_finite() && fraction <= self.max_filled_area + 1e-6
    }

    /// 计算实际 TTL：`Ok(None)` 表示常驻不自动过期（直到 `overlay.clear` 或全局“停下”热键）。
    pub fn resolve_ttl(
        &self,
        requested: Option<u64>,
        persistent: bool,
    ) -> Result<Option<u64>, String> {
        if persistent || (requested == Some(0) && self.allow_persistent) {
            if !self.allow_persistent {
                return Err(format!(
                    "当前调用方不支持常驻显示，请设置 ttl_ms（最多 {} 毫秒）",
                    self.max_ttl_ms
                ));
            }
            return Ok(None);
        }
        Ok(Some(match requested {
            None | Some(0) => DEFAULT_TTL_MS,
            Some(ms) => ms.min(self.max_ttl_ms),
        }))
    }
}

/// 调用方要的 TTL → 实际用的：不写或写 0 用默认，超过上限按上限。
pub fn ttl_ms(requested: Option<u64>) -> u64 {
    match requested {
        None | Some(0) => DEFAULT_TTL_MS,
        Some(ms) => ms.min(MAX_TTL_MS),
    }
}

/// 这个调用方已经有 `on_screen` 个在屏，又来 `incoming` 个：能留下几个（其余截断）。
pub fn room_for(on_screen: usize, incoming: usize) -> usize {
    incoming.min(MAX_SHAPES_PER_CALLER.saturating_sub(on_screen))
}

/// 一次画的非透明填充占屏幕的比例（`0.0`–`1.0`）在上限里吗。
pub fn filled_area_ok(fraction: f64) -> bool {
    fraction.is_finite() && fraction <= MAX_FILLED_AREA
}

/// 带到期时间的一组东西（同一个 key 再放一次就换掉、重新计时）。
#[derive(Debug)]
pub struct Expiring<K> {
    items: Vec<(K, u64)>,
}

impl<K> Default for Expiring<K> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl<K: PartialEq + Clone> Expiring<K> {
    /// 放进来，`now + ttl` 到期。
    pub fn put(&mut self, key: K, now: u64, ttl: u64) {
        self.items.retain(|(k, _)| *k != key);
        self.items.push((key, now.saturating_add(ttl)));
    }

    /// 提前拿掉。返回原来有没有。
    pub fn remove(&mut self, key: &K) -> bool {
        let before = self.items.len();
        self.items.retain(|(k, _)| k != key);
        before != self.items.len()
    }

    /// 全拿掉（“停下”清屏）。返回拿掉了几个。
    pub fn clear(&mut self) -> usize {
        std::mem::take(&mut self.items).len()
    }

    /// 到点的拿掉，返回它们。
    pub fn expire(&mut self, now: u64) -> Vec<K> {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.items)
            .into_iter()
            .partition(|(_, at)| *at <= now);
        self.items = kept;
        gone.into_iter().map(|(k, _)| k).collect()
    }

    /// 下一个到点的时间（空的时候 None：不用排定时器）。
    pub fn next_deadline(&self) -> Option<u64> {
        self.items.iter().map(|(_, at)| *at).min()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// 每个调用方每秒最多 `limit` 次（一秒一个窗口，和总线的做法一样）。
#[derive(Debug)]
pub struct Rate<K> {
    limit: usize,
    windows: HashMap<K, (u64, usize)>,
}

impl<K: Eq + Hash> Rate<K> {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            windows: HashMap::new(),
        }
    }

    /// 这一次放不放行（`now` 毫秒）。超了的返回 false（调用方丢掉、记日志）。
    pub fn allow(&mut self, who: K, now: u64) -> bool {
        let window = self.windows.entry(who).or_insert((now, 0));
        if now.saturating_sub(window.0) >= 1_000 {
            *window = (now, 0);
        }
        window.1 += 1;
        window.1 <= self.limit
    }
}

impl<K: Eq + Hash> Default for Rate<K> {
    fn default() -> Self {
        Self::new(RATE_LIMIT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TTL：不写或 0 用 5 秒，超过 30 秒按 30 秒。
    #[test]
    fn ttl_defaults_to_five_seconds_and_caps_at_thirty() {
        assert_eq!(ttl_ms(None), 5_000);
        assert_eq!(ttl_ms(Some(0)), 5_000);
        assert_eq!(ttl_ms(Some(1_200)), 1_200);
        assert_eq!(ttl_ms(Some(30_000)), 30_000);
        assert_eq!(ttl_ms(Some(600_000)), 30_000);
    }

    /// ADR 074“怎么验收”：TTL 到期自动移除；同一个 key 再放一次重新计时；没东西时不用排定时器；清屏全拿掉。
    #[test]
    fn expired_items_are_removed() {
        let mut items = Expiring::default();
        assert_eq!(items.next_deadline(), None);
        items.put("box", 1_000, ttl_ms(None));
        items.put("arrow", 1_000, 2_000);
        assert_eq!(items.next_deadline(), Some(3_000));
        assert!(items.expire(2_999).is_empty());
        assert_eq!(items.expire(3_000), ["arrow"]);
        assert_eq!(items.len(), 1);
        // 同一个 key 原地更新：重新计时
        items.put("box", 5_000, 5_000);
        assert!(items.expire(6_000).is_empty(), "更新过，还没到点");
        assert_eq!(items.expire(10_000), ["box"]);
        assert!(items.is_empty());
        assert_eq!(items.next_deadline(), None);
        items.put("a", 0, 100);
        items.put("b", 0, 100);
        assert!(items.remove(&"a"));
        assert!(!items.remove(&"a"));
        assert_eq!(items.clear(), 1);
        assert!(items.is_empty());
    }

    /// ADR 074“怎么验收”：单个调用方超过 12 个图形时截断；非透明填充面积超限时拒绝。
    #[test]
    fn a_caller_gets_at_most_twelve_shapes_and_a_quarter_of_the_screen() {
        assert_eq!(room_for(0, 5), 5);
        assert_eq!(room_for(0, 20), 12, "一次来 20 个：留 12 个");
        assert_eq!(room_for(10, 5), 2, "已经有 10 个：再留 2 个");
        assert_eq!(room_for(12, 1), 0);
        assert_eq!(room_for(15, 1), 0);
        assert!(filled_area_ok(0.0));
        assert!(filled_area_ok(0.25));
        assert!(!filled_area_ok(0.26));
        assert!(!filled_area_ok(f64::NAN));
    }

    /// 频率：每个调用方每秒 20 次，别的调用方不受影响，下一秒重新算。
    #[test]
    fn each_caller_gets_twenty_a_second() {
        let mut rate = Rate::default();
        assert_eq!(RATE_LIMIT, 20);
        for i in 0..20 {
            assert!(rate.allow("plugin:a", 1_000 + i), "第 {i} 次");
        }
        assert!(!rate.allow("plugin:a", 1_500), "第 21 次丢掉");
        assert!(rate.allow("plugin:b", 1_500), "别的调用方照常");
        assert!(rate.allow("plugin:a", 2_000), "下一秒重新算");
    }
}
