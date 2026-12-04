// 英雄联盟插件“操作客户端”的偏好（ADR 038 第 3.5 步，照 LeagueAkari）：camelCase，和后端 plugins/lol/src/control.rs 的
// ControlSettings 一致。数据开关 `control` 默认关。
//
// 第 4 步 8d-2b 起经插件的工具读写（`lol.control_get` / `lol.control_set`，只给页面；存插件数据目录的 control.json，以前在设置
// `plugins.lol.settings`）。`lol.control_set` 只改写了的几项、每项整个换（不往下合并）：改选 / 禁英雄的一项时整份 `pick` / `ban`
// 一起发，其余的偏好不动。
import { pluginCall } from "$lib/plugins";

export interface SelectPrefs {
  enabled: boolean;
  /** 按顺序，第一个能用的。 */
  champions: number[];
  /** 选了就锁定（禁英雄总是直接禁）。 */
  lockIn: boolean;
  /** 轮到自己以后等几秒。 */
  delaySeconds: number;
}

export interface ControlPrefs {
  autoAccept: boolean;
  acceptDelaySeconds: number;
  pick: SelectPrefs;
  ban: SelectPrefs;
}

/** 和后端夹的范围一致：确认对局一共约 10 秒，最多等 8 秒；选 / 禁最多等 20 秒。 */
export const ACCEPT_DELAY_MAX = 8;
export const SELECT_DELAY_MAX = 20;

const num = (v: unknown, max: number) => {
  const n = typeof v === "number" && Number.isFinite(v) ? Math.round(v) : 0;
  return Math.min(Math.max(n, 0), max);
};

function select(v: unknown): SelectPrefs {
  const o = (v && typeof v === "object" ? v : {}) as Record<string, unknown>;
  return {
    enabled: o.enabled === true,
    champions: Array.isArray(o.champions) ? o.champions.filter((c): c is number => typeof c === "number" && c > 0) : [],
    lockIn: o.lockIn === true,
    delaySeconds: num(o.delaySeconds, SELECT_DELAY_MAX),
  };
}

/** 工具回的偏好（没写的按默认：全关、不等）。 */
export function controlPrefs(raw: unknown): ControlPrefs {
  const o = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  return {
    autoAccept: o.autoAccept === true,
    acceptDelaySeconds: num(o.acceptDelaySeconds, ACCEPT_DELAY_MAX),
    pick: select(o.pick),
    ban: select(o.ban),
  };
}

/** 读现在的偏好（`lol.control_get`）。没回整份（插件关着、还没起来、出错了）是 null：界面上不当成默认值（全关）显示，也不让改
 *  （8d-2b 审查：不然玩家看到“全关”、一改就把存着的偏好盖掉）。 */
export async function loadControl(plugin: string): Promise<ControlPrefs | null> {
  const data = (await pluginCall(plugin, "lol.control_get")).structuredContent;
  return data && typeof data === "object" ? controlPrefs(data) : null;
}

/** 存一部分偏好（`lol.control_set`：写了的几项整个换），回存好以后的整份。 */
export async function saveControl(plugin: string, patch: Partial<ControlPrefs>): Promise<ControlPrefs> {
  const result = await pluginCall(plugin, "lol.control_set", patch as Record<string, unknown>);
  // 没回整份（插件说没改成）：照它的话报错，界面上的不动
  if (!result.structuredContent) throw new Error(typeof result.content === "string" ? result.content : JSON.stringify(result.content));
  return controlPrefs(result.structuredContent);
}

/** 列表里上移 / 下移一项（到头了不动）。 */
export function move(list: number[], index: number, delta: -1 | 1): number[] {
  const to = index + delta;
  if (index < 0 || to < 0 || to >= list.length) return list;
  const next = [...list];
  [next[index], next[to]] = [next[to], next[index]];
  return next;
}
