// dev:web（浏览器预览、Playwright）里的同传插件（ADR 021、038、071；事件驱动 + 直控首页）：清单照桌面端
// 合成的老清单（plugins/host/builtin.rs：名字、说明、默认开、事件照 plugin.toml），插件页要的 `bridge`（翻译、首页、工具名、旧地址 →
// 现在的）和清单声明的设置表单；工具照插件 crate 回（src/lib.rs、src/listen.rs、src/processes.rs、src/prefs.rs 的样子）。
//
// 首页的“开始听队友”“翻我说的话”“停止”直接调 `interpreter.speaker.start` / `interpreter.mic.start` / `interpreter.stop`；
// 扫描进程调 `interpreter.processes`；首页设置面板实时调 `interpreter.home.save`（和插件设置页共用 `plugins.interpreter.settings`）。
//
// 测试往“最近字幕”里放听到的双语字幕：`interpreterHeard({ orig?, text?, trans?, source?, app?, language? })`。
// apps/desktop/src/lib/ipc/pluginsMock.ts 引它；页面本身由 vite.config.ts 的 mcpAppsDevServer 给。
import en from "../messages/en.json";
import zh from "../messages/zh.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";
import { getHearingStatus, getSettings, listConnections, updateSettings } from "$lib/ipc/browserMock";

// i18n-ignore-start：下面的中文是插件 crate 自己的字（清单里的中文就是键，英文在 messages/en.json；工具的回执照 Rust 原样回）和示例数据，
// 不是宿主界面的字；一直到文件末尾
export const INTERPRETER_ID = "interpreter";
/** 首页（清单 `[[pages]]`）。 */
export const HOME_PAGE = "ui://interpreter/home";
/** 6b 以前首页的地址（外壳里的 Svelte 页面）：她的 ui.open、以前的对话里记着它（src/lib.rs 的 OLD_PAGES）。 */
export const OLD_HOME_PAGE = "ui://kotone/interpreter/home";
/** 6c 以前“这局的同传”推送卡片的地址（以前的对话里记着它）→ 她用地基输出 card 放的、一行一行累积的那种卡片（src/lib.rs 的 OLD_PAGES）。 */
export const OLD_LINES_PAGE = "ui://kotone/interpreter/lines";
export const LINES_CARD = "ui://kotone/companion/lines";
/** 页面 → 代理地址里的那一段（和后端一样是 uri 的最后一段）。 */
export const INTERPRETER_PAGES: Record<string, string> = { [HOME_PAGE]: "home" };
/** 插件带的自动化（automations/*.luau 的 id）。 */
export const INTERPRETER_AUTOMATIONS = ["listen", "speak"];
/** 常见译成语言预设（第一个是默认，和 src/prefs.rs 的 TARGETS 一样）。 */
const TARGETS = ["中文", "英语", "日语", "韩语", "俄语", "法语", "德语", "西班牙语"];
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
  pages: [],
  events: [
    {
      type: "interpreter.heard",
      label: "同传听到一句",
      needs: [],
      data: {
        text: "听到的原话",
        source: "从哪听的：speaker 某个程序的声音，mic 玩家的麦克风",
        app: "哪个程序（进程名，例如 Discord.exe）；麦克风的没有这个字段",
        language: "识别判的语种（例如 en、zh、ja）；判不出时没有这个字段",
        session: "哪一路（interpreter.speaker.start / mic.start 回的 session）",
        atMs: "听到这句话的时间戳（Unix 毫秒）",
        history: "分块滑动窗口内的双语历史（user / assistant 交替消息）",
        recent: "最近听到的几句原话（最多 5 句）",
      },
    },
    {
      type: "interpreter.stopped",
      label: "同传已停止",
      needs: [],
      data: {
        session: "已停止的那一路 id",
        source: "来源：speaker 或 mic",
        reason: "停止原因",
        apps: "这一路监听的程序列表",
      },
    },
  ],
};

/** `plugins_list` 里走插件桥的内置插件多出来的那些（后端 `builtin::describe`）：翻译、页面、工具名、旧地址。 */
export const interpreterBridge = {
  i18n: { default: "zh-CN", messages: { en, zh } },
  pages: [{ uri: HOME_PAGE, title: "同传" }],
  library: false,
  tools: [
    { name: "interpreter.speaker.start", title: "开始听程序的声音" },
    { name: "interpreter.mic.start", title: "开始听麦克风" },
    { name: "interpreter.stop", title: "停止听" },
    { name: "interpreter.status", title: "在听什么" },
    { name: "interpreter.record", title: "记录同传双语字幕" },
    { name: "interpreter.home", title: "同传首页的状态" },
    { name: "interpreter.processes", title: "扫描可监听的程序" },
    { name: "interpreter.home.save", title: "保存同传的设置" },
  ],
  oldPages: { [OLD_HOME_PAGE]: HOME_PAGE, [OLD_LINES_PAGE]: LINES_CARD },
};

export const interpreterTools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  ...["speaker.start", "mic.start", "stop", "status"].map((n) => ({ name: `interpreter.${n}`, needs: [], visibility: BOTH, page: null })),
  { name: "interpreter.record", needs: [], visibility: ME, page: null },
  { name: "interpreter.home", needs: [], visibility: PAGE, page: null },
  { name: "interpreter.processes", needs: [], visibility: PAGE, page: null },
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
      { key: key("app"), kind: "string", label: "听哪个程序", description: "同传页面点“开始”时她听哪个程序：填进程名，例如 Discord.exe、KOOK.exe（几个用逗号隔开，最多 8 个；不能有空格）；空着就听现在的游戏。不是进程名的当没填", default: "", required: false, common: true, tags: ["同传", "程序", "进程"] },
      { key: key("target"), kind: "string", label: "译成", description: "同传页面点“开始”时她把外语译成什么：常见预设中文（默认）、英语、日语、韩语、俄语、法语、德语、西班牙语，也支持填写自定义语言", default: "中文", required: false, common: true, tags: ["同传", "翻译", "语言"] },
      { key: key("display"), kind: "enum", label: "怎么显示", description: "译文怎么显示：bubble 悬浮窗里她头像旁边的一行（默认），danmaku 从右往左飘的弹幕。两种都记进聊天里“这局的同传”卡片", default: "bubble", options: ["bubble", "danmaku"], required: false, common: true, tags: ["同传", "气泡", "弹幕"] },
      { key: key("speak_output"), kind: "enum", label: "我的发言输出方式", description: "翻我说的话时如何输出：chat 发到游戏聊天（默认），voice 用她的声音说到游戏语音里", default: "chat", options: ["chat", "voice"], required: false, common: true, tags: ["同传", "发言", "输出"] },
      { key: key("speak_target"), kind: "string", label: "我的发言译成", description: "翻我说的话时把中文译成什么语言（留空 = 自动按识别到的队友语言）", default: "", required: false, common: true, tags: ["同传", "发言", "语言"] },
      { key: key("engine_tool"), kind: "string", label: "翻译引擎工具", description: "负责翻译文本的工具名（默认 llm.complete；也可指定其他兼容的插件或本地模型工具）", default: "llm.complete", required: false, common: true, tags: ["同传", "翻译", "模型"] },
    ],
    values: { app: "", target: "中文", display: "bubble", speak_output: "chat", speak_target: "", engine_tool: "llm.complete" },
    secrets: {},
  };
}

type RawPrefs = {
  app?: unknown;
  target?: unknown;
  display?: unknown;
  speak_output?: unknown;
  speakOutput?: unknown;
  speak_target?: unknown;
  speakTarget?: unknown;
  engine_tool?: unknown;
  engineTool?: unknown;
};
interface NormalizedPrefs {
  app: string;
  target: string;
  display: "bubble" | "danmaku";
  speakOutput: "chat" | "voice";
  speakTarget: string;
  engineTool: string;
}
type Source = "speaker" | "mic";
interface Session { session: string; source: Source; apps: string[]; language?: string; recognizer: string; online: boolean }
interface Line { text: string; orig: string; trans?: string; source: Source; app?: string; language?: string; atMs: number }
interface ProcessItem { exe: string; label: string; kind: "game" | "voice"; foreground?: boolean }

const MAX_APPS = 8;

function splitApps(text: string): string[] {
  return text.split(/[,，、\s]+/).filter((n) => n.length > 0);
}

function parseApps(text: string): string {
  const names = splitApps(text);
  if (names.length > MAX_APPS) throw new Error(`听哪个程序最多写 ${MAX_APPS} 个`);
  for (const name of names) {
    const stem = name.endsWith(".exe") || name.endsWith(".EXE") || name.endsWith(".Exe") ? name.slice(0, -4) : null;
    const ok = !!stem && [...name].length <= 60 && !/[\s\u0000-\u001f\u007f\\/:*?"<>|]/.test(name);
    if (!ok) throw new Error('听哪个程序要写进程名，例如 Discord.exe（几个用逗号隔开；不能有空格和 \\ / : * ? " < > |）');
  }
  return names.join(", ");
}

function parseTarget(text: string): string {
  const trimmed = text.trim();
  if (!trimmed) return TARGETS[0];
  if ([...trimmed].length > 24) throw new Error("目标语言最多写 24 个字");
  if (/[\u0000-\u001f\u007f"'[\]{}()<>\\\r\n]/.test(trimmed)) {
    throw new Error("目标语言不能包含引号、括号、反斜杠或换行");
  }
  return trimmed;
}

function parseEngineTool(text: string): string {
  const trimmed = text.trim();
  if (!trimmed) return "llm.complete";
  const ok = trimmed.length <= 64 && /^[A-Za-z][A-Za-z0-9_.-]*$/.test(trimmed) && !trimmed.endsWith(".") && !trimmed.includes("..");
  if (!ok) throw new Error("翻译引擎工具格式不对（例如 llm.complete）");
  return trimmed;
}

function prefsOf(raw: RawPrefs): NormalizedPrefs {
  const text = (v: unknown) => (typeof v === "string" ? v.trim() : "");
  let app = "";
  try { app = parseApps(text(raw.app)); } catch { app = ""; }
  let target = TARGETS[0];
  try { target = parseTarget(text(raw.target)); } catch { target = TARGETS[0]; }
  const speakOutput = (text(raw.speak_output) || text(raw.speakOutput)) === "voice" ? "voice" : "chat";
  const rawSpeakTarget = text(raw.speak_target) || text(raw.speakTarget);
  let speakTarget = "";
  if (rawSpeakTarget) {
    try { speakTarget = parseTarget(rawSpeakTarget); } catch { speakTarget = ""; }
  }
  let engineTool = "llm.complete";
  try { engineTool = parseEngineTool(text(raw.engine_tool) || text(raw.engineTool)); } catch { engineTool = "llm.complete"; }
  return {
    app,
    target,
    display: raw.display === "danmaku" ? "danmaku" : "bubble",
    speakOutput,
    speakTarget,
    engineTool,
  };
}

async function prefsNow(): Promise<NormalizedPrefs> {
  return prefsOf(((await getSettings()).plugins?.[INTERPRETER_ID]?.settings ?? {}) as RawPrefs);
}

const DEFAULT_PROCESSES: ProcessItem[] = [
  { exe: SAMPLE_GAME, label: "PUBG", kind: "game", foreground: true },
  { exe: "Discord.exe", label: "Discord", kind: "voice" },
  { exe: "KOOK.exe", label: "KOOK", kind: "voice" },
];

const preview = {
  sessions: [] as Session[],
  recent: [] as Line[],
  processes: structuredClone(DEFAULT_PROCESSES),
  detectedTeammateLanguage: null as string | null,
  next: 1,
};

const ok = (data: unknown): PluginToolResult =>
  ({ content: { status: "ok", text: JSON.stringify(data) }, structuredContent: data as Record<string, unknown> });

function snapshot() {
  return {
    sessions: structuredClone(preview.sessions),
    listeningToMic: preview.sessions.some((s) => s.source === "mic"),
  };
}

async function modelStatus(): Promise<{ ready: boolean; reason?: string }> {
  const id = ((await getSettings()).assistant?.connectionId ?? "").trim();
  if (!id) return { ready: false, reason: "还没有选 API 连接：请在聊天页输入框旁的「她用的模型」里选一个（还没有连接就先在「设置 → API 连接」里添加）" };
  const connection = (await listConnections()).find((c) => c.id === id);
  if (!connection?.hasApiKey) return { ready: false, reason: "这条 API 连接还没有保存 Key，请在「设置 → API 连接」里填写" };
  return { ready: true };
}

async function recognitionStatus(): Promise<{ ready: boolean; recognizer?: string; online?: boolean; reason?: string }> {
  const hearing = await getHearingStatus();
  return hearing.listenModelId
    ? { ready: true, recognizer: hearing.listenModelId, online: !!hearing.listenOnline }
    : { ready: false, online: false, ...(hearing.listenError ? { reason: hearing.listenError } : {}) };
}

/** 测试放进来的一句字幕（orig/text + 可选 trans）。 */
export function interpreterHeard(line: { text?: string; orig?: string; trans?: string; source?: Source; app?: string; language?: string }): void {
  const source = line.source ?? "speaker";
  const orig = line.orig ?? line.text ?? "";
  preview.recent.push({
    text: orig,
    orig,
    ...(line.trans ? { trans: line.trans } : {}),
    source,
    ...(source === "speaker" ? { app: line.app ?? preview.sessions.find((s) => s.source === "speaker")?.apps[0] ?? SAMPLE_GAME } : {}),
    ...(line.language ? { language: line.language } : {}),
    atMs: Date.now(),
  });
  preview.recent = preview.recent.slice(-30);
}

/** 同传的工具（插件开着时；开关由 pluginsMock 先看）。认不得的是 null。 */
export async function interpreterCall(tool: string, args: Record<string, unknown>): Promise<PluginToolResult | null> {
  switch (tool) {
    case "interpreter.home": {
      const settings = await getSettings();
      const gvEnabled = settings.plugins?.["game-voice"]?.enabled ?? false;
      return ok({
        ...snapshot(),
        prefs: await prefsNow(),
        detectedTeammateLanguage: preview.detectedTeammateLanguage,
        targets: [...TARGETS],
        recent: structuredClone(preview.recent),
        runningProcesses: structuredClone(preview.processes),
        model: await modelStatus(),
        recognition: await recognitionStatus(),
        gameVoiceEnabled: gvEnabled,
        automations: { listen: "listen", speak: "speak" },
      });
    }
    case "interpreter.processes":
      return ok({ processes: structuredClone(preview.processes) });
    case "interpreter.status":
      return ok({
        ...snapshot(),
        prefs: await prefsNow(),
        detectedTeammateLanguage: preview.detectedTeammateLanguage,
      });
    case "interpreter.home.save": {
      const values: Record<string, unknown> = {};
      if (typeof args.app === "string") values.app = parseApps(args.app);
      if (typeof args.target === "string") values.target = parseTarget(args.target);
      if (typeof args.display === "string") {
        if (args.display !== "bubble" && args.display !== "danmaku") throw new Error("怎么显示只能是 bubble 或 danmaku");
        values.display = args.display;
      }
      if (typeof args.speakOutput === "string") {
        if (args.speakOutput !== "chat" && args.speakOutput !== "voice") throw new Error("我的发言输出方式只能是 chat 或 voice");
        values.speak_output = args.speakOutput;
      }
      if (typeof args.speakTarget === "string") {
        const trimmed = args.speakTarget.trim();
        values.speak_target = trimmed ? parseTarget(trimmed) : "";
      }
      if (typeof args.engineTool === "string") {
        values.engine_tool = parseEngineTool(args.engineTool);
      }
      if (!Object.keys(values).length) throw new Error("要写至少一项设置");
      const before = ((await getSettings()).plugins?.[INTERPRETER_ID]?.settings ?? {}) as Record<string, unknown>;
      await updateSettings({ plugins: { [INTERPRETER_ID]: { settings: { ...before, ...values } } } } as Parameters<typeof updateSettings>[0]);
      return ok({ prefs: await prefsNow() });
    }
    case "interpreter.speaker.start": {
      const rec = await recognitionStatus();
      if (!rec.ready) throw new Error(`开不了：${rec.reason || "语音识别不可用"}`);
      const prefs = await prefsNow();
      let apps = Array.isArray(args.apps) ? args.apps.filter((a): a is string => typeof a === "string" && a.trim().length > 0) : [];
      if (!apps.length) apps = splitApps(prefs.app);
      if (!apps.length) apps = [SAMPLE_GAME];
      const session = `s${preview.next++}`;
      const language = typeof args.language === "string" && args.language.trim() ? args.language.trim() : undefined;
      preview.sessions.push({
        session,
        source: "speaker",
        apps,
        ...(language ? { language } : {}),
        recognizer: rec.recognizer!,
        online: !!rec.online,
      });
      return ok({ session, source: "speaker", apps, recognizer: rec.recognizer, online: !!rec.online });
    }
    case "interpreter.mic.start": {
      const rec = await recognitionStatus();
      if (!rec.ready) throw new Error(`开不了：${rec.reason || "语音识别不可用"}`);
      const session = `s${preview.next++}`;
      const language = typeof args.language === "string" && args.language.trim() ? args.language.trim() : undefined;
      preview.sessions.push({
        session,
        source: "mic",
        apps: [],
        ...(language ? { language } : {}),
        recognizer: rec.recognizer!,
        online: !!rec.online,
      });
      return ok({ session, source: "mic", recognizer: rec.recognizer, online: !!rec.online });
    }
    case "interpreter.stop": {
      const one = typeof args.session === "string" ? args.session : null;
      const stopped = preview.sessions.filter((s) => !one || s.session === one).map((s) => s.session);
      preview.sessions = preview.sessions.filter((s) => !stopped.includes(s.session));
      return ok({ stopped });
    }
    default:
      return null;
  }
}

export async function interpreterRunAutomation(automation: string, _name: string): Promise<PluginToolResult> {
  if (!INTERPRETER_AUTOMATIONS.includes(automation)) throw new Error(`interpreter.${automation} 不在页面上跑`);
  return { content: { status: "ok", text: JSON.stringify({ runId: `preview-${automation}-${preview.next}`, status: "running" }) } };
}
// i18n-ignore-end
