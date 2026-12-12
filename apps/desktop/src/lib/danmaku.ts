import hello from "../assets/brand/stickers/hello.webp";
import cheering from "../assets/brand/stickers/cheering.webp";
import pointing from "../assets/brand/stickers/pointing.webp";
import amazed from "../assets/brand/stickers/amazed.webp";
import { m } from "./paraglide/messages.js";

export type DanmakuEmote = "none" | "hello" | "cheering" | "pointing" | "amazed";
export interface DanmakuPresentation {
  id: number;
  text: string;
  startedAtMs: number;
  expiresAtMs: number;
  speedPxPerSec: number;
  fontSize: number;
  /** 旧事件和快照未提供时保持完全不透明。 */
  opacityPercent?: number;
  topOffsetPx: number;
  color: string;
  emote: DanmakuEmote;
  /** 第几条轨道（0 起，缺省 0）。 */
  track?: number;
}

export const DANMAKU_EMOTES: { id: DanmakuEmote; label: string; src: string | null }[] = [
  { id: "none", label: m.misc_danmaku_emote_none(), src: null },
  { id: "hello", label: m.misc_danmaku_emote_hello(), src: hello },
  { id: "cheering", label: m.misc_danmaku_emote_cheering(), src: cheering },
  { id: "pointing", label: m.misc_danmaku_emote_pointing(), src: pointing },
  { id: "amazed", label: m.misc_danmaku_emote_amazed(), src: amazed },
];
export const DANMAKU_PREVIEW_EVENT = "kotone:preview-danmaku";
export const DANMAKU_PREVIEW_FINISHED_EVENT = "kotone:preview-danmaku-finished";
export const MAX_DANMAKU_DURATION_MS = 45_000;
export const DEFAULT_DANMAKU_TOP_OFFSET_PX = 120;

const clamp = (value: number, fallback: number, min: number, max: number): number =>
  Number.isFinite(value) ? Math.min(max, Math.max(min, value)) : fallback;

export function danmakuText(text: string): string {
  return text.replace(/\s+/gu, " ").trim();
}

export function danmakuStyle(
  presentation: Pick<DanmakuPresentation, "text" | "fontSize" | "opacityPercent" | "color" | "emote">,
  scale = 1,
) {
  const requestedSize = clamp(presentation.fontSize, 32, 16, 72);
  const edge = 1.5 * scale;
  return {
    fontSize: Array.from(danmakuText(presentation.text)).length > 100
      ? Math.min(requestedSize, 24) : requestedSize,
    opacity: clamp(presentation.opacityPercent ?? 100, 100, 10, 100) / 100,
    textShadow: `-${edge}px -${edge}px 0 #000, ${edge}px -${edge}px 0 #000, -${edge}px ${edge}px 0 #000, ${edge}px ${edge}px 0 #000, 0 ${2 * scale}px ${6 * scale}px #000c`,
    color: /^#[\da-f]{6}$/i.test(presentation.color) ? presentation.color : "#FFFFFF",
    emote: DANMAKU_EMOTES.find((item) => item.id === presentation.emote) ?? DANMAKU_EMOTES[0],
  };
}

/** Actual rendered width (including the emote) determines travel time, in CSS pixels.
 *  For ultra-wide / 4K@100% viewports (>1920 CSS px), scale speed proportionally so travel duration stays brisk. */
export function danmakuMotion(viewportWidth: number, contentWidth: number, speedPxPerSec: number) {
  const startX = Math.max(0, viewportWidth) + 24;
  const endX = -Math.max(0, contentWidth) - 24;
  const baseSpeed = clamp(speedPxPerSec, 160, 40, 600);
  const scaleFactor = viewportWidth > 1920 ? viewportWidth / 1920 : 1;
  const speed = baseSpeed * scaleFactor;
  const durationMs = Math.min(MAX_DANMAKU_DURATION_MS, Math.max(1_200, (startX - endX) / speed * 1000));
  return { startX, endX, durationMs };
}

export const DANMAKU_TRACK_GAP_PX = 8;

/** Position in logical/CSS pixels; missing values from older events keep the default. */
export function danmakuTop(
  viewportHeight: number,
  contentHeight: number,
  topOffsetPx?: number,
  track = 0,
): number {
  const base = Math.round(clamp(topOffsetPx ?? DEFAULT_DANMAKU_TOP_OFFSET_PX, DEFAULT_DANMAKU_TOP_OFFSET_PX, 0, 2160));
  const lane = Math.max(0, Math.floor(track));
  const requested = base + lane * Math.round(contentHeight + DANMAKU_TRACK_GAP_PX);
  return Math.min(requested, Math.max(0, viewportHeight - contentHeight));
}

/** Explicit browser-only fixture event; it does not schedule an OS reminder. */
export function showDanmakuPreview(presentation: DanmakuPresentation | DanmakuPresentation[] | null): void {
  window.dispatchEvent(new CustomEvent(DANMAKU_PREVIEW_EVENT, { detail: presentation }));
}
