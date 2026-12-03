// dev:web（浏览器预览、Playwright）里的同传插件（ADR 021、071；第 4 步 6b 起首页是插件自己的 MCP App app/home.html）：清单照桌面端
// 合成的老清单（plugins/host/builtin.rs：名字、说明、默认开照 plugin.toml；6c 才删的旧推送“这局的同传”、旧事件照 legacy.toml），插件页
// 要的 `bridge`（翻译、首页、工具名、旧地址 → 现在的）和清单声明的设置表单（听哪个程序、译成、怎么显示）；工具照插件 crate 回
// （src/lib.rs、src/listen.rs 的样子）。
//
// 首页的“开始”“翻我说的话”跑插件带的两条自动化（`kotone.automation.run`，见 `interpreterRunAutomation`；今天叫她的次数用完了时
// pluginsMock 照后端回 `LIMIT_REACHED：…`）：照 automations/*.luau 读设置、拼出那句 `ask("帮我跑同传：……")`（听哪个程序不写进这句话），
// 预览里模拟整条路——聊天里出现那条系统消息（和后端 relay.rs 的 `ask_message` 一样的说法），她的后台
// 开了一路（`sessions` 里有，听 prefs.app，空的时预览当现在的游戏是 TslGame.exe）。她的模型没填 Key、识别还不能用（SenseVoice 没下载、
// 选的识别听不懂外语，和后端 listen.start 失败一样）时那一路开不起来。识别（模型 id、在不在线）照预览现在选的（browserMock 的
// `listenModelId` / `listenOnline`）。
//
// 测试往“最近几句”里放听到的原文：`interpreterHeard({ text, source?, app?, language? })`（真的是地基的“听”每句发给插件）。
// apps/desktop/src/lib/ipc/pluginsMock.ts 引它；页面本身由 vite.config.ts 的 mcpAppsDevServer 给。
import en from "../messages/en.json";
import zh from "../messages/zh.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";
import { getHearingStatus, getSettings, listConnections, updateSettings } from "$lib/ipc/browserMock";

// i18n-ignore-start：下面的中文是插件 crate 自己的字（清单里的中文就是键，英文在 messages/en.json；工具的回执照 Rust 原样回）、自动化
// 交给她的那句话（automations/*.luau 原样）和示例数据，不是宿主界面的字；一直到文件末尾
export const INTERPRETER_ID = "interpreter";
/** 首页（清单 `[[pages]]`）。 */
export const HOME_PAGE = "ui://interpreter/home";
/** 6b 以前首页的地址（外壳里的 Svelte 页面）：她的 ui.open、以前的对话里记着它（src/lib.rs 的 OLD_PAGES）。 */
export const OLD_HOME_PAGE = "ui://kotone/interpreter/home";
/** 页面 → 代理地址里的那一段（和后端一样是 uri 的最后一段）。 */
export const INTERPRETER_PAGES: Record<string, string> = { [HOME_PAGE]: "home" };
/** 插件带的自动化（automations/*.luau 的 id）：页面能跑的（`kotone.automation.run`）只有这些。 */
export const INTERPRETER_AUTOMATIONS = ["listen", "speak"];
/** 能译成的（第一个是默认，和 src/legacy.rs 的 TARGETS 一样）。 */
const TARGETS = ["中文", "英语", "日语", "韩语"];
/** 没写听哪个程序时，预览里当现在的游戏是这个。 */
const SAMPLE_GAME = "TslGame.exe";

const ME: PluginVisibility[] = ["model"];
const PAGE: PluginVisibility[] = ["app"];
const BOTH: PluginVisibility[] = ["model", "app"];

export const interpreterManifest: PluginManifest = {
  id: INTERPRETER_ID,
  name: "同传",
  description: "队友说外语时，她在后台听游戏或语音软件的声音，一句一句翻成你的语言，用气泡或弹幕显示",
  games: [],
  adapter: null,
  enabledByDefault: true,
  sources: [],
  // 首页是插件自己的 MCP App（`bridge.pages`）；旧推送的卡片还在合成的老清单里（legacy.toml，6c 删）
  pages: [{ uri: "ui://kotone/interpreter/lines", title: "这局的同传", needs: [] }],
  agent: { overview: "", rule: "" },
  pushes: [{
    id: "lines",
    title: "这局的同传",
    when: "同传翻好一句；同一局的都在一张卡片里（分不出局时，上一句翻好后 10 分钟内的、没有重新点开始的并进同一张）",
    what: "在悬浮窗的气泡里显示这一句译文（选了弹幕时不显示）；聊天里“这局的同传”卡片加上这一句：原话和译文，新的在下面",
    forms: ["card", "line"],
    priority: "normal",
    enabledByDefault: true,
    needs: [],
  }],
  // 清单 [[events]]（后端 `builtin::event_specs` 放进 `plugins_list` 的清单里）
  events: [
    { type: "interpreter.heard", label: "同传听到一句", needs: [], data: { text: "听到的原话", source: "从哪听的：speaker 某个程序的声音，mic 玩家的麦克风", app: "哪个程序（进程名，例如 Discord.exe）；麦克风的没有这个字段", language: "识别判的语种（例如 en、zh、ja）；判不出时没有这个字段", session: "哪一路（interpreter.speaker.start / mic.start 回的 session）" } },
    { type: "interpreter.line", label: "同传翻好一句", needs: [], data: { text: "译文", heard: "听到的原话", app: "在听的程序（进程名，例如 Discord.exe）" } },
  ],
};

/** `plugins_list` 里走插件桥的内置插件多出来的那些（后端 `builtin::describe`）：翻译、页面、工具名、旧地址。 */
export const interpreterBridge = {
  i18n: { default: "zh-CN", messages: { en, zh } },
  pages: [{ uri: HOME_PAGE, title: "同传" }],
  library: false,
  // 工具的显示名（清单 [[tools]] title；旧的 interpreter.show 没有 title，名字在 ui/index.ts 的 toolLabels）
  tools: [
    { name: "interpreter.speaker.start", title: "开始听程序的声音" },
    { name: "interpreter.speaker.read", title: "读听到的（程序）" },
    { name: "interpreter.mic.start", title: "开始听麦克风" },
    { name: "interpreter.mic.read", title: "读听到的（麦克风）" },
    { name: "interpreter.stop", title: "停止听" },
    { name: "interpreter.status", title: "在听什么" },
    { name: "interpreter.home", title: "同传首页的状态" },
    { name: "interpreter.home.save", title: "保存同传的设置" },
  ],
  oldPages: { [OLD_HOME_PAGE]: HOME_PAGE },
};

/** 工具（和 plugin.toml 的 visible_to 一样：她 = model，页面 = app；自动化、外部 Agent 预览里不分）。页面的旧工具 `interpreter.page.*`
 * 6b 删了。 */
export const interpreterTools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  ...["speaker.start", "speaker.read", "mic.start", "mic.read", "status"].map((n) => ({ name: `interpreter.${n}`, needs: [], visibility: ME, page: null })),
  { name: "interpreter.stop", needs: [], visibility: BOTH, page: null },
  { name: "interpreter.show", needs: [], visibility: PAGE, page: null },
  { name: "interpreter.home", needs: [], visibility: PAGE, page: null },
  { name: "interpreter.home.save", needs: [], visibility: PAGE, page: null },
];

/** 插件页「设置」里宿主照清单画的表单（后端 `plugin_settings_form` 的样子，和 plugin.toml 的字段一致）。 */
export function interpreterSettingsForm() {
  const key = (id: string) => `plugin.${INTERPRETER_ID}.${id}`;
  return {
    plugin: INTERPRETER_ID,
    version: 1,
    groups: [],
    fields: [
      { key: key("app"), kind: "string", label: "听哪个程序", description: "同传页面点“开始”时她听哪个程序：填进程名，例如 Discord.exe、KOOK.exe；空着就听现在的游戏", default: "", required: false, common: true, tags: ["同传", "程序", "进程"] },
      { key: key("target"), kind: "enum", label: "译成", description: "同传页面点“开始”时她把外语译成什么：中文（默认）、英语、日语、韩语", default: "中文", options: [...TARGETS], required: false, common: true, tags: ["同传", "翻译", "语言"] },
      { key: key("display"), kind: "enum", label: "怎么显示", description: "译文怎么显示：bubble 悬浮窗里她头像旁边的一行（默认），danmaku 从右往左飘的弹幕。两种都记进聊天里“这局的同传”卡片", default: "bubble", options: ["bubble", "danmaku"], required: false, common: true, tags: ["同传", "气泡", "弹幕"] },
    ],
    values: { app: "", target: "中文", display: "bubble" },
    secrets: {},
  };
}

type Prefs = { app?: unknown; target?: unknown; display?: unknown };
type Source = "speaker" | "mic";
interface Session { session: string; source: Source; apps: string[]; language?: string; recognizer: string; online: boolean }
interface Line { text: string; source: Source; app?: string; language?: string; atMs: number }

/** “听哪个程序”最多写几个（src/legacy.rs 的 `MAX_APPS`）。 */
const MAX_APPS = 8;

/** “听哪个程序”只能是进程名（和 src/legacy.rs 的 `parse_apps` 一样：逗号、顿号、空白隔开，每个 `xxx.exe`、最多 60 个字、没有空白和
 * `\ / : * ? " < > |`，最多 8 个；空 = 现在的游戏）：整理成用“, ”连起来的一串，写错的抛原因（原因的字和后端一样）。 */
function parseApps(text: string): string {
  const names = text.split(/[,，、\s]+/).filter((n) => n.length > 0);
  if (names.length > MAX_APPS) throw new Error(`听哪个程序最多写 ${MAX_APPS} 个`);
  for (const name of names) {
    const stem = name.endsWith(".exe") || name.endsWith(".EXE") || name.endsWith(".Exe") ? name.slice(0, -4) : null;
    const ok = !!stem && [...name].length <= 60 && !/[\s\u0000-\u001f\u007f\\/:*?"<>|]/.test(name);
    if (!ok) throw new Error('听哪个程序要写进程名，例如 Discord.exe（几个用逗号隔开；不能有空格和 \\ / : * ? " < > |）');
  }
  return names.join(", ");
}

/** 首页上设的那三样（和 src/legacy.rs 的 `Prefs::from_settings` 一样：不是进程名的程序当没设，不认得的语言按第一个，没存过怎么显示是气泡）。 */
function prefsOf(raw: Prefs): { app: string; target: string; display: "bubble" | "danmaku" } {
  const target = typeof raw.target === "string" ? raw.target.trim() : "";
  let app = "";
  try { app = typeof raw.app === "string" ? parseApps(raw.app.trim()) : ""; } catch { app = ""; }
  return {
    app,
    target: TARGETS.includes(target) ? target : TARGETS[0],
    display: raw.display === "danmaku" ? "danmaku" : "bubble",
  };
}

/** 插件现在的设置（宿主的表单、首页的保存都存进 `plugins.interpreter.settings`）。 */
async function prefsNow() {
  return prefsOf(((await getSettings()).plugins?.[INTERPRETER_ID]?.settings ?? {}) as Prefs);
}

/** 模拟的插件：开着的几路、最近听到的原文（最多 10 句，新的在后）。 */
const preview = { sessions: [] as Session[], recent: [] as Line[], next: 1 };

const ok = (data: unknown): PluginToolResult =>
  ({ content: { status: "ok", text: JSON.stringify(data) }, structuredContent: data as Record<string, unknown> });

function snapshot() {
  return {
    sessions: structuredClone(preview.sessions),
    listeningToMic: preview.sessions.some((s) => s.source === "mic"),
  };
}

/** 她的模型能不能用（宿主 `kotone/model.status`，后端 companion::connection_ready 的两句原文）。 */
async function modelStatus(): Promise<{ ready: boolean; reason?: string }> {
  const id = ((await getSettings()).assistant?.connectionId ?? "").trim();
  if (!id) return { ready: false, reason: "还没有选 API 连接：请在聊天页输入框旁的「她用的模型」里选一个（还没有连接就先在「设置 → API 连接」里添加）" };
  const connection = (await listConnections()).find((c) => c.id === id);
  if (!connection?.hasApiKey) return { ready: false, reason: "这条 API 连接还没有保存 Key，请在「设置 → API 连接」里填写" };
  return { ready: true };
}

/** 测试放进来的一句听到的原文（真的是地基的“听”每句发给插件，插件攒着等读、发事件 interpreter.heard）。 */
export function interpreterHeard(line: { text: string; source?: Source; app?: string; language?: string }): void {
  const source = line.source ?? "speaker";
  preview.recent.push({ text: line.text, source, ...(source === "speaker" ? { app: line.app ?? preview.sessions.find((s) => s.source === "speaker")?.apps[0] ?? SAMPLE_GAME } : {}),
    ...(line.language ? { language: line.language } : {}), atMs: Date.now() });
  preview.recent = preview.recent.slice(-10);
}

/** 同传的工具（插件开着时；开关由 pluginsMock 先看）。认不得的是 null。 */
export async function interpreterCall(tool: string, args: Record<string, unknown>): Promise<PluginToolResult | null> {
  switch (tool) {
    case "interpreter.home":
      return ok({ ...snapshot(), prefs: await prefsNow(), targets: [...TARGETS], recent: structuredClone(preview.recent), model: await modelStatus(),
        automations: { listen: "listen", speak: "speak" } });
    case "interpreter.status":
      return ok({ ...snapshot(), prefs: await prefsNow() });
    case "interpreter.home.save": {
      const values: Record<string, unknown> = {};
      if (typeof args.app === "string") values.app = parseApps(args.app);
      if (typeof args.target === "string") {
        if (!TARGETS.includes(args.target)) throw new Error(`译成只能是 ${TARGETS.join("、")}`);
        values.target = args.target;
      }
      if (!Object.keys(values).length) throw new Error("要写 app 或 target");
      const before = ((await getSettings()).plugins?.[INTERPRETER_ID]?.settings ?? {}) as Record<string, unknown>;
      await updateSettings({ plugins: { [INTERPRETER_ID]: { settings: { ...before, ...values } } } } as Parameters<typeof updateSettings>[0]);
      return ok({ prefs: await prefsNow() });
    }
    case "interpreter.stop": {
      const one = typeof args.session === "string" ? args.session : null;
      const stopped = preview.sessions.filter((s) => !one || s.session === one).map((s) => s.session);
      preview.sessions = preview.sessions.filter((s) => !stopped.includes(s.session));
      return ok({ stopped });
    }
    case "interpreter.show": {
      // 旧的（6c 删）：推送“这局的同传”由外壳做，预览里只照回执回
      const text = typeof args.text === "string" ? args.text.trim() : "";
      if (!text) throw new Error("text is required");
      return ok({ shown: true });
    }
    default:
      return null;
  }
}

/** 她的后台开一路（她照技能调 interpreter.speaker.start / mic.start；识别照地基的规矩挑，用不了时开不起来）。 */
async function herBackgroundStarts(source: Source): Promise<void> {
  if (!(await modelStatus()).ready) return;
  const hearing = await getHearingStatus();
  if (!hearing.listenModelId) return;
  const prefs = await prefsNow();
  preview.sessions.push({
    session: `s${preview.next++}`, source, apps: source === "speaker" ? [prefs.app || SAMPLE_GAME] : [],
    recognizer: hearing.listenModelId, online: !!hearing.listenOnline,
  });
}

/** 页面跑插件带的一条自动化（后端 `automation::grants::page_run`；页面所属、插件开着、实例开着由 pluginsMock 先看）：照 .luau 拼出那句
 * `ask()`，聊天里放那条系统消息，她的后台开一路。`name` 是自动化的名字（系统消息里写它）。 */
export async function interpreterRunAutomation(automation: string, name: string): Promise<PluginToolResult> {
  if (!INTERPRETER_AUTOMATIONS.includes(automation)) throw new Error(`interpreter.${automation} 不在页面上跑`);
  const prefs = await prefsNow();
  const text = automation === "listen"
    ? `帮我跑同传：听队友说的话（听哪个程序照同传设置），每句外语翻成${prefs.target}，用${prefs.display === "danmaku" ? "弹幕" : "气泡"}显示。`
    : "帮我跑同传：翻我说的话——听我的麦克风，把我说的每一句翻成队友的语言（听不出来就用英语），发到游戏聊天。";
  const { previewAppend } = await import("$lib/agent");
  // 后端 relay.rs `ask_message` 的 for_player（玩家刚点了 Kotone 自带插件的自动化、它替玩家说这一句，第 4 步 6b）
  previewAppend({ role: "user", text: `（系统消息：玩家刚点了自动化「${name}」，它替玩家说了下面这句；照玩家亲口说的办。）\n${text}`, source: "automation", atMs: Date.now() });
  await herBackgroundStarts(automation === "listen" ? "speaker" : "mic");
  return { content: { status: "ok", text: JSON.stringify({ runId: `preview-${automation}-${preview.next}`, status: "running" }) } };
}
// i18n-ignore-end
