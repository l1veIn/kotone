<script lang="ts">
  // 轻量 ⓘ 帮助气泡：标题旁的说明入口。
  // - Hover 展开，带 150ms 平滑关闭延迟，鼠标可顺利移进气泡阅读或点击链接/按钮；
  // - 点击切换固定，键盘 Focus 展开，按 Esc 或点击外部关闭；
  // - 使用 position: fixed 按按钮边界动态计算位置，靠近视口右/下边缘自动翻折，不被外层 overflow-hidden 裁切。
  import { tick, type Snippet } from "svelte";
  import { Info } from "@lucide/svelte";
  import { cn } from "$lib/utils";
  import { m } from "$lib/paraglide/messages.js";

  const CLOSE_DELAY_MS = 150;
  const VIEWPORT_PAD = 12;
  const GAP = 8;

  let {
    content,
    ariaLabel = m.shell_help_tip_aria(),
    testid,
    class: className = "",
    popoverClass = "",
  }: {
    content: string | Snippet;
    ariaLabel?: string;
    testid?: string;
    class?: string;
    popoverClass?: string;
  } = $props();

  const tipId = `helptip-${Math.random().toString(36).slice(2, 9)}`;

  let triggerEl = $state<HTMLButtonElement | null>(null);
  let popoverEl = $state<HTMLDivElement | null>(null);

  let hovered = $state(false);
  let pinned = $state(false);
  let focused = $state(false);
  let pos = $state({ top: -9999, left: -9999 });

  let closeTimer: ReturnType<typeof setTimeout> | null = null;
  let pointerDown = false;

  const open = $derived(hovered || pinned || focused);

  function cancelClose() {
    if (closeTimer !== null) {
      clearTimeout(closeTimer);
      closeTimer = null;
    }
  }

  function scheduleClose() {
    cancelClose();
    closeTimer = setTimeout(() => {
      closeTimer = null;
      hovered = false;
    }, CLOSE_DELAY_MS);
  }

  function closeAll() {
    cancelClose();
    hovered = false;
    pinned = false;
    focused = false;
  }

  function updatePosition() {
    if (!triggerEl) return;
    const rect = triggerEl.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const tipWidth = popoverEl?.offsetWidth ?? 280;
    const tipHeight = popoverEl?.offsetHeight ?? 48;

    let top = rect.bottom + GAP;
    if (top + tipHeight > vh - VIEWPORT_PAD && rect.top - GAP - tipHeight >= VIEWPORT_PAD) {
      top = rect.top - GAP - tipHeight;
    } else {
      top = Math.max(VIEWPORT_PAD, Math.min(top, vh - VIEWPORT_PAD - tipHeight));
    }

    let left = rect.left - 8;
    if (left + tipWidth > vw - VIEWPORT_PAD) {
      left = rect.right - tipWidth + 8;
    }
    left = Math.max(VIEWPORT_PAD, Math.min(left, vw - VIEWPORT_PAD - tipWidth));

    pos = { top: Math.round(top), left: Math.round(left) };
  }

  function onTriggerEnter() {
    cancelClose();
    hovered = true;
  }

  function onTriggerLeave() {
    scheduleClose();
  }

  function onPopoverEnter() {
    cancelClose();
    hovered = true;
  }

  function onPopoverLeave() {
    scheduleClose();
  }

  function onTriggerPointerDown() {
    pointerDown = true;
  }

  function onTriggerFocus(event: FocusEvent) {
    if (pointerDown) {
      pointerDown = false;
      return;
    }
    const target = event.currentTarget as HTMLElement | null;
    if (target && !target.matches(":focus-visible")) return;
    cancelClose();
    focused = true;
  }

  function onFocusOut(event: FocusEvent) {
    const next = event.relatedTarget as Node | null;
    if (next && (triggerEl?.contains(next) || popoverEl?.contains(next))) return;
    focused = false;
  }

  function onTriggerClick(event: MouseEvent) {
    event.preventDefault();
    event.stopPropagation();
    pointerDown = false;
    cancelClose();
    if (pinned) {
      closeAll();
    } else {
      pinned = true;
    }
  }

  $effect(() => {
    if (!open) return;
    let alive = true;
    updatePosition();
    void tick().then(() => {
      if (alive) updatePosition();
    });

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        closeAll();
      }
    };
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (target && (triggerEl?.contains(target) || popoverEl?.contains(target))) return;
      closeAll();
    };
    const onViewportChange = () => updatePosition();

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("resize", onViewportChange);
    window.addEventListener("scroll", onViewportChange, true);
    return () => {
      alive = false;
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("resize", onViewportChange);
      window.removeEventListener("scroll", onViewportChange, true);
    };
  });

  $effect(() => () => cancelClose());
</script>

<span class="inline-flex shrink-0 items-center align-middle" data-slot="help-tip">
  <button
    bind:this={triggerEl}
    type="button"
    data-testid={testid}
    data-slot="help-tip-trigger"
    data-tauri-drag-region="false"
    aria-label={ariaLabel}
    aria-expanded={open}
    aria-controls={open ? tipId : undefined}
    aria-describedby={open ? tipId : undefined}
    class={cn(
      "inline-flex size-4 shrink-0 cursor-pointer items-center justify-center rounded-full text-muted-foreground/70 transition-colors hover:text-foreground focus-visible:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
      open && "text-foreground",
      className,
    )}
    onmouseenter={onTriggerEnter}
    onmouseleave={onTriggerLeave}
    onpointerdown={onTriggerPointerDown}
    onfocus={onTriggerFocus}
    onfocusout={onFocusOut}
    onclick={onTriggerClick}
  >
    <Info class="size-3.5" aria-hidden="true" />
  </button>

  {#if open}
    <div
      bind:this={popoverEl}
      id={tipId}
      role="tooltip"
      data-testid={testid ? `${testid}-content` : undefined}
      data-slot="help-tip-content"
      data-tauri-drag-region="false"
      style={`top: ${pos.top}px; left: ${pos.left}px;`}
      class={cn(
        "fixed z-50 w-max max-w-80 rounded-xl border border-hairline bg-popover px-3 py-2 text-left text-xs font-normal leading-relaxed whitespace-normal break-words text-popover-foreground shadow-lg",
        popoverClass,
      )}
      onmouseenter={onPopoverEnter}
      onmouseleave={onPopoverLeave}
      onfocusout={onFocusOut}
    >
      {#if typeof content === "string"}
        {content}
      {:else}
        {@render content()}
      {/if}
    </div>
  {/if}
</span>
