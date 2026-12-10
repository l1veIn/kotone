<script lang="ts">
  // 屏幕标注层（ADR 074 第 2 期）：后端画板上的框/实色遮罩、圆圈、箭头、多行文字、高亮，一个 SVG 画完。
  // 只在收到新的一份或者有图形到点时重画（不跑动画循环）；空了整个 SVG 都不在（穿透层由后端隐藏）。点击完全穿透（pointer-events: none）。
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { isTauri } from "../../lib/ipc";
  import {
    HIGHLIGHT_OPACITY, OVERLAY_ANNOTATIONS_EVENT, OVERLAY_PREVIEW_EVENT, OVERLAY_STROKE_PX, OVERLAY_TEXT_PX,
    arrowHead, liveMarks, nextExpiry, type OverlayMark,
  } from "../../lib/overlay";

  let marks = $state<OverlayMark[]>([]);
  let viewportW = $state(typeof window !== "undefined" ? window.innerWidth : 1920);
  let viewportH = $state(typeof window !== "undefined" ? window.innerHeight : 1080);

  // 未自定义透明度的标准高亮放入同一个半透明组：叠在一起也只有一层不透明度（ADR 074 审查后）
  const groupedHighlights = $derived(
    marks.filter((mark) => mark.kind === "highlight" && mark.opacity === undefined),
  );
  let expiry: ReturnType<typeof setTimeout> | undefined;

  function show(next: OverlayMark[]) {
    clearTimeout(expiry);
    marks = liveMarks(next, Date.now());
    const at = nextExpiry(marks);
    if (at !== null) expiry = setTimeout(() => show(marks), Math.max(0, at - Date.now()));
  }

  function textMetrics(text: string, fontSize: number) {
    const lines = text.split("\n");
    const maxUnits = Math.max(
      1,
      ...lines.map((line) =>
        Array.from(line).reduce((acc, ch) => acc + (ch.charCodeAt(0) > 0x7f ? 1 : 0.6), 0),
      ),
    );
    const lineHeight = fontSize * 1.35;
    return {
      lines,
      lineHeight,
      boxW: maxUnits * fontSize + 16,
      boxH: lines.length * lineHeight + 10,
    };
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const onResize = () => {
      viewportW = window.innerWidth || 1920;
      viewportH = window.innerHeight || 1080;
    };
    onResize();
    window.addEventListener("resize", onResize);
    if (isTauri) {
      void (async () => {
        let revision = 0;
        const stop = await listen<OverlayMark[]>(OVERLAY_ANNOTATIONS_EVENT, ({ payload }) => {
          revision += 1;
          if (!disposed) show(payload ?? []);
        });
        if (disposed) { stop(); return; }
        unlisten = stop;
        const snapshotRevision = revision;
        const snapshot = await invoke<OverlayMark[]>("get_overlay_annotations");
        // 请求期间来的事件更新，以它为准
        if (!disposed && revision === snapshotRevision) show(snapshot);
      })().catch(() => {});
    } else {
      const onPreview = (event: Event) => show((event as CustomEvent<OverlayMark[]>).detail ?? []);
      window.addEventListener(OVERLAY_PREVIEW_EVENT, onPreview);
      unlisten = () => window.removeEventListener(OVERLAY_PREVIEW_EVENT, onPreview);
    }
    return () => {
      disposed = true;
      window.removeEventListener("resize", onResize);
      unlisten?.();
      clearTimeout(expiry);
    };
  });
</script>

{#if marks.length}
  <svg
    class="annotations"
    data-testid="overlay-annotations"
    viewBox={`0 0 ${viewportW} ${viewportH}`}
    aria-hidden="true"
  >
    {#if groupedHighlights.length}
      <g data-testid="overlay-highlights" opacity={HIGHLIGHT_OPACITY}>
        {#each groupedHighlights as mark (mark.id)}
          {#if mark.kind === "highlight"}
            <rect x={mark.x} y={mark.y} width={mark.w} height={mark.h} rx="4" fill={mark.color} />
          {/if}
        {/each}
      </g>
    {/if}
    {#each marks as mark (mark.id)}
      {#if mark.kind === "rect"}
        {@const sw = mark.strokeWidth ?? (mark.fill ? 0 : OVERLAY_STROKE_PX)}
        <g
          data-testid="overlay-mark"
          data-kind="rect"
          stroke={sw > 0 ? mark.color : "none"}
          fill={mark.fill ?? "none"}
          stroke-width={sw}
          opacity={mark.opacity ?? 1}
        >
          <rect x={mark.x} y={mark.y} width={mark.w} height={mark.h} rx={mark.radius ?? 4} />
        </g>
      {:else if mark.kind === "highlight"}
        <g data-testid="overlay-mark" data-kind="highlight" stroke={mark.color} fill="none" stroke-width={OVERLAY_STROKE_PX}>
          {#if mark.opacity !== undefined}
            <rect x={mark.x} y={mark.y} width={mark.w} height={mark.h} rx="4" fill={mark.color} fill-opacity={mark.opacity} stroke-opacity="0.6" />
          {:else}
            <rect x={mark.x} y={mark.y} width={mark.w} height={mark.h} rx="4" stroke-opacity="0.6" />
          {/if}
        </g>
      {:else if mark.kind === "circle"}
        {@const sw = mark.strokeWidth ?? (mark.fill ? 0 : OVERLAY_STROKE_PX)}
        <g
          data-testid="overlay-mark"
          data-kind="circle"
          stroke={sw > 0 ? mark.color : "none"}
          fill={mark.fill ?? "none"}
          stroke-width={sw}
          opacity={mark.opacity ?? 1}
        >
          <circle cx={mark.cx} cy={mark.cy} r={mark.r} />
        </g>
      {:else if mark.kind === "arrow"}
        {@const sw = mark.strokeWidth ?? OVERLAY_STROKE_PX}
        <g data-testid="overlay-mark" data-kind="arrow" stroke={mark.color} fill="none" stroke-width={sw}>
          <line x1={mark.x1} y1={mark.y1} x2={mark.x2} y2={mark.y2} stroke-linecap="round" />
          <polygon points={arrowHead(mark.x1, mark.y1, mark.x2, mark.y2, Math.max(14, sw * 4.5))} fill={mark.color} stroke="none" />
        </g>
      {:else if mark.kind === "text"}
        {@const fs = mark.fontSize ?? OVERLAY_TEXT_PX}
        {@const metrics = textMetrics(mark.text, fs)}
        <g data-testid="overlay-mark" data-kind="text" opacity={mark.opacity ?? 1}>
          {#if mark.background}
            <rect
              x={mark.x - 8}
              y={mark.y - 4}
              width={metrics.boxW}
              height={metrics.boxH}
              rx="8"
              fill={mark.background}
              fill-opacity="0.82"
              stroke="none"
            />
          {/if}
          {#if metrics.lines.length === 1}
            <text
              x={mark.x}
              y={mark.y + fs}
              font-size={fs}
              fill={mark.color}
              stroke="#000"
              stroke-width="3"
              paint-order="stroke"
            >{metrics.lines[0]}</text>
          {:else}
            <text
              x={mark.x}
              y={mark.y + fs}
              font-size={fs}
              fill={mark.color}
              stroke="#000"
              stroke-width="3"
              paint-order="stroke"
            >
              {#each metrics.lines as line, idx}
                <tspan x={mark.x} dy={idx === 0 ? 0 : metrics.lineHeight}>{line}</tspan>
              {/each}
            </text>
          {/if}
        </g>
      {/if}
    {/each}
  </svg>
{/if}

<style>
  .annotations { position: fixed; inset: 0; width: 100vw; height: 100vh; pointer-events: none; overflow: visible; }
  text { font-weight: 700; }
</style>
