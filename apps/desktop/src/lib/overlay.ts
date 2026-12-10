// 覆盖层的穿透层（ADR 074）：弹幕轨、屏幕标注与贴图媒体画在同一个整屏透明、点击穿透的窗口上（routes/overlay/）。
// 这里是屏幕标注（Layer::Annotations）和贴图媒体（Layer::Media）用的纯逻辑与 IPC 辅助。

import { invoke } from "@tauri-apps/api/core";
import { isTauri, type OverlayMonitorInfo } from "./ipc";

export type OverlayImageFit = "contain" | "cover" | "fill";

/** 一个覆盖层图形或贴图（`kotone_core::overlay::draw::Mark`，形状的字段摊平在里面；`expiresAtMs === 0` 表示常驻不自动过期）。 */
export type OverlayMark = { id: number; color: string; expiresAtMs: number } & (
  | { kind: "rect"; x: number; y: number; w: number; h: number; fill?: string; opacity?: number; strokeWidth?: number; radius?: number }
  | { kind: "highlight"; x: number; y: number; w: number; h: number; opacity?: number }
  | { kind: "circle"; cx: number; cy: number; r: number; fill?: string; opacity?: number; strokeWidth?: number }
  | { kind: "arrow"; x1: number; y1: number; x2: number; y2: number; strokeWidth?: number }
  | { kind: "text"; x: number; y: number; text: string; fontSize?: number; background?: string; opacity?: number }
  | { kind: "image"; x: number; y: number; w: number; h: number; src: string; fit?: OverlayImageFit; opacity?: number; radius?: number; caption?: string }
);

/** 后端发来整份矢量标注的事件（空数组 = 全没了）。 */
export const OVERLAY_ANNOTATIONS_EVENT = "kotone://overlay-annotations";
/** 后端发来整份贴图媒体的事件（`Layer::Media`，空数组 = 全没了）。 */
export const OVERLAY_MEDIA_EVENT = "kotone://overlay-media";
/** 浏览器预览（没有后端）：直接给一份标注。 */
export const OVERLAY_PREVIEW_EVENT = "kotone:preview-annotations";
/** 浏览器预览（没有后端）：直接给一份贴图。 */
export const OVERLAY_MEDIA_PREVIEW_EVENT = "kotone:preview-media";
/** 短文字的默认字号（和后端 `TEXT_PX` 一样）。 */
export const OVERLAY_TEXT_PX = 20;
/** 高亮填充那一组的不透明度：几块叠在一起也只有这一层。 */
export const HIGHLIGHT_OPACITY = 0.25;
/** 默认线宽。 */
export const OVERLAY_STROKE_PX = 4;

/** 还没到点的（`expiresAtMs === 0` 表示常驻不过期）。 */
export function liveMarks(marks: OverlayMark[], now: number): OverlayMark[] {
  return marks.filter((mark) => mark.expiresAtMs === 0 || mark.expiresAtMs > now);
}

/** 最早到点的时间（没有有限期的就是 null：不用排定时器）。 */
export function nextExpiry(marks: OverlayMark[]): number | null {
  const finite = marks.filter((mark) => mark.expiresAtMs > 0);
  return finite.length ? Math.min(...finite.map((mark) => mark.expiresAtMs)) : null;
}

/** 箭头尖（三角形的三个点，SVG polygon 的 points）：尖在 (x2, y2)，沿箭杆往回 size。 */
export function arrowHead(x1: number, y1: number, x2: number, y2: number, size = 18): string {
  const angle = Math.atan2(y2 - y1, x2 - x1);
  const wing = Math.PI / 7;
  const point = (a: number) => `${x2 - size * Math.cos(a)},${y2 - size * Math.sin(a)}`;
  return `${x2},${y2} ${point(angle - wing)} ${point(angle + wing)}`;
}

/** 浏览器预览：给穿透页一份标注（只在没有后端时用，测试和设计预览）。 */
export function showAnnotationsPreview(marks: OverlayMark[]): void {
  window.dispatchEvent(new CustomEvent(OVERLAY_PREVIEW_EVENT, { detail: marks }));
}

/** 浏览器预览：给穿透页一份贴图（只在没有后端时用，测试和设计预览）。 */
export function showMediaPreview(marks: OverlayMark[]): void {
  window.dispatchEvent(new CustomEvent(OVERLAY_MEDIA_PREVIEW_EVENT, { detail: marks }));
}

/** 查询当前系统可用显示器列表（供设置页「覆盖层显示屏幕」下拉框使用）。 */
export async function listOverlayMonitors(): Promise<OverlayMonitorInfo[]> {
  if (!isTauri) {
    // i18n-ignore-start：浏览器预览示例显示器列表（真实应用由后端按系统显示器生成）
    return [
      { id: "\\\\.\\DISPLAY1", name: "显示器 1（2560×1440 · 主屏）", width: 2560, height: 1440, scale: 1.25, isPrimary: true },
      { id: "\\\\.\\DISPLAY2", name: "显示器 2（1920×1080）", width: 1920, height: 1080, scale: 1, isPrimary: false },
    ];
    // i18n-ignore-end
  }
  const result = await invoke<OverlayMonitorInfo[] | null>("list_overlay_monitors");
  return Array.isArray(result) ? result : [];
}
