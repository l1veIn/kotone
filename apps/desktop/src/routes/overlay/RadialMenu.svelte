<script lang="ts">
  /**
   * 覆盖层快捷轮盘（ADR 076）：全透明穿透层上的 60fps 环形 HUD。
   * 仅在打开或松手确认闪烁的 140ms 内挂载 SVG，关闭时零 DOM、零动画。
   */
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { ChevronRight } from "@lucide/svelte";
  import { getRadialMenuState, isTauri, type RadialFrame, type RadialSlotView } from "../../lib/ipc";
  import {
    directionalArcPath,
    playRadialConfirm,
    playRadialOpen,
    playRadialSubmenu,
    playRadialTick,
    RADIAL_DEADZONE_R,
    RADIAL_INNER_R,
    RADIAL_MENU_EVENT,
    RADIAL_OUTER_R,
    RADIAL_POP_PX,
    RADIAL_PREVIEW_EVENT,
    radialIconComponent,
    radialSlotPath,
    sectorBisectorOffset,
    sectorContentAnchor,
  } from "../../lib/radialMenu";
  import { m } from "$lib/paraglide/messages.js";

  const STAGE_HALF = 176;
  const STAGE_SIZE = STAGE_HALF * 2;
  const CONFIRM_FLASH_MS = 140;

  let activeFrame = $state<RadialFrame | null>(null);
  let flashTimer: ReturnType<typeof setTimeout> | undefined;

  let wasOpen = false;
  let prevHoveredSlot: number | null = null;
  let prevSubmenuTitle: string | null = null;
  let prevConfirmedSlot: number | null = null;

  function clearFlashTimer() {
    if (flashTimer !== undefined) {
      clearTimeout(flashTimer);
      flashTimer = undefined;
    }
  }

  function applyFrame(next: RadialFrame | null | undefined) {
    if (!next) {
      clearFlashTimer();
      activeFrame = null;
      wasOpen = false;
      prevHoveredSlot = null;
      prevSubmenuTitle = null;
      prevConfirmedSlot = null;
      return;
    }

    if (next.soundEnabled) {
      const vol = next.soundVolume;
      if (next.confirmedSlot !== null && prevConfirmedSlot === null) {
        playRadialConfirm(vol);
      } else if (!wasOpen && next.open) {
        playRadialOpen(vol);
      } else if (wasOpen && next.open && prevSubmenuTitle !== next.submenuTitle && next.submenuTitle !== null) {
        playRadialSubmenu(vol);
      } else if (
        next.open
        && next.hoveredSlot !== null
        && next.hoveredSlot !== prevHoveredSlot
        && prevSubmenuTitle === next.submenuTitle
      ) {
        playRadialTick(vol);
      }
    }

    wasOpen = next.open;
    prevHoveredSlot = next.hoveredSlot;
    prevSubmenuTitle = next.submenuTitle;
    prevConfirmedSlot = next.confirmedSlot;

    if (next.open) {
      clearFlashTimer();
      activeFrame = next;
      return;
    }

    if (next.confirmedSlot !== null) {
      clearFlashTimer();
      activeFrame = next;
      flashTimer = setTimeout(() => {
        flashTimer = undefined;
        activeFrame = null;
        wasOpen = false;
        prevHoveredSlot = null;
        prevSubmenuTitle = null;
        prevConfirmedSlot = null;
      }, CONFIRM_FLASH_MS);
      return;
    }

    clearFlashTimer();
    activeFrame = null;
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    if (isTauri) {
      void (async () => {
        let revision = 0;
        const stop = await listen<RadialFrame>(RADIAL_MENU_EVENT, ({ payload }) => {
          revision += 1;
          if (!disposed) applyFrame(payload);
        });
        if (disposed) {
          stop();
          return;
        }
        unlisten = stop;
        const snapshotRevision = revision;
        const snapshot = await getRadialMenuState();
        if (!disposed && revision === snapshotRevision) applyFrame(snapshot);
      })().catch(() => {});
    } else {
      const onPreview = (event: Event) => {
        applyFrame((event as CustomEvent<RadialFrame | null>).detail);
      };
      window.addEventListener(RADIAL_PREVIEW_EVENT, onPreview);
      unlisten = () => window.removeEventListener(RADIAL_PREVIEW_EVENT, onPreview);
    }
    return () => {
      disposed = true;
      unlisten?.();
      clearFlashTimer();
    };
  });

  const deadzoneR = $derived(
    activeFrame ? Math.max(20, Math.min(80, activeFrame.deadzonePx || RADIAL_DEADZONE_R)) : RADIAL_DEADZONE_R,
  );
  const slotCount = $derived(
    activeFrame ? Math.max(1, activeFrame.slotCount || activeFrame.slots.length || 6) : 6,
  );
  const hoveredView = $derived.by((): RadialSlotView | null => {
    if (!activeFrame) return null;
    const idx = activeFrame.confirmedSlot ?? activeFrame.hoveredSlot;
    if (idx === null || idx === undefined) return null;
    return activeFrame.slots[idx] ?? null;
  });
  const hasActiveSector = $derived(
    !!activeFrame && (activeFrame.hoveredSlot !== null || activeFrame.confirmedSlot !== null),
  );
  const centerPrimaryText = $derived.by(() => {
    if (!activeFrame) return "";
    if (hoveredView) {
      if (hoveredView.kind === "empty") return m.radial_empty_slot();
      return hoveredView.label || hoveredView.subtitle || m.radial_empty_slot();
    }
    return m.radial_release_cancel();
  });
  const centerSecondaryText = $derived.by(() => {
    if (!activeFrame) return "";
    if (hoveredView) {
      if (!hoveredView.available) return hoveredView.blockedReason || m.radial_blocked_badge();
      if (hoveredView.kind === "empty") return "";
      if (hoveredView.subtitle && hoveredView.subtitle !== hoveredView.label) return hoveredView.subtitle;
      return activeFrame.submenuTitle || activeFrame.setName;
    }
    return activeFrame.submenuTitle || activeFrame.setName || m.radial_hotkey_name();
  });
</script>

{#if activeFrame}
  <div
    class="radial-stage"
    data-testid="radial-menu"
    data-open={activeFrame.open ? "true" : "false"}
    aria-hidden="true"
  >
    <div
      class="radial-wheel"
      style:left={`${activeFrame.centerX - STAGE_HALF}px`}
      style:top={`${activeFrame.centerY - STAGE_HALF}px`}
      style:width={`${STAGE_SIZE}px`}
      style:height={`${STAGE_SIZE}px`}
    >
      <svg
        class="radial-svg"
        width={STAGE_SIZE}
        height={STAGE_SIZE}
        viewBox={`0 0 ${STAGE_SIZE} ${STAGE_SIZE}`}
      >
        <defs>
          <filter id="radial-hud-shadow" x="-25%" y="-25%" width="150%" height="150%">
            <feDropShadow dx="0" dy="6" stdDeviation="10" flood-color="#000000" flood-opacity="0.55" />
          </filter>
        </defs>

        <g filter="url(#radial-hud-shadow)">
          {#each activeFrame.slots as slot, i (slot.id || i)}
            {@const isHovered = activeFrame.open && activeFrame.hoveredSlot === i}
            {@const isConfirmed = activeFrame.confirmedSlot === i}
            {@const isMuted = !slot.available && slot.kind !== "empty"}
            {@const pop = isHovered || isConfirmed ? sectorBisectorOffset(i, slotCount, RADIAL_POP_PX) : { x: 0, y: 0 }}
            {@const path = radialSlotPath(STAGE_HALF, STAGE_HALF, i, slotCount, RADIAL_INNER_R, RADIAL_OUTER_R)}
            {@const anchor = sectorContentAnchor(STAGE_HALF, STAGE_HALF, i, slotCount)}
            {@const Icon = radialIconComponent(slot.icon)}
            {@const shortText = slot.kind === "empty" ? m.radial_empty_slot() : (slot.label || slot.subtitle)}

            <g
              class="radial-sector"
              class:is-hovered={isHovered}
              class:is-confirmed={isConfirmed}
              class:is-dimmed={hasActiveSector && !isHovered && !isConfirmed}
              class:is-muted={isMuted}
              data-testid={`radial-sector-${i}`}
              data-active={isHovered ? "true" : "false"}
              data-confirmed={isConfirmed ? "true" : "false"}
              data-kind={slot.kind}
              data-available={slot.available ? "true" : "false"}
              style:transform={`translate3d(${pop.x.toFixed(2)}px, ${pop.y.toFixed(2)}px, 0)`}
            >
              <!-- 外层 1px 深色描边 + 暗色半透明磨砂底 -->
              <path
                d={path}
                class="sector-plate"
                stroke="rgba(0, 0, 0, 0.78)"
                stroke-width="1.5"
              />
              <!-- 内层 1px 亮色高光描边（悬停/确认转为主题强调色） -->
              <path
                d={path}
                class="sector-rim"
                fill="none"
                stroke={isHovered || isConfirmed ? "var(--primary, #60a5fa)" : "rgba(255, 255, 255, 0.16)"}
                stroke-width={isHovered || isConfirmed ? "2" : "1"}
              />

              {#if slot.kind !== "empty"}
                <g transform={`translate(${anchor.x.toFixed(2)}, ${anchor.y.toFixed(2)})`}>
                  <svg x="-10" y="-20" width="20" height="20" class="sector-icon">
                    <Icon size={20} strokeWidth={2} />
                  </svg>
                  <text
                    x="0"
                    y="14"
                    text-anchor="middle"
                    class="sector-label"
                  >
                    {shortText.length > 6 ? `${shortText.slice(0, 5)}…` : shortText}
                  </text>
                  {#if slot.kind === "submenu"}
                    <g data-testid="radial-submenu-badge" transform="translate(0, 24)">
                      <circle cx="0" cy="0" r="2.5" class="submenu-dot" />
                      <svg x="4" y="-5" width="10" height="10" class="submenu-chevron">
                        <ChevronRight size={10} strokeWidth={2.5} />
                      </svg>
                    </g>
                  {/if}
                </g>
              {:else}
                <circle
                  cx={anchor.x}
                  cy={anchor.y}
                  r="3"
                  fill="rgba(255, 255, 255, 0.18)"
                />
              {/if}
            </g>
          {/each}
        </g>

        <!-- 中心取消环与 60fps 方向指示弧 -->
        <g transform={`translate(${STAGE_HALF}, ${STAGE_HALF})`}>
          <circle
            cx="0"
            cy="0"
            r={deadzoneR}
            fill="rgba(14, 17, 25, 0.9)"
            stroke="rgba(255, 255, 255, 0.18)"
            stroke-width="1.25"
          />
          <circle
            cx="0"
            cy="0"
            r={deadzoneR + 1}
            fill="none"
            stroke="rgba(0, 0, 0, 0.72)"
            stroke-width="1"
          />
          <g
            class="radial-indicator"
            data-testid="radial-indicator"
            style:transform={`rotate(${activeFrame.cursorAngleDeg.toFixed(2)}deg)`}
            style:opacity={activeFrame.cursorDistancePx >= 6 ? 1 : 0.45}
          >
            <path
              d={directionalArcPath(0, 0, deadzoneR + 3, 46)}
              fill="none"
              stroke="var(--primary, #60a5fa)"
              stroke-width="3"
              stroke-linecap="round"
            />
          </g>
        </g>
      </svg>

      <!-- 中心动态信息区 -->
      <div
        class="radial-center"
        data-testid="radial-center"
        style:width={`${deadzoneR * 2 - 8}px`}
        style:height={`${deadzoneR * 2 - 8}px`}
      >
        <span class="center-title">{centerPrimaryText}</span>
        {#if centerSecondaryText}
          <span class="center-sub">{centerSecondaryText}</span>
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .radial-stage {
    position: fixed;
    inset: 0;
    pointer-events: none;
    overflow: visible;
    user-select: none;
  }

  .radial-wheel {
    position: absolute;
    pointer-events: none;
  }

  .radial-svg {
    display: block;
    overflow: visible;
  }

  .radial-sector {
    opacity: 1;
    transition:
      transform 90ms cubic-bezier(0.22, 1, 0.36, 1),
      opacity 90ms ease;
    will-change: transform, opacity;
  }

  .radial-sector.is-dimmed {
    opacity: 0.68;
  }

  .radial-sector.is-muted .sector-icon,
  .radial-sector.is-muted .sector-label {
    opacity: 0.48;
  }

  .sector-plate {
    fill: rgba(14, 17, 25, 0.86);
  }

  .radial-sector.is-hovered .sector-plate {
    fill: rgba(24, 34, 54, 0.94);
  }

  .radial-sector.is-confirmed {
    animation: radial-confirm-pulse 120ms ease-out forwards;
  }

  .radial-sector.is-confirmed .sector-plate {
    fill: rgba(34, 58, 92, 0.96);
  }

  .sector-icon {
    color: #f3f6ff;
    overflow: visible;
  }

  .radial-sector.is-hovered .sector-icon,
  .radial-sector.is-confirmed .sector-icon {
    color: var(--primary, #60a5fa);
  }

  .sector-label {
    fill: #f3f6ff;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.01em;
    paint-order: stroke;
    stroke: rgba(0, 0, 0, 0.82);
    stroke-width: 2.5px;
    stroke-linejoin: round;
  }

  .submenu-dot {
    fill: var(--primary, #60a5fa);
  }

  .submenu-chevron {
    color: var(--primary, #60a5fa);
    overflow: visible;
  }

  .radial-indicator {
    transform-origin: 0 0;
    transition: opacity 90ms ease;
    will-change: transform, opacity;
  }

  .radial-center {
    position: absolute;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 2px;
    padding: 4px;
    text-align: center;
    pointer-events: none;
  }

  .center-title {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 11px;
    font-weight: 700;
    line-height: 1.2;
    color: #f8fafc;
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.9);
  }

  .center-sub {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 9px;
    line-height: 1.15;
    color: rgba(226, 232, 240, 0.78);
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.9);
  }

  @keyframes radial-confirm-pulse {
    0% {
      opacity: 1;
    }
    55% {
      opacity: 0.95;
    }
    100% {
      opacity: 0.25;
    }
  }
</style>
