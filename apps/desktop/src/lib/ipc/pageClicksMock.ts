/**
 * dev:web 里宿主记下的“玩家在插件页面上点了”（ADR 061 第 3 期，后端 `plugins/gate.rs` 的 `PageClicks`）：
 * 每个插件只记最近一次，3 秒内有效。网易云的“放”看它标“玩家开的”（第 4 步 4b）。以前同传页面的开始 / 停止要用掉这次点击才能替玩家
 * 对她说一句（`interpreter.page.*`），第 4 步 6b 改成跑插件自带的自动化，那两个工具和“用掉一次点击”都删了。
 */

/** 多久以内算“刚点了”（和后端 `CLICK_VALID_FOR` 一样）。 */
export const CLICK_VALID_MS = 3000;

const clicks = new Map<string, number>();

/** 玩家在这个插件的页面上点了一下。 */
export function noteClick(plugin: string): void {
  clicks.set(plugin, Date.now());
}

/** 这个插件 3 秒内有没有点过（不用掉：和后端 `PageClicks::fresh` 一样，网易云的“放”看它标“玩家开的”）。 */
export function fresh(plugin: string): boolean {
  const at = clicks.get(plugin);
  return at !== undefined && Date.now() - at <= CLICK_VALID_MS;
}
