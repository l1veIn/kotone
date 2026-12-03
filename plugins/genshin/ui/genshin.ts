// 原神插件（ADR 047 第 3 期）：驱动玩家装的 BetterGI。后端 plugins/genshin/src/（第 4 步 5a 起走插件桥）；工具 `genshin.*`：
// list（一条龙配置、配置组、计划）、status（全份在 structuredContent，content 是给她的短的）、run、stop（如实说没有停止接口）、
// 只给页面的 webhook（一键填好）。走插件桥以后工具的 content 是给她的一段字，页面要的对象都在 structuredContent；“驱动 BetterGI”
// 关着时宿主回 `{status: "disabled"}`（在 content 里）。
// 设置在 `plugins.genshin.settings.path`（BetterGI 的目录；空 = 自己找），第 4 步 5a 起在插件页「设置」最上面宿主照清单画的表单里填。
// 这一页（外壳里的 Svelte）第 4 步 5b 搬进插件（MCP App）时整个删掉。
import { pluginCall, type PluginToolResult } from "$lib/plugins";

export const PLUGIN_ID = "genshin";
export const PAGE_HOME = "ui://kotone/genshin/home";
/** 以前推送“BetterGI 的运行”的卡片地址：第 4 步 5a 起是原神插件自带的自动化“BetterGI 任务进度”的卡片（插件的
 * `ui://genshin/cards/run`，MCP App），以前对话里的旧地址由宿主照 `bridge.oldPages` 显示成它。 */
export const PAGE_RUN = "ui://kotone/genshin/run";

export type RunKind = "dragon" | "group" | "plan" | "task";
export type RunStatus = "starting" | "running" | "succeeded" | "partial" | "cancelled" | "failed" | "unknown";

/** 一次运行（卡片的数据，和后端的 `Run` 一致）。 */
export interface GenshinRun {
  key: string;
  kind: RunKind;
  name: string;
  status: RunStatus;
  message: string;
  step: string;
  error: string;
  byKotone: boolean;
  startedAtMs: number;
  finishedAtMs: number | null;
  planId?: string;
  pending?: string[];
}

export interface GenshinLists {
  status: string;
  text?: string;
  oneDragon: { name: string; selected: boolean }[];
  groups: { name: string; projects: number }[];
  plans: { id: string; name: string; description: string }[];
  plansSupported: boolean;
}

export interface PlanRun {
  planId?: string;
  planName: string;
  status: string;
  message: string;
  submittedAt: string;
  finishedAt: string;
}

export interface GenshinStatus {
  status: string;
  text?: string;
  searched?: string[];
  install?: { dir: string; exe: string; version: string | null; found: "settings" | "env" | "common" | "shortcut" };
  running?: boolean;
  webhook?: {
    url: string | null; listening: boolean; error: string; enabled: boolean; configured: boolean; toKotone: boolean;
    lastNoticeAtMs: number | null; lastTestAtMs: number | null;
  };
  external?: { httpApi: boolean; webSocket: boolean; mcp: boolean; port: number } | null;
  health?: { status?: string; uptimeSeconds?: number } | null;
  plans?: { supported: boolean; queue: { active: PlanRun[]; pending: number }; recent: PlanRun[] };
  current?: GenshinRun[];
  recent?: GenshinRun[];
  log?: { time: string; level: string; text: string }[];
  stop?: string;
  automation?: { allowed: boolean; text?: string };
}

/** 工具回的对象：页面要的在 structuredContent（走插件桥的工具），没有时看 content（宿主回的“关着”）。 */
function answer<T>(result: PluginToolResult): (T & { status?: string }) | null {
  const value = result.structuredContent ?? result.content;
  return value && typeof value === "object" ? (value as T & { status?: string }) : null;
}

/** 工具的回答：插件关着、数据开关关着时 null。 */
function body<T>(result: PluginToolResult): T | null {
  const content = answer<T>(result);
  if (!content || content.status === "disabled") return null;
  return content;
}

export async function genshinStatus(): Promise<GenshinStatus | null> {
  return body<GenshinStatus>(await pluginCall(PLUGIN_ID, "genshin.status"));
}

export async function genshinLists(): Promise<GenshinLists | null> {
  return body<GenshinLists>(await pluginCall(PLUGIN_ID, "genshin.list"));
}

export interface RunAnswer { status: string; text?: string; name?: string; notes?: string[] }

export async function genshinRun(kind: "dragon" | "group" | "plan", name: string): Promise<RunAnswer> {
  const args: Record<string, unknown> = { kind };
  if (name) args.name = name;
  return (answer<RunAnswer>(await pluginCall(PLUGIN_ID, "genshin.run", args)) ?? { status: "error" }) as RunAnswer;
}

export async function genshinFillWebhook(): Promise<{ status: string; text?: string; url?: string; backup?: string }> {
  return answer<{ status: string; text?: string; url?: string; backup?: string }>(
    await pluginCall(PLUGIN_ID, "genshin.webhook", { action: "fill" }),
  ) ?? { status: "error" };
}

export const isRun = (data: unknown): data is GenshinRun =>
  !!data && typeof data === "object" && "kind" in data && "status" in data && "startedAtMs" in data;
