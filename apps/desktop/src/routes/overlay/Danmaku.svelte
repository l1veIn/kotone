<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { isTauri } from "../../lib/ipc";
  import {
    DANMAKU_PREVIEW_EVENT, DANMAKU_PREVIEW_FINISHED_EVENT,
    danmakuMotion, danmakuStyle, danmakuText, danmakuTop, DEFAULT_DANMAKU_TOP_OFFSET_PX, type DanmakuPresentation,
  } from "../../lib/danmaku";

  type Payload = DanmakuPresentation | DanmakuPresentation[] | null;

  let items = $state<DanmakuPresentation[]>([]);
  let lastSingleId = -1;
  const dismissedIds = new Set<number>();
  const timers = new Map<number, ReturnType<typeof setTimeout>>();

  function clearTimer(id: number) {
    const t = timers.get(id);
    if (t !== undefined) {
      clearTimeout(t);
      timers.delete(id);
    }
  }

  function clearAllTimers() {
    for (const t of timers.values()) clearTimeout(t);
    timers.clear();
  }

  function complete(id: number) {
    if (!items.some((item) => item.id === id)) return;
    dismissedIds.add(id);
    clearTimer(id);
    items = items.filter((item) => item.id !== id);
    if (isTauri) void invoke("finish_danmaku", { id }).catch(() => {});
    else window.dispatchEvent(new CustomEvent(DANMAKU_PREVIEW_FINISHED_EVENT, { detail: id }));
  }

  function scheduleExpiry(item: DanmakuPresentation) {
    clearTimer(item.id);
    const wait = item.expiresAtMs - Date.now();
    if (wait <= 0) {
      complete(item.id);
      return;
    }
    timers.set(item.id, setTimeout(() => complete(item.id), wait));
  }

  function applyPayload(next: Payload) {
    if (!next) {
      clearAllTimers();
      for (const item of items) dismissedIds.add(item.id);
      items = [];
      return;
    }
    if (Array.isArray(next)) {
      const now = Date.now();
      const kept = next.filter((item) => !dismissedIds.has(item.id) && item.expiresAtMs > now);
      const keptIds = new Set(kept.map((item) => item.id));
      for (const existing of items) {
        if (!keptIds.has(existing.id)) {
          clearTimer(existing.id);
          dismissedIds.add(existing.id);
        }
      }
      for (const item of kept) {
        if (item.id > lastSingleId) lastSingleId = item.id;
        if (!timers.has(item.id)) scheduleExpiry(item);
      }
      items = kept;
      return;
    }
    // Single-item payload (legacy / preview fixture): replace mode with monotonic id guard.
    if (next.id <= lastSingleId || dismissedIds.has(next.id)) return;
    lastSingleId = next.id;
    if (next.expiresAtMs <= Date.now()) return;
    clearAllTimers();
    items = [next];
    scheduleExpiry(next);
  }

  function fly(node: HTMLElement, presentation: DanmakuPresentation) {
    let disposed = false;
    let animation: Animation | undefined;
    let raf = 0;
    const reposition = () => {
      if (disposed) return;
      node.style.top = `${danmakuTop(
        window.innerHeight,
        node.getBoundingClientRect().height,
        presentation.topOffsetPx,
        presentation.track ?? 0,
      )}px`;
    };
    // Position can follow screen/DPI/font changes without restarting horizontal travel.
    reposition();
    window.addEventListener("resize", reposition);
    window.visualViewport?.addEventListener("resize", reposition);
    const sizeObserver = new ResizeObserver(reposition);
    sizeObserver.observe(node);

    const startMotion = () => {
      if (disposed || !items.some((item) => item.id === presentation.id)) return;
      reposition();
      const motion = danmakuMotion(window.innerWidth, node.getBoundingClientRect().width, presentation.speedPxPerSec);
      const elapsed = Math.max(0, Date.now() - presentation.startedAtMs);
      if (elapsed >= motion.durationMs || presentation.expiresAtMs <= Date.now()) {
        complete(presentation.id);
        return;
      }
      node.dataset.durationMs = String(motion.durationMs);
      animation = node.animate([
        { transform: `translate3d(${motion.startX}px,0,0)` },
        { transform: `translate3d(${motion.endX}px,0,0)` },
      ], { duration: motion.durationMs, easing: "linear", fill: "both" });
      animation.currentTime = elapsed;
      // Only acknowledge an animation that started, never a stale snapshot or a cancelled item.
      if (isTauri) void invoke("danmaku_started", { id: presentation.id }).catch(() => {});
      void animation.finished.then(() => {
        if (!disposed) complete(presentation.id);
      }, () => {});
    };

    void document.fonts.ready.then(() => {
      if (disposed) return;
      // Wait one paint frame only in native Tauri window so an immediate monitor resize settles first.
      if (isTauri) {
        raf = requestAnimationFrame(startMotion);
      } else {
        startMotion();
      }
    });

    return { destroy() {
      disposed = true;
      if (raf) cancelAnimationFrame(raf);
      window.removeEventListener("resize", reposition);
      window.visualViewport?.removeEventListener("resize", reposition);
      sizeObserver.disconnect();
      animation?.cancel();
    } };
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    if (isTauri) {
      void (async () => {
        let revision = 0;
        const stop = await listen<Payload>("kotone://danmaku", ({ payload }) => {
          revision += 1;
          if (!disposed) applyPayload(payload);
        });
        if (disposed) { stop(); return; }
        unlisten = stop;
        const snapshotRevision = revision;
        const snapshot = await invoke<Payload>("get_danmaku");
        // An event during the request is newer, including a cancellation or a null snapshot.
        if (!disposed && revision === snapshotRevision) applyPayload(snapshot);
      })().catch(() => {});
    } else {
      const onPreview = (event: Event) => applyPayload((event as CustomEvent<Payload>).detail);
      window.addEventListener(DANMAKU_PREVIEW_EVENT, onPreview);
      unlisten = () => window.removeEventListener(DANMAKU_PREVIEW_EVENT, onPreview);
      // i18n-ignore-start：浏览器预览的示例数据（真实应用里来自后端或玩家自己的数据），不是界面文字
      applyPayload({ id: 1, text: "该打小龙了", startedAtMs: Date.now(), expiresAtMs: Date.now() + 60_000, speedPxPerSec: 160, fontSize: 32, topOffsetPx: DEFAULT_DANMAKU_TOP_OFFSET_PX, color: "#FFFFFF", emote: "none" });
      // i18n-ignore-end
    }
    return () => { disposed = true; unlisten?.(); clearAllTimers(); };
  });
</script>

<div class="stage" aria-live="polite" aria-atomic="true">
  {#each items as item (item.id)}
    {@const appearance = danmakuStyle(item)}
    <div class="message" data-testid="danmaku-message" data-presentation-id={item.id} data-track={item.track ?? 0}
      style:opacity={appearance.opacity} style:text-shadow={appearance.textShadow}
      style:font-size={`min(${appearance.fontSize}px, calc(100vh / 1.4))`} style:color={appearance.color} use:fly={item}>
      {#if appearance.emote.src}<img class="emote" src={appearance.emote.src} alt="" draggable="false" />{/if}
      <span>{danmakuText(item.text)}</span>
    </div>
  {/each}
</div>

<style>
  .stage { position: fixed; inset: 0; pointer-events: none; overflow: hidden; background: transparent; user-select: none; }
  .message { position: absolute; top: 0; left: 0; display: inline-flex; align-items: center; gap: .2em; width: max-content; max-width: none; padding: 0; margin: 0; border: 0; background: none; box-shadow: none; font-weight: 700; line-height: 1.35; white-space: nowrap; pointer-events: none; transform: translate3d(100vw, 0, 0); will-change: transform; }
  .emote { width: 1.4em; height: 1.4em; flex: 0 0 auto; object-fit: contain; pointer-events: none; }
</style>
