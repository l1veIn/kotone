/**
 * dev:web 里宿主记下的“玩家在插件页面上点了”（ADR 061 第 3 期，后端 `plugins/gate.rs` 的 `PageClicks`）：
 * 每个插件只记最近一次，3 秒内有效，用一次就没了。替玩家对她说话的页面工具（同传的开始 / 停止）没有新点击就被拒。
 */

/** 多久以内算“刚点了”（和后端 `CLICK_VALID_FOR` 一样）。 */
export const CLICK_VALID_MS = 3000;

/** 和后端拒绝时一样的原因（不是界面文字：页面照原样显示错误）。 */
// i18n-ignore-start
export const NO_FRESH_CLICK = "玩家没有刚在这个插件的页面上点过，不能替玩家说话";
// i18n-ignore-end

const clicks = new Map<string, number>();

/** 玩家在这个插件的页面上点了一下。 */
export function noteClick(plugin: string): void {
  clicks.set(plugin, Date.now());
}

/** 用掉这个插件最近一次点击：3 秒以内的算数。 */
export function takeClick(plugin: string): boolean {
  const at = clicks.get(plugin);
  clicks.delete(plugin);
  return at !== undefined && Date.now() - at <= CLICK_VALID_MS;
}

/** 这个插件 3 秒内有没有点过（不用掉：和后端 `PageClicks::fresh` 一样，网易云的“放”看它标“玩家开的”）。 */
export function fresh(plugin: string): boolean {
  const at = clicks.get(plugin);
  return at !== undefined && Date.now() - at <= CLICK_VALID_MS;
}
