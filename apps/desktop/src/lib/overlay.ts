// 覆盖层的穿透层（ADR 074）：弹幕轨和屏幕标注画在同一个整屏透明、点击穿透的窗口上（routes/overlay/）。
// 这里是屏幕标注那一层用的：后端（foundation/overlay/annotations.rs）发来的图形（逻辑像素，相对这块屏的左上角，
// 已经换算好、过了上限和避让区），页面只管照着画、到点拿掉。

/** 一个标注（`kotone_core::overlay::draw::Mark`，形状的字段摊平在里面）。 */
export type OverlayMark = { id: number; color: string; expiresAtMs: number } & (
  | { kind: "rect"; x: number; y: number; w: number; h: number }
  | { kind: "highlight"; x: number; y: number; w: number; h: number }
  | { kind: "circle"; cx: number; cy: number; r: number }
  | { kind: "arrow"; x1: number; y1: number; x2: number; y2: number }
  | { kind: "text"; x: number; y: number; text: string }
);

/** 后端发来整份标注的事件（空数组 = 全没了）。 */
export const OVERLAY_ANNOTATIONS_EVENT = "kotone://overlay-annotations";
/** 浏览器预览（没有后端）：直接给一份标注。 */
export const OVERLAY_PREVIEW_EVENT = "kotone:preview-annotations";
/** 短文字的字号（和后端 `TEXT_PX` 一样）。 */
export const OVERLAY_TEXT_PX = 20;
/** 高亮填充那一组的不透明度：几块叠在一起也只有这一层。 */
export const HIGHLIGHT_OPACITY = 0.25;
/** 线宽。 */
export const OVERLAY_STROKE_PX = 4;

/** 还没到点的。 */
export function liveMarks(marks: OverlayMark[], now: number): OverlayMark[] {
  return marks.filter((mark) => mark.expiresAtMs > now);
}

/** 最早到点的时间（没有就是 null：不用排定时器）。 */
export function nextExpiry(marks: OverlayMark[]): number | null {
  return marks.length ? Math.min(...marks.map((mark) => mark.expiresAtMs)) : null;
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
