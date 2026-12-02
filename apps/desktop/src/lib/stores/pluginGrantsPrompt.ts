// 插件带的自动化的说明（ADR 067 第 3 期）什么时候弹：全 Kotone 只有一个说明弹窗（Settings.svelte 里的 PluginGrantDialog），
// 这里排着要弹哪个插件的。第三方插件信任连上、它带的自动化出现时就排上（不等玩家点开插件页）；内置插件第一次打开插件页时排上。
// 一次只弹一个；这次运行里弹过的不再弹（“以后再说”以后要看，去插件页「设置」或「设置 → 权限」）。
// 插件页的“风险和许可”（PluginRiskDialog）要等说明弹完再弹，不叠在一起（[`grantsPending`]）。
import { get, writable } from "svelte/store";

/** 正在弹的那个插件（没有是 null）。 */
export const grantsPrompt = writable<string | null>(null);
/** 还排着的。 */
export const grantsQueue = writable<string[]>([]);
const shown = new Set<string>();

/** 排上这个插件的说明（这次运行里弹过的不再弹）。 */
export function promptGrants(plugin: string): void {
  if (shown.has(plugin)) return;
  shown.add(plugin);
  if (get(grantsPrompt) === null) grantsPrompt.set(plugin);
  else grantsQueue.update((q) => [...q, plugin]);
}

/** 说明关掉了：弹下一个。 */
export function grantsPromptClosed(): void {
  const [next, ...rest] = get(grantsQueue);
  grantsQueue.set(rest);
  grantsPrompt.set(next ?? null);
}

/** 有说明正开着或排着（“风险和许可”要等它弹完）。 */
export function grantsPending(prompt: string | null, queue: string[]): boolean {
  return prompt !== null || queue.length > 0;
}
