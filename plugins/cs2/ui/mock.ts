// dev:web（浏览器预览、Playwright）里的 CS2 插件（第 4 步 7a 起走插件桥）：清单照桌面端合成的老清单（plugins/host/builtin.rs 的
// `BridgePlugin::new`：名字、说明、默认开、数据开关“收 CS2 的数据”照 plugin.toml；三个页面 7a 还在外壳里，老清单照列；以前的五个
// 推送成了自带的四条自动化，`pushes` 空），插件页要的 `bridge`（翻译、没有插件自己的页面）和清单声明的设置表单（写入游戏的配置
// 文件）；工具照后端回（走插件桥以后 content 是一段字，页面要的对象在 structuredContent）：`cs2.status` / `cs2.cfg` 用一个假的 cfg
// 目录（不碰任何真东西），`cs2.state` / `cs2.rounds` 用一局合成的数据。“写入游戏的配置文件”和真的一样存在
// `plugins.cs2.settings.write_cfg`（设置表单和页面上的开关是同一个）。
// 测试用 `window.__kotoneCs2Match = "live" | "none"` 切有没有在打。apps/desktop/src/lib/ipc/pluginsMock.ts 引它。
// 第 4 步 7b 首页、卡片搬进插件（MCP App）时这里跟着换。
import zh from "../messages/zh-CN.json";
import en from "../messages/bridge/en.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";
import { getSettings, updateSettings } from "$lib/ipc/browserMock";
import type { Cs2Status, MatchView } from "./cs2";

const text = zh as Record<string, string>;
const BOTH: PluginVisibility[] = ["model", "app"];
const CS2_ID = "cs2";
const WRITE_CFG = "write_cfg";

// i18n-ignore-start：插件 crate 自己的字（清单里的中文就是键，英文在 messages/bridge/en.json），到设置表单为止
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
  // 7a 还在外壳里的三个页面（老清单照列；标题照旧用外壳的文案）
  pages: [
    { uri: "ui://kotone/cs2/home", title: text.plugin_cs2_name, needs: [] },
    { uri: "ui://kotone/cs2/match", title: text.plugin_cs2_section_match, needs: [] },
    { uri: "ui://kotone/cs2/bomb", title: text.plugin_cs2_card_bomb_title, needs: [] },
  ],
  agent: { overview: "", rule: "" },
  // 以前的五个推送成了自带的自动化“下包倒数”“赛点”“半场”“比赛结束”（ADR 068“推送怎么拆”）
  pushes: [],
  events: EVENTS.map(([name, label, fields]) => ({
    type: `cs2.${name}`, label, needs: ["gsi"], data: Object.fromEntries(fields.map((f) => [f, f])),
  })),
};

/** 插件页要的、走插件桥的内置插件多出来的那些（和桌面端 `builtin::describe` 一样）：7a 没有插件自己的页面。 */
export const cs2Bridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: [],
  library: false,
  // 工具的显示名（清单 [[tools]] title）
  tools: [
    { name: "cs2.state", title: "看 CS2 这一局" },
    { name: "cs2.rounds", title: "看 CS2 每回合" },
    { name: "cs2.status", title: "CS2 页面的状态" },
    { name: "cs2.cfg", title: "写入游戏的配置文件" },
    { name: "cs2.cleanup", title: "删掉写进 CS2 的配置文件" },
  ],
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

export const cs2Tools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  // 以前结果用“这一局”页面显示（page = ui://kotone/cs2/match）；7a 起新清单的工具没有这一格（7b 跟着页面做）
  { name: "cs2.state", needs: [], visibility: BOTH, page: null },
  { name: "cs2.rounds", needs: [], visibility: BOTH, page: null },
  { name: "cs2.status", needs: [], visibility: ["app"], page: null },
  { name: "cs2.cfg", needs: [], visibility: ["app"], page: null },
];

// i18n-ignore-start：示例数据（一直到 sampleMatch 结束）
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
// i18n-ignore-end

function playing(): boolean {
  return ((globalThis as { __kotoneCs2Match?: string }).__kotoneCs2Match ?? "none") === "live";
}

/** “写入游戏的配置文件”现在开着没有（`plugins.cs2.settings.write_cfg`，没存过是开着）。 */
async function writeCfg(): Promise<boolean> {
  const saved = (await getSettings()).plugins?.[CS2_ID]?.settings as Record<string, unknown> | undefined;
  return saved?.[WRITE_CFG] !== false;
}

function status(write: boolean): Cs2Status {
  const live = playing();
  return {
    enabled: true, listening: 23730, bindError: "", connected: live, lastPostMs: live ? Date.now() : 0, rejected: 0, gameRunning: live,
    cfg: { writeCfg: write, found: "dir", path: PATH, state: write ? "written" : "absent", error: "", port: 23730 },
    match: live ? sampleMatch() : { playing: false, connected: false, lastMatch: null },
  };
}

/** 工具的回答（和走插件桥的一样：content 是那个对象的一段字，对象在 structuredContent）。 */
function json(value: unknown): PluginToolResult {
  return { content: JSON.stringify(value), structuredContent: value };
}

export async function cs2Call(tool: string, args: Record<string, unknown>): Promise<PluginToolResult | null> {
  switch (tool) {
    case "cs2.status":
      return json(status(await writeCfg()));
    case "cs2.cfg": {
      const write = args.write === true;
      await updateSettings({ plugins: { [CS2_ID]: { settings: { [WRITE_CFG]: write } } } } as Parameters<typeof updateSettings>[0]);
      return json({ ...status(write), status: "ok" });
    }
    case "cs2.state":
      // 在打：给她的短的在 content，这一局在 structuredContent（和后端 `state_tool` 一样）；没在打：一个对象
      return playing()
        ? { content: JSON.stringify({ status: "ok" }), structuredContent: sampleMatch() }
        : json({ status: "no_data", text: "dev:web" });
    case "cs2.rounds":
      return json(playing() ? { status: "ok", rounds: sampleMatch().rounds } : { status: "no_data", text: "dev:web" });
    default:
      return null;
  }
}
