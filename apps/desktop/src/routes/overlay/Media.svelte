<script lang="ts">
  // 贴图媒体层（Layer::Media）：独立 HTML <img> 图层，走 GPU 合成，支持 PNG / JPEG / WebP / GIF 动图；
  // 图片经安全的 kotone-media 自定义协议加载；空的时候整个节点卸载，零开销、完全点击穿透。
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { isTauri } from "../../lib/ipc";
  import {
    OVERLAY_MEDIA_EVENT, OVERLAY_MEDIA_PREVIEW_EVENT, liveMarks, nextExpiry, type OverlayMark,
  } from "../../lib/overlay";

  type MediaMark = Extract<OverlayMark, { kind: "image" }>;

  let items = $state<MediaMark[]>([]);
  let expiry: ReturnType<typeof setTimeout> | undefined;

  function show(next: OverlayMark[]) {
    clearTimeout(expiry);
    const live = liveMarks(next, Date.now()).filter((m): m is MediaMark => m.kind === "image");
    items = live;
    const at = nextExpiry(live);
    if (at !== null) expiry = setTimeout(() => show(items), Math.max(0, at - Date.now()));
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    if (isTauri) {
      void (async () => {
        let revision = 0;
        const stop = await listen<OverlayMark[]>(OVERLAY_MEDIA_EVENT, ({ payload }) => {
          revision += 1;
          if (!disposed) show(payload ?? []);
        });
        if (disposed) { stop(); return; }
        unlisten = stop;
        const snapshotRevision = revision;
        const snapshot = await invoke<OverlayMark[]>("get_overlay_media");
        if (!disposed && revision === snapshotRevision) show(snapshot);
      })().catch(() => {});
    } else {
      const onPreview = (event: Event) => show((event as CustomEvent<OverlayMark[]>).detail ?? []);
      window.addEventListener(OVERLAY_MEDIA_PREVIEW_EVENT, onPreview);
      unlisten = () => window.removeEventListener(OVERLAY_MEDIA_PREVIEW_EVENT, onPreview);
    }
    return () => { disposed = true; unlisten?.(); clearTimeout(expiry); };
  });
</script>

{#if items.length}
  <div class="media-layer" data-testid="overlay-media" aria-hidden="true">
    {#each items as item (item.id)}
      <figure
        class="media-box"
        data-testid="overlay-media-item"
        style:left={`${item.x}px`}
        style:top={`${item.y}px`}
        style:width={`${item.w}px`}
        style:height={`${item.h}px`}
        style:opacity={item.opacity ?? 1}
        style:border-radius={`${item.radius ?? 12}px`}
      >
        <img
          src={item.src}
          alt=""
          draggable="false"
          style:object-fit={item.fit ?? "contain"}
        />
        {#if item.caption}
          <figcaption class="media-caption">{item.caption}</figcaption>
        {/if}
      </figure>
    {/each}
  </div>
{/if}

<style>
  .media-layer {
    position: fixed;
    inset: 0;
    pointer-events: none;
    overflow: hidden;
    user-select: none;
  }
  .media-box {
    position: absolute;
    margin: 0;
    overflow: hidden;
    pointer-events: none;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .media-box img {
    width: 100%;
    height: 100%;
    display: block;
    pointer-events: none;
  }
  .media-caption {
    position: absolute;
    left: 12px;
    right: 12px;
    bottom: 12px;
    padding: 6px 12px;
    border-radius: 10px;
    background: rgba(12, 12, 18, 0.78);
    color: #fff;
    font-size: 16px;
    font-weight: 700;
    line-height: 1.35;
    text-align: center;
    text-shadow: 0 1px 3px rgba(0, 0, 0, 0.85);
    pointer-events: none;
  }
</style>
