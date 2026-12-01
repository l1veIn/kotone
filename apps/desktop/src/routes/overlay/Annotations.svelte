<script lang="ts">
  // 屏幕标注层（ADR 074 第 2 期）：后端画板上的框、圆圈、箭头、短文字、高亮，一个 SVG 画完。只在收到新的一份或者有图形到点时
  // 重画（不跑动画循环）；空了整个 SVG 都不在（穿透层由后端隐藏）。点击完全穿透（pointer-events: none）。
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { isTauri } from "../../lib/ipc";
  import {
    HIGHLIGHT_OPACITY, OVERLAY_ANNOTATIONS_EVENT, OVERLAY_PREVIEW_EVENT, OVERLAY_STROKE_PX, OVERLAY_TEXT_PX,
    arrowHead, liveMarks, nextExpiry, type OverlayMark,
  } from "../../lib/overlay";

  let marks = $state<OverlayMark[]>([]);
  // 高亮的填充放进同一个半透明的组：叠在一起的几块合起来只有一层的不透明度（后端按调用方限面积，这里限叠加，ADR 074 审查后）
  const highlights = $derived(marks.filter((mark) => mark.kind === "highlight"));
  let expiry: ReturnType<typeof setTimeout> | undefined;

  function show(next: OverlayMark[]) {
    clearTimeout(expiry);
    marks = liveMarks(next, Date.now());
    const at = nextExpiry(marks);
    if (at !== null) expiry = setTimeout(() => show(marks), Math.max(0, at - Date.now()));
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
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
    return () => { disposed = true; unlisten?.(); clearTimeout(expiry); };
  });
</script>

{#if marks.length}
  <svg class="annotations" data-testid="overlay-annotations" aria-hidden="true">
    {#if highlights.length}
      <g data-testid="overlay-highlights" opacity={HIGHLIGHT_OPACITY}>
        {#each highlights as mark (mark.id)}
          {#if mark.kind === "highlight"}
            <rect x={mark.x} y={mark.y} width={mark.w} height={mark.h} rx="4" fill={mark.color} />
          {/if}
        {/each}
      </g>
    {/if}
    {#each marks as mark (mark.id)}
      <g data-testid="overlay-mark" data-kind={mark.kind} stroke={mark.color} fill="none" stroke-width={OVERLAY_STROKE_PX}>
        {#if mark.kind === "rect"}
          <rect x={mark.x} y={mark.y} width={mark.w} height={mark.h} rx="4" />
        {:else if mark.kind === "highlight"}
          <rect x={mark.x} y={mark.y} width={mark.w} height={mark.h} rx="4" stroke-opacity="0.6" />
        {:else if mark.kind === "circle"}
          <circle cx={mark.cx} cy={mark.cy} r={mark.r} />
        {:else if mark.kind === "arrow"}
          <line x1={mark.x1} y1={mark.y1} x2={mark.x2} y2={mark.y2} stroke-linecap="round" />
          <polygon points={arrowHead(mark.x1, mark.y1, mark.x2, mark.y2)} fill={mark.color} stroke="none" />
        {:else if mark.kind === "text"}
          <text x={mark.x} y={mark.y + OVERLAY_TEXT_PX} font-size={OVERLAY_TEXT_PX} fill={mark.color} stroke="#000" stroke-width="3" paint-order="stroke">{mark.text}</text>
        {/if}
      </g>
    {/each}
  </svg>
{/if}

<style>
  .annotations { position: fixed; inset: 0; width: 100vw; height: 100vh; pointer-events: none; overflow: visible; }
  text { font-weight: 700; }
</style>
