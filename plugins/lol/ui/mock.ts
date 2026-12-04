// dev:web（浏览器预览、Playwright）里英雄联盟插件走插件桥的那一部分（第 4 步 8d-2b 起）：插件页要的 `bridge`（翻译、0.2 清单的页面和
// 卡片、工具的显示名、旧地址 → 现在的，和桌面端 `builtin::describe` 一样）、页面 / 卡片用打包里的哪一页（和插件 src/app.rs 的
// `bundle_page` 一样；8d-3 起多了操作客户端的页面 `ui://lol/control`）、清单声明的设置表单（“三选一时看画面”）、“操作客户端”的偏好（`lol.control_get` / `lol.control_set`，预览里
// 存在这个模块里，和真的一样不在设置 `plugins.lol.settings`）。工具的示例数据还在 apps/desktop/src/lib/ipc/pluginsMock.ts
// （lolMock.ts、lolStatsMock.ts），页面本身由 vite.config.ts 的 mcpAppsDevServer 给（plugins/lol/app/dist）。
import en from "../messages/bridge/en.json";
import type { PluginToolResult } from "$lib/plugins";

export const LOL_ID = "lol";

// i18n-ignore-start：插件 crate 自己的字（0.2 清单里的中文就是键，英文在 messages/bridge/en.json），到设置表单为止
const PAGES: [string, string][] = [
  ["home", "主页"], ["match", "这局"], ["player", "战绩"], ["game", "单局详情"], ["champion", "英雄"], ["tier", "强度榜"],
  ["control", "操作客户端"],
];
const CARDS: [string, string][] = [
  ["opening", "加载时双方战绩"], ["summary", "这局总结"], ["today", "今天的状态"], ["champ-select", "选英雄"],
  ["augment-pick", "海克斯三选一 / 四选一"], ["augment-ocr", "文字识别模型"], ["enemy-build", "对面的装备"],
  ["match", "这局"], ["player", "战绩"], ["game", "单局详情"], ["champion", "英雄"], ["tier", "强度榜"],
];
/** 整页要的数据开关（清单 `[[pages]] needs`；卡片不写）。 */
const PAGE_NEEDS: Record<string, string> = { match: "client", player: "client", game: "client", champion: "stats", tier: "stats" };

/** 0.2 清单里的页面、卡片 → 打包里的哪一页（代理地址里的那一段）和要的数据开关：整页同名；卡片里开局战绩 → 这局、这局总结 → 单局详情，
 * 别的同名。 */
export const LOL_PAGES: Record<string, { page: string; needs: string | null }> = Object.fromEntries([
  ...PAGES.map(([page]) => [`ui://lol/${page}`, { page, needs: PAGE_NEEDS[page] ?? null }]),
  ...CARDS.map(([card]) => [`ui://lol/cards/${card}`, { page: card === "opening" ? "match" : card === "summary" ? "game" : card, needs: null }]),
]);

/** 插件页要的、走插件桥的内置插件多出来的那些（和桌面端 `builtin::describe` 一样）。 */
export const lolBridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: PAGES.map(([page, title]) => ({ uri: `ui://lol/${page}`, title })),
  cards: CARDS.map(([card, title]) => ({ uri: `ui://lol/cards/${card}`, title })),
  library: false,
  // 工具的显示名（清单 [[tools]] title）
  tools: [
    ["lol.match", "看这局"], ["lol.spell", "记召唤师技能"], ["lol.scout", "查这局的战绩"], ["lol.player", "查战绩"],
    ["lol.game", "看一局的详情"], ["lol.history", "翻战绩"], ["lol.champion", "查英雄数据"], ["lol.tier", "看强度榜"],
    ["lol.client", "操作客户端"], ["lol.shout", "一键喊话"], ["lol.shout_text", "一键喊话要喊的几行"], ["lol.champions", "英雄列表"],
    ["lol.source", "记下数据来源"], ["lol.augment_ocr", "下载文字识别模型"], ["lol.import", "一键导入符文和出装"],
    ["lol.card", "卡片的数据"], ["lol.chat_send", "经客户端发聊天"], ["lol.control_get", "看操作客户端的偏好"],
    ["lol.control_set", "改操作客户端的偏好"],
  ].map(([name, title]) => ({ name, title })),
  // 以前外壳里的地址 → 现在的（插件 src/lib.rs 的 OLD_PAGES；以前的设置页不在这里：它就是 App 里“去设置”的地址，打开插件页的设置）
  oldPages: {
    ...Object.fromEntries(PAGES.map(([page]) => [`ui://kotone/lol/${page}`, `ui://lol/${page}`])),
    ...Object.fromEntries(["champ-select", "augment-pick", "augment-ocr", "today", "enemy-build"].map((card) => [`ui://kotone/lol/${card}`, `ui://lol/cards/${card}`])),
  },
};

/** 清单声明的设置（`[settings]`）：宿主照它画的表单（和桌面端 `plugin_settings_form` 回的一样）。 */
export function lolSettingsForm() {
  return {
    plugin: LOL_ID,
    version: 1,
    groups: [],
    fields: [
      { key: `plugin.${LOL_ID}.watch_augments`, kind: "boolean", label: "三选一时看画面", description: "海斗对局里出现海克斯三选一时，截屏识别三张海克斯给自带的自动化“海斗三选一”用（要本地文字识别模型，没装时问一次要不要下载）。关掉就不截屏识别，也不再问。", default: true, required: false, common: true, tags: ["英雄联盟", "海斗", "海克斯", "文字识别"] },
    ],
    values: { watch_augments: true },
    secrets: {},
  };
}
// i18n-ignore-end

/** “操作客户端”的偏好（插件数据目录的 control.json；预览里在这里）：测试可以在页面加载前放 `window.__kotoneLolControl`。 */
const control: Record<string, unknown> = typeof window !== "undefined"
  ? ((window as unknown as { __kotoneLolControl?: Record<string, unknown> }).__kotoneLolControl ??= {})
  : {};
const KEYS = ["autoAccept", "acceptDelaySeconds", "pick", "ban"];

/** 和插件的 `control_value` 一样整理（秒数夹在范围里，英雄 id 去掉不对的）。 */
function tidy(raw: Record<string, unknown>): Record<string, unknown> {
  const num = (v: unknown, max: number) => Math.min(Math.max(typeof v === "number" && Number.isFinite(v) ? Math.round(v) : 0, 0), max);
  const select = (v: unknown) => {
    const o = (v && typeof v === "object" ? v : {}) as Record<string, unknown>;
    return {
      enabled: o.enabled === true,
      champions: Array.isArray(o.champions) ? o.champions.filter((c): c is number => typeof c === "number" && c > 0) : [],
      lockIn: o.lockIn === true,
      delaySeconds: num(o.delaySeconds, 20),
    };
  };
  return { autoAccept: raw.autoAccept === true, acceptDelaySeconds: num(raw.acceptDelaySeconds, 8), pick: select(raw.pick), ban: select(raw.ban) };
}

/** `lol.control_get` / `lol.control_set`（只给页面，不要数据开关）；别的工具回 null。`lol.control_get` 和真的一样带上两个数据开关
 * 现在开没开（`on`：“操作客户端”“读客户端数据”，第 4 步 8d-3 的页面照它显示）。 */
export async function lolControlCall(
  tool: string,
  args: Record<string, unknown>,
  on: { control: boolean; client: boolean },
): Promise<PluginToolResult | null> {
  if (tool === "lol.control_get") {
    // 测试：插件读不到存着的偏好（还没起来、出错了）时页面怎么显示
    if ((globalThis as { __kotoneLolControlFails?: boolean }).__kotoneLolControlFails) throw new Error("lol.control_get");
    const now = { ...tidy(control), controlOn: on.control, clientOn: on.client };
    return { content: JSON.stringify(now), structuredContent: now };
  }
  if (tool !== "lol.control_set") return null;
  // 测试：插件回得慢（页面连点时一个一个排着发，第 4 步 8d-3 审查）
  const slow = (globalThis as { __kotoneLolControlSlowMs?: number }).__kotoneLolControlSlowMs;
  if (slow) await new Promise((done) => setTimeout(done, slow));
  const unknown = Object.keys(args).find((key) => !KEYS.includes(key));
  if (unknown) throw new Error(`lol.control_set: ${unknown}`);
  Object.assign(control, args);
  const now = tidy(control);
  Object.assign(control, now);
  return { content: JSON.stringify(now), structuredContent: now };
}
