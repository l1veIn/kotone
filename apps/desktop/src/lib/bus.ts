// 事件总线的界面出口（ADR 057 第 3 期）：后端把总线上每一件事转成一个 Tauri 事件 `kotone://bus`（载荷就是那件事），
// 界面按 `type` 自己挑：「游戏列表」看游戏的事刷新、“听”的状态看 `hearing.status`、「自动化」看 `automation.*`。
// 录音状态、边说边出字、音量这些高频的流不在这里，走 `kotone://hearing/*`（stores/state.ts）。

import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export const BUS_EVENT = "kotone://bus";

/** 谁发的（后端 `kotone_core::catalog::Caller`）。 */
export interface BusSource {
  kind: "player" | "kotone" | "companion" | "automation" | "plugin" | "externalAgent";
  id?: string;
  name?: string;
}

/** 总线上的一件事（后端 `kotone_core::bus::Event`）。 */
export interface BusEvent<T = unknown> {
  id: string;
  seq: number;
  type: string;
  version: number;
  source: BusSource;
  timeMs: number;
  game?: string;
  match?: string;
  gameTime?: number;
  data: T;
}

/** 类型写法对不对得上：精确、`<前缀>.*`、`*`（和后端 `bus::type_matches` 一样）。 */
export function typeMatches(pattern: string, type: string): boolean {
  if (pattern === "*") return true;
  if (pattern.endsWith(".*")) return type.startsWith(pattern.slice(0, -1));
  return pattern === type;
}

/** 订阅总线上的事：`which` 是类型写法的列表，或者自己判断要不要。 */
export function onBus<T = unknown>(
  which: string[] | ((event: BusEvent) => boolean),
  callback: (event: BusEvent<T>) => void,
): Promise<UnlistenFn> {
  const wants = Array.isArray(which) ? (e: BusEvent) => which.some((p) => typeMatches(p, e.type)) : which;
  return listen<BusEvent<T>>(BUS_EVENT, ({ payload }) => {
    if (payload && wants(payload)) callback(payload);
  });
}

/** 游戏的事（游戏中心和插件报的：来源不是 Kotone 自己）：「游戏列表」收到就刷新。 */
export function isGameEvent(event: BusEvent): boolean {
  return event.source?.kind !== "kotone";
}
