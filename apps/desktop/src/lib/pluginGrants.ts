// 插件带的自动化能做什么（ADR 067 第 3 期：两档、要确认的工具、叫她每天的上限）。后端 `automation::grants` 照权限表“插件带的
// 自动化”那一行算好一份（`plugin_automation_grants`）：插件页弹出来的说明、插件页「设置」、「设置 → 权限」都照这同一份画
// （PluginGrantPanel），内容一样。改也只有一个口子（`plugin_automation_grant_set`，一次改一样）。
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./ipc";
import * as pluginsMock from "./ipc/pluginsMock";

/** 第二档的三样（ADR 067）。 */
export type SecondTierOutput = "game_chat.send" | "game_voice.say" | "ask";
/** 第一档会用到的那几样。 */
export type FirstTierOutput = "say" | "danmaku" | "card" | "ask_player" | "overlay.draw";

export interface GrantAutomation { id: string; name: string; enabled: boolean; defaultEnabled: boolean }
export interface GrantTool {
  /** 工具名；`program.input` 是程序自己按键、点鼠标。 */
  name: string;
  title: string;
  effect: "read" | "local" | "game" | "external";
  /** allowed：内置插件照清单允许；confirmed：确认过；confirm：要你确认。 */
  state: "allowed" | "confirmed" | "confirm";
  automations: string[];
}
export interface PluginGrants {
  plugin: string;
  name: string;
  builtin: boolean;
  /** 弹窗里点过“好”（第三方的自动化这之后才运行）。 */
  accepted: boolean;
  automations: GrantAutomation[];
  firstTier: { output: FirstTierOutput; automations: string[] }[];
  secondTier: { output: SecondTierOutput; on: boolean; default: boolean; automations: string[] }[];
  /** `broken`：次数记录坏了，今天先不叫她（不写叫了几次）。`limit` 为 null 或 0（`unlimited: true`）表示不限。 */
  asks: { used: boolean; limit: number | null; unlimited?: boolean; default: number; max: number; today: number; broken: boolean };
  /** 第三方插件登记的入口方法（接管这个游戏怎么发聊天 / 读聊天 / 说到游戏语音里）：单独一个开关，默认关；没登记是 null。 */
  methods: { on: boolean; entries: { entry: string; games: string[] }[] } | null;
  tools: GrantTool[];
  skills: { name: string; description: string }[];
  network: string[];
}
export interface GrantChange {
  accept?: boolean;
  output?: SecondTierOutput;
  on?: boolean;
  asksPerDay?: number;
  confirmTool?: string;
  revokeTool?: string;
  methods?: boolean;
}

/** 程序自己按键、点鼠标那一条的名字（和后端 `kotone_core::permissions::PROGRAM_INPUT` 一样）。 */
export const PROGRAM_INPUT = "program.input";

/** 一个插件的（没带自动化是 null）。 */
export async function pluginGrants(plugin: string): Promise<PluginGrants | null> {
  if (!isTauri) return pluginsMock.pluginGrants(plugin);
  return invoke("plugin_automation_grants", { plugin });
}

/** 所有带自动化的插件（「设置 → 权限」）。 */
export async function allPluginGrants(): Promise<PluginGrants[]> {
  if (!isTauri) return pluginsMock.allPluginGrants();
  return invoke("plugin_automation_grants", { plugin: null });
}

/** 改一样，返回改完的那一份。 */
export async function setPluginGrant(plugin: string, change: GrantChange): Promise<PluginGrants> {
  if (!isTauri) return pluginsMock.setPluginGrant(plugin, change);
  return invoke("plugin_automation_grant_set", { plugin, change });
}

/** 这个插件要不要自己弹一次说明：第三方没点过“好”、内置第一次打开（也记在 `accepted` 上）。不带自动化的不弹（在「设置 → 权限」里点“好”）。 */
export function grantsUnseen(grants: PluginGrants | null): boolean {
  return !!grants && !grants.accepted && grants.automations.length > 0;
}
