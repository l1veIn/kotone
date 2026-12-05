// dev:web（浏览器预览、Playwright）里英雄联盟插件走插件桥的那一部分（第 4 步 8d-2b 起）：插件页要的 `bridge`（翻译、0.2 清单的页面和
// 卡片、工具的显示名、旧地址 → 现在的，和桌面端 `builtin::describe` 一样）、页面 / 卡片用打包里的哪一页（和插件 src/app.rs 的
// `bundle_page` 一样；8d-3 起多了操作客户端的页面 `ui://lol/control`）、清单声明的设置表单（“三选一时看画面”）、“操作客户端”的偏好（`lol.control_get` / `lol.control_set`，预览里
// 存在这个模块里，和真的一样不在设置 `plugins.lol.settings`）。工具的示例数据在旁边的 lolMock.ts、lolStatsMock.ts
// （9e-1 审查从 apps/desktop/src/lib/ipc/ 挪来；按工具名回哪一份还在 apps/desktop/src/lib/ipc/pluginsMock.ts），页面本身由 vite.config.ts 的 mcpAppsDevServer 给（plugins/lol/app/dist）。
import en from "../messages/en.json";
import lolZh from "../app/messages/zh-CN.json";
import type { PluginManifest, PluginToolResult } from "$lib/plugins";
import type { AgentMessage } from "$lib/agent";
import type { PreviewAutomation, ToolState } from "$lib/automation";
import { sampleMatch } from "./lolMock";
import { findSampleChampion, sampleChampionRift, sampleTierRift } from "./lolStatsMock";

export const LOL_ID = "lol";

// i18n-ignore-start：插件 crate 自己的字（0.2 清单里的中文就是键，英文在 messages/en.json），到设置表单为止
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

/** 在悬浮窗里点开（那里只有摘要）进「这局」的卡片（清单 `[[cards]] page`，第 4 步 8e）。 */
const TO_MATCH_CARDS = ["opening", "match"];

/** 插件页要的、走插件桥的内置插件多出来的那些（和桌面端 `builtin::describe` 一样）。 */
export const lolBridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: PAGES.map(([page, title]) => ({ uri: `ui://lol/${page}`, title, ...(PAGE_NEEDS[page] ? { needs: [PAGE_NEEDS[page]] } : {}) })),
  cards: CARDS.map(([card, title]) => ({
    uri: `ui://lol/cards/${card}`, title, ...(TO_MATCH_CARDS.includes(card) ? { page: "ui://lol/match" } : {}),
  })),
  // 页面自己带导航（清单 `[ui] app_nav`）：插件页不画一排切换
  appNav: true,
  // 声明的热键（清单 `[[resources]] kind = "hotkey"`）：插件「设置」里“去绑键”
  hotkeys: [{ id: "shout", label: "一键喊话", description: "自带的四条一键喊话（喊对面闪现、对面战绩、我方战绩、开黑情况）用热键触发：按一下，把几行发到队伍聊天" }],
  library: false,
  // 聊天页「准备好了吗」里一行（内置插件表的 ready_source）、替玩家往游戏聊天里发的工具（副作用 input）：和 builtin::describe 一样
  ready: { source: "client" },
  typesIntoGames: ["lol.shout"],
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

/** 合成的老清单（和桌面端 `plugins_list` 一样；第 4 步 8e 从 apps/desktop/src/lib/ipc/pluginsMock.ts 搬来）。字从 App 的文案读
 * （app/messages/zh-CN.json 里约定的键，和 plugin.toml 一致，插件的 Rust 测试对过）。 */
export const lolManifest: PluginManifest = {
  id: "lol",
  name: lolZh.plugin_lol_name,
  description: lolZh.plugin_lol_description,
  games: ["lol"],
  adapter: "lol",
  enabledByDefault: true,
  sources: [{
    id: "client",
    name: lolZh.plugin_lol_source_client_name,
    description: lolZh.plugin_lol_source_client_desc,
    enabledByDefault: true,
    risk: lolZh.plugin_lol_source_client_risk,
  }, {
    id: "stats",
    name: lolZh.plugin_lol_source_stats_name,
    description: lolZh.plugin_lol_source_stats_desc,
    enabledByDefault: true,
    risk: lolZh.plugin_lol_source_stats_risk,
  }, {
    // OP.GG：默认开（ADR 043 D9，玩家决定“直接用”；用法照 opgginc/opgg-mcp#26 里答应的）
    id: "opgg",
    name: lolZh.plugin_lol_source_opgg_name,
    description: lolZh.plugin_lol_source_opgg_desc,
    enabledByDefault: true,
    risk: lolZh.plugin_lol_source_opgg_risk,
  }, {
    // 操作客户端（照 LeagueAkari，第 3.5 步）：默认关，风险提示写着 LeagueAkari #523
    id: "control",
    name: lolZh.plugin_lol_source_control_name,
    description: lolZh.plugin_lol_source_control_desc,
    enabledByDefault: false,
    risk: lolZh.plugin_lol_source_control_risk,
  }, {
    // 在客户端里发聊天（ADR 041 第 2 期）：选英雄、房间里经客户端的聊天接口发，不按键；默认开，风险提示带出处
    id: "chat",
    name: lolZh.plugin_lol_source_chat_name,
    description: lolZh.plugin_lol_source_chat_desc,
    enabledByDefault: true,
    risk: lolZh.plugin_lol_source_chat_risk,
  }],
  // 页面、卡片是插件自己的 MCP App（`bridge.pages` / `bridge.cards`，第 4 步 8d-2b 起），合成的老清单里不再列页面（和桌面端一样）
  pages: [],
  // 参考（plugin.toml 的 [[references]]，ADR 049 D7）：和 plugin.toml 一样
  references: [
    { name: "LeagueAkari", url: "https://github.com/LeagueAkari/LeagueAkari" },
    { name: "aramhex", url: "https://github.com/czgreat/aramhex" },
  ],
  // 许可和出处（plugin.toml 的 [[notices]]，ADR 043 D8）：标题、正文用插件的文案，链接和 plugin.toml 一样
  notices: ([
    ["aramhex-data", ["https://github.com/czgreat/aramhex-data", "https://creativecommons.org/licenses/by-nc/4.0/"]],
    ["opgg", ["https://op.gg/", "https://github.com/opgginc/opgg-mcp/issues/26"]],
    ["images", ["https://www.communitydragon.org/"]],
    ["riot", ["https://www.riotgames.com/en/legal"]],
  ] as [string, string[]][]).map(([id, links]) => ({
    id,
    title: (lolZh as Record<string, string>)[`plugin_lol_notice_${id.replace(/-/g, "_")}_title`],
    body: (lolZh as Record<string, string>)[`plugin_lol_notice_${id.replace(/-/g, "_")}_body`],
    links,
  })),
  // 内置推送（ADR 043 D4）第 4 步 8b 删光了：对局中的六条（8b-1）、卡片那五条（8b-2）都成了自带的自动化（plugins/lol/automations/*.luau）；
  // 清单的 `pushes` 第 9b 期删了
  // 游戏中心的事（plugin.toml 的 [[events]]）：名字用插件的文案；都要“读客户端数据”；带 team 的能选哪一边
  events: ([
    ["first_blood", true], ["dragon_kill", true], ["herald_kill", true], ["baron_kill", true], ["turret_killed", true],
    ["inhib_killed", true], ["ace", true], ["multikill", true], ["my_death", false], ["my_respawn", false],
    ["level", true], ["item", true], ["loading", false],
  ] as [string, boolean][]).map(([name, team]) => ({
    type: `lol.${name}`,
    label: (lolZh as Record<string, string>)[`plugin_lol_event_${name}`],
    needs: ["client"],
    data: (team ? { team: "ally / enemy" } : {}) as Record<string, string>,
  })),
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
    // 去插件某一页的入口（清单 `[[settings.pages]]`，第 4 步 8e）
    pages: [{ uri: "ui://lol/control", label: "操作客户端", description: "照 LeagueAkari：自动接受对局、按你排好的顺序自动选 / 禁英雄。改了马上生效。" }],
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

// ---------- 聊天页的浏览器预览（第 4 步 9e-1 从 apps/desktop/src/lib/agent.ts 挪来：本体不写游戏 id，锚点文件夹规矩 3）

/** 用量页按来源分的示例里的“英雄联盟插件”。 */
export const LOL_PREVIEW_USAGE = { kind: "plugin", id: LOL_ID } as const;

/** 预览对话里问战绩、英雄、强度榜的那几段（她调英雄联盟的工具，结果用插件的卡片显示）。`t0`：对话开始的时间。 */
export function lolPreviewMessages(t0: number): AgentMessage[] {
  // i18n-ignore-start：浏览器预览的示例对话（真实应用里来自后端），不是界面文字
  return [
    // 插件工具带页面的结果（ADR 038）：聊天里出一张卡片，点开在右侧栏
    { role: "user", text: "查一下这把的战绩，对面谁是突破口", source: "chat", atMs: t0 + 240_000 },
    { role: "assistant", text: "", atMs: t0 + 241_000, toolCalls: [{ id: "call-3", name: "lol.scout", arguments: "{}" }] },
    { role: "tool", callId: "call-3", name: "lol.scout", content: '{"status":"ok","text":"每人最近 20 局……对面：- 疾风剑豪 亚索 · 近 20 局 6 胜 14 负 · 6 连败……隐藏了身份（客户端不给名字和战绩，不查）：我方 2 人"}', isError: false, untrusted: true, atMs: t0 + 242_000,
      display: { structuredContent: sampleMatch(), ui: { uri: "ui://lol/cards/match" } } },
    { role: "assistant", text: "对面亚索最近 20 局只赢 6 局，刚 6 连败，可以多找他。", atMs: t0 + 244_000 },
    // 网上的统计（ADR 038 第 3 步）：英雄卡片
    { role: "user", text: "亚索克制谁", source: "chat", atMs: t0 + 260_000 },
    { role: "assistant", text: "", atMs: t0 + 261_000, toolCalls: [{ id: "call-4", name: "lol.champion", arguments: '{"champion":"亚索"}' }] },
    { role: "tool", callId: "call-4", name: "lol.champion", content: '{"status":"ok","text":"亚索 上路（16.23 版本，国服全段位）：T1……"}', isError: false, untrusted: true, atMs: t0 + 262_000,
      display: { structuredContent: sampleChampionRift(findSampleChampion("亚索")!), ui: { uri: "ui://lol/cards/champion" } } },
    { role: "assistant", text: "掌盟的数据：亚索上路怕贾克斯、雷克顿、孙悟空，对斯莫德、斯维因好打。", atMs: t0 + 264_000 },
    // 强度榜是插件的 MCP App（ADR 039 D5）：卡片里是同一个 App（inline）
    { role: "user", text: "现在上单什么强", source: "chat", atMs: t0 + 280_000 },
    { role: "assistant", text: "", atMs: t0 + 281_000, toolCalls: [{ id: "call-5", name: "lol.tier", arguments: '{"lane":"上"}' }] },
    { role: "tool", callId: "call-5", name: "lol.tier", content: '{"status":"ok","text":"上路：……"}', isError: false, untrusted: true, atMs: t0 + 282_000,
      display: { structuredContent: sampleTierRift("TOP"), ui: { uri: "ui://lol/cards/tier", params: { lane: "上" } } } },
    { role: "assistant", text: "掌盟的数据：上路的强度榜在这里。", atMs: t0 + 284_000 },
  ];
  // i18n-ignore-end
}

// ---------- 「自动化」页的浏览器预览（第 4 步 9e-1 从 apps/desktop/src/lib/automation.ts 挪来）

/** 预览里英雄联盟的工具（真实应用由后端按权限、插件开关和工具目录算）：程序里能调的、调了白调的各一个。 */
// i18n-ignore-start：预览里模拟后端给的工具说明和原因
export const LOL_PREVIEW_TOOLS: Record<string, { title: string; state: ToolState; reason: string }> = {
  "lol.match": { title: "英雄联盟这局现在的样子（马上返回）：模式、游戏时间、比分", state: "ready", reason: "" },
  "lol.scout": { title: "查这局 10 个人的战绩", state: "blocked", reason: "lol.scout 的结果是别人写的字，程序拿不到（只回 status），调了也白调" },
};
// i18n-ignore-end

/** 预览里玩家自己写的一条“让她做”：进加载界面时查对面（按游戏事件触发、关着）。`t0`：示例数据的时间。 */
export function lolPreviewAutomation(t0: number): PreviewAutomation {
  // i18n-ignore-start：浏览器预览的示例数据
  return {
    // 玩家自己写的一条“让她做”，按游戏事件触发、关着（英雄联盟插件带的那条“进加载界面播报突破口”是插件的实例，不在这里）
    id: "preview-auto-3", name: "界面示例：进加载界面看对面",
    description: "进加载界面时她查一下这局 10 个人的战绩，用一句话告诉你对面谁是突破口。每次花一次 AI 调用。",
    createdBy: "user", createdAtMs: t0, updatedAtMs: t0, params: [],
    action: { kind: "program", source: "ask(\"这局进加载界面了。用 lol.scout 看看对面谁是突破口，用一句话告诉我原因（说成信息，不贴标签）。\")" },
    // 老用户以前存的样子：游戏中心的“阶段变化”（ADR 069 第 4 期删了，不会再发生；本体不写插件的事件名，进加载界面现在是英雄联盟插件
    // 自己登记的事）。阶段选择随游戏中心删了，说明只写“阶段变化”
    on: { event: ["game.phase_changed"], game: "lol", match: { to: "loading" }, oncePerMatch: true, enabled: false },
    usesWindow: false, asks: true,
  };
  // i18n-ignore-end
}
