// 游戏状态和事件（ADR 036）：界面里的事件名、阶段名，自动化“游戏事件触发”的说明，现在在玩什么。
// 事件目录只有一种登记方式（插件重构第 7 步）：本体的 game.* 在这里；游戏专用的事由插件在 plugin.toml 的
// [[events]] 里登记（带适配器的以适配器 id 开头；没有适配器的插件——语音输入——以插件 id 开头，挂在所有游戏上，ADR 043 D10），
// 界面从插件清单读（`manifest.events`），名字用插件自己的文案（plugin_<id>_event_<名字>）。
// 插件关着（或它要的数据开关关着）时它的事不在选择里，但还认得（已经保存的照样显示、能保存）。
// 第三方插件（ADR 047 D5）的事从它的 Kotone 清单来（`remote.kotoneManifest`，`<插件 id>.<名字>`），挂在清单的 games 上
// （空 = 只在“任何游戏”下能选）；名字后面标着是第三方插件的；它的观察项没打开、要确认时标着为什么不会发生（`remote.watches`）。
// 规则和后端 games::event_catalog 一致（保存时后端还会再校验一次）。
import { invoke } from "@tauri-apps/api/core";
import { get } from "svelte/store";
import { isTauri } from "./ipc";
import type { Settings } from "./ipc/contracts";
import { isStateTrigger, type StateTrigger, type Trigger } from "./automation";
import { pluginEnabled, pluginName, pluginsStore, pluginText, sourceEnabled, sourceName, type PluginInfo, type PluginManifest, type PluginEventSpec } from "./plugins";
import { remoteOf, type RemoteInfo } from "./mcpServers";
import { m } from "./paraglide/messages.js";

export type GamePhase = "stopped" | "running" | "menu" | "queue" | "pre_match" | "loading" | "in_match" | "post_match";

/** 触发器里能选的阶段（stopped / running 用“游戏启动 / 退出”更直接，不列）。 */
export const TRIGGER_PHASES: GamePhase[] = ["menu", "queue", "pre_match", "loading", "in_match", "post_match"];

export function phaseLabel(phase: string): string {
  switch (phase) {
    case "stopped": return m.game_phase_stopped();
    case "running": return m.game_phase_running();
    case "menu": return m.game_phase_menu();
    case "queue": return m.game_phase_queue();
    case "pre_match": return m.game_phase_pre_match();
    case "loading": return m.game_phase_loading();
    case "in_match": return m.game_phase_in_match();
    case "post_match": return m.game_phase_post_match();
    default: return phase;
  }
}

export interface GameEventInfo {
  type: string;
  /** 中文说明（插件登记的；本体的 game.* 用本体的文案） */
  label: string;
  /** 登记它的插件；本体的 game.* 为 null（任何有进程名的游戏都有） */
  plugin: PluginManifest | null;
  /** 数据里有 team（我方 / 对面）可以选 */
  team: boolean;
  /** 现在为什么不会发生（“英雄联盟插件关着”）；null = 会发生 */
  off: string | null;
  /** 第三方插件登记的（ADR 047 D5）：挂在哪些游戏上（空 = 不挂在哪个游戏上） */
  thirdParty?: { games: string[] };
}

/** 本体登记的（和 kotone_core::games::generic_events 一致）。 */
const GENERIC_EVENTS = [
  "game.started", "game.stopped", "game.phase_changed", "game.match_started", "game.match_ended", "game.focused", "game.unfocused",
];

function eventOff(settings: Settings | null | undefined, plugin: PluginManifest, spec: PluginEventSpec): string | null {
  if (!pluginEnabled(settings, plugin)) return m.game_event_off_plugin({ plugin: pluginName(plugin) });
  const missing = (spec.needs ?? []).find((s) => !sourceEnabled(settings, plugin, s));
  if (missing === undefined) return null;
  const source = plugin.sources.find((s) => s.id === missing);
  return m.game_event_off_source({ plugin: pluginName(plugin), source: source ? sourceName(plugin, source) : missing });
}

/** 第三方插件的这件事现在为什么不会发生：插件关着；它的观察项不能查（还没信任这个插件）、停下了（照后端）。ADR 065 第 5 期起
 * 观察项由 Kotone 照插件的清单替它跑，不用一个个打开。 */
function remoteOff(settings: Settings | null | undefined, plugin: PluginManifest, remote: RemoteInfo, name: string): string | null {
  if (!pluginEnabled(settings, plugin)) return m.game_event_off_plugin({ plugin: plugin.id });
  const status = remote.watches?.find((w) => w.event === name)?.status;
  return status && "reason" in status ? status.reason : null;
}

/** 合并后的事件目录：本体的 game.*，加上每个插件登记的（关着的也在，标着为什么不会发生）。 */
export function eventCatalog(plugins: PluginInfo[] | null | undefined, settings: Settings | null | undefined): GameEventInfo[] {
  const out: GameEventInfo[] = GENERIC_EVENTS.map((type) => ({ type, label: type, plugin: null, team: false, off: null }));
  for (const info of plugins ?? []) {
    const remote = remoteOf(info);
    const kotone = remote?.kotoneManifest;
    if (!remote || !kotone) continue;
    for (const event of kotone.manifest.events) {
      const type = `${info.manifest.id}.${event.name}`;
      if (out.some((e) => e.type === type)) continue;
      out.push({
        type, label: event.label, plugin: info.manifest, team: "team" in (event.data ?? {}),
        off: remoteOff(settings, info.manifest, remote, event.name), thirdParty: { games: kotone.manifest.games },
      });
    }
    // 0.1 清单的事件：照样列着（已存的自动化编辑时认得），标着要升级、不会发生
    for (const event of kotone.legacyEvents ?? []) {
      const type = `${info.manifest.id}.${event.name}`;
      if (out.some((e) => e.type === type)) continue;
      out.push({
        type, label: event.label, plugin: info.manifest, team: "team" in (event.data ?? {}),
        off: m.game_event_off_upgrade({ plugin: info.manifest.id }), thirdParty: { games: kotone.manifest.games },
      });
    }
  }
  for (const { manifest } of plugins ?? []) {
    for (const spec of manifest.events ?? []) {
      if (out.some((e) => e.type === spec.type)) continue;
      out.push({ type: spec.type, label: spec.label, plugin: manifest, team: "team" in (spec.data ?? {}), off: eventOff(settings, manifest, spec) });
    }
  }
  return out;
}

/** 这个游戏配置现在能选的事（不选游戏 = 通用的，加上不是游戏插件的，例如语音输入的）：插件关着的不在里面。
 * 第三方插件的放在它挂的游戏下；不挂在哪个游戏上的只在“任何游戏”下（它发的事没有游戏）。 */
export function eventsFor(catalog: GameEventInfo[], game: string | null | undefined): GameEventInfo[] {
  return catalog.filter((e) => {
    if (e.off) return false;
    if (e.thirdParty) return e.thirdParty.games.length === 0 ? !game : !!game && e.thirdParty.games.includes(game);
    return !e.plugin || !e.plugin.adapter || (!!game && (e.plugin.games.length === 0 || e.plugin.games.includes(game)));
  });
}

/** 这个写法（一种事，或 `<范围>.*`）对上的事。 */
function matching(catalog: GameEventInfo[], pattern: string): GameEventInfo[] {
  if (!pattern.endsWith(".*")) return catalog.filter((e) => e.type === pattern);
  const prefix = pattern.slice(0, -1);
  return catalog.filter((e) => e.type.startsWith(prefix));
}

export function eventLabel(type: string, catalog: GameEventInfo[]): string {
  switch (type) {
    case "game.started": return m.game_event_started();
    case "game.stopped": return m.game_event_stopped();
    case "game.phase_changed": return m.game_event_phase_changed();
    case "game.match_started": return m.game_event_match_started();
    case "game.match_ended": return m.game_event_match_ended();
    case "game.focused": return m.game_event_focused();
    case "game.unfocused": return m.game_event_unfocused();
  }
  if (type.endsWith(".*")) {
    const plugin = matching(catalog, type).find((e) => e.plugin)?.plugin;
    return plugin ? m.game_event_any_plugin({ plugin: pluginName(plugin) }) : type;
  }
  const info = catalog.find((e) => e.type === type);
  if (!info?.plugin) return type;
  // 第三方插件的说明是别人写的：照它的原话，后面标着是哪个第三方插件
  if (info.thirdParty) return m.game_event_third_party({ event: info.label, plugin: info.plugin.id });
  return pluginText(info.plugin.id, `event_${type.slice(type.indexOf(".") + 1)}`, info.label);
}

/** 触发里有整种不会发生的事时，第一个原因（“英雄联盟插件关着”）；都会发生（或触发关着）时 null。 */
export function triggerOff(on: Trigger, catalog: GameEventInfo[]): string | null {
  // 状态条件触发：命名空间现在有没有状态，保存时后端提醒（triggerNotes），这里不猜
  if (!on.enabled || isStateTrigger(on)) return null;
  for (const pattern of on.event) {
    const hits = matching(catalog, pattern);
    if (hits.length && hits.every((e) => e.off)) return hits[0].off;
  }
  return null;
}

function values(value: unknown): string[] {
  if (value === undefined || value === null) return [];
  return (Array.isArray(value) ? value : [value]).map(String);
}

/** 给人看的触发说明：“英雄联盟 · 阶段变成加载 · 每局一次”。`gameName` 把游戏配置 id 换成名字；事件名从目录来。 */
export function describeTrigger(on: Trigger, catalog: GameEventInfo[], gameName: (id: string) => string = (id) => id): string {
  if (isStateTrigger(on)) return describeStateTrigger(on);
  const match = on.match ?? {};
  const events = on.event.map((type) => {
    if (type === "game.phase_changed" && values(match.to).length) {
      const phases = values(match.to).map(phaseLabel).join(" / ");
      return on.for ? m.game_event_phase_to_hold({ phase: phases, seconds: on.for }) : m.game_event_phase_to({ phase: phases });
    }
    const team = values(match.team);
    const side = team.length === 1 ? (team[0] === "ally" ? m.game_event_team_ally() : m.game_event_team_enemy()) : "";
    return side ? m.game_event_with_team({ event: eventLabel(type, catalog), team: side }) : eventLabel(type, catalog);
  });
  const parts = [on.game ? gameName(on.game) : m.game_event_any_game(), events.join(" / ")];
  if (on.oncePerMatch) parts.push(m.game_event_once_per_match());
  return parts.join(" · ");
}

/** 状态条件触发的说明：“状态条件 · 音乐 · playing ~= nil · 连续 3 秒 · 等 … 成立后才再触发”。命名空间显示插件名（插件清单里
 *  没有的——没装、第三方的——照 id），条件照原文显示（是程序）。 */
export function describeStateTrigger(on: StateTrigger): string {
  const parts = [m.game_event_state_trigger({ namespace: stateNamespaceName(on.state), when: on.when })];
  if (on.forSecs) parts.push(m.game_event_state_for({ seconds: on.forSecs }));
  if (on.resetWhen) parts.push(m.game_event_state_reset({ reset: on.resetWhen }));
  return parts.join(" · ");
}

/** 状态表命名空间给人看的名字：`kotone` 是 Kotone，插件的是插件名（取不到再用 id）。 */
function stateNamespaceName(namespace: string): string {
  if (namespace === "kotone") return "Kotone";
  const plugin = get(pluginsStore).find((p) => p.manifest.id === namespace);
  return plugin ? pluginName(plugin.manifest) : namespace;
}

/** 一个在跑的游戏（`game_state`）。 */
export interface PlayingGame {
  game: string;
  name: string;
  phase: GamePhase;
  nativePhase: string;
  focused: boolean;
  runningSeconds: number;
  matchSeconds: number | null;
}

/** 现在在玩什么（浏览器预览里没有游戏在跑）。 */
export async function playingGames(): Promise<PlayingGame[]> {
  if (!isTauri) return [];
  const state = await invoke<{ playing: PlayingGame[] }>("game_state");
  return state.playing;
}
