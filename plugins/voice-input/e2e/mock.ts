// dev:web（浏览器预览、Playwright）里的语音输入（ADR 070 第 1 期）：插件清单照 plugin.toml（清单里写的中文就是键，英文在
// messages/en.json），工具照插件 crate 回（src/lib.rs 的样子）。屏蔽词用插件自己 data/ 里自带的那份词表；识别记录是两条示例，
// 改动只记在内存里。预览里她没有 Key（润色、翻译跳过，单调润色、翻译报错），测试可以在页面加载前放
// `window.__kotoneVoiceInputSeed`：{ keyReady?: 有 Key（润色在句尾加“。”、翻译在前面加 [EN]，只是看得出做过）,
// prefs?: 覆盖设置（filter / polish / polish_style / translate / translate_to / records …，和 plugin.toml 的字段同名）,
// records?: 换掉示例记录 }。设置表单（宿主照清单画的）见 `voiceInputSettingsForm`。
// apps/desktop/src/lib/ipc/pluginsMock.ts 引它；页面本身（app/records.html、app/processing.html）由 vite.config.ts 的
// mcpAppsDevServer 给。
import starterCsv from "../data/lol-zh-cn-starter.csv?raw";
import builtinProfilesJson from "../data/profiles.json";
import en from "../messages/en.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";

// i18n-ignore-start：下面的中文是插件 crate 自己的字（清单里的中文就是键，英文在 messages/en.json；工具的错误照 Rust 原样回），
// 不是宿主界面的字；一直到文件末尾
export const VOICE_INPUT_ID = "voice-input";
export const HOME_PAGE = "ui://voice-input/home";
export const RECORDS_PAGE = "ui://voice-input/records";
export const PROCESSING_PAGE = "ui://voice-input/processing";
export const PROFILES_PAGE = "ui://voice-input/profiles";
export const VOICE_INPUT_PAGES: Record<string, string> = {
  [HOME_PAGE]: "home",
  [RECORDS_PAGE]: "records",
  [PROCESSING_PAGE]: "processing",
  [PROFILES_PAGE]: "profiles",
};

export const voiceInputManifest: PluginManifest = {
  id: VOICE_INPUT_ID,
  name: "语音输入法",
  description: "把你说的话处理一下：屏蔽脏话、润色、翻译；记下识别过的每一句",
  games: [],
  adapter: null,
  enabledByDefault: true,
  sources: [],
  pages: [],
};

/** `plugins_list` 里走插件桥的内置插件多出来的那些（后端 `builtin::describe`）。 */
export const voiceInputBridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: [
    { uri: HOME_PAGE, title: "概览" },
    { uri: RECORDS_PAGE, title: "识别记录" },
    { uri: PROCESSING_PAGE, title: "文字处理" },
    { uri: PROFILES_PAGE, title: "游戏方案" },
  ],
  library: false,
  // 声明的热键（清单 `[[resources]] kind = "hotkey"`，和桌面端 `builtin::describe` 一样）：插件「设置」里那一节“热键”
  hotkeys: [{ id: "talk", label: "语音输入", description: "按住说话键说一句，处理一下，发到游戏聊天" }],
  // 替玩家往游戏聊天里发的工具（副作用 input，和 builtin::describe 一样）
  typesIntoGames: ["voice-input.resend", "voice-input.send"],
};

const MODEL_AND_PAGE: PluginVisibility[] = ["model", "app"];
export const voiceInputTools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  ...["filter", "polish", "translate", "try", "status", "records", "records.delete", "records.clear", "channel.next", "channel.current", "send", "resend"].map((n) => ({
    name: `voice-input.${n}`, needs: [], visibility: MODEL_AND_PAGE, page: null,
  })),
  ...["process", "mark"].map((n) => ({ name: `voice-input.${n}`, needs: [], visibility: ["model"] as PluginVisibility[], page: null })),
  ...["audio", "blocklist", "profiles.list", "profiles.save", "profiles.delete", "profiles.reset"].map((n) => ({ name: `voice-input.${n}`, needs: [], visibility: ["app"] as PluginVisibility[], page: null })),
];

const CONTINUE = "继续使用上一步结果";
const STOP = "停止，不发送";
const RECORDS_CAPPED = "保留最近几条";
const KEEP = ["filter", "polish", "translate"] as const;
type Step = (typeof KEEP)[number];
const NAMES: Record<Step, string> = { filter: "屏蔽词", polish: "润色", translate: "翻译" };

/** 插件设置的默认（plugin.toml 的 `[[settings.fields]]`）。 */
const DEFAULT_PREFS: Record<string, unknown> = {
  filter: true, polish: false, polish_style: "少改去口癖", polish_on_error: CONTINUE,
  translate: false, translate_to: "英文", translate_on_error: CONTINUE, records: RECORDS_CAPPED, records_max: 1000,
  records_audio: false,
};

/** 插件页「设置」里宿主照清单画的表单（后端 `plugin_settings_form` 的样子，和 plugin.toml 的字段一致）。 */
export function voiceInputSettingsForm() {
  const key = (id: string) => `plugin.${VOICE_INPUT_ID}.${id}`;
  const onPolish = { field: key("polish"), equals: true };
  const onTranslate = { field: key("translate"), equals: true };
  return {
    plugin: VOICE_INPUT_ID,
    version: 1,
    groups: [
      { id: "processing", label: "文字处理", description: "按顺序：屏蔽词 → 润色 → 翻译。润色、翻译要 Key（用她的模型），没有 Key 时这两步跳过" },
      { id: "records", label: "识别记录", description: "说过的每一句都记在这台电脑上" },
    ],
    fields: [
      { key: key("filter"), kind: "boolean", label: "屏蔽词", description: "把脏话换成 *（或者你写的替换词）。在本机做，不用 Key；屏蔽词表读不了时这一句不发", default: true, required: false, group: "processing", common: true, tags: ["脏话", "过滤", "屏蔽"] },
      { key: key("blocklist"), kind: "file", label: "自己的屏蔽词表", description: "CSV 文件，两列：屏蔽词,替换词（替换词空着就换成 *）。不选用自带的英雄联盟那份；想改词，先在「文字处理」页导出默认这份当模板", required: false, group: "processing", common: false, showIf: { field: key("filter"), equals: true }, tags: ["词表", "CSV"] },
      { key: key("polish"), kind: "boolean", label: "润色", description: "去掉口癖、改正明显的识别错误（要 Key，用她的模型，会把这句话发给那家服务商）", default: false, required: false, group: "processing", common: true, tags: ["改写", "口癖"] },
      { key: key("polish_style"), kind: "enum", label: "润色风格", description: "怎么改：少改只去口癖，或者换一种口吻", options: ["少改去口癖", "队友短讯", "猫娘可爱", "诗人", "严谨学术", "商务正式", "幽默段子", "改写成英文", "改写成日文", "改写成韩文", "只纠错"], default: "少改去口癖", required: false, group: "processing", common: true, showIf: onPolish, tags: ["风格", "语气"] },
      { key: key("polish_on_error"), kind: "enum", label: "润色失败时", description: "继续：发上一步的结果；停止：这一句不发", options: [CONTINUE, STOP], default: CONTINUE, required: false, group: "processing", common: false, showIf: onPolish },
      { key: key("translate"), kind: "boolean", label: "翻译", description: "翻成另一种语言再发，游戏术语照游戏里的叫法（要 Key，用她的模型）", default: false, required: false, group: "processing", common: true, tags: ["外语", "英文"] },
      { key: key("translate_to"), kind: "enum", label: "翻译成", description: "翻成哪种语言", options: ["英文", "日文", "韩文"], default: "英文", required: false, group: "processing", common: true, showIf: onTranslate, tags: ["语言"] },
      { key: key("translate_on_error"), kind: "enum", label: "翻译失败时", description: "继续：发上一步的结果；停止：这一句不发", options: [CONTINUE, STOP], default: CONTINUE, required: false, group: "processing", common: false, showIf: onTranslate },
      { key: key("records"), kind: "enum", label: "识别记录", description: "记几条：只留最近的、全部留着，或者不记", options: [RECORDS_CAPPED, "全部保留", "不记录"], default: RECORDS_CAPPED, required: false, group: "records", common: true, tags: ["历史", "隐私"] },
      { key: key("records_max"), kind: "number", label: "保留几条", description: "超过就删掉最早的（连同录音）", default: 1000, min: 1, max: 100000, required: false, group: "records", common: true, showIf: { field: key("records"), equals: RECORDS_CAPPED } },
      { key: key("records_audio"), kind: "boolean", label: "连录音一起存", description: "给之后的新记录单独存一份录音（WAV），在「识别记录」页能回听；会多占磁盘", default: false, required: false, group: "records", common: true, tags: ["录音", "回听", "音频"] },
    ],
    values: { ...DEFAULT_PREFS },
    secrets: {},
  };
}

interface MockRecord {
  sessionId: string;
  ts: string;
  engineId: string;
  profileId: string | null;
  finalText: string;
  sourceText?: string;
  processDurationMs?: number;
  audioMs: number;
  firstPartialMs: number | null;
  finalizeLatencyMs: number | null;
  outcome: "processed" | "sent" | "error" | "cancelled";
  error: string | null;
  audioFile: string | null;
  game?: { id: string; name: string };
  channel?: { id: string; name: string };
}

const SAMPLE_RECORDS: MockRecord[] = [
  {
    sessionId: "20260725-101443-736", ts: "2026-07-25T10:14:43Z", engineId: "mock-stream", profileId: "lol",
    finalText: "对面打野在下路", audioMs: 2465, firstPartialMs: 312, finalizeLatencyMs: 60, outcome: "sent", error: null,
    audioFile: null, game: { id: "lol", name: "英雄联盟" }, channel: { id: "team", name: "队伍" },
  },
  {
    sessionId: "20260725-100524-711", ts: "2026-07-25T10:05:24Z", engineId: "mock-stream", profileId: null,
    finalText: "", audioMs: 1200, firstPartialMs: null, finalizeLatencyMs: null, outcome: "cancelled", error: null, audioFile: null,
  },
];

interface MockChannel {
  id: string;
  label: string;
  openKey?: string | null;
  textPrefix?: string | null;
  default?: boolean;
}

interface MockInputProfile {
  id: string;
  name: string;
  processNames: string[];
  openKey: string;
  sendKey: string;
  preOpenMs: number;
  prePasteMs: number;
  preSendMs: number;
  preferClipboardPaste: boolean;
  channels: MockChannel[];
  hotwords: string[];
  builtin: boolean;
  customized: boolean;
}

function defaultMockProfiles(): MockInputProfile[] {
  return (builtinProfilesJson as Omit<MockInputProfile, "hotwords" | "builtin" | "customized">[]).map((p) => ({
    ...structuredClone(p),
    hotwords: [],
    builtin: true,
    customized: false,
  }));
}

type Seed = { keyReady?: boolean; prefs?: Record<string, unknown>; records?: MockRecord[]; activeProfile?: string };
interface State {
  keyReady: boolean;
  prefs: Record<string, unknown>;
  records: MockRecord[];
  profiles: MockInputProfile[];
  activeProfile: string;
  channel: Record<string, string>;
  next: number;
}
let state: State | null = null;

function current(): State {
  if (!state) {
    const seed = (globalThis as { __kotoneVoiceInputSeed?: Seed }).__kotoneVoiceInputSeed ?? {};
    state = {
      keyReady: seed.keyReady ?? false,
      prefs: { ...DEFAULT_PREFS, ...structuredClone(seed.prefs ?? {}) },
      records: structuredClone(seed.records ?? SAMPLE_RECORDS),
      profiles: defaultMockProfiles(),
      activeProfile: seed.activeProfile ?? "*",
      channel: {},
      next: 1,
    };
  }
  return state;
}

const rules = starterCsv
  .replace(/^﻿/, "")
  .split(/\r?\n/)
  .slice(1)
  .filter(Boolean)
  .map((row) => {
    const at = row.indexOf(",");
    const pattern = at < 0 ? row : row.slice(0, at);
    const replacement = at < 0 ? "" : row.slice(at + 1);
    return { pattern, replacement: replacement || "*".repeat(Array.from(pattern).length) };
  })
  .sort((a, b) => Array.from(b.pattern).length - Array.from(a.pattern).length);

/** 自带词表的屏蔽（最长的先配，和 process/blocklist.rs 一样）。 */
function filter(text: string): string {
  let out = "";
  for (let at = 0; at < text.length; ) {
    const rule = rules.find(({ pattern }) => text.startsWith(pattern, at));
    if (rule) {
      out += rule.replacement;
      at += rule.pattern.length;
    } else {
      const ch = String.fromCodePoint(text.codePointAt(at)!);
      out += ch;
      at += ch.length;
    }
  }
  return out;
}

const NO_KEY_REASON = "她还没有能用的模型";
const noKey = (step: Step) => `${NAMES[step]}要 Key（用她的模型）：${NO_KEY_REASON}。在「设置」→「API 连接」给她选一条带 Key 的连接`;

const ok = (data: unknown): PluginToolResult =>
  ({ content: { status: "ok", text: JSON.stringify(data) }, structuredContent: data as Record<string, unknown> });

function textArg(args: Record<string, unknown>): string {
  const text = typeof args.text === "string" ? args.text : "";
  if (!text.trim()) throw new Error("text 不能是空的");
  return text;
}

function stepsArg(args: Record<string, unknown>): Step[] | null {
  if (args.steps === undefined || args.steps === null) return null;
  if (!Array.isArray(args.steps)) throw new Error("steps 是步骤的列表");
  return args.steps.map((s) => {
    if (!KEEP.includes(s as Step)) throw new Error(`没有 ${String(s)} 这一步`);
    return s as Step;
  });
}

function stepsOn(prefs: Record<string, unknown>): Step[] {
  return KEEP.filter((s) => prefs[s] === true);
}

const required = (prefs: Record<string, unknown>, step: Step) =>
  step === "filter" || prefs[`${step}_on_error`] === STOP;

function doStep(step: Step, text: string): string {
  if (step === "filter") return filter(text);
  if (step === "polish") return text.endsWith("。") ? text : `${text}。`;
  return `[EN] ${text}`;
}

interface Ran {
  text: string;
  sourceText: string;
  durationMs: number;
  steps: { step: Step; name: string; durationMs: number; outcome: "succeeded" | "failed"; error?: string }[];
  skipped: { step: Step; reason: string }[];
  failed: string | null;
}

/** 照设置（或只跑 `only`）处理一句：要 Key 的没有 Key 跳过（和 src/lib.rs 的 `run` 一样）。 */
function run(text: string, only: Step[] | null): Ran {
  const s = current();
  let steps = only ?? stepsOn(s.prefs);
  const skipped: Ran["skipped"] = [];
  if (!s.keyReady) {
    steps = steps.filter((step) => {
      if (step === "filter") return true;
      skipped.push({ step, reason: noKey(step) });
      return false;
    });
  }
  let out = text;
  const done: Ran["steps"] = [];
  for (const step of steps) {
    out = doStep(step, out);
    done.push({ step, name: NAMES[step], durationMs: 0, outcome: "succeeded" });
  }
  return { text: out, sourceText: text, durationMs: 0, steps: done, skipped, failed: null };
}

/** 语音输入的工具（页面经桥调；她和自动化的那几个在预览里也走这里）。认不得的工具是 null。 */
export function voiceInputCall(tool: string, args: Record<string, unknown>): PluginToolResult | null {
  const s = current();
  switch (tool) {
    case "voice-input.filter": {
      const text = textArg(args);
      const out = filter(text);
      return ok({ changed: out !== text, text: out });
    }
    case "voice-input.polish":
    case "voice-input.translate": {
      const step: Step = tool === "voice-input.polish" ? "polish" : "translate";
      const text = textArg(args);
      if (!s.keyReady) throw new Error(noKey(step));
      return ok({ text: doStep(step, text) });
    }
    case "voice-input.try": {
      const ran = run(textArg(args), stepsArg(args));
      return ok({ text: ran.text, sourceText: ran.sourceText, durationMs: ran.durationMs, steps: ran.steps, skipped: ran.skipped });
    }
    case "voice-input.process": {
      const ran = run(textArg(args), stepsArg(args));
      const record = `mock-${s.next++}`;
      if (s.prefs.records !== "不记录") {
        s.records.unshift({
          sessionId: record, ts: new Date().toISOString(), engineId: "", profileId: null, finalText: ran.text,
          sourceText: ran.sourceText, processDurationMs: ran.durationMs, audioMs: 0, firstPartialMs: null,
          finalizeLatencyMs: null, outcome: "processed", error: null, audioFile: null,
        });
      }
      return ok({ text: ran.text, sourceText: ran.sourceText, record, steps: ran.steps, skipped: ran.skipped });
    }
    case "voice-input.mark": {
      const id = typeof args.record === "string" ? args.record : "";
      if (!id) throw new Error("要给 record");
      if (args.result !== "sent" && args.result !== "failed") throw new Error("result 是 sent 或 failed");
      const outcome = args.result === "sent" ? "sent" : "error";
      const found = s.records.find((r) => r.sessionId === id);
      // 找不到（识别记录关着、被删了、清空了）不算错：记账不挡着发
      if (found) {
        const receipt = (args.receipt ?? {}) as { reason?: string; game?: MockRecord["game"]; channel?: MockRecord["channel"] };
        found.outcome = outcome;
        found.error = outcome === "sent" ? null : receipt.reason || "没发出去";
        if (receipt.game) found.game = receipt.game;
        if (receipt.channel) found.channel = receipt.channel;
      }
      return ok({ record: id, outcome, found: !!found });
    }
    case "voice-input.status": {
      const p = s.prefs;
      const onError = (step: Step) => (required(p, step) ? "required" : "best-effort");
      const out: Record<string, unknown> = {
        steps: [
          { step: "filter", name: NAMES.filter, on: p.filter === true, onError: onError("filter"), blocklist: { custom: false, path: null, rules: rules.length } },
          { step: "polish", name: NAMES.polish, on: p.polish === true, onError: onError("polish"), style: p.polish_style },
          { step: "translate", name: NAMES.translate, on: p.translate === true, onError: onError("translate"), to: p.translate_to },
        ],
        keyReady: s.keyReady,
        records: { mode: p.records, max: p.records_max, audio: p.records_audio === true },
      };
      if (!s.keyReady) out.reason = NO_KEY_REASON;
      return ok(out);
    }
    case "voice-input.records": {
      const limit = typeof args.limit === "number" ? Math.min(Math.max(args.limit, 1), 1000) : 50;
      return ok({ records: structuredClone(s.records.slice(0, limit)), total: s.records.length, truncated: s.records.length > limit });
    }
    case "voice-input.records.delete": {
      if (typeof args.sessionId !== "string" || typeof args.ts !== "string") throw new Error("要给 sessionId 和 ts");
      s.records = s.records.filter((r) => !(r.sessionId === args.sessionId && r.ts === args.ts));
      return ok({ deleted: true });
    }
    case "voice-input.records.clear":
      s.records = [];
      return ok({ cleared: true });
    case "voice-input.audio":
      return ok({ data: null });
    case "voice-input.blocklist":
      return ok({ csv: starterCsv, rules: rules.length });
    case "voice-input.profiles.list":
      return ok({ profiles: structuredClone(s.profiles), activeProfile: s.activeProfile });
    case "voice-input.profiles.save": {
      const id = String(args.id ?? "").trim();
      const name = String(args.name ?? "").trim();
      if (!id || !name) throw new Error("方案 id 和名称不能为空");
      const existing = s.profiles.find((p) => p.id === id);
      const nextProfile: MockInputProfile = {
        id,
        name,
        processNames: id === "*" ? [] : Array.isArray(args.processNames) ? args.processNames.map(String) : [],
        openKey: String(args.openKey ?? ""),
        sendKey: String(args.sendKey ?? ""),
        preOpenMs: Number(args.preOpenMs ?? 0),
        prePasteMs: Number(args.prePasteMs ?? 0),
        preSendMs: Number(args.preSendMs ?? 0),
        preferClipboardPaste: Boolean(args.preferClipboardPaste),
        channels: Array.isArray(args.channels) ? structuredClone(args.channels as MockChannel[]) : [],
        hotwords: Array.isArray(args.hotwords) ? args.hotwords.map(String) : [],
        builtin: existing?.builtin ?? false,
        customized: true,
      };
      if (existing) Object.assign(existing, nextProfile);
      else s.profiles.push(nextProfile);
      return ok({ profile: structuredClone(nextProfile) });
    }
    case "voice-input.profiles.delete": {
      const id = String(args.id ?? "").trim();
      if (id === "*") throw new Error("通用方案（*）不能删除");
      s.profiles = s.profiles.filter((p) => p.id !== id);
      return ok({ deleted: true, id });
    }
    case "voice-input.profiles.reset": {
      const id = String(args.id ?? "").trim();
      const base = defaultMockProfiles().find((p) => p.id === id);
      if (!base) throw new Error(`${id} 不是内置预设方案`);
      const idx = s.profiles.findIndex((p) => p.id === id);
      if (idx >= 0) s.profiles[idx] = base;
      else s.profiles.push(base);
      return ok({ profile: structuredClone(base) });
    }
    case "voice-input.channel.next": {
      const pid = typeof args.profile === "string" && args.profile ? args.profile : s.activeProfile;
      const p = s.profiles.find((x) => x.id === pid) ?? s.profiles[0];
      if (!p || p.channels.length < 2) {
        return ok({ profile: p?.id ?? "*", switched: false, reason: "这个游戏只有一个频道" });
      }
      const cur = s.channel[p.id];
      const idx = cur ? p.channels.findIndex((c) => c.id === cur) : p.channels.findIndex((c) => c.default);
      const nextCh = p.channels[((idx < 0 ? 0 : idx) + 1) % p.channels.length];
      s.channel[p.id] = nextCh.id;
      return ok({ profile: p.id, switched: true, channel: nextCh.id, label: nextCh.label });
    }
    case "voice-input.channel.current": {
      const pid = typeof args.profile === "string" && args.profile ? args.profile : s.activeProfile;
      const p = s.profiles.find((x) => x.id === pid) ?? s.profiles[0];
      const ch = p?.channels.find((c) => c.id === s.channel[p.id]) ?? p?.channels.find((c) => c.default) ?? p?.channels[0];
      return ok({ profile: p?.id ?? "*", channel: ch?.id ?? "default", label: ch?.label ?? "默认" });
    }
    case "voice-input.resend": {
      const wanted = typeof args.record === "string" && args.record ? args.record : null;
      const found = wanted
        ? s.records.find((r) => r.sessionId === wanted)
        : s.records.find((r) => r.finalText.trim().length > 0);
      if (!found) throw new Error("找不到这条识别记录（可能删了或者清空了）");
      if (!found.finalText.trim()) throw new Error("这条识别记录没有字，没什么可发");
      found.outcome = "sent";
      found.error = null;
      return ok({
        record: found.sessionId,
        text: found.finalText,
        ok: true,
        game: found.game ?? { id: s.activeProfile, name: s.activeProfile === "*" ? "通用" : s.activeProfile },
        channel: found.channel ?? { id: "default", name: "默认" },
      });
    }
    case "voice-input.send":
      return ok({
        ok: true,
        game: { id: s.activeProfile, name: s.activeProfile === "*" ? "通用" : s.activeProfile },
        channel: { id: String(args.channel ?? "default"), name: String(args.channel ?? "默认") },
        route: "keys",
        lines: 1,
        sentLines: 1,
      });
    default:
      return null;
  }
}
// i18n-ignore-end
