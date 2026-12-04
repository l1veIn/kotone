// dev:web（浏览器预览、Playwright）里的 CS2 插件（第 4 步 7a 起走插件桥；7b 起首页、卡片是插件自己的 MCP App：app/home.html、
// app/cards/bomb.html、app/cards/match.html）：清单照桌面端合成的老清单（plugins/host/builtin.rs 的 `BridgePlugin::new`：名字、说明、
// 默认开、数据开关“收 CS2 的数据”照 plugin.toml；页面是插件自己的，老清单里不列；以前的五个推送成了自带的四条自动化，清单
// 没有推送了），插件页要的 `bridge`（翻译、首页、旧地址 → 现在的）和清单声明的设置表单（写入游戏的配置文件）；工具照后端回（content 是
// 一段字，页面要的对象在 structuredContent）：`cs2.status` / `cs2.cfg` 用一个假的 cfg 目录（不碰任何真东西），`cs2.state` /
// `cs2.rounds` 用一局合成的数据。“写入游戏的配置文件”和真的一样存在 `plugins.cs2.settings.write_cfg`（设置表单和页面上的开关是
// 同一个）；数据开关“收 CS2 的数据”照 `plugins.cs2.sources.gsi`。apps/desktop/src/lib/ipc/pluginsMock.ts 引它；页面本身由
// vite.config.ts 的 mcpAppsDevServer 给。
// 测试切状态：`window.__kotoneCs2Match = "live" | "none" | "menu"`（在打 / 没开 CS2 / CS2 开着在主菜单）。
import en from "../messages/en.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";
import { getSettings, updateSettings } from "$lib/ipc/browserMock";

const BOTH: PluginVisibility[] = ["model", "app"];
export const CS2_ID = "cs2";
const WRITE_CFG = "write_cfg";
const SOURCE = "gsi";
/** 首页（清单 `[[pages]]`）。 */
export const HOME_PAGE = "ui://cs2/home";
/** 两种卡片（自带的自动化“下包倒数”“比赛结束”放的；她调 cs2.state 在打的时候也出“这一局”）。 */
export const BOMB_CARD = "ui://cs2/cards/bomb";
export const MATCH_CARD = "ui://cs2/cards/match";
/** 页面、卡片 → 代理地址里的那一段（和后端一样是 uri 的最后一段；卡片的文件在 app/cards/ 下）。 */
export const CS2_PAGES: Record<string, string> = { [HOME_PAGE]: "home", [BOMB_CARD]: "bomb", [MATCH_CARD]: "match" };

/** 这一回合的炸弹（插件 engine.rs 的 bomb_data）。 */
export interface BombView {
  matchId?: string;
  round: number;
  state: "planted" | "defused" | "exploded" | "over";
  plantedAtMs: number;
  explodesAtMs: number;
  endedAtMs?: number;
  map: string;
  mapName?: string;
}
/** 一张图（插件 engine.rs 的 match_data）。 */
export interface MatchView {
  playing: true;
  over: boolean;
  map: string;
  mapName?: string;
  mode: string;
  modeName?: string;
  phase: string;
  round: number;
  ctScore: number;
  tScore: number;
  myTeam?: "CT" | "T";
  myScore?: number;
  enemyScore?: number;
  result: "" | "win" | "loss" | "tie";
  stats?: { kills: number; deaths: number; assists: number; mvps: number; score: number };
  me?: Record<string, unknown>;
  bomb?: BombView | null;
  rounds: { round: number; winner: "CT" | "T"; won?: boolean; reason: string; ctScore: number; tScore: number }[];
  updatedAtMs: number;
}

// i18n-ignore-start：插件 crate 自己的字（清单里的中文就是键，英文在 messages/en.json），到设置表单为止
const EVENTS: [string, string, string[]][] = [
  ["round_started", "回合开始（冻结时间结束）", ["round", "ctScore", "tScore", "myTeam"]],
  ["round_ended", "回合结束", ["round", "winner", "won", "reason", "ctScore", "tScore", "myScore", "enemyScore"]],
  ["bomb_planted", "炸弹下了", ["round", "seconds", "bomb"]],
  ["bomb_defused", "炸弹拆了", ["round"]],
  ["bomb_exploded", "炸弹炸了", ["round"]],
  ["halftime", "半场换边", ["ctScore", "tScore", "myScore", "enemyScore"]],
  ["match_point", "赛点", ["team", "ours", "ctScore", "tScore", "myScore", "enemyScore"]],
  ["match_ended", "比赛结束（这张图打完了）", ["map", "mode", "ctScore", "tScore", "myScore", "enemyScore", "result", "kills", "deaths", "assists", "mvps", "score", "match"]],
  ["my_death", "你阵亡了", ["round"]],
];

export const cs2Manifest: PluginManifest = {
  id: CS2_ID,
  name: "CS2",
  description: "CS2 这一局的比分、回合、你的数据和炸弹倒数；用 Valve 官方的游戏状态接口（往游戏的 cfg 目录写一个文件）",
  games: ["cs2"],
  adapter: "cs2",
  enabledByDefault: true,
  // 新的数据开关（以前没有）：只管事件，官方接口，没有风险说明
  sources: [{
    id: "gsi",
    name: "收 CS2 的数据",
    description: "在这台电脑的 127.0.0.1 上开一个端口，收 CS2 用 Valve 官方的游戏状态接口发来的比分、回合、你的数据和炸弹",
    enabledByDefault: true,
    risk: "",
  }],
  // 首页、卡片是插件自己的 MCP App（`bridge.pages`），合成的老清单里不再列页面（和桌面端一样）
  pages: [],
  agent: { overview: "", rule: "" },
  // 以前的五个推送成了自带的自动化“下包倒数”“赛点”“半场”“比赛结束”（ADR 068“推送怎么拆”；清单的 `pushes` 第 9b 期删了）
  events: EVENTS.map(([name, label, fields]) => ({
    type: `cs2.${name}`, label, needs: ["gsi"], data: Object.fromEntries(fields.map((f) => [f, f])),
  })),
};

/** 插件页要的、走插件桥的内置插件多出来的那些（和桌面端 `builtin::describe` 一样）。 */
export const cs2Bridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: [{ uri: HOME_PAGE, title: "CS2" }],
  cards: [{ uri: BOMB_CARD, title: "下包倒数" }, { uri: MATCH_CARD, title: "这一局" }],
  library: false,
  // 工具的显示名（清单 [[tools]] title）
  tools: [
    { name: "cs2.state", title: "看 CS2 这一局" },
    { name: "cs2.rounds", title: "看 CS2 每回合" },
    { name: "cs2.status", title: "CS2 页面的状态" },
    { name: "cs2.cfg", title: "写入游戏的配置文件" },
    { name: "cs2.cleanup", title: "删掉写进 CS2 的配置文件" },
  ],
  // 以前外壳里的三个地址 → 现在的（src/lib.rs 的 OLD_PAGES）
  oldPages: { "ui://kotone/cs2/home": HOME_PAGE, "ui://kotone/cs2/match": MATCH_CARD, "ui://kotone/cs2/bomb": BOMB_CARD },
};

/** 清单声明的设置（`[settings]`）：宿主照它画的表单（和桌面端 `plugin_settings_form` 回的一样）。 */
export function cs2SettingsForm() {
  return {
    plugin: CS2_ID,
    version: 1,
    groups: [],
    fields: [
      { key: `plugin.${CS2_ID}.${WRITE_CFG}`, kind: "boolean", label: "写入游戏的配置文件", description: "CS2 只把数据发给 cfg 目录里登记过的地址。开着时 Kotone 在那里放一个 gamestate_integration_kotone.cfg（只发到这台电脑上 Kotone 开的端口、带随机令牌）；关掉就删掉它（只删 Kotone 写的），Kotone 写之前那里原来有同名文件的放回去。CS2 开着时等它关了再写、删；写上以后要重新打开 CS2 才收得到数据。", default: true, required: false, common: true, tags: ["CS2", "GSI", "cfg", "配置文件"] },
    ],
    values: { [WRITE_CFG]: true },
    secrets: {},
  };
}
// i18n-ignore-end

/** 工具（和桌面端老表里的一格一格一样）：cs2.state 的结果在打的时候用“这一局”的卡片显示（以前的 ui://kotone/cs2/match）。 */
export const cs2Tools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  { name: "cs2.state", needs: [SOURCE], visibility: BOTH, page: MATCH_CARD },
  { name: "cs2.rounds", needs: [SOURCE], visibility: BOTH, page: null },
  { name: "cs2.status", needs: [], visibility: ["app"], page: null },
  { name: "cs2.cfg", needs: [], visibility: ["app"], page: null },
];

// i18n-ignore-start：示例数据和插件工具照 Rust 原样回的字（一直到文件末尾）
const PATH = "D:\\SteamLibrary\\steamapps\\common\\Counter-Strike Global Offensive\\game\\csgo\\cfg\\gamestate_integration_kotone.cfg";

function sampleMatch(): MatchView {
  const now = Date.now();
  const wins: [string, boolean, string][] = [
    ["CT", false, "elimination"], ["T", true, "bomb"], ["T", true, "elimination"], ["CT", false, "defuse"],
    ["T", true, "elimination"], ["T", true, "bomb"], ["CT", false, "time"],
  ];
  let ct = 0;
  let t = 0;
  const rounds = wins.map(([winner, won, reason], i) => {
    if (winner === "CT") ct++; else t++;
    return { round: i + 1, winner: winner as "CT" | "T", won, reason, ctScore: ct, tScore: t };
  });
  return {
    playing: true, over: false, map: "de_mirage", mapName: "荒漠迷城", mode: "competitive", modeName: "竞技",
    phase: "live", round: 8, ctScore: ct, tScore: t, myTeam: "T", myScore: t, enemyScore: ct, result: "",
    stats: { kills: 9, deaths: 5, assists: 2, mvps: 2, score: 21 },
    me: { health: 100, armor: 100, helmet: true, money: 3200, roundKills: 1, equipValue: 4700 },
    bomb: { round: 8, state: "planted", plantedAtMs: now - 12_000, explodesAtMs: now + 28_000, map: "de_mirage", mapName: "荒漠迷城" },
    rounds, updatedAtMs: now,
  };
}

function match(): string {
  return (globalThis as { __kotoneCs2Match?: string }).__kotoneCs2Match ?? "none";
}
function playing(): boolean {
  return match() === "live";
}

/** 数据开关“收 CS2 的数据”开着没有（`plugins.cs2.sources.gsi`，没存过是开着）。 */
async function dataOn(): Promise<boolean> {
  return (await getSettings()).plugins?.[CS2_ID]?.sources?.[SOURCE] !== false;
}

/** “写入游戏的配置文件”现在开着没有（`plugins.cs2.settings.write_cfg`，没存过是开着）。 */
async function writeCfg(): Promise<boolean> {
  const saved = (await getSettings()).plugins?.[CS2_ID]?.settings as Record<string, unknown> | undefined;
  return saved?.[WRITE_CFG] !== false;
}

/** `cs2.status` 的全份（和后端 plugin.rs 的 `status` 一样）。 */
function status(write: boolean, on: boolean): Record<string, unknown> {
  const connected = on && match() !== "none";
  const live = on && playing();
  return {
    enabled: true, dataOn: on, listening: on ? 23730 : null, bindError: "", connected, lastPostMs: connected ? Date.now() : 0, rejected: 0,
    // CS2 开没开和数据开关无关（插件照进程看）：关着数据开关、CS2 开着时 gameRunning 照样是 true（7b 审查：首页不该说要重启）
    gameRunning: match() !== "none", offReason: connected ? "" : on ? "dev:web" : "CS2 插件的数据开关“收 CS2 的数据”关着，Kotone 不收 CS2 的数据",
    cfg: { writeCfg: write, found: "dir", path: PATH, state: write ? "written" : "absent", error: "", port: 23730 },
    match: live ? sampleMatch() : { playing: false, connected, phase: connected ? "menu" : "", updatedAtMs: 0, lastMatch: null },
  };
}

/** 工具的回答（和走插件桥的一样：content 是那个对象的一段字，对象在 structuredContent）。 */
function json(value: unknown): PluginToolResult {
  return { content: JSON.stringify(value), structuredContent: value };
}

export async function cs2Call(tool: string, args: Record<string, unknown>): Promise<PluginToolResult | null> {
  switch (tool) {
    case "cs2.status":
      return json(status(await writeCfg(), await dataOn()));
    case "cs2.cfg": {
      const write = args.write === true;
      await updateSettings({ plugins: { [CS2_ID]: { settings: { [WRITE_CFG]: write } } } } as Parameters<typeof updateSettings>[0]);
      return json({ ...status(write, await dataOn()), status: "ok" });
    }
    case "cs2.state":
      if (!(await dataOn())) return { content: { status: "disabled", text: `${cs2Manifest.name}插件的“${cs2Manifest.sources[0].name}”关着` } };
      // 在打：给她的短的在 content，这一局在 structuredContent（和后端 `state_tool` 一样）；没在打：一个对象
      return playing()
        ? { content: JSON.stringify({ status: "ok" }), structuredContent: sampleMatch() }
        : json({ status: "no_data", text: "dev:web" });
    case "cs2.rounds":
      if (!(await dataOn())) return { content: { status: "disabled", text: `${cs2Manifest.name}插件的“${cs2Manifest.sources[0].name}”关着` } };
      return json(playing() ? { status: "ok", rounds: sampleMatch().rounds } : { status: "no_data", text: "dev:web" });
    default:
      return null;
  }
}
// i18n-ignore-end
