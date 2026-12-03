// 游戏语音插件（ADR 020、038、068）：她用虚拟麦克风（VB-CABLE）替你在游戏语音里说话。
// 页面经插件工具（第 4 步 3b 起走插件桥，叫 `game-voice.*`，和她、外部 Agent 用的是同一个实现）读状态、自动安装、改 / 改回
// Windows 默认麦克风、测试；“试说一句”走地基的入口 `game_voice.say`（插件的 `game-voice.say` 是入口的方法，页面不能直接调，
// 外壳的 `game_voice_try_say`）。开关是插件开关（`plugins.game-voice.enabled`）；自己的麦克风、音量是插件的设置
// （`plugins.game-voice.settings` 的 `include_mic` / `mic_device` / `mic_gain`，清单 `[settings]`）。插件关着时工具只回
// `{status: "disabled"}`，页面那时只显示开关。这一页是过渡（3c 搬成插件自己的 MCP App 页面时删掉）。
import type { Settings } from "$lib/ipc/contracts";
import { gameVoiceTrySay, pluginCall } from "$lib/plugins";

export const PLUGIN_ID = "game-voice";
export const PAGE_HOME = "ui://kotone/game-voice/home";
/** 以前推送“她对队友说了”的卡片（第 4 步 3b 起是插件自带的自动化放的卡片 `ui://game-voice/cards/said`；旧对话里的卡片还用这个）。 */
export const PAGE_SAID = "ui://kotone/game-voice/said";

/** “她对队友说了”卡片里的数据：上一句说完后 2 分钟内的几句，一句一行。 */
export interface SaidCardData {
  lines: { text: string; atMs: number }[];
}

export interface CaptureEndpoint {
  id: string;
  name: string;
}

export interface VoiceChatStatus {
  driverInstalled: boolean;
  installing: boolean;
  devices: { cableInput: string | null; cableOutput: string | null };
  /** 插件开着（转发开着） */
  enabled: boolean;
  includeMic: boolean;
  micDeviceId: string;
  micGain: number;
  /** 转发在运行 */
  running: boolean;
  /** 正在转发的真实输入，系统默认麦克风改为虚拟线时也能识别。 */
  activeMic: string | null;
  error: string | null;
  windowsDefaultMic: CaptureEndpoint | null;
  windowsCommunicationsMic: CaptureEndpoint | null;
  windowsDefaultIsCable: boolean;
  canRestoreDefaultMic: boolean;
  /** 当前语音引擎能不能送进游戏（系统语音不行） */
  ttsCanSpeak: boolean;
  attribution: string;
}

/** 插件自己的设置（页面里用的样子）。 */
export interface VoiceChatPrefs {
  includeMic: boolean;
  micDeviceId: string;
  micGain: number;
}

/** 存进 `plugins.game-voice.settings` 的字段名（清单 `[settings]` 的短名，和后端 plugins/game-voice/src/config.rs 一致）。 */
const STORED: Record<keyof VoiceChatPrefs, string> = { includeMic: "include_mic", micDeviceId: "mic_device", micGain: "mic_gain" };

/** 设置里现在的偏好（没写的按默认：混入自己的麦克风、系统默认麦克风、100%）。 */
export function voiceChatPrefs(settings: Settings | null | undefined): VoiceChatPrefs {
  const raw = (settings?.plugins?.[PLUGIN_ID]?.settings ?? {}) as Record<string, unknown>;
  const gainRaw = raw[STORED.micGain];
  const device = raw[STORED.micDeviceId];
  const gain = typeof gainRaw === "number" && Number.isFinite(gainRaw) ? Math.round(gainRaw) : 100;
  return {
    includeMic: raw[STORED.includeMic] !== false,
    micDeviceId: typeof device === "string" && device.trim() ? device : "default",
    micGain: Math.min(Math.max(gain, 0), 400),
  };
}

/** 页面里改的几项 → 存进插件设置的样子（短名）。 */
export function storedPrefs(patch: Partial<VoiceChatPrefs>): Record<string, unknown> {
  return Object.fromEntries(Object.entries(patch).map(([key, value]) => [STORED[key as keyof VoiceChatPrefs], value]));
}

/** 调本插件的工具：插件关着时报错（页面那时不该调）。 */
async function call<T>(tool: string, args: Record<string, unknown> = {}): Promise<T> {
  const result = await pluginCall(PLUGIN_ID, tool, args);
  const content = result.content as (T & { status?: string; text?: string }) | null;
  if (content && typeof content === "object" && content.status === "disabled") throw new Error(content.text ?? "disabled");
  return content as T;
}

/** 状态；插件关着时 null。 */
export async function voiceChatStatus(): Promise<VoiceChatStatus | null> {
  const result = await pluginCall(PLUGIN_ID, "game-voice.status");
  const content = result.content as (VoiceChatStatus & { status?: string }) | null;
  return content && content.status !== "disabled" ? content : null;
}

export interface InstallResult {
  installed: boolean;
  needsReboot?: boolean;
  alreadyInstalled?: boolean;
  note?: string;
}

export const voiceChatInstall = () => call<InstallResult>("game-voice.install");

export const voiceChatDefaultMic = (useCable: boolean) =>
  call<{ defaultMic: string | null }>("game-voice.default_mic", { use: useCable ? "cable" : "restore" });

export const voiceChatTest = () => call<{ ok: boolean; peak: number; note: string }>("game-voice.test");

/** 试说一句：经地基的入口 `game_voice.say`（调用方是玩家）。 */
export const voiceChatSay = (text: string) => gameVoiceTrySay(text) as Promise<{ sent: boolean; durationMs: number }>;
