/**
 * 快捷轮盘（ADR 076）：纯 SVG 环形几何计算、命中测试、精选图标目录、零依赖 Web Audio 微音效与开箱预设。
 * 角度约定与后端 `kotone_core::radial` 完全一致：正上方（12 点钟）为 0°，顺时针递增，槽位 0 居中于 0°。
 */
import type { Component } from "svelte";
import {
  Bell,
  Clock,
  Compass,
  Crosshair,
  Eye,
  Flag,
  Folder,
  Layers,
  MessageCircle,
  Mic,
  Music,
  Play,
  Send,
  Shield,
  Sparkles,
  Sword,
  Terminal,
  Volume2,
  Zap,
} from "@lucide/svelte";
import type {
  RadialFrame,
  RadialMenuConfig,
  RadialSet,
  RadialSlot,
  RadialSlotCount,
  RadialSubSlot,
} from "./ipc/contracts";
import { m } from "./paraglide/messages.js";

export const RADIAL_DEADZONE_R = 38;
export const RADIAL_INNER_R = 48;
export const RADIAL_OUTER_R = 144;
export const RADIAL_GAP_DEG = 2.5;
export const RADIAL_POP_PX = 8;

/** 后端推送轮盘状态的 Tauri 事件名。 */
export const RADIAL_MENU_EVENT = "kotone://radial-menu";
/** 浏览器预览 / E2E 注入轮盘帧的 CustomEvent 名。 */
export const RADIAL_PREVIEW_EVENT = "kotone:radial-preview";

/** 在非 Tauri 浏览器预览 / E2E 中向穿透层推送一帧轮盘状态。 */
export function showRadialPreview(frame: RadialFrame): void {
  window.dispatchEvent(new CustomEvent(RADIAL_PREVIEW_EVENT, { detail: frame }));
}

// ---------- 纯几何计算与 SVG 路径 ----------

export interface Point2D {
  x: number;
  y: number;
}

export interface RadialHitResult {
  angleDeg: number;
  distancePx: number;
  hovered: number | null;
}

/** 极坐标转 SVG 笛卡尔坐标（0° 在正上方，顺时针递增）。 */
export function polarToCartesian(cx: number, cy: number, radius: number, angleDeg: number): Point2D {
  const rad = ((angleDeg - 90) * Math.PI) / 180;
  return {
    x: cx + radius * Math.cos(rad),
    y: cy + radius * Math.sin(rad),
  };
}

/** 扇区中心角（度）：槽位 0 居中于 0°。 */
export function sectorCenterAngle(index: number, slotCount: number): number {
  if (slotCount <= 0) return 0;
  return (index * 360) / slotCount;
}

/** 单个环形扇区的 SVG path（带扇区间角间隙）。 */
export function sectorPath(
  cx: number,
  cy: number,
  innerR: number,
  outerR: number,
  startDeg: number,
  endDeg: number,
  gapDeg = RADIAL_GAP_DEG,
): string {
  const halfGap = Math.min(gapDeg / 2, Math.max(0, (endDeg - startDeg) / 4));
  const start = startDeg + halfGap;
  const end = endDeg - halfGap;
  const outerStart = polarToCartesian(cx, cy, outerR, start);
  const outerEnd = polarToCartesian(cx, cy, outerR, end);
  const innerEnd = polarToCartesian(cx, cy, innerR, end);
  const innerStart = polarToCartesian(cx, cy, innerR, start);
  const largeArc = end - start > 180 ? 1 : 0;

  return [
    `M ${outerStart.x.toFixed(2)} ${outerStart.y.toFixed(2)}`,
    `A ${outerR} ${outerR} 0 ${largeArc} 1 ${outerEnd.x.toFixed(2)} ${outerEnd.y.toFixed(2)}`,
    `L ${innerEnd.x.toFixed(2)} ${innerEnd.y.toFixed(2)}`,
    `A ${innerR} ${innerR} 0 ${largeArc} 0 ${innerStart.x.toFixed(2)} ${innerStart.y.toFixed(2)}`,
    "Z",
  ].join(" ");
}

/** 根据槽位下标和总数生成环形扇区路径（槽位 0 居中于 12 点钟）。 */
export function radialSlotPath(
  cx: number,
  cy: number,
  index: number,
  slotCount: number,
  innerR = RADIAL_INNER_R,
  outerR = RADIAL_OUTER_R,
  gapDeg = RADIAL_GAP_DEG,
): string {
  const step = 360 / Math.max(1, slotCount);
  const center = index * step;
  return sectorPath(cx, cy, innerR, outerR, center - step / 2, center + step / 2, gapDeg);
}

/** 扇区沿角平分线外弹的 GPU 位移向量。 */
export function sectorBisectorOffset(
  index: number,
  slotCount: number,
  distancePx = RADIAL_POP_PX,
): Point2D {
  return polarToCartesian(0, 0, distancePx, sectorCenterAngle(index, slotCount));
}

/** 扇区内容（图标 + 短标签）的锚点坐标。 */
export function sectorContentAnchor(
  cx: number,
  cy: number,
  index: number,
  slotCount: number,
  radius = (RADIAL_INNER_R + RADIAL_OUTER_R) / 2,
): Point2D {
  return polarToCartesian(cx, cy, radius, sectorCenterAngle(index, slotCount));
}

/** 中心环外缘的方向指示弧路径（以 0° 为中心对称绘制，配合 CSS rotate(angleDeg) 60fps 跟随）。 */
export function directionalArcPath(
  cx: number,
  cy: number,
  radius: number,
  spanDeg = 46,
): string {
  const half = spanDeg / 2;
  const start = polarToCartesian(cx, cy, radius, -half);
  const end = polarToCartesian(cx, cy, radius, half);
  return `M ${start.x.toFixed(2)} ${start.y.toFixed(2)} A ${radius} ${radius} 0 0 1 ${end.x.toFixed(2)} ${end.y.toFixed(2)}`;
}

/** 相对轮盘中心的方向角（0° 为正上方，顺时针 [0, 360)）。 */
export function angleFromTopDeg(dx: number, dy: number): number {
  const deg = (Math.atan2(dy, dx) * 180) / Math.PI + 90;
  return ((deg % 360) + 360) % 360;
}

/** 根据角度与扇区数计算命中扇区下标（槽位 0 居中于 0°）。 */
export function sectorForAngle(angleDeg: number, slotCount: number): number {
  if (slotCount <= 0) return 0;
  const sectorDeg = 360 / slotCount;
  const shifted = (((angleDeg + sectorDeg / 2) % 360) + 360) % 360;
  return Math.min(Math.floor(shifted / sectorDeg), slotCount - 1);
}

/** 与后端 `kotone_core::radial::hit_test` 一致的客户端命中测试（供设置页试手感预览）。 */
export function radialHitTest(
  dx: number,
  dy: number,
  slotCount: number,
  deadzonePx = RADIAL_DEADZONE_R,
): RadialHitResult {
  const distancePx = Math.hypot(dx, dy);
  const angleDeg = distancePx === 0 ? 0 : angleFromTopDeg(dx, dy);
  const hovered = slotCount <= 0 || distancePx < deadzonePx
    ? null
    : sectorForAngle(angleDeg, slotCount);
  return { angleDeg, distancePx, hovered };
}

// ---------- Web Audio API 零外部资源微音效 ----------

let sharedAudioCtx: AudioContext | null = null;

function getAudioContext(): AudioContext | null {
  if (typeof window === "undefined") return null;
  try {
    const win = window as unknown as {
      AudioContext?: typeof AudioContext;
      webkitAudioContext?: typeof AudioContext;
    };
    const Ctor = win.AudioContext ?? win.webkitAudioContext;
    if (!Ctor) return null;
    if (!sharedAudioCtx || sharedAudioCtx.state === "closed") {
      sharedAudioCtx = new Ctor();
    }
    if (sharedAudioCtx.state === "suspended") {
      void sharedAudioCtx.resume().catch(() => {});
    }
    return sharedAudioCtx;
  } catch {
    return null;
  }
}

function normalizedGain(volume: number): number {
  const clamped = Math.max(0, Math.min(100, Number.isFinite(volume) ? volume : 55));
  return clamped / 100;
}

function playTone(
  freqStart: number,
  freqEnd: number,
  durationSec: number,
  peakGain: number,
  type: OscillatorType = "sine",
  delaySec = 0,
): void {
  if (peakGain <= 0.0005) return;
  const ctx = getAudioContext();
  if (!ctx) return;
  try {
    const now = ctx.currentTime + delaySec;
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.type = type;
    osc.frequency.setValueAtTime(freqStart, now);
    if (freqEnd !== freqStart) {
      osc.frequency.exponentialRampToValueAtTime(Math.max(40, freqEnd), now + durationSec);
    }
    gain.gain.setValueAtTime(0.0001, now);
    gain.gain.linearRampToValueAtTime(peakGain, now + Math.min(0.006, durationSec * 0.25));
    gain.gain.exponentialRampToValueAtTime(0.0001, now + durationSec);
    osc.connect(gain);
    gain.connect(ctx.destination);
    osc.start(now);
    osc.stop(now + durationSec + 0.005);
  } catch {
    // 浏览器或无声卡环境下静默跳过
  }
}

/** 轮盘展开提示音（约 45ms 柔和上扬）。 */
export function playRadialOpen(volume = 55): void {
  const level = normalizedGain(volume);
  playTone(520, 780, 0.045, level * 0.08, "sine");
}

/** 扇区切换棘轮轻响（约 20ms 短促机械感）。 */
export function playRadialTick(volume = 55): void {
  const level = normalizedGain(volume);
  playTone(1120, 680, 0.02, level * 0.06, "triangle");
}

/** 松开确认高亮提示音（约 55ms 双泛音）。 */
export function playRadialConfirm(volume = 55): void {
  const level = normalizedGain(volume);
  playTone(660, 880, 0.048, level * 0.09, "sine");
  playTone(990, 1320, 0.055, level * 0.05, "triangle", 0.014);
}

/** 展开子轮盘提示音（约 50ms 轻盈上行）。 */
export function playRadialSubmenu(volume = 55): void {
  const level = normalizedGain(volume);
  playTone(580, 1040, 0.05, level * 0.08, "sine");
}

// ---------- 精选 Lucide 图标目录 ----------

export type RadialIconComponent = Component<{ class?: string; size?: number | string; strokeWidth?: number | string }>;

export interface RadialIconOption {
  key: string;
  component: RadialIconComponent;
}

export const RADIAL_ICON_OPTIONS: RadialIconOption[] = [
  { key: "sparkles", component: Sparkles as RadialIconComponent },
  { key: "zap", component: Zap as RadialIconComponent },
  { key: "message-circle", component: MessageCircle as RadialIconComponent },
  { key: "terminal", component: Terminal as RadialIconComponent },
  { key: "shield", component: Shield as RadialIconComponent },
  { key: "sword", component: Sword as RadialIconComponent },
  { key: "crosshair", component: Crosshair as RadialIconComponent },
  { key: "eye", component: Eye as RadialIconComponent },
  { key: "volume-2", component: Volume2 as RadialIconComponent },
  { key: "music", component: Music as RadialIconComponent },
  { key: "clock", component: Clock as RadialIconComponent },
  { key: "compass", component: Compass as RadialIconComponent },
  { key: "layers", component: Layers as RadialIconComponent },
  { key: "play", component: Play as RadialIconComponent },
  { key: "flag", component: Flag as RadialIconComponent },
  { key: "bell", component: Bell as RadialIconComponent },
];

const EXTRA_ICON_ALIASES: Record<string, RadialIconComponent> = {
  chat: MessageCircle as RadialIconComponent,
  mic: Mic as RadialIconComponent,
  send: Send as RadialIconComponent,
  folder: Folder as RadialIconComponent,
};

const ICON_MAP = new Map<string, RadialIconComponent>([
  ...RADIAL_ICON_OPTIONS.map((item) => [item.key, item.component] as const),
  ...Object.entries(EXTRA_ICON_ALIASES),
]);

/** 根据图标键名解析 Lucide Svelte 组件。 */
export function radialIconComponent(key: string | undefined | null): RadialIconComponent {
  if (!key) return Sparkles as RadialIconComponent;
  return ICON_MAP.get(key) ?? (Sparkles as RadialIconComponent);
}

// ---------- 默认配置、槽位调整与通用开箱预设 ----------

export function emptyRadialSlot(index: number, prefix = "slot"): RadialSlot {
  return {
    id: `${prefix}-${index + 1}`,
    label: "",
    icon: "",
    action: { type: "empty" },
  };
}

export function emptyRadialSubSlot(index: number): RadialSubSlot {
  return {
    id: `sub-${index + 1}`,
    label: "",
    icon: "",
    action: { type: "empty" },
  };
}

export function cloneRadialData<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

export function resizeRadialSet(set: RadialSet, slotCount: RadialSlotCount): RadialSet {
  const slots = Array.from({ length: slotCount }, (_, i) => {
    const prev = set.slots[i];
    return prev ? cloneRadialData(prev) : emptyRadialSlot(i);
  });
  return { ...set, slotCount, slots };
}

export function resizeSubSlots(slots: RadialSubSlot[], slotCount: RadialSlotCount): RadialSubSlot[] {
  return Array.from({ length: slotCount }, (_, i) => {
    const prev = slots[i];
    return prev ? cloneRadialData(prev) : emptyRadialSubSlot(i);
  });
}

export function createDefaultRadialConfig(): RadialMenuConfig {
  return {
    enabled: true,
    hotkey: "",
    soundEnabled: true,
    soundVolume: 55,
    deadzonePx: RADIAL_DEADZONE_R,
    defaultSet: {
      name: m.radial_set_global_name(),
      slotCount: 6,
      slots: Array.from({ length: 6 }, (_, i) => emptyRadialSlot(i)),
    },
    gameSets: {},
  };
}

/** 一键填入与具体游戏无关的通用开箱预设（使用 Paraglide 文案，不绑定具体游戏）。 */
export function createStarterRadialSet(
  slotCount: RadialSlotCount = 6,
  existingName?: string,
): RadialSet {
  const subSlots: RadialSubSlot[] = [
    {
      id: "sub-1",
      label: m.radial_preset_ping_label(),
      icon: "crosshair",
      action: { type: "ask", text: m.radial_preset_ping_prompt() },
    },
    {
      id: "sub-2",
      label: m.radial_preset_quick_label(),
      icon: "zap",
      action: { type: "ask", text: m.radial_preset_quick_prompt() },
    },
    emptyRadialSubSlot(2),
    emptyRadialSubSlot(3),
  ];

  const templates: RadialSlot[] = [
    {
      id: "slot-1",
      label: m.radial_preset_status_label(),
      icon: "eye",
      action: { type: "ask", text: m.radial_preset_status_prompt() },
    },
    {
      id: "slot-2",
      label: m.radial_preset_advice_label(),
      icon: "sparkles",
      action: { type: "ask", text: m.radial_preset_advice_prompt() },
    },
    {
      id: "slot-3",
      label: m.radial_preset_recap_label(),
      icon: "compass",
      action: { type: "ask", text: m.radial_preset_recap_prompt() },
    },
    {
      id: "slot-4",
      label: m.radial_preset_more_label(),
      icon: "layers",
      action: {
        type: "submenu",
        title: m.radial_preset_more_label(),
        slotCount: 4,
        slots: subSlots,
      },
    },
    {
      id: "slot-5",
      label: m.radial_preset_callout_label(),
      icon: "flag",
      action: { type: "ask", text: m.radial_preset_callout_prompt() },
    },
    {
      id: "slot-6",
      label: m.radial_preset_remind_label(),
      icon: "bell",
      action: { type: "ask", text: m.radial_preset_remind_prompt() },
    },
    {
      id: "slot-7",
      label: m.radial_preset_ping_label(),
      icon: "crosshair",
      action: { type: "ask", text: m.radial_preset_ping_prompt() },
    },
    {
      id: "slot-8",
      label: m.radial_preset_quick_label(),
      icon: "zap",
      action: { type: "ask", text: m.radial_preset_quick_prompt() },
    },
  ];

  return {
    name: existingName?.trim() || m.radial_set_global_name(),
    slotCount,
    slots: templates.slice(0, slotCount),
  };
}
