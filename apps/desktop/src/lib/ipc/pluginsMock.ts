/**
 * dev:web 的插件后端（ADR 038）：照桌面端 `plugins.rs` 列出内置插件、按设置现算开关、
 * 插件页面调工具。清单的文字从插件自己的文案读（plugins/<id>/messages/zh-CN.json），和 plugin.toml 一致
 * （插件的 Rust 测试对过）。英雄联盟的工具返回示例数据（lolMock.ts），页面和聊天卡片照真的显示；
 * 同传（第 4 步 6a 起走插件桥，默认开；6b 起首页是插件自己的 MCP App）照 plugins/interpreter/ui/mock.ts：首页的“开始”跑插件带的自动化，
 * 聊天里放那句 `ask()` 的系统消息、她的后台开一路（模拟的）；“停止”调 interpreter.stop。
 * 游戏库（走插件桥的内置插件，ADR 069 第 4 期）的清单、工具和页面照插件 crate（plugins/game-library/ui/mock.ts），列表里多一个
 * `bridge`（翻译、页面、是不是游戏库），和桌面端 `builtin::describe` 一样。语音输入（ADR 070 第 1 期，也走插件桥）同样照它自己的
 * plugins/voice-input/ui/mock.ts：识别记录、文字处理两页。游戏语音（第 4 步 3c 起也走插件桥，默认关）照 plugins/game-voice/ui/mock.ts：
 * 首页和“她对队友说了”的卡片，驱动、默认麦克风是模拟的；页面上的“说一句”经地基的入口 `game_voice.say`。网易云音乐（第 4 步 4b
 * 起也走插件桥，默认开）照 plugins/music/ui/mock.ts：音乐页、侧栏的小播放条、“登录过期”卡片，网易云和播放器是模拟的。原神（第 4 步 5a
 * 起也走插件桥，默认关）照 plugins/genshin/ui/mock.ts：首页和“BetterGI 任务进度”的卡片（5b 起是插件自己的 MCP App），BetterGI 是模拟的。
 * CS2（第 4 步 7a 起也走插件桥，默认开）照 plugins/cs2/ui/mock.ts：首页和“下包倒数”“这一局”两种卡片（7b 起是插件自己的 MCP App），
 * cfg 目录是假的。
 */
import lolZh from "../../../../../plugins/lol/messages/zh-CN.json";
import type { PluginInfo, PluginManifest, PluginToolResult, PluginVisibility } from "../plugins";
import type { GrantChange, PluginGrants } from "../pluginGrants";
import { getSettings, updateSettings } from "./browserMock";
import { remoteCall, remotePage, remotePlugins } from "./mcpServersMock";
import { CS2_PAGES, cs2Bridge, cs2Call, cs2Manifest, cs2SettingsForm, cs2Tools } from "$plugins/cs2/ui/mock";
import { GENSHIN_PAGES, genshinBridge, genshinCall, genshinManifest, genshinSettingsForm, genshinTools } from "$plugins/genshin/ui/mock";
import { GAME_LIBRARY_PAGE, gameLibraryBridge, gameLibraryCall, gameLibraryManifest, gameLibraryTools } from "$plugins/game-library/ui/mock";
import {
  GAME_VOICE_AUTOMATIONS, GAME_VOICE_PAGES, gameVoiceBridge, gameVoiceCall, gameVoiceManifest, gameVoiceRunAutomation, gameVoiceSettingsForm,
  gameVoiceTools,
} from "$plugins/game-voice/ui/mock";
import {
  VOICE_INPUT_PAGES, voiceInputBridge, voiceInputCall, voiceInputManifest, voiceInputSettingsForm, voiceInputTools,
} from "$plugins/voice-input/ui/mock";
import {
  INTERPRETER_AUTOMATIONS, INTERPRETER_PAGES, interpreterBridge, interpreterCall, interpreterManifest, interpreterRunAutomation,
  interpreterSettingsForm, interpreterTools,
} from "$plugins/interpreter/ui/mock";
/** 测试往同传首页“最近听到的”里放一句原文（plugins/interpreter/ui/mock.ts）。 */
export { interpreterHeard } from "$plugins/interpreter/ui/mock";
import {
  MUSIC_CSP, MUSIC_PAGES, musicBridge, musicCall, musicManifest, musicSettingsForm, musicTools, musicTurnedOff,
} from "$plugins/music/ui/mock";
import {
  findSamplePlayer, sampleGame, sampleHistory, sampleMatch, samplePlayer, sampleSummary, sampleToday, type SamplePhase,
} from "./lolMock";
import {
  findSampleChampion, sampleChampionList, sampleChampionMayhem, sampleChampionRift, sampleChampSelect, sampleTierMayhem,
  sampleTierRift,
} from "./lolStatsMock";
import {
  PAGE_AUGMENT_OCR, PAGE_AUGMENT_PICK, PAGE_CHAMP_SELECT, PAGE_CHAMPION, PAGE_ENEMY_BUILD, PAGE_GAME, PAGE_LOL_HOME, PAGE_MATCH,
  PAGE_PLAYER, PAGE_TIER, PAGE_TODAY,
} from "$plugins/lol/ui/types";

const lol: PluginManifest = {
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
  pages: [
    { uri: PAGE_LOL_HOME, title: lolZh.plugin_lol_page_home, needs: [] },
    { uri: PAGE_MATCH, title: lolZh.plugin_lol_page_match, needs: ["client"] },
    { uri: PAGE_PLAYER, title: lolZh.plugin_lol_page_player, needs: ["client"] },
    { uri: PAGE_GAME, title: lolZh.plugin_lol_page_game, needs: ["client"] },
    { uri: PAGE_CHAMPION, title: lolZh.plugin_lol_page_champion, needs: ["stats"] },
    { uri: PAGE_TIER, title: lolZh.plugin_lol_page_tier, needs: ["stats"] },
    // 只在推送里出现的两张卡片（ADR 043 D7）
    { uri: PAGE_CHAMP_SELECT, title: lolZh.plugin_lol_page_champ_select, needs: ["stats"] },
    { uri: PAGE_AUGMENT_OCR, title: lolZh.plugin_lol_page_augment_ocr, needs: ["stats"] },
    // 进房间或排队时的“今天的状态”（ADR 043 B 轮）
    { uri: PAGE_TODAY, title: lolZh.plugin_lol_page_today, needs: ["client"] },
    // 海斗三选一的卡片（ADR 043 D7 的 2026-11-26 晚修订）、你阵亡时对面的装备（B 轮）
    { uri: PAGE_AUGMENT_PICK, title: lolZh.plugin_lol_page_augment_pick, needs: ["stats"] },
    { uri: PAGE_ENEMY_BUILD, title: lolZh.plugin_lol_page_enemy_build, needs: ["client"] },
    { uri: "ui://kotone/lol/settings", title: lolZh.plugin_lol_tab_settings, needs: [] },
  ],
  agent: { overview: "", rule: "" },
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
  // 内置推送（ADR 043 D4）第 4 步 8b 删光了：对局中的六条（8b-1）、卡片那五条（8b-2）都成了自带的自动化（plugins/lol/automations/*.luau）
  pushes: [],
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

interface MockTool { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }
const BOTH: PluginVisibility[] = ["model", "app"];
const TOOLS: Record<string, MockTool[]> = {
  lol: [
    { name: "lol.match", needs: ["client"], visibility: BOTH, page: null },
    { name: "lol.spell", needs: ["client"], visibility: BOTH, page: null },
    { name: "lol.scout", needs: ["client"], visibility: BOTH, page: PAGE_MATCH },
    { name: "lol.player", needs: ["client"], visibility: BOTH, page: PAGE_PLAYER },
    { name: "lol.history", needs: ["client"], visibility: ["app"], page: null },
    { name: "lol.game", needs: ["client"], visibility: ["app"], page: PAGE_GAME },
    { name: "lol.champion", needs: ["stats"], visibility: BOTH, page: PAGE_CHAMPION },
    { name: "lol.tier", needs: ["stats"], visibility: BOTH, page: PAGE_TIER },
    { name: "lol.client", needs: ["client", "control"], visibility: BOTH, page: null },
    { name: "lol.champions", needs: [], visibility: ["app"], page: "ui://kotone/lol/settings" },
    // 来源标签换来源（ADR 043 D8）：只给页面，写 plugins.lol.settings.sourceFor
    { name: "lol.source", needs: [], visibility: ["app"], page: null },
    { name: "lol.augment_ocr", needs: ["stats"], visibility: ["app"], page: PAGE_AUGMENT_OCR },
    // 四张大卡片的数据（ADR 068 第 8a 期，只给页面）：自带的自动化放的卡片只带 {kind, key}，旧页面用它取（8b-2）
    { name: "lol.card", needs: ["client"], visibility: ["app"], page: null },
    // 选人卡片上的一键导入（ADR 043 B 轮）：只给页面，要“操作客户端”（默认关）
    { name: "lol.import", needs: ["client", "control"], visibility: ["app"], page: null },
  ],
  "game-voice": gameVoiceTools,
  music: musicTools,
  cs2: cs2Tools,
  genshin: genshinTools,
  "game-library": gameLibraryTools,
  "voice-input": voiceInputTools,
  interpreter: interpreterTools,
};

const MANIFESTS: PluginManifest[] = [lol, cs2Manifest, genshinManifest, gameVoiceManifest, musicManifest, interpreterManifest, gameLibraryManifest, voiceInputManifest];

/** 走插件桥的内置插件：`plugins_list` 里多出来的 `bridge`（和桌面端 `builtin::describe` 一样）、它的工具。 */
const BRIDGED: Record<string, {
  manifest: PluginManifest;
  bridge: unknown;
  call: (tool: string, args: Record<string, unknown>) => PluginToolResult | null | Promise<PluginToolResult | null>;
  /** 清单里声明了设置的：后端 `plugin_settings_form` 回的那份表单。 */
  settingsForm?: () => unknown;
}> = {
  [gameLibraryManifest.id]: { manifest: gameLibraryManifest, bridge: gameLibraryBridge, call: gameLibraryCall },
  [voiceInputManifest.id]: { manifest: voiceInputManifest, bridge: voiceInputBridge, call: voiceInputCall, settingsForm: voiceInputSettingsForm },
  // 工具读插件现在的设置（宿主的表单存进 `plugins.game-voice.settings`，和桌面端一样）
  [gameVoiceManifest.id]: {
    manifest: gameVoiceManifest, bridge: gameVoiceBridge, settingsForm: gameVoiceSettingsForm,
    call: async (tool, args) => gameVoiceCall(tool, args, (await getSettings()).plugins?.[gameVoiceManifest.id]?.settings ?? {}),
  },
  [musicManifest.id]: { manifest: musicManifest, bridge: musicBridge, call: musicCall, settingsForm: musicSettingsForm },
  // CS2（第 4 步 7a 起走插件桥；首页、卡片 7b 才搬进插件，还是外壳里的 Svelte）
  [cs2Manifest.id]: { manifest: cs2Manifest, bridge: cs2Bridge, call: cs2Call, settingsForm: cs2SettingsForm },
  // 原神（第 4 步 5a 起走插件桥；5b 起首页、卡片都是插件自己的 MCP App）
  [genshinManifest.id]: { manifest: genshinManifest, bridge: genshinBridge, call: genshinCall, settingsForm: genshinSettingsForm },
  // 同传（第 4 步 6a 起走插件桥；6b 起首页是插件自己的 MCP App，设置由清单声明）
  [interpreterManifest.id]: { manifest: interpreterManifest, bridge: interpreterBridge, call: interpreterCall, settingsForm: interpreterSettingsForm },
};

/** 预览里走插件桥的内置插件自己带的设置表单（插件 id → `{ form }`，`pluginSettings` 的预览当作后端回的）。 */
export function previewSettingsForms(): Record<string, { form: unknown }> {
  return Object.fromEntries(
    Object.entries(BRIDGED).flatMap(([id, b]) => (b.settingsForm ? [[id, { form: b.settingsForm() }]] : [])),
  );
}

/** 插件开着没有（设置里写了按设置，没写按清单的默认）。 */
async function enabled(manifest: PluginManifest): Promise<boolean> {
  return (await getSettings()).plugins?.[manifest.id]?.enabled ?? manifest.enabledByDefault;
}

/** 插件发给界面的事件（真的是 `kotone://plugin`）：预览里没有插件发（网易云的页面第 4 步 4b 起自己读状态）。 */
export function subscribe(_plugin: string, _event: string, _callback: (payload: unknown) => void): () => void {
  return () => {};
}

/** 设置变了（插件开关）：和桌面端一样，关掉放歌插件就停下。 */
export async function settingsChanged(): Promise<void> {
  if (!(await enabled(musicManifest))) musicTurnedOff();
}

export async function listPlugins(): Promise<PluginInfo[]> {
  const settings = await getSettings();
  // 第三方插件（MCP 方案第 2 期）接在内置的后面，和桌面端 plugins::list 一样
  const remote = await remotePlugins();
  return MANIFESTS.map((manifest): PluginInfo => {
    const config = settings.plugins?.[manifest.id] ?? {};
    const enabled = config.enabled ?? manifest.enabledByDefault;
    const sources = Object.fromEntries(manifest.sources.map((s) => [s.id, enabled && (config.sources?.[s.id] ?? s.enabledByDefault)]));
    const bridged = BRIDGED[manifest.id];
    const bridge = bridged ? { bridge: structuredClone(bridged.bridge) } : {};
    // 第 4 步 8b 起没有插件带推送了（宿主画的“推送”一节 8d 才删）：测试用 window.__kotonePluginPushes[<插件>] 放几条，看那一节照旧能用
    const seededPushes = (globalThis as { __kotonePluginPushes?: Record<string, PluginManifest["pushes"]> }).__kotonePluginPushes?.[manifest.id];
    return {
      ...bridge,
      manifest: seededPushes ? { ...structuredClone(manifest), pushes: structuredClone(seededPushes) } : structuredClone(manifest),
      // 「插件信息」里宿主统一填的（和桌面端 plugins::builtin_about 一样）
      about: {
        author: "Kotone",
        repository: `https://github.com/l1veIn/kotone/tree/main/plugins/${manifest.id}`,
        license: "MIT",
        version: __APP_VERSION__,
        notices: "https://github.com/l1veIn/kotone/blob/main/THIRD_PARTY_NOTICES.md",
      },
      enabled,
      sources,
      tools: (TOOLS[manifest.id] ?? []).map((t) => ({
        name: t.name,
        visibility: [...t.visibility],
        page: t.page,
        available: enabled && t.needs.every((n) => sources[n]),
      })),
    };
  }).concat(remote);
}

/** 和真的一样：工具要的数据开关关着时只回一句“已关闭”。 */
async function sourceOff(source: string): Promise<boolean> {
  const settings = await getSettings();
  const config = settings.plugins?.lol ?? {};
  const spec = lol.sources.find((s) => s.id === source);
  return (config.enabled ?? true) === false || (config.sources?.[source] ?? spec?.enabledByDefault ?? true) === false;
}

/** 预览里插件工具被调过的记录（测试看 App 调工具时宿主绑定的是哪个插件）：`window.__kotonePluginCalls`。
 * 开发服务器热更新过这个文件时，页面里可能有两份这个模块（带不同的 `?t=`）：两份记进同一个数组，不互相盖掉。 */
const calls: { plugin: string; tool: string }[] = typeof window !== "undefined"
  ? ((window as unknown as { __kotonePluginCalls?: { plugin: string; tool: string }[] }).__kotonePluginCalls ??= [])
  : [];

/** 页面跑本插件带的一条自动化时调的名字（和 mcpApps.ts 的 `PAGE_RUN_AUTOMATION`、后端 `automation::grants::PAGE_RUN` 一样）。 */
const PAGE_RUN = "kotone.automation.run";

/** 预览里页面真的跑得了的、插件带的自动化（插件 id → 自动化 id → 默认开没开、名字）：游戏语音的“试说一句”（3c），同传的“开始听队友”
 * “开始翻我说的话”（6b，和 automations/*.luau 头部的 default_enabled、name 一样）。别的插件带的预览里不在页面上跑。 */
const PAGE_AUTOMATIONS: Record<string, { list: string[]; defaults: Record<string, boolean>; names: Record<string, string> }> = {
  [gameVoiceManifest.id]: { list: GAME_VOICE_AUTOMATIONS, defaults: {}, names: {} },
  // i18n-ignore-start：插件自带的自动化的名字（.luau 头部原文，后端照它写进系统消息）
  [interpreterManifest.id]: { list: INTERPRETER_AUTOMATIONS, defaults: { listen: true, speak: false }, names: { listen: "开始听队友", speak: "开始翻我说的话" } },
  // i18n-ignore-end
};

export async function pluginCall(plugin: string, tool: string, args: Record<string, unknown>): Promise<PluginToolResult> {
  calls.push({ plugin, tool });
  // 页面跑本插件带的一条自动化（和桌面端 plugins::call_from_page / automation::grants::page_run 一样：只能是页面所属插件自己带的，
  // 插件开着、那一条开着才跑；记为玩家在页面上点的）。预览里真的跑的见 PAGE_AUTOMATIONS；实例没放进预览的照 .luau 的默认开没开
  if (tool === PAGE_RUN) {
    const automation = typeof args.automation === "string" ? args.automation.trim() : "";
    if (!automation || automation.includes(".")) throw new Error(`a page of ${plugin} can only run its own automations`);
    const own = PAGE_AUTOMATIONS[plugin];
    if (!own?.list.includes(automation)) throw new Error(`${plugin} has no automation ${plugin}.${automation}`);
    const manifest = MANIFESTS.find((m) => m.id === plugin)!;
    if (!(await enabled(manifest))) throw new Error(`${plugin} is off`);
    const { previewInstanceState } = await import("../automation");
    const instance = previewInstanceState(`${plugin}.${automation}`);
    if (!(instance ? instance.enabled : own.defaults[automation] ?? true)) throw new Error(`${plugin}.${automation} is off`);
    // 会叫她的那一条（同传的两条都 ask()），这个插件今天叫她的次数用完了：不跑，回 LIMIT_REACHED 开头的原因（和后端
    // automation::grants::page_asks_left 一样；预览里“今天叫了几次 / 每天最多几次”照测试放的 __kotonePluginGrantsSeed）
    const asks = plugin === interpreterManifest.id ? grantsSeed.find((g) => g.plugin === plugin)?.asks : undefined;
    if (asks && asks.today >= asks.limit) {
      // i18n-ignore-start：后端回的原因（automation::grants::page_asks_left 原文）
      throw new Error(`LIMIT_REACHED：这个插件的自动化今天叫她的次数用完了（每天最多 ${asks.limit} 次，插件的设置里能改）`);
      // i18n-ignore-end
    }
    if (plugin === interpreterManifest.id) return interpreterRunAutomation(automation, own.names[automation] ?? automation);
    return gameVoiceRunAutomation(automation, instance?.values ?? {}, (await getSettings()).plugins?.[plugin]?.settings ?? {});
  }
  const spec = (TOOLS[plugin] ?? []).find((t) => t.name === tool);
  if (!spec) {
    // 第三方插件（预览里是 mcpServersMock 的服务器）：只调它自己的、给页面的工具（和后端 plugins::call_from_page 一样）
    if (!tool.startsWith(`${plugin}.`)) throw new Error(`${plugin}: ${tool}`);
    const remote = await remoteCall(plugin, tool, args);
    if (remote) return remote;
    throw new Error(`${plugin}: ${tool}`);
  }
  const bridged = BRIDGED[plugin];
  if (bridged) {
    if (!(await enabled(bridged.manifest))) throw new Error(`${plugin} is off`);
    const result = await bridged.call(tool, args);
    if (result) return result;
    throw new Error(`${plugin}: ${tool}`);
  }
  if (plugin !== "lol") return { content: { status: "error", text: tool } };
  for (const needs of spec.needs) {
    if (await sourceOff(needs)) {
      const name = lol.sources.find((s) => s.id === needs)?.name ?? needs;
      return { content: { status: "disabled", text: name } };
    }
  }
  switch (tool) {
    case "lol.champions":
      return { content: { status: "ok" }, structuredContent: { champions: sampleChampionList() }, ui: { uri: "ui://kotone/lol/settings" } };
    case "lol.augment_ocr": {
      // 预览里不真的下载：点“下载”马上算下好了，点“不用”记下（和真的一样回卡片的数据）；问现在的样子时测试可以用
      // window.__kotoneLolOcrState 换（看卡片打开时先问一次，8b-2 审查后）
      const action = typeof args.action === "string" ? args.action : "status";
      const now = (globalThis as { __kotoneLolOcrState?: string }).__kotoneLolOcrState ?? "ask";
      const state = action === "download" ? "ready" : action === "decline" ? "declined" : now;
      const card = state === "declined" ? { state } : { state, model: "PP-OCRv5 mobile", sizeMb: state === "ask" ? 21 : 0 };
      return { content: { status: "ok", text: state }, structuredContent: card, ui: { uri: PAGE_AUGMENT_OCR } };
    }
    case "lol.card": {
      // 预览里没有客户端：按 kind 给示例数据（和以前推送的卡片数据同一种）；测试可以用 window.__kotoneLolCards["<kind>:<key>"]
      // 换成自己的一份（看原地更新时页面再取），写成 null 是插件说取不到（存下的那一刻也没了：页面显示卡片上那一行字）
      const kind = String(args.kind ?? "");
      const key = args.key === undefined || args.key === null ? "" : String(args.key);
      const seeded = (globalThis as { __kotoneLolCards?: Record<string, unknown> }).__kotoneLolCards?.[`${kind}:${key}`];
      const data = seeded !== undefined ? seeded
        : kind === "opening" ? sampleMatch("loading")
        : kind === "summary" ? sampleSummary(Number(key) || undefined)
        : kind === "today" ? sampleToday(5, key || undefined)
        : kind === "champ_select" ? sampleChampSelect()
        : null;
      if (!data) return { content: { status: "not_found", text: kind }, structuredContent: { status: "not_found", reason: seeded === null ? "not_kept" : "no_card" } };
      return { content: { status: "ok", kind, key }, structuredContent: data };
    }
    case "lol.import": {
      // 预览里没有客户端：照真的回答写了什么（符文页新建、出装方案写好、召唤师技能换好）
      // i18n-ignore-start：示例数据
      const name = "Kotone 亚索 中路";
      // i18n-ignore-end
      return { content: {
        status: "ok", text: "dev:web", champion: 157, name,
        runes: { result: "created", name },
        items: { result: "written", name, blocks: 5 },
        spells: { result: "written", spells: [4, 14] },
      } };
    }
    case "lol.client":
      // 预览里没有客户端：照真的回答“现在不在这个阶段”
      return { content: { status: "not_now", text: "dev:web" } };
    case "lol.champion": {
      const query = typeof args.champion === "string" ? args.champion : "";
      const champion = findSampleChampion(query);
      if (!champion) return { content: { status: "not_found", text: query } };
      // 来源（ADR 043 D8）：参数里写了用参数的，不然用玩家选的（plugins.lol.settings.sourceFor），OP.GG 关着退回默认
      const mayhem = args.mode === "mayhem";
      const kind = mayhem ? "mayhemAugments" : "rift";
      const opggOn = !(await sourceOff("opgg"));
      const picked = ((await getSettings()).plugins?.lol?.settings as { sourceFor?: Record<string, string> } | undefined)?.sourceFor?.[kind];
      const asked = typeof args.source === "string" ? args.source : picked;
      const opgg = asked === "opgg" && opggOn;
      const data = mayhem
        ? sampleChampionMayhem(champion, opgg ? "opgg" : "aramhex", opggOn)
        : sampleChampionRift(champion, typeof args.lane === "string" && args.lane ? args.lane : "TOP", opgg ? "opgg" : "qq101", opggOn);
      return { content: { status: "ok", text: champion.label }, structuredContent: data, ui: { uri: PAGE_CHAMPION } };
    }
    case "lol.source": {
      const kind = String(args.kind ?? "");
      const source = String(args.source ?? "");
      const options: Record<string, string[]> = { rift: ["qq101", "opgg"], mayhemAugments: ["aramhex", "opgg"] };
      if (!options[kind]?.includes(source)) return { content: { status: "error", text: `${kind}: ${source}` } };
      const lolSettings = ((await getSettings()).plugins?.lol?.settings ?? {}) as { sourceFor?: Record<string, string> };
      const sourceFor = { ...(lolSettings.sourceFor ?? {}), [kind]: source };
      await updateSettings({ plugins: { lol: { settings: { ...lolSettings, sourceFor } } } } as never);
      return { content: { status: "ok", kind, source } };
    }
    case "lol.tier": {
      const data = args.mode === "mayhem" ? sampleTierMayhem() : sampleTierRift(typeof args.lane === "string" ? args.lane : undefined);
      return { content: { status: "ok", text: "tier" }, structuredContent: data, ui: { uri: PAGE_TIER } };
    }
    case "lol.scout": {
      // 预览和测试切阶段：window.__kotoneLolPhase（none = 不在对局里）
      const phase = (globalThis as { __kotoneLolPhase?: string }).__kotoneLolPhase ?? "loading";
      if (phase === "none") return { content: { status: "not_in_game", reason: "not_in_game", text: "dev:web" } };
      return { content: { status: "ok", text: "scout" }, structuredContent: sampleMatch(phase as SamplePhase), ui: { uri: PAGE_MATCH } };
    }
    case "lol.player": {
      const query = typeof args.player === "string" ? args.player : "";
      const id = typeof args.puuid === "string" ? args.puuid : query ? findSamplePlayer(query) : undefined;
      if (id === null) return { content: { status: "not_found", text: query } };
      const data = samplePlayer(id);
      if (args.includeProfileBackground === true && !id && !query) {
        data.profileBackground = "/lol-game-data/assets/ASSETS/Characters/Irelia/Skins/Base/Images/irelia_splash_uncentered_0.jpg";
      }
      return { content: { status: "ok", text: data.riotId }, structuredContent: data, ui: { uri: PAGE_PLAYER } };
    }
    case "lol.history": {
      const { puuid, offset, pageSize } = args;
      if (typeof puuid !== "string" || typeof offset !== "number" || !Number.isSafeInteger(offset) || offset < 0 ||
        (pageSize !== 10 && pageSize !== 20)) return { content: { status: "error", text: "Invalid history page" } };
      return { content: { status: "ok" }, structuredContent: sampleHistory(puuid, offset, pageSize) };
    }
    case "lol.game": {
      const gameId = Number(args.gameId);
      if (!Number.isFinite(gameId) || gameId <= 0) return { content: { status: "error", text: "gameId" } };
      return { content: { status: "ok", gameId }, structuredContent: sampleGame(gameId), ui: { uri: PAGE_GAME } };
    }
    default:
      return { content: { status: "not_in_game", text: "dev:web" } };
  }
}

// ---------- 插件的 MCP App（ADR 039 D5） ----------

/** 做成 App 的页面（和 plugins/lol/src/app.rs 的 APP_PAGES 一致）和它们要的数据开关（plugin.toml 的 pages.needs）。
 * 三处（这里、plugins/lol/ui/index.ts 的 `app: true`、Rust）对不上时桌面端的 Rust 测试
 * `plugins::host::apps::tests::app_pages_agree_with_the_frontend` 报错。 */
const APP_PAGES: Record<string, string | null> = {
  [PAGE_LOL_HOME]: null,
  [PAGE_MATCH]: "client", [PAGE_PLAYER]: "client", [PAGE_GAME]: "client", [PAGE_CHAMPION]: "stats", [PAGE_TIER]: "stats",
  [PAGE_CHAMP_SELECT]: "stats", [PAGE_AUGMENT_OCR]: "stats", [PAGE_TODAY]: "client",
  [PAGE_AUGMENT_PICK]: "stats", [PAGE_ENEMY_BUILD]: "client",
};
/** 预览里代理路径的“密钥”（真的是每次启动随机的 64 位十六进制）。 */
const MOCK_KEY = "0000feed";

/** 预览的 App 地址：沙盒代理页和 App 由 Vite 开发服务器旁边的一个小服务照回环代理的路径给（vite.config.ts 的
 * mcpAppsDevServer），和真的一样在 127.0.0.1 的另一个端口上（另一个源，和 Kotone 的页面隔开）。 */
async function appBase(): Promise<string> {
  const { origin } = (await (await fetch("/__kotone/app-proxy")).json()) as { origin: string };
  return `${origin}/${MOCK_KEY}`;
}

/** `plugin_app`：和真的一样，插件或页面要的数据开关关着、页面不是 App 时报错。第三方插件（不是 `ui://kotone/` 的地址）的
 * 页面按“哪个服务器给的”认（`plugin` 写了就只看它），代理路径里放它的 slug。 */
export async function pluginApp(uri: string, plugin?: string | null): Promise<{ plugin: string; uri: string; sandboxUrl: string; ui: Record<string, unknown> }> {
  if (uri === GAME_LIBRARY_PAGE && (!plugin || plugin === gameLibraryManifest.id)) {
    if (!(await enabled(gameLibraryManifest))) throw new Error(`${uri} is off`);
    return { plugin: gameLibraryManifest.id, uri, sandboxUrl: `${await appBase()}/sandbox/game-library/main`, ui: {} };
  }
  if (uri in VOICE_INPUT_PAGES && (!plugin || plugin === voiceInputManifest.id)) {
    if (!(await enabled(voiceInputManifest))) throw new Error(`${uri} is off`);
    return { plugin: voiceInputManifest.id, uri, sandboxUrl: `${await appBase()}/sandbox/voice-input/${VOICE_INPUT_PAGES[uri]}`, ui: {} };
  }
  if (uri in GAME_VOICE_PAGES && (!plugin || plugin === gameVoiceManifest.id)) {
    if (!(await enabled(gameVoiceManifest))) throw new Error(`${uri} is off`);
    return { plugin: gameVoiceManifest.id, uri, sandboxUrl: `${await appBase()}/sandbox/game-voice/${GAME_VOICE_PAGES[uri]}`, ui: {} };
  }
  if (uri in CS2_PAGES && (!plugin || plugin === cs2Manifest.id)) {
    if (!(await enabled(cs2Manifest))) throw new Error(`${uri} is off`);
    return { plugin: cs2Manifest.id, uri, sandboxUrl: `${await appBase()}/sandbox/cs2/${CS2_PAGES[uri]}`, ui: {} };
  }
  if (uri in GENSHIN_PAGES && (!plugin || plugin === genshinManifest.id)) {
    if (!(await enabled(genshinManifest))) throw new Error(`${uri} is off`);
    return { plugin: genshinManifest.id, uri, sandboxUrl: `${await appBase()}/sandbox/genshin/${GENSHIN_PAGES[uri]}`, ui: {} };
  }
  if (uri in INTERPRETER_PAGES && (!plugin || plugin === interpreterManifest.id)) {
    if (!(await enabled(interpreterManifest))) throw new Error(`${uri} is off`);
    return { plugin: interpreterManifest.id, uri, sandboxUrl: `${await appBase()}/sandbox/interpreter/${INTERPRETER_PAGES[uri]}`, ui: {} };
  }
  if (uri in MUSIC_PAGES && (!plugin || plugin === musicManifest.id)) {
    if (!(await enabled(musicManifest))) throw new Error(`${uri} is off`);
    return { plugin: musicManifest.id, uri, sandboxUrl: `${await appBase()}/sandbox/music/${MUSIC_PAGES[uri]}`, ui: { csp: MUSIC_CSP } };
  }
  if (!uri.startsWith("ui://kotone/")) {
    const remote = await remotePage(uri, plugin);
    if (!remote) throw new Error(`${uri} is not an app`);
    return { plugin: remote.id, uri, sandboxUrl: `${await appBase()}/sandbox/${remote.id}/${remote.slug}`, ui: {} };
  }
  if (!(uri in APP_PAGES)) throw new Error(`${uri} is not an app`);
  const source = APP_PAGES[uri];
  if (!(await enabled(lol)) || (source && await sourceOff(source))) throw new Error(`${uri} is off`);
  const page = uri.slice(uri.lastIndexOf("/") + 1);
  return {
    plugin: "lol",
    uri,
    sandboxUrl: `${await appBase()}/sandbox/lol/${page}`,
    ui: { csp: { resourceDomains: ["https://raw.communitydragon.org"] }, prefersBorder: false },
  };
}

/** `plugin_resource`：App 读自己插件的资源。 */
export async function pluginResource(plugin: string, uri: string): Promise<Record<string, unknown>> {
  if (plugin === gameLibraryManifest.id) {
    if (uri !== GAME_LIBRARY_PAGE) throw new Error(`${plugin} cannot read ${uri}`);
    const text = await (await fetch("/__kotone/app-html/game-library/main")).text();
    return { uri, mimeType: "text/html;profile=mcp-app", text };
  }
  if (plugin === voiceInputManifest.id) {
    if (!(uri in VOICE_INPUT_PAGES)) throw new Error(`${plugin} cannot read ${uri}`);
    const text = await (await fetch(`/__kotone/app-html/voice-input/${VOICE_INPUT_PAGES[uri]}`)).text();
    return { uri, mimeType: "text/html;profile=mcp-app", text };
  }
  if (plugin === gameVoiceManifest.id) {
    if (!(uri in GAME_VOICE_PAGES)) throw new Error(`${plugin} cannot read ${uri}`);
    const text = await (await fetch(`/__kotone/app-html/game-voice/${GAME_VOICE_PAGES[uri]}`)).text();
    return { uri, mimeType: "text/html;profile=mcp-app", text };
  }
  if (plugin === cs2Manifest.id) {
    if (!(uri in CS2_PAGES)) throw new Error(`${plugin} cannot read ${uri}`);
    const text = await (await fetch(`/__kotone/app-html/cs2/${CS2_PAGES[uri]}`)).text();
    return { uri, mimeType: "text/html;profile=mcp-app", text };
  }
  if (plugin === genshinManifest.id) {
    if (!(uri in GENSHIN_PAGES)) throw new Error(`${plugin} cannot read ${uri}`);
    const text = await (await fetch(`/__kotone/app-html/genshin/${GENSHIN_PAGES[uri]}`)).text();
    return { uri, mimeType: "text/html;profile=mcp-app", text };
  }
  if (plugin === interpreterManifest.id) {
    if (!(uri in INTERPRETER_PAGES)) throw new Error(`${plugin} cannot read ${uri}`);
    const text = await (await fetch(`/__kotone/app-html/interpreter/${INTERPRETER_PAGES[uri]}`)).text();
    return { uri, mimeType: "text/html;profile=mcp-app", text };
  }
  if (plugin === musicManifest.id) {
    if (!(uri in MUSIC_PAGES)) throw new Error(`${plugin} cannot read ${uri}`);
    const text = await (await fetch(`/__kotone/app-html/music/${MUSIC_PAGES[uri]}`)).text();
    return { uri, mimeType: "text/html;profile=mcp-app", text, _meta: { ui: { csp: MUSIC_CSP } } };
  }
  if (plugin !== "lol") {
    const remote = await remotePage(uri, plugin);
    if (!remote) throw new Error(`${plugin} cannot read ${uri}`);
    const text = await (await fetch(`/__kotone/app-html/${remote.id}/${remote.slug}`)).text();
    return { uri, mimeType: "text/html;profile=mcp-app", text };
  }
  if (!(uri in APP_PAGES)) throw new Error(`${plugin} cannot read ${uri}`);
  const page = uri.slice(uri.lastIndexOf("/") + 1);
  const text = await (await fetch(`/__kotone/app-html/lol/${page}`)).text();
  return { uri, mimeType: "text/html;profile=mcp-app", text, _meta: { ui: { csp: { resourceDomains: ["https://raw.communitydragon.org"] } } } };
}

// ---------- 插件带的自动化能做什么（ADR 067 第 3 期，浏览器预览 / Playwright） ----------
// 测试在页面加载前放 `window.__kotonePluginGrantsSeed`（后端 `plugin_automation_grants` 给的样子，一个插件一份）；改动照后端
// `automation::grants::apply` 的规矩落在这份上。


const grantsSeed: PluginGrants[] = typeof window !== "undefined"
  ? ((window as unknown as { __kotonePluginGrantsSeed?: PluginGrants[] }).__kotonePluginGrantsSeed ?? [])
  : [];

export async function pluginGrants(plugin: string): Promise<PluginGrants | null> {
  const found = grantsSeed.find((g) => g.plugin === plugin);
  return found ? structuredClone(found) : null;
}

export async function allPluginGrants(): Promise<PluginGrants[]> {
  return structuredClone(grantsSeed);
}

export async function setPluginGrant(plugin: string, change: GrantChange): Promise<PluginGrants> {
  const grants = grantsSeed.find((g) => g.plugin === plugin);
  if (!grants) throw new Error(`no plugin ${plugin}`);
  if (change.accept) grants.accepted = true;
  if (change.output) {
    const item = grants.secondTier.find((s) => s.output === change.output);
    if (!item || change.on === undefined) throw new Error(`${change.output} is not a second-tier output`);
    item.on = change.on;
  }
  if (change.asksPerDay !== undefined) {
    if (change.asksPerDay > grants.asks.max) throw new Error(`at most ${grants.asks.max} a day`);
    grants.asks.limit = change.asksPerDay;
  }
  if (change.confirmTool) {
    const tool = grants.tools.find((t) => t.name === change.confirmTool);
    if (tool) tool.state = "confirmed";
  }
  if (change.methods !== undefined) {
    if (!grants.methods) throw new Error("no entry methods");
    grants.methods.on = change.methods;
  }
  if (change.revokeTool) {
    const tool = grants.tools.find((t) => t.name === change.revokeTool);
    if (tool && tool.state === "confirmed") tool.state = "confirm";
  }
  return structuredClone(grants);
}
