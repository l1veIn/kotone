// 同传插件（ADR 021、038）：页面上设好听哪个程序、译成什么、怎么显示，点“开始”就等于玩家在聊天里对她说了那句话，
// 她交给后台去听、去翻（后端 plugins/interpreter/src/lib.rs）。工具 `interpreter.*` 只给页面用：
// status 读设置和她的耳朵现在在听哪些程序，start / stop 替玩家对她说一句。
// 设置在 `plugins.interpreter.settings`（app、target、display，和后端的 Prefs 一致）；插件关着时工具只回 `{status: "disabled"}`。
import type { Settings } from "$lib/ipc/contracts";
import { updateSettings } from "$lib/ipc";
import { pluginCall } from "$lib/plugins";
import { settingsStore } from "$lib/stores/ui";

export const PLUGIN_ID = "interpreter";
export const PAGE_HOME = "ui://kotone/interpreter/home";
/** 推送“这局的同传”的卡片（ADR 043 D11，后端 plugins/interpreter/src/pushes.rs）。 */
export const PAGE_LINES = "ui://kotone/interpreter/lines";

/** “这局的同传”卡片里的数据：一局一张，lines 只留最近的几句，total 是一共几句。 */
export interface LinesCardData {
  target: string;
  startedAtMs: number;
  total: number;
  lines: { text: string; heard?: string; app?: string; atMs: number }[];
}

/** 气泡 = 悬浮窗里她头像旁边的一行（推送的一行）；弹幕 = 从右往左飘的字。 */
export type InterpreterDisplay = "danmaku" | "bubble";

export interface InterpreterStatus {
  /** 她的耳朵现在在听的程序（进程名）。 */
  listening: string[];
  /** null = 当前对话的同传任务未运行；空列表 = 任务运行中、还没有监听程序。 */
  sessionListeners: string[] | null;
  recent: { text: string; heard?: string | null; app?: string | null; atMs: number } | null;
  /** 听哪个程序；空 = 现在的游戏。 */
  app: string;
  target: string;
  display: InterpreterDisplay;
  /** 能译成的语言（第一个是默认）。 */
  targets: string[];
}

/** 插件自己的设置（`plugins.interpreter.settings`）。 */
export interface InterpreterPrefs {
  app: string;
  target: string;
  display: InterpreterDisplay;
}

/** 设置里现在的偏好；语言不在 `targets` 里时按第一个（和后端一样）。没存过怎么显示时是气泡（2026-11-26 起）。 */
export function interpreterPrefs(settings: Settings | null | undefined, targets: string[]): InterpreterPrefs {
  const raw = (settings?.plugins?.[PLUGIN_ID]?.settings ?? {}) as Record<string, unknown>;
  const target = typeof raw.target === "string" ? raw.target.trim() : "";
  return {
    app: typeof raw.app === "string" ? raw.app : "",
    target: targets.includes(target) ? target : (targets[0] ?? ""),
    display: raw.display === "danmaku" ? "danmaku" : "bubble",
  };
}

/**
 * 设置的格式版本：和插件清单 `[settings] version` 一样（`plugins/interpreter/src/upgrade.rs` 的 `SETTINGS_VERSION`，外壳
 * `plugins/interpreter.rs` 的测试锁着）。存的时候一起写上：启动时的升级只迁版本 0 的老设置，不写的话这里存的（新装的玩家第一次存）
 * 下次启动会被当成老设置恢复默认（第 4 步 6a 审查 4）。
 */
export const SETTINGS_VERSION = 1;

/** 存一部分偏好（连同设置的格式版本）。 */
export async function saveInterpreter(patch: Partial<InterpreterPrefs>): Promise<void> {
  settingsStore.set(await updateSettings({ plugins: { [PLUGIN_ID]: { settings: patch, settingsVersion: SETTINGS_VERSION } } }));
}

/** 状态；插件关着时 null。 */
export async function interpreterStatus(): Promise<InterpreterStatus | null> {
  const result = await pluginCall(PLUGIN_ID, "interpreter.page.status");
  const content = result.content as (InterpreterStatus & { status?: string; text?: string }) | null;
  if (content?.status === "disabled") return null;
  if (!Array.isArray(content?.targets)) throw new Error(content?.text ?? "interpreter.page.status");
  return content;
}

/** 替玩家对她说一句（开始 / 停止同传）；回替玩家说了什么。插件关着时报错。 */
async function say(tool: "interpreter.page.start" | "interpreter.page.stop"): Promise<string> {
  const result = await pluginCall(PLUGIN_ID, tool);
  const content = result.content as { said?: string; status?: string; text?: string } | null;
  if (!content?.said) throw new Error(content?.text ?? content?.status ?? tool);
  return content.said;
}

// 第 4 步 6a 同传搬上插件桥：页面的三个按钮改名 `interpreter.page.*`（以前的名字让给了“开始听”那几个新工具）
export const interpreterStart = () => say("interpreter.page.start");
export const interpreterStop = () => say("interpreter.page.stop");
