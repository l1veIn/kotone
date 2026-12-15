// 自动化（ADR 013、ADR 045）：执行记录（含提醒）、已保存的自动化、运行与停止。动作只有程序一种：
// 说一句、弹幕、推送、交给她都是程序里的函数；“用不用游戏窗口”“会不会叫她”由后端看源码算好给界面。
// 浏览器预览使用本地示例数据，不运行任何程序、不按键。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { isTauri } from "./ipc";
import { onBus } from "./bus";
import type { DeliveryKind } from "./assistant";
import type { FieldSpec } from "./pluginSettings";
import { m } from "./paraglide/messages.js";
import { PREVIEW_PLUGIN_TOOLS, previewPluginAutomations } from "./ipc/pluginsMock";

export type RunStatus = "pending" | "running" | "finished" | "failed" | "cancelled" | "missed";

export interface RunTarget { handle: number; pid: number; label: string }

/** 一次执行跑的程序（快照）。`automationId`、`target` 总是在（临时程序、不用游戏窗口的是 null）；
 * 只有按游戏事件触发的才带 `event`（只露类型和游戏）。列表里带源码（认提醒用）。 */
export interface RunAction {
  kind: "program";
  name: string;
  source?: string;
  automationId: string | null;
  args: Record<string, unknown>;
  target: RunTarget | null;
  event?: { type: string; game?: string | null };
}

export interface ProgramReport { outcome: "finished" | "stopped" | "limit" | "error"; keys: number; durationMs: number; log: string[] }

/** 调用方（ADR 057，后端 `kotone_core::catalog::Caller`）：谁发起的。 */
export type RunCaller =
  | { kind: "player" }
  | { kind: "kotone" }
  | { kind: "companion"; background: boolean }
  | { kind: "automation"; id: string; author: { kind: string; id?: string; name?: string } }
  | { kind: "plugin"; id: string }
  | { kind: "externalAgent"; name: string };

/** 一次执行（执行记录） */
export interface AutomationRun {
  id: string;
  /** 谁发起的（以前是 `sessionId` 一串字）。 */
  caller: RunCaller;
  /** 她发起的：哪段对话（别人发起的没有）。 */
  conversation?: string;
  action: RunAction;
  createdAtMs: number;
  dueAtMs: number;
  status: RunStatus;
  message?: string | null;
  startedAtMs?: number | null;
  finishedAtMs?: number | null;
  report?: ProgramReport | null;
}

export interface RunsSnapshot { running: number; pending: number; maxRunning: number; runs: AutomationRun[] }

export type ParamType = "number" | "text" | "boolean" | "choice" | "key" | "region" | "color" | "image";
export interface Region { x: number; y: number; w: number; h: number }
export interface Color { r: number; g: number; b: number }

/** 入参声明（没有 default = 必填） */
export interface ParamSpec {
  name: string;
  label: string;
  description: string;
  type: ParamType;
  min?: number | null;
  max?: number | null;
  integer?: boolean;
  maxLength?: number;
  options?: string[];
  default?: unknown;
}

/** 自动化做什么：一段程序（列表里不带源码，`automation_get` 才带）。 */
export interface AutomationBody { kind: "program"; source?: string }

/** 游戏事件触发（ADR 036 D6）：哪些事发生时运行。 */
export interface EventTrigger {
  /** 事件类型（“或”），也可以写前缀 lol.* */
  event: string[];
  /** 只在这个游戏配置上触发；不写 = 任何游戏 */
  game?: string | null;
  /** 对事件数据的子集匹配，数组表示“或” */
  match?: Record<string, unknown>;
  /** 阶段保持多少秒才触发（只用于 game.phase_changed：ADR 069 第 4 期起它不会再发生，界面不再编辑，存着的照留） */
  for?: number;
  mode?: "single" | "restart" | "queued";
  oncePerMatch?: boolean;
  cooldownSeconds?: number;
  enabled: boolean;
}

/** 状态条件触发（`on.when`，ADR 075 第 3 期）：共享世界状态表里一个命名空间（`kotone` 或插件 id）的条件从不成立变成成立时
 * 运行一次。条件由她或插件写，界面只显示、能开关（改条件跟她说，待玩家定）。 */
export interface StateTrigger {
  state: string;
  /** 只读的 Luau 条件，快照顶层字段是全局名字 */
  when: string;
  /** 要连续成立几秒（没有 = 一成立就算） */
  forSecs?: number;
  /** 触发以后要等它成立才能再触发 */
  resetWhen?: string | null;
  /** 每局（或命名空间清空前）最多触发一次 */
  oncePerMatch?: boolean;
  /** 两次触发之间至少间隔多少秒 */
  cooldownSeconds?: number;
  enabled: boolean;
}

/** 自动化的 `on`：游戏事件触发或状态条件触发。 */
export type Trigger = EventTrigger | StateTrigger;

export function isStateTrigger(on: Trigger | null | undefined): on is StateTrigger {
  return !!on && "state" in on;
}

/** 程序里的 ask()（交给她）按游戏事件触发时每个自动化每局最多几次（和后端 `games::ASKS_PER_MATCH` 一致）。 */
export const ASKS_PER_MATCH = 3;

/** 定时（类似 crontab，本地时间）：到点用 args 运行一次；错过的不补。 */
export interface Schedule { cron: string; enabled: boolean; args: Record<string, unknown> }

export interface Automation {
  id: string;
  name: string;
  description: string;
  params: ParamSpec[];
  action: AutomationBody;
  createdBy: "user" | "companion" | "agent";
  createdAtMs: number;
  updatedAtMs: number;
  schedule?: Schedule | null;
  /** 游戏事件触发或状态条件触发。 */
  on?: Trigger | null;
  /** 只靠宿主注入的事件数据运行，不能绑热键或轮盘。 */
  requiresEvent?: boolean;
  /** 定时的下一次（列表里才有）。 */
  nextRunAtMs?: number | null;
  /** 程序里用到游戏窗口（按键、看屏幕……）：▶ 先倒数让你切到游戏，运行时绑那个窗口（ADR 045 D4）。 */
  usesWindow: boolean;
  /** 程序里会叫她（ask）：每次花一次 AI 调用，不当工具交给她。 */
  asks: boolean;
  /** 程序里 `tool()` 调的工具（按出现的先后）现在怎么样（ADR 046 D9，后端按权限和插件开关算）。 */
  tools: ProgramTool[];
  /** 有要你在「自动化」页点“允许”的工具：允许之前它完全不运行（ADR 046 D3）。 */
  needsConfirm: boolean;
  /** 插件带的自动化（ADR 067 第 2 期）：能开关、能调参数，不能改、不能删。普通自动化没有。 */
  instance?: AutomationInstance | null;
  /** 从插件带的哪条自动化复制来的：界面写“不再跟着插件更新”。 */
  forkedFrom?: ForkedFrom | null;
  /** 升级时按对照表改写过程序里的旧名字（ADR 072：“0.2.0 变了什么”那一页列“已按新名字改写”）；再存一次就没了。 */
  renamedIn?: string | null;
}

/** 旧列表和浏览器预览没有 requiresEvent，照桌面端 automation::hotkeys 的规则判断。 */
export function canBindManually(a: Automation): boolean {
  if (a.requiresEvent != null) return !a.requiresEvent;
  return !a.instance || !!a.instance.hotkey || !!a.schedule || !a.on || isStateTrigger(a.on);
}

/** 插件带的自动化现在为什么不跑：插件关着 / 第三方插件要等权限里允许（ADR 067 第 3 期）。 */
export type InstanceBlocked = "pluginOff" | "needsPermission";

/** 插件自带自动化依赖的其他插件及其当前状态。 */
export interface AutomationDependency {
  plugin: string;
  name: string;
  installed: boolean;
  enabled: boolean;
}

/** 插件带的自动化（实例，后端 `kotone_script::bundled::InstanceView`）：源码在插件里，这里只有开关和参数。 */
export interface AutomationInstance {
  plugin: string;
  pluginName: string;
  automation: string;
  pluginVersion: string;
  enabled: boolean;
  blocked?: InstanceBlocked | string | null;
  /** 参数（和插件设置同一种字段定义，表单照它画）。 */
  fields: FieldSpec[];
  /** 现在用的值（短名 → 值）。 */
  values: Record<string, unknown>;
  /** 改过的（短名）。 */
  changed: string[];
  /** 插件升级后重置了哪些参数（`params` 是参数的名字）：那一条上写一行字，再调参数就没了。 */
  notice?: { version: string; params: string[] } | null;
  /** 原版的更新说明。from 列出需提醒其副本的插件版本。 */
  update?: { from: string[]; note: string } | null;
  hotkey?: { press: "tap" | "hold" } | null;
  defaultEnabled: boolean;
  /** 依赖的其他插件及其安装 / 开启状态。 */
  dependencies?: AutomationDependency[];
  /** 整个 .luau 文件（说明 + 程序）：只在 getAutomation 里有。 */
  file?: string;
}

export interface ForkedFrom { plugin: string; automation: string; pluginVersion: string }

/** 程序里调的一个工具现在怎么样：ready 能调；confirm 要你允许；off 插件或数据开关关着；blocked 调不了。 */
export type ToolState = "ready" | "confirm" | "off" | "blocked";

/** `title` 是工具说明的第一句（可能很长、可能是英文），界面上用 `toolLabel`；`reason` 说为什么（ready 是空的）。 */
export interface ProgramTool { name: string; title: string; state: ToolState; reason: string }

/** 编辑器里“会调用：…”那一行（`automation_tools`，照编辑器里还没存的程序算）：工具名不是直接写的时 `tools` 为空、
 * `error` 说原因（这样存不进来）。 */
export interface ToolsPreview { tools: ProgramTool[]; needsConfirm: boolean; error: string | null }

const HAN = /[\u4e00-\u9fff]/;
/** 工具在界面上的名字（`title` 很长，例如“放歌（网易云音乐，Kotone 自己放，马上出声）”）：说明第一句截到第一个括号、
 * 逗号、冒号之前，短的中文写成“放歌（music）”，别的（英文说明、太长）只写工具名。 */
export function toolLabel(tool: Pick<ProgramTool, "name" | "title">): string {
  const short = tool.title.split(/[\uff08(\uff0c,\uff1a:\uff1b;\u3002]/)[0].trim();
  return short && short !== tool.name && HAN.test(short) && [...short].length <= 12 ? m.auto_tools_label({ title: short, name: tool.name }) : tool.name;
}

/** 一个工具为什么调不了 / 要允许的那句：原因里本来就写了工具名的照原样，没写的前面加上是哪个工具。 */
export function toolReason(tool: ProgramTool): string {
  return tool.reason.includes(tool.name) ? tool.reason : m.auto_tools_reason({ tool: toolLabel(tool), reason: tool.reason });
}

/** 插件关着、调不了的工具：存得下，改好之前它不运行（ADR 046 D3）。 */
export function unusableTools(tools: ProgramTool[]): ProgramTool[] {
  return tools.filter((t) => t.state === "off" || t.state === "blocked");
}

/** 新建时选的模板（ADR 045 D9）：说一句 / 放一行字 / 让她做 / 空白程序，和带触发的“一条龙跑完放一行字”。名字和说明界面按 id 取文案。 */
export interface AutomationTemplate {
  id: string;
  name: string;
  description: string;
  params: ParamSpec[];
  source: string;
  /** 带好的“当……的时候”（没有 = 新建时自己选）。 */
  on?: EventTrigger;
  /** 要哪个第三方插件：Kotone 预设的 id（`zzz-onedragon`）；触发里的事件名以它开头，界面换成用着这份预设的插件的 id。 */
  preset?: string;
}

/** `automation_saved_list` 的结果。 */
export interface SavedList { automations: Automation[]; max: number; templates: AutomationTemplate[] }

/** ▶ 的结果：用到游戏窗口的先倒数；不用的直接排上（马上开始的是 started，晚一会儿的是 scheduled）。 */
export type RunSavedResult =
  | { status: "countdown"; seconds: number }
  | { status: "started" | "scheduled"; id: string; target: null; dueAtUnixMs: number };

/** 定时的常用写法（界面里选）；其余写 cron。 */
export type SchedulePreset =
  | { kind: "daily"; time: string }
  | { kind: "weekdays"; time: string }
  | { kind: "hourly" }
  | { kind: "minutes"; every: number }
  | { kind: "cron"; cron: string };

export function presetToCron(preset: SchedulePreset): string {
  const hm = (time: string) => {
    const [h, m] = time.split(":").map((v) => Number(v) || 0);
    return `${Math.min(59, Math.max(0, m))} ${Math.min(23, Math.max(0, h))}`;
  };
  switch (preset.kind) {
    case "daily": return `${hm(preset.time)} * * *`;
    case "weekdays": return `${hm(preset.time)} * * 1-5`;
    case "hourly": return "0 * * * *";
    case "minutes": return `*/${Math.min(59, Math.max(1, Math.round(preset.every)))} * * * *`;
    case "cron": return preset.cron.trim();
  }
}

export function cronToPreset(cron: string): SchedulePreset {
  const t = cron.trim();
  const pad = (n: string) => n.padStart(2, "0");
  let m = /^(\d{1,2}) (\d{1,2}) \* \* \*$/.exec(t);
  if (m) return { kind: "daily", time: `${pad(m[2])}:${pad(m[1])}` };
  m = /^(\d{1,2}) (\d{1,2}) \* \* 1-5$/.exec(t);
  if (m) return { kind: "weekdays", time: `${pad(m[2])}:${pad(m[1])}` };
  if (t === "0 * * * *" || t === "@hourly") return { kind: "hourly" };
  m = /^\*\/(\d{1,2}) \* \* \* \*$/.exec(t);
  if (m) return { kind: "minutes", every: Number(m[1]) };
  return { kind: "cron", cron: t };
}

/** 给人看的定时说明：“每天 08:00”“工作日 09:30”“每 10 分钟”…… */
export function describeSchedule(cron: string): string {
  const p = cronToPreset(cron);
  switch (p.kind) {
    case "daily": return m.auto_schedule_daily({ time: p.time });
    case "weekdays": return m.auto_schedule_weekdays({ time: p.time });
    case "hourly": return m.auto_schedule_hourly();
    case "minutes": return m.auto_schedule_every_minutes({ minutes: p.every });
    case "cron": return cron === "@daily" ? m.auto_schedule_daily_midnight() : m.auto_schedule_cron({ cron });
  }
}

export interface AutomationDraft {
  id?: string | null;
  name: string;
  description: string;
  params: ParamSpec[];
  action: AutomationBody;
  schedule?: Schedule | null;
  on?: Trigger | null;
}

export const PARAM_TYPES: { id: ParamType; label: string }[] = [
  { id: "number", label: m.auto_param_type_number() },
  { id: "text", label: m.auto_param_type_text() },
  { id: "boolean", label: m.auto_param_type_boolean() },
  { id: "choice", label: m.auto_param_type_choice() },
  { id: "key", label: m.auto_param_type_key() },
  { id: "region", label: m.auto_param_type_region() },
  { id: "color", label: m.auto_param_type_color() },
  { id: "image", label: m.auto_param_type_image() },
];

/** 提醒的三段固定程序（和后端 `kotone-script/src/runs.rs` 的 REMIND_* 一致，ADR 045 D3）→ 回答方式。 */
const REMINDER_SOURCES: Record<string, DeliveryKind[]> = {
  "say(args.text)": ["voice"],
  "danmaku(args.text)": ["danmaku"],
  "say(args.text, { danmaku = true })": ["voice", "danmaku"],
};

/** 提醒形状的程序（三段固定源码之一、`args.text` 是文字）：她设的提醒、旧的播报、“X 秒之后提醒我”（样子）跑出来的都是。
 * 和后端 `Run::as_reminder` 同一个认法；执行记录里带源码，所以不靠“有没有绑窗口”猜。 */
export function reminderOf(run: AutomationRun): { text: string; delivery: DeliveryKind[] } | null {
  const delivery = REMINDER_SOURCES[run.action.source?.trim() ?? ""];
  const text = run.action.args?.text;
  return delivery && typeof text === "string" ? { text, delivery } : null;
}

/** 展示名：提醒取正文，别的取名字。 */
export function runTitle(run: AutomationRun): string {
  return reminderOf(run)?.text || run.action.name || m.auto_kind_program();
}

// ---------- 浏览器预览数据 ----------

const t0 = Date.now();
/** 预览数据：今天或明天的 h:m。 */
function nextAt(h: number, m: number): number {
  const d = new Date();
  d.setHours(h, m, 0, 0);
  if (d.getTime() <= Date.now()) d.setDate(d.getDate() + 1);
  return d.getTime();
}

/** 预览里粗略地看程序用到了什么（真实应用由后端 `ProgramUses::of` 算）：去掉注释和字符串，找当函数名用的名字。 */
const WINDOW_FUNCTIONS = ["key", "key_down", "key_up", "type_text", "chat", "click", "mouse_move", "mouse_down", "mouse_up", "scroll",
  "brightness", "color_at", "ocr", "find_text", "find_color", "find_image", "game_focused"];
function previewUses(source: string): { usesWindow: boolean; asks: boolean } {
  const code = source.replace(/--\[(=*)\[[\s\S]*?\]\1\]|--[^\n]*|\[(=*)\[[\s\S]*?\]\2\]|"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'/g, " ");
  const names = new Set([...code.matchAll(/(?<![.:\w])([A-Za-z_]\w*)(?!\s*=[^=])/g)].map((match) => match[1]));
  return { usesWindow: WINDOW_FUNCTIONS.some((name) => names.has(name)), asks: names.has("ask") };
}

/** 预览里的工具（真实应用由后端按权限、插件开关和工具目录算，ADR 046 D2、D3）：标题是说明的第一句。 */
// i18n-ignore-start：预览里模拟后端给的工具说明和原因
const PREVIEW_TOOLS: Record<string, { title: string; state: ToolState; reason: string }> = {
  "music.player": { title: "放歌（网易云音乐，Kotone 自己放，马上出声）", state: "ready", reason: "" },
  "settings.update": { title: "Deep-merge a partial settings patch, exactly like saving in the settings page: values are validated…", state: "confirm", reason: "会修改设置" },
  "game_chat.send": { title: "把一段话发到当前游戏的聊天", state: "blocked", reason: "game_chat.send 会往游戏里打字或按键，程序里不能调：用程序自己的 chat() / key() / click()" },
  // 插件的工具（第 4 步 9e-1 起示例在各插件的 e2e/mock.ts，本体不写游戏 id）
  ...PREVIEW_PLUGIN_TOOLS,
};
const previewMissing = (name: string) => /^(automation|saved)\./.test(name)
  ? `程序里不能调自动化自己的工具（${name}）：会绕圈，也能绕过确认`
  : `找不到工具 ${name}（插件没装或被删了，或者名字写错了）`;
const NOT_A_LITERAL = "tool() 的第一个参数要直接写工具名，例如 tool(\"music.player\", { action = \"play\" })：不能用变量或拼出来的名字，也别拿 tool 当变量名";
// i18n-ignore-end

/** 预览里粗略地列程序调的工具（真实应用由后端 `tools_called` 用记号器算）：去掉注释，`tool(` / `tool ` 后面要直接写名字。 */
function previewToolNames(source: string): { names: string[]; error: string | null } {
  const code = source.replace(/--\[(=*)\[[\s\S]*?\]\1\]|--[^\n]*/g, " ");
  const names: string[] = [];
  const call = /(?<![.:\w])tool\s*(\()?\s*/g;
  for (let found = call.exec(code); found; found = call.exec(code)) {
    const literal = /^(["'])((?:[^"'\\\n]|\\.)*)\1/.exec(code.slice(call.lastIndex));
    if (literal) {
      if (!names.includes(literal[2])) names.push(literal[2]);
    } else if (found[1]) {
      return { names: [], error: NOT_A_LITERAL };
    }
  }
  return { names, error: null };
}

/** 预览里每个工具现在怎么样：要允许的，`allowed` 里有它就算能调（程序没改过才传）。 */
function previewToolStates(source: string, allowed: string[]): ToolsPreview {
  const { names, error } = previewToolNames(source);
  const tools: ProgramTool[] = names.map((name) => {
    const known = PREVIEW_TOOLS[name];
    if (!known) return { name, title: name, state: "blocked", reason: previewMissing(name) };
    return known.state === "confirm" && allowed.includes(name)
      ? { name, title: known.title, state: "ready", reason: "" }
      : { name, title: known.title, state: known.state, reason: known.reason };
  });
  return { tools, needsConfirm: tools.some((t) => t.state === "confirm"), error };
}

const REMIND_BOTH = "say(args.text, { danmaku = true })";
let previewRuns: AutomationRun[] = [
  {
    id: "preview-run-1", caller: { kind: "player" }, status: "running", createdAtMs: t0 - 20_000, dueAtMs: t0 - 20_000, startedAtMs: t0 - 20_000,
    // i18n-ignore-start：浏览器预览的示例数据（真实应用里来自后端或玩家自己的数据），不是界面文字
    action: { kind: "program", name: "界面示例：每秒按 Q", source: "every(args.interval, function() key(args.key) end, { times = args.times })", automationId: "preview-auto-1", args: { key: "Q", interval: 1000 }, target: { handle: 1, pid: 1, label: "示例游戏 (game.exe)" } },
  },
  {
    // 她设的提醒：提醒形状的程序，不属于任何已保存的自动化、不绑窗口
    id: "preview-run-2", caller: { kind: "player" }, status: "pending", createdAtMs: t0, dueAtMs: t0 + 300_000,
    action: { kind: "program", name: "界面示例：打野有闪了", source: REMIND_BOTH, automationId: null, args: { text: "界面示例：打野有闪了" }, target: null },
  },
  {
    id: "preview-run-3", caller: { kind: "player" }, status: "finished", createdAtMs: t0 - 600_000, dueAtMs: t0 - 600_000, startedAtMs: t0 - 600_000, finishedAtMs: t0 - 590_000,
    action: { kind: "program", name: "界面示例：变黑就按回车", source: "wait_until(function() return brightness(region(0, 0, 0.1, 0.1)) < 0.1 end); key(\"Enter\")", automationId: null, args: {},
      target: { handle: 1, pid: 1, label: "示例游戏 (game.exe)" } },
    report: { outcome: "finished", keys: 1, durationMs: 9_800, log: ["左上角变黑了"] },
  },
];
/** 预览里存着的自动化：调的工具和要不要允许每次照源码现算（`describePreview`）。 */
export type PreviewAutomation = Omit<Automation, "tools" | "needsConfirm">;
let previewAutomations: PreviewAutomation[] = [
  {
    id: "preview-auto-1", name: "界面示例：连按某键", description: "每隔一段时间按一次指定的键", createdBy: "user", createdAtMs: t0, updatedAtMs: t0,
    params: [
      { name: "key", label: "按键", description: "", type: "key", default: "Q" },
      { name: "interval", label: "间隔（毫秒）", description: "", type: "number", min: 50, max: 10000, integer: true, default: 1000 },
      { name: "times", label: "次数", description: "", type: "number", min: 1, max: 1000, integer: true },
    ],
    action: { kind: "program", source: "every(args.interval, function() key(args.key) end, { times = args.times })" },
    usesWindow: true, asks: false,
  },
  {
    // 以前的“播报”转换过来就是这样一小段程序（ADR 045 D1）
    id: "preview-auto-2", name: "界面示例：喝水提醒", description: "", createdBy: "agent", createdAtMs: t0, updatedAtMs: t0,
    params: [], action: { kind: "program", source: "danmaku(\"该喝水了\")" },
    schedule: { cron: "0 22 * * *", enabled: true, args: {} }, nextRunAtMs: nextAt(22, 0),
    usesWindow: false, asks: false,
  },
  {
    // 本体不内置任何自动化（ADR 067 第 5 期）：这是玩家自己的一条（老用户以前装的“X 秒之后提醒我”升级后留下来的就是这样，“提醒什么”
    // 没有缺省值）；新建时选样子“X 秒之后提醒我”得到的也是它
    id: "preview-remind", name: "X 秒之后提醒我", description: "过一会儿用语音和弹幕提醒你一句话，例如 300 秒后提醒“打小龙”。",
    createdBy: "user", createdAtMs: t0, updatedAtMs: t0,
    params: [
      { name: "delay_seconds", label: "几秒之后", description: "最多一天（86400 秒）", type: "number", min: 1, max: 86400, integer: true, default: 60 },
      { name: "text", label: "提醒什么", description: "", type: "text", maxLength: 100 },
    ],
    action: { kind: "program", source: REMIND_BOTH },
    usesWindow: false, asks: false,
  },
  // 玩家自己写的一条“让她做”，按游戏事件触发、关着（第 4 步 9e-1 起示例在各插件的 e2e/mock.ts）
  ...previewPluginAutomations(t0),
];
/** 和后端 `library::templates()` 一样的模板（名字和说明界面按 id 取文案，这里的只是后端给的原文）。 */
const previewTemplates: AutomationTemplate[] = [
  { id: "say", name: "说一句", description: "她开口说一句话。想同时弹幕就写 say(args.text, { danmaku = true })。",
    params: [{ name: "text", label: "说什么", description: "", type: "text", maxLength: 200, default: "该看小地图了" }], source: "say(args.text)\n" },
  { id: "push", name: "放一行字", description: "在 Kotone 聊天里记一条、悬浮窗显示一行；不出声，不调用 AI。最多 40 字。",
    params: [{ name: "text", label: "显示什么", description: "", type: "text", maxLength: 40, default: "记得买真眼" }], source: "line(args.text)\n" },
  { id: "ask", name: "让她做", description: "把一句话交给她，她看着办（查战绩、说话、调工具都行）。每次花一次 AI 调用；按游戏事件触发时每局最多 3 次。",
    params: [{ name: "request", label: "让她做什么", description: "", type: "text", maxLength: 200, default: "看看现在的情况，用一句话告诉我该注意什么" }], source: "ask(args.request)\n" },
  { id: "blank", name: "空白程序", description: "自己写一段程序。要通知就写 say / danmaku / line，不写就安静；按键、连点这类可以先选对应的样子再改。",
    params: [], source: "-- 在这里写程序，例如：\n-- say(\"该买眼了\")\n" },
  // 以前本体装的提醒和按键连点类（ADR 067 第 5 期起是样子，`crates/kotone-script/templates/*.luau` 原样抄来）
  {"id": "remind-later", "name": "X 秒之后提醒我", "description": "过一会儿用语音和弹幕提醒你一句话，例如 300 秒后提醒“打小龙”。", "params": [{"name": "delay_seconds", "label": "几秒之后", "description": "最多一天（86400 秒）", "type": "number", "min": 1, "max": 86400, "integer": true, "default": 60}, {"name": "text", "label": "提醒什么", "description": "", "type": "text", "maxLength": 100, "default": "打小龙"}], "source": "say(args.text, { danmaku = true })\n"},
  {"id": "key-repeat", "name": "每隔几毫秒按一个键", "description": "连发：每隔一段时间按一次同一个键，按到时间为止（例如每 500 毫秒按一次 F 拾取）。", "params": [{"name": "key", "label": "按哪个键", "description": "例如 Q、F、Space、Ctrl+1", "type": "key", "default": "F"}, {"name": "interval_ms", "label": "每隔几毫秒", "description": "最快 50 毫秒", "type": "number", "min": 50, "max": 60000, "integer": true, "default": 500}, {"name": "seconds", "label": "一共按多少秒", "description": "最长 30 分钟", "type": "number", "min": 1, "max": 1800, "integer": true, "default": 60}], "source": "every(args.interval_ms, function()\n  key(args.key)\nend, { for_ms = args.seconds * 1000 })\n"},
  {"id": "auto-click", "name": "连点鼠标", "description": "连点器：每隔一段时间在指定位置点一下鼠标（位置取区域的中心），点到时间为止。", "params": [{"name": "area", "label": "点哪里", "description": "在游戏窗口里框一块，点它的中心", "type": "region", "default": {"x": 0.45, "y": 0.45, "w": 0.1, "h": 0.1}}, {"name": "button", "label": "哪个键", "description": "", "type": "choice", "options": ["左键", "右键"], "default": "左键"}, {"name": "interval_ms", "label": "每隔几毫秒", "description": "最快 50 毫秒", "type": "number", "min": 50, "max": 60000, "integer": true, "default": 200}, {"name": "seconds", "label": "一共点多少秒", "description": "最长 30 分钟", "type": "number", "min": 1, "max": 1800, "integer": true, "default": 10}], "source": "local x = args.area.x + args.area.w / 2\nlocal y = args.area.y + args.area.h / 2\nlocal button = \"left\"\nif args.button == \"右键\" then button = \"right\" end\nevery(args.interval_ms, function()\n  click(x, y, { button = button })\nend, { for_ms = args.seconds * 1000 })\n"},
  {"id": "hold-key", "name": "按住一个键几秒", "description": "按住不放（例如自动往前跑、蓄力），到时间松开；中途停止也会松开。", "params": [{"name": "key", "label": "按哪个键", "description": "例如 Q、F、Space、Ctrl+1", "type": "key", "default": "W"}, {"name": "seconds", "label": "按住几秒", "description": "最长 30 分钟", "type": "number", "min": 1, "max": 1800, "integer": true, "default": 10}], "source": "key_down(args.key)\nwait(args.seconds * 1000)\nkey_up(args.key)\n"},
  {"id": "key-sequence", "name": "按一串键（连招）", "description": "按顺序按一串键，键之间等一会儿，可以重复几遍（例如 Q W E R 连招）。", "params": [{"name": "keys", "label": "按哪些键", "description": "用空格隔开，例如 Q W E R", "type": "text", "maxLength": 100, "default": "Q W E R"}, {"name": "interval_ms", "label": "每个键之间等几毫秒", "description": "", "type": "number", "min": 50, "max": 10000, "integer": true, "default": 150}, {"name": "times", "label": "重复几遍", "description": "", "type": "number", "min": 1, "max": 100, "integer": true, "default": 1}], "source": "for round = 1, args.times do\n  for k in string.gmatch(args.keys, \"%S+\") do\n    key(k)\n    wait(args.interval_ms)\n  end\nend\n"},
  {"id": "chat-repeat", "name": "每隔几秒在聊天里发一句", "description": "定时喊话：往游戏聊天里发一句（聊天键和频道用游戏配置里的），隔一会儿再发，发够次数为止。别刷屏。", "params": [{"name": "text", "label": "发什么", "description": "", "type": "text", "maxLength": 100, "default": "组队来人"}, {"name": "interval_seconds", "label": "每隔几秒", "description": "", "type": "number", "min": 5, "max": 1800, "integer": true, "default": 60}, {"name": "times", "label": "发几次", "description": "", "type": "number", "min": 1, "max": 20, "integer": true, "default": 3}], "source": "for i = 1, args.times do\n  chat(args.text)\n  if i < args.times then\n    wait(args.interval_seconds * 1000)\n  end\nend\n"},
  {"id": "text-then-key", "name": "看到某段文字就点它或按键", "description": "盯着画面上的一块区域，认出这段文字就点它（或按一个键），例如“接受”出现就点接受。每隔一会儿识别一次文字；用在线文字识别会按次计费。", "params": [{"name": "text", "label": "等哪段文字", "description": "", "type": "text", "maxLength": 40, "default": "接受"}, {"name": "area", "label": "在哪里找", "description": "框小一点识别更快", "type": "region", "default": {"x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0}}, {"name": "click_it", "label": "看到后点它", "description": "关掉就按下面的键", "type": "boolean", "default": true}, {"name": "key", "label": "按哪个键", "description": "例如 Q、F、Space、Ctrl+1", "type": "key", "default": "Enter"}, {"name": "check_ms", "label": "每隔几毫秒看一次", "description": "", "type": "number", "min": 500, "max": 60000, "integer": true, "default": 1500}, {"name": "minutes", "label": "最多等几分钟", "description": "", "type": "number", "min": 1, "max": 30, "integer": true, "default": 10}], "source": "local done = false\nevery(args.check_ms, function()\n  local x, y = find_text(args.area, args.text)\n  if x then\n    if args.click_it then\n      click(x, y)\n    else\n      key(args.key)\n    end\n    done = true\n    return false\n  end\nend, { for_ms = args.minutes * 60000 })\nif not done then\n  danmaku(\"没等到：\" .. args.text)\nend\n"},
  {"id": "color-then-key", "name": "看到某个颜色就按键", "description": "盯着一块区域的颜色（例如血条），这个颜色出现（或消失）时按一个键（例如喝药），按完歇一会儿再看。", "params": [{"name": "area", "label": "看哪里", "description": "框住血条之类的一小块", "type": "region", "default": {"x": 0.05, "y": 0.9, "w": 0.2, "h": 0.04}}, {"name": "color", "label": "什么颜色", "description": "", "type": "color", "default": {"r": 200, "g": 30, "b": 30}}, {"name": "when", "label": "什么时候按", "description": "", "type": "choice", "options": ["颜色消失时", "颜色出现时"], "default": "颜色消失时"}, {"name": "key", "label": "按哪个键", "description": "例如 Q、F、Space、Ctrl+1", "type": "key", "default": "1"}, {"name": "variation", "label": "颜色容差", "description": "0 = 完全一样，越大越宽松", "type": "number", "min": 0, "max": 255, "integer": true, "default": 30}, {"name": "check_ms", "label": "每隔几毫秒看一次", "description": "", "type": "number", "min": 100, "max": 10000, "integer": true, "default": 500}, {"name": "cooldown_ms", "label": "按完歇几毫秒", "description": "", "type": "number", "min": 0, "max": 60000, "integer": true, "default": 3000}, {"name": "minutes", "label": "一共盯几分钟", "description": "最长 30 分钟", "type": "number", "min": 1, "max": 30, "integer": true, "default": 30}], "source": "local want_present = args.when == \"颜色出现时\"\nevery(args.check_ms, function()\n  local x = find_color(args.area, args.color, { variation = args.variation })\n  local present = x ~= nil\n  if present == want_present then\n    key(args.key)\n    if args.cooldown_ms > 0 then\n      wait(args.cooldown_ms)\n    end\n  end\nend, { for_ms = args.minutes * 60000 })\n"},
  { id: "onedragon-push", name: "一条龙跑完放一行字",
    description: "绝区零一条龙跑完或出错时，在 Kotone 聊天里记一行、悬浮窗显示一行；不出声，不调用 AI。要先加绝区零一条龙插件，并在它的「设置 → 事件」里打开“跑完了”“出错了”。",
    params: [{ name: "to", label: "现在的状态（事件自动填）", description: "", type: "text", maxLength: 20, default: "success" }],
    source: "-- 绝区零一条龙跑完 / 出错时放一行字（args.to 由事件自动填上：success 或 failed）\nif args.to == \"failed\" then\n  line(\"绝区零一条龙出错了，去看看\")\nelse\n  line(\"绝区零一条龙跑完了\")\nend\n",
    on: { event: ["zzz-onedragon.run_finished", "zzz-onedragon.run_failed"], game: "zzz", match: {}, for: 0, mode: "single", oncePerMatch: false, cooldownSeconds: 0, enabled: true },
    preset: "zzz-onedragon" },
];
// i18n-ignore-end

/** 测试和演示可以在页面加载前放 `window.__kotoneAutomationSeed`（`[{name, source, createdBy?, description?}]`）：当作她或
 * 外部 Agent 存的（默认 companion），加在示例数据后面。 */
type PreviewSeed = {
  name: string; source: string; createdBy?: Automation["createdBy"]; description?: string;
  on?: Trigger; renamedIn?: string; forkedFrom?: ForkedFrom;
};
const seeds = typeof window === "undefined" ? undefined : (window as unknown as { __kotoneAutomationSeed?: PreviewSeed[] }).__kotoneAutomationSeed;
previewAutomations = [...previewAutomations, ...(Array.isArray(seeds) ? seeds : []).map((seed, index): PreviewAutomation => ({
  id: `preview-seed-${index + 1}`, name: seed.name, description: seed.description ?? "", createdBy: seed.createdBy ?? "companion",
  createdAtMs: t0, updatedAtMs: t0, params: [], action: { kind: "program", source: seed.source }, ...previewUses(seed.source),
  on: seed.on ?? null, ...(seed.renamedIn ? { renamedIn: seed.renamedIn } : {}),
  ...(seed.forkedFrom ? { forkedFrom: seed.forkedFrom } : {}),
}))];

/** 测试和演示可以在页面加载前放 `window.__kotonePluginAutomationSeed`（后端 `automation_get` 给的插件带的自动化，带
 * `instance`，例如 hello 的样本 `crates/kotone-plugin/examples/hello/automation-instance.json`）：当作装着的插件带的自动化。 */
let previewInstances: Automation[] = (() => {
  const seeded = typeof window === "undefined" ? undefined
    : (window as unknown as { __kotonePluginAutomationSeed?: Automation[] }).__kotonePluginAutomationSeed;
  return Array.isArray(seeded) ? structuredClone(seeded) : [];
})();
const previewInstance = (id: string) => previewInstances.find((a) => a.id === id);
/** 预览里插件带的一条自动化（`<插件>.<自动化>`）现在开没开、参数现在的值；没放进来的是 null（当它照默认开着）。插件页面跑它时
 * （`kotone.automation.run`，pluginsMock）看。 */
export function previewInstanceState(id: string): { enabled: boolean; values: Record<string, unknown> } | null {
  const instance = previewInstance(id)?.instance;
  return instance ? { enabled: instance.enabled, values: structuredClone(instance.values ?? {}) } : null;
}
/** 列表里的样子：不带源码和整个文件。 */
function listedInstance(a: Automation): Automation {
  const copy = structuredClone(a);
  copy.action = { kind: "program" };
  if (copy.instance) delete copy.instance.file;
  return copy;
}

/** 预览里玩家点过“允许”的：自动化 id → 允许时的那份程序和允许的工具（真实应用记在定义上；程序一改就作废，ADR 046 D3）。 */
const previewAllowed = new Map<string, { source: string; tools: string[] }>();
function describePreview(a: PreviewAutomation): Automation {
  const source = a.action.source ?? "";
  const allowed = previewAllowed.get(a.id);
  const { tools, needsConfirm } = previewToolStates(source, allowed && allowed.source === source.trim() ? allowed.tools : []);
  return { ...structuredClone(a), tools, needsConfirm };
}
/** 照这份程序记下要允许的工具（和以前允许过的合在一起）。 */
function previewAllow(a: PreviewAutomation) {
  const source = (a.action.source ?? "").trim();
  const before = previewAllowed.get(a.id);
  const kept = before && before.source === source ? before.tools : [];
  const now = previewToolStates(source, kept).tools.filter((t) => t.state === "confirm").map((t) => t.name);
  previewAllowed.set(a.id, { source, tools: [...kept, ...now] });
}

const previewListeners = new Set<() => void>();
const notify = () => previewListeners.forEach((listener) => listener());
const PREVIEW_ONLY = m.auto_preview_only();
/** 列表里不带源码（和后端 `automation_saved_list` 一样），要源码用 getAutomation。 */
const listed = (a: PreviewAutomation): Automation => ({ ...describePreview(a), action: { kind: "program" } });

// ---------- 调用 ----------

export async function listRuns(): Promise<RunsSnapshot> {
  if (isTauri) return invoke("automation_runs");
  const runs = structuredClone(previewRuns);
  return {
    // 名额只数绑了游戏窗口、正在跑的（ADR 045 D5）
    running: runs.filter((r) => r.status === "running" && r.action.target).length,
    pending: runs.filter((r) => r.status === "pending").length,
    maxRunning: 3,
    runs,
  };
}

/** 取消 / 停止一条执行；不给 id = 停下（ADR 045 D6）：运行中的全停，等待中的只取消绑了游戏窗口的，等待中的提醒保留。返回涉及条数。 */
export async function stopRuns(id?: string): Promise<number> {
  if (isTauri) return invoke("automation_stop", { id: id ?? null });
  let count = 0;
  for (const run of previewRuns) {
    const open = run.status === "pending" || run.status === "running";
    const hit = id ? run.id === id : run.status === "running" || !!run.action.target;
    if (open && hit) {
      run.status = "cancelled";
      run.message = "用户停止"; // i18n-ignore：预览里模拟后端写的原因
      run.finishedAtMs = Date.now();
      count++;
    }
  }
  notify();
  return count;
}

const HISTORY_CLEARED_KEY = "kotone.automation.historyClearedBeforeMs";

/** 桌面端记住“清空记录”的时间戳，仅隐藏早于该时刻的已结束执行（不影响进行中的运行）。 */
export function getHistoryClearedBefore(): number {
  if (!isTauri || typeof localStorage === "undefined") return 0;
  try { return Number(localStorage.getItem(HISTORY_CLEARED_KEY)) || 0; } catch { return 0; }
}

/** 清空已结束的历史执行记录（保留运行中与等待中）。返回清空条数。 */
export async function clearHistoryRuns(currentHistoryCount?: number): Promise<number> {
  if (isTauri) {
    try { localStorage.setItem(HISTORY_CLEARED_KEY, String(Date.now())); } catch { /* 仅本地视图状态 */ }
    return currentHistoryCount ?? 0;
  }
  const before = previewRuns.length;
  previewRuns = previewRuns.filter((r) => r.status === "pending" || r.status === "running");
  const removed = before - previewRuns.length;
  if (removed > 0) notify();
  return removed;
}

/** 已保存的自动化、上限和新建用的模板。 */
export async function listSaved(): Promise<SavedList> {
  if (isTauri) return invoke("automation_saved_list");
  return { automations: [...previewAutomations.map(listed), ...previewInstances.map(listedInstance)], max: 200, templates: structuredClone(previewTemplates) };
}

export async function listAutomations(): Promise<Automation[]> {
  return (await listSaved()).automations;
}

export async function getAutomation(id: string): Promise<Automation> {
  if (isTauri) return invoke("automation_get", { id });
  const instance = previewInstance(id);
  if (instance) return structuredClone(instance);
  const found = previewAutomations.find((a) => a.id === id);
  if (!found) throw new Error(`找不到自动化 ${id}`); // i18n-ignore：预览里模拟后端的错误
  return describePreview(found);
}

/** 保存。`confirm` = 玩家点了“允许并保存”（ADR 046 D9）：存好以后照刚存的这份程序允许要确认的工具。
 * 改了程序的，存的时候就要再允许一次（存的时候以前的允许已经作废了）。 */
export async function saveAutomation(draft: AutomationDraft, confirm = false): Promise<Automation> {
  if (isTauri) return invoke("automation_save", { draft, confirm });
  // 草稿可能带着界面状态的代理：存成普通 JSON，之后 structuredClone 才不会出错
  draft = JSON.parse(JSON.stringify(draft)) as AutomationDraft;
  // i18n-ignore-start：预览里模拟后端的错误
  if (!draft.name.trim()) throw new Error("自动化名字不能为空，最多 40 字");
  if (!draft.action.source?.trim()) throw new Error("自动化内容为空或超过 8000 字");
  // i18n-ignore-end
  const now = Date.now();
  const instance = draft.id ? previewInstance(draft.id) : undefined;
  if (instance) return previewFork(instance, draft, now);
  const existing = draft.id ? previewAutomations.find((a) => a.id === draft.id) : undefined;
  const source = draft.action.source.trim();
  const { error } = previewToolNames(source);
  if (error) throw new Error(error);
  const saved: PreviewAutomation = {
    id: existing?.id ?? `preview-auto-${now}`, name: draft.name.trim(), description: draft.description.trim(),
    params: draft.params.map((p) => ({ ...p, label: p.label.trim() || p.name })), action: { kind: "program", source },
    createdBy: existing?.createdBy ?? "user", createdAtMs: existing?.createdAtMs ?? now, updatedAtMs: now,
    schedule: draft.schedule ?? null, nextRunAtMs: draft.schedule?.enabled ? now + 3_600_000 : null,
    on: draft.on ?? null,
    ...previewUses(source),
  };
  previewAutomations = existing ? previewAutomations.map((a) => (a.id === saved.id ? saved : a)) : [...previewAutomations, saved];
  if (confirm) previewAllow(saved);
  notify();
  return describePreview(saved);
}

/** 列表上点“允许”（ADR 046 D3）：`source` 是界面上看到的那份程序，和现在存的不一样（这期间被她、外部 Agent 改了）就不认。
 * 返回允许后的定义（带源码）。 */
export async function confirmAutomation(id: string, source: string): Promise<Automation> {
  if (isTauri) return invoke("automation_confirm", { id, source });
  const found = previewAutomations.find((a) => a.id === id);
  // i18n-ignore-start：预览里模拟后端的错误
  if (!found) throw new Error(`找不到自动化 ${id}`);
  if ((found.action.source ?? "").trim() !== source.trim()) throw new Error("程序刚被改过，请重新看一遍");
  // i18n-ignore-end
  previewAllow(found);
  notify();
  return describePreview(found);
}

/** 编辑器里程序下面那一行“会调用：…”：照编辑器里现在这份程序（还没存）算；`id` 是正在改的那个（新建的不传），
 * 程序没改过时它允许过的照样算数。 */
export async function programTools(source: string, id?: string | null): Promise<ToolsPreview> {
  if (isTauri) return invoke("automation_tools", { source, id: id ?? null });
  const allowed = id ? previewAllowed.get(id) : undefined;
  return previewToolStates(source, allowed && allowed.source === source.trim() ? allowed.tools : []);
}

/** 预览里改了插件带的自动化的程序：复制成一条普通自动化（记着从哪来），原来的关掉；程序没改就不收（和后端一样）。 */
function previewFork(instance: Automation, draft: AutomationDraft, now: number): Automation {
  const source = (draft.action.source ?? "").trim();
  // i18n-ignore-start：预览里模拟后端的错误
  if (source === (instance.action.source ?? "").trim()) {
    throw new Error(`「${instance.name}」是插件带的自动化：开关、调参数在「自动化」页或用 automation.set_params；改了程序才会复制成一条自己的自动化（不再跟着插件更新）`);
  }
  // i18n-ignore-end
  const view = instance.instance!;
  const copy: PreviewAutomation = {
    id: `preview-auto-${now}`, name: draft.name.trim(), description: draft.description.trim(),
    params: draft.params, action: { kind: "program", source }, createdBy: "user", createdAtMs: now, updatedAtMs: now,
    schedule: draft.schedule ?? null, on: draft.on ?? null,
    forkedFrom: { plugin: view.plugin, automation: view.automation, pluginVersion: view.pluginVersion },
    ...previewUses(source),
  };
  previewAutomations = [...previewAutomations, copy];
  setPreviewInstance(instance.id, { enabled: false });
  notify();
  return describePreview(copy);
}

/** 预览里开关、调参数（后端 `Instance::set_params` 的规矩：不认识的参数、放不进的值整份不改；null = 恢复默认；改了参数清掉那行字）。 */
function setPreviewInstance(id: string, change: { enabled?: boolean; params?: Record<string, unknown> }): Automation {
  const found = previewInstance(id);
  // i18n-ignore-start：预览里模拟后端的错误
  if (!found?.instance) throw new Error(`找不到插件带的自动化 ${id}（插件可能没装上）`);
  const view = found.instance;
  const values = { ...view.values };
  const changed = new Set(view.changed);
  for (const [name, value] of Object.entries(change.params ?? {})) {
    const field = view.fields.find((f) => f.key.split(".").pop() === name);
    if (!field) throw new Error(`「${found.name}」没有名为 ${name} 的参数`);
    if (value === null) { values[name] = field.default; changed.delete(name); continue; }
    const fits = field.kind === "enum" ? typeof value === "string" && (field.options ?? []).includes(value)
      : field.kind === "number" ? typeof value === "number" && (field.min === undefined || value >= field.min) && (field.max === undefined || value <= field.max)
      : field.kind === "boolean" ? typeof value === "boolean" : typeof value === "string";
    if (!fits) throw new Error(`「${field.label}」放不进 ${JSON.stringify(value)}`);
    values[name] = value;
    changed.add(name);
  }
  // i18n-ignore-end
  view.values = values;
  view.changed = [...changed].sort();
  if (change.params) view.notice = null;
  if (change.enabled !== undefined) view.enabled = change.enabled;
  const runs = view.enabled && !view.blocked;
  if (found.on) found.on.enabled = runs;
  if (found.schedule) found.schedule.enabled = runs;
  found.params = found.params.map((p) => ({ ...p, default: values[p.name] ?? p.default }));
  return structuredClone(found);
}

/** 开关插件带的自动化、调它的参数（ADR 067 第 2 期；`params` 里 null = 恢复插件的默认值）。返回改好的样子（带源码）。 */
export async function setPluginAutomation(id: string, change: { enabled?: boolean; params?: Record<string, unknown> }): Promise<Automation> {
  if (isTauri) return invoke("automation_instance_set", { id, enabled: change.enabled ?? null, params: change.params ?? null });
  const updated = setPreviewInstance(id, change);
  notify();
  return updated;
}

/** 从某个插件带的自动化复制出来的普通自动化（卸载那个插件时问你留不留）。 */
export async function pluginAutomationCopies(plugin: string): Promise<{ id: string; name: string }[]> {
  if (isTauri) return invoke("automation_plugin_copies", { plugin });
  return previewAutomations.filter((a) => a.forkedFrom?.plugin === plugin).map((a) => ({ id: a.id, name: a.name }));
}

/** 预览里卸载插件：它带的自动化没了；`keepCopies` 是 false 时连复制出来的也删。 */
export function previewPluginRemoved(plugin: string, keepCopies: boolean) {
  previewInstances = previewInstances.filter((a) => a.instance?.plugin !== plugin);
  if (!keepCopies) previewAutomations = previewAutomations.filter((a) => a.forkedFrom?.plugin !== plugin);
  notify();
}

/** 插件带的自动化（按插件分组用）：`plugin` 给了就只要那个插件的。 */
export function pluginAutomations(automations: Automation[], plugin?: string): Automation[] {
  return automations.filter((a) => a.instance && (!plugin || a.instance.plugin === plugin));
}

export async function deleteAutomation(id: string): Promise<boolean> {
  if (isTauri) return invoke("automation_delete", { id });
  // 插件带的自动化删不掉：删就是关（和后端一样回 false）
  if (previewInstance(id)) {
    setPreviewInstance(id, { enabled: false });
    notify();
    return false;
  }
  const before = previewAutomations.length;
  previewAutomations = previewAutomations.filter((a) => a.id !== id);
  previewAllowed.delete(id);
  notify();
  return previewAutomations.length !== before;
}

/** 从设置页运行（▶）：用到游戏窗口的倒数 switchSeconds 秒（切到游戏）后以那时的前台窗口为目标；
 * 不用的直接排上（声明了数字参数 delay_seconds 的晚这么多秒开始）。 */
export async function runAutomation(id: string, args: Record<string, unknown>, switchSeconds: number): Promise<RunSavedResult> {
  if (isTauri) return invoke("automation_run_saved", { id, args, switchSeconds });
  // 浏览器预览：只在列表里加一条示例执行，不会真的按键或出声
  const automation = previewAutomations.find((a) => a.id === id);
  // i18n-ignore-start：预览里模拟后端的错误和示例窗口
  if (!automation) throw new Error(`找不到自动化 ${id}`);
  // 等你确认的、调不了的不运行（ADR 046 D3），和后端一样说清是哪个工具
  const problems = describePreview(automation).tools.filter((t) => t.state !== "ready")
    .map((t) => t.state === "confirm" ? `要先在「自动化」页点“允许”，才能调用 ${t.name}（${t.reason}）` : t.reason.includes(t.name) ? t.reason : `${t.name}：${t.reason}`);
  if (problems.length) throw new Error(problems.join("；"));
  const now = Date.now();
  const missing = automation.params.find((p) => (p.default === undefined || p.default === null) && (args[p.name] === undefined || args[p.name] === ""));
  if (missing) throw new Error(`缺少参数 ${missing.label || missing.name}`);
  const values = Object.fromEntries(automation.params.flatMap((p) => {
    const value = args[p.name] ?? p.default;
    return value === undefined || value === null ? [] : [[p.name, value]];
  }));
  const action: RunAction = { kind: "program", name: automation.name, source: automation.action.source, automationId: id, args: values, target: null };
  const runId = `preview-run-${now}`;
  if (automation.usesWindow) {
    previewRuns = [...previewRuns, { id: runId, caller: { kind: "player" }, status: "running", createdAtMs: now, dueAtMs: now, startedAtMs: now,
      action: { ...action, target: { handle: 1, pid: 1, label: "示例游戏 (game.exe)" } } }];
    notify();
    return { status: "countdown", seconds: switchSeconds };
  }
  // i18n-ignore-end
  const delay = automation.params.some((p) => p.name === "delay_seconds" && p.type === "number") ? Number(values.delay_seconds ?? 0) * 1000 : 0;
  const dueAtMs = now + delay;
  // 预览不出声：马上开始的直接记成跑完
  previewRuns = [...previewRuns, delay > 0
    ? { id: runId, caller: { kind: "player" }, status: "pending", createdAtMs: now, dueAtMs, action }
    : { id: runId, caller: { kind: "player" }, status: "finished", createdAtMs: now, dueAtMs, startedAtMs: now, finishedAtMs: now, action, message: PREVIEW_ONLY }];
  notify();
  return { status: delay > 0 ? "scheduled" : "started", id: runId, target: null, dueAtUnixMs: dueAtMs };
}

/** 自动化或执行记录变了就刷新：保存、删除是总线上的 `automation.saved` / `automation.deleted`（ADR 057 第 3 期）；
 * 执行记录变了、确认变了这些只让页面刷新的，后端照旧发 `kotone://automations-updated`。 */
export async function subscribeAutomations(callback: () => void): Promise<UnlistenFn> {
  if (isTauri) {
    const [refresh, bus] = await Promise.all([
      listen("kotone://automations-updated", callback),
      onBus(["automation.saved", "automation.deleted"], () => callback()),
    ]);
    return () => { refresh(); bus(); };
  }
  previewListeners.add(callback);
  return () => { previewListeners.delete(callback); };
}

// ---------- 自动化 ask() 触及额度（聊天里的交互确认卡片） ----------

export type AskQuotaLimitKind = "daily" | "per_match" | "per_hour";
export type AskQuotaStatus = "pending" | "allowed_once" | "lifted_today" | "kept";
export type AskQuotaDecision = "allow_once" | "lift_today" | "keep";

export interface AskQuotaRequest {
  id: string;
  automationId: string;
  automationName: string;
  pluginId: string | null;
  pluginName: string | null;
  limitKind: AskQuotaLimitKind;
  reason: string;
  promptPreview: string;
  createdAtMs: number;
  status: AskQuotaStatus;
}

const previewAskQuotaListeners = new Set<(list: AskQuotaRequest[]) => void>();
let previewAskQuotas: AskQuotaRequest[] | null = null;

function readPreviewAskQuotas(): AskQuotaRequest[] {
  if (previewAskQuotas !== null) return previewAskQuotas;
  const seeded = typeof window !== "undefined"
    ? (window as unknown as { __kotoneAskQuotaSeed?: AskQuotaRequest[] }).__kotoneAskQuotaSeed
    : undefined;
  previewAskQuotas = Array.isArray(seeded) ? structuredClone(seeded) : [];
  return previewAskQuotas;
}

export async function automationAskQuotaList(): Promise<AskQuotaRequest[]> {
  if (isTauri) return (await invoke<AskQuotaRequest[] | null>("automation_ask_quota_list")) ?? [];
  return structuredClone(readPreviewAskQuotas());
}

export async function automationAskQuotaDecide(id: string, decision: AskQuotaDecision): Promise<AskQuotaRequest[]> {
  if (isTauri) return (await invoke<AskQuotaRequest[] | null>("automation_ask_quota_decide", { id, decision })) ?? [];
  const list = readPreviewAskQuotas();
  const item = list.find((q) => q.id === id);
  if (!item) throw new Error(`missing ask quota request ${id}`);
  if (item.status !== "pending") throw new Error("already decided");
  item.status = decision === "allow_once" ? "allowed_once" : decision === "lift_today" ? "lifted_today" : "kept";
  const snapshot = structuredClone(list);
  for (const listener of previewAskQuotaListeners) listener(snapshot);
  return snapshot;
}

export async function subscribeAskQuotaUpdated(callback: (list: AskQuotaRequest[]) => void): Promise<UnlistenFn> {
  if (isTauri) {
    return listen<AskQuotaRequest[] | null>("kotone://ask-quota-updated", (e) => {
      callback(Array.isArray(e.payload) ? e.payload : []);
    });
  }
  previewAskQuotaListeners.add(callback);
  return () => { previewAskQuotaListeners.delete(callback); };
}
