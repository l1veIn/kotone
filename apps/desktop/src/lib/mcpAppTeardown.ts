// 开着的插件 MCP App 页面（ADR 066：关掉前一定先发 `ui/resource-teardown`）。McpAppFrame 握手完就登记、关掉时撤掉。
// 整个窗口要重新加载（换界面语言，lib/locale.ts）时，重新加载前对还开着的每个页面尽力发一次 teardown，最多等 RELOAD_WAIT_MS；
// 窗口直接关掉（pagehide）时等不了，只把 teardown 发出去，送不送得到不保证。
// 这里不依赖别的模块（locale.ts 也用它）。

/** 一个开着的页面：发 teardown（等它回），回了或出错都算完。 */
type Teardown = () => Promise<unknown>;

/** 全窗口一份（放在 globalThis 上：开发服务器热更新过这个文件时页面里可能有两份这个模块，两份要看到同一批页面）。 */
const open: Set<Teardown> = ((globalThis as { __kotoneOpenMcpApps?: Set<Teardown> }).__kotoneOpenMcpApps ??= new Set<Teardown>());

/** 重新加载前最多等几毫秒。 */
export const RELOAD_WAIT_MS = 500;

/** 登记一个开着的页面；返回撤掉它的函数（页面自己关掉时调）。 */
export function registerOpenApp(teardown: Teardown): () => void {
  open.add(teardown);
  return () => {
    open.delete(teardown);
  };
}

/** 正在等的那一轮（换语言时设置窗口自己也收到 kotone://locale-changed：两处一起调，后来的也要等同一轮，不能马上重新加载）。 */
let round: Promise<void> | null = null;

/** 对还开着的每个页面发 teardown，等它们都回、或者等满 `waitMs`。发过的就撤掉（不会再发第二次）。正在等的时候再调，等同一轮。 */
export function teardownOpenApps(waitMs = RELOAD_WAIT_MS): Promise<void> {
  if (round) return round;
  const all = [...open];
  open.clear();
  if (!all.length) return Promise.resolve();
  const sent = Promise.allSettled(all.map((teardown) => teardown()));
  round = Promise.race([sent, new Promise((resolve) => setTimeout(resolve, waitMs))]).then(() => {
    round = null;
  });
  return round;
}

if (typeof window !== "undefined") {
  // 窗口关掉：等不了，发出去就算
  window.addEventListener("pagehide", () => {
    void teardownOpenApps(0);
  });
}
