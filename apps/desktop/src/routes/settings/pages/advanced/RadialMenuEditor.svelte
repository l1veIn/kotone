<script lang="ts">
  /**
   * 「设置 → 热键」下的快捷轮盘所见即所得编辑器（ADR 076）：
   * 开关、呼出热键、微音效与死区滑块、全局/按游戏方案切换、4/6/8 扇区调整、
   * 左侧可点击 SVG 轮盘（含 60fps「试手感」模式与 1 级子轮盘下钻）、右侧槽位动作面板。
   */
  import { onMount } from "svelte";
  import { ArrowLeft, ChevronRight, Layers, Play, Plus, RotateCcw, Save, Trash2 } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import SettingsRow from "$lib/components/settings/SettingsRow.svelte";
  import ToggleField from "$lib/components/settings/ToggleField.svelte";
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import HotkeyField from "../../../../lib/components/HotkeyField.svelte";
  import {
    knownGames,
    listRadialBindableTools,
    updateSettings,
    type KnownGame,
    type RadialAction,
    type RadialBindableTool,
    type RadialLeafAction,
    type RadialMenuConfig,
    type RadialSet,
    type RadialSlot,
    type RadialSlotCount,
    type RadialSubSlot,
  } from "../../../../lib/ipc";
  import { canBindManually, type Automation } from "../../../../lib/automation";
  import {
    cloneRadialData,
    createDefaultRadialConfig,
    createStarterRadialSet,
    directionalArcPath,
    emptyRadialSubSlot,
    playRadialConfirm,
    playRadialOpen,
    playRadialTick,
    RADIAL_ICON_OPTIONS,
    RADIAL_INNER_R,
    RADIAL_OUTER_R,
    RADIAL_POP_PX,
    radialHitTest,
    radialIconComponent,
    radialSlotPath,
    resizeRadialSet,
    resizeSubSlots,
    sectorBisectorOffset,
    sectorContentAnchor,
  } from "../../../../lib/radialMenu";
  import { companionName } from "../../../../lib/stores/companion";
  import { errText, settingsStore, toast } from "../../../../lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  const EDITOR_HALF = 166;
  const EDITOR_SIZE = EDITOR_HALF * 2;
  const SLOT_COUNTS: RadialSlotCount[] = [4, 6, 8];

  let { automations = [] }: { automations?: Automation[] } = $props();

  let draft = $state<RadialMenuConfig>(createDefaultRadialConfig());
  let dirty = $state(false);
  let saving = $state(false);

  /** `"__default__"` 表示全局轮盘，其余为 `gameSets` 里的游戏 ID。 */
  let activeSetKey = $state<string>("__default__");
  let newGameId = $state("");
  let selectedIdx = $state(0);
  /** 非 null 时表示正在编辑根轮盘第 `editingSubmenuIdx` 格的子轮盘。 */
  let editingSubmenuIdx = $state<number | null>(null);

  let bindableTools = $state<RadialBindableTool[]>([]);
  let gameList = $state<KnownGame[]>([]);

  /** 「试手感」交互预览态。 */
  let previewMode = $state(false);
  let previewAngleDeg = $state(0);
  let previewDistancePx = $state(0);
  let previewHoveredIdx = $state<number | null>(null);
  let previewConfirmedIdx = $state<number | null>(null);
  let previewFlashTimer: ReturnType<typeof setTimeout> | undefined;
  let wheelSvgEl = $state<SVGSVGElement | null>(null);

  // 未处于本地未保存编辑态时，跟随后端设置同步
  $effect(() => {
    const incoming = $settingsStore?.radialMenu;
    if (incoming && !dirty) {
      draft = cloneRadialData(incoming);
    }
  });

  onMount(() => {
    void listRadialBindableTools()
      .then((list) => { bindableTools = list; })
      .catch(() => {});
    void knownGames()
      .then((games) => { gameList = games.filter((g) => g.id !== "generic"); })
      .catch(() => {});
    return () => {
      if (previewFlashTimer !== undefined) clearTimeout(previewFlashTimer);
    };
  });

  const gameSetKeys = $derived(Object.keys(draft.gameSets));
  const activeGameName = $derived(
    activeSetKey === "__default__"
      ? ""
      : (gameList.find((g) => g.id === activeSetKey)?.name ?? activeSetKey),
  );
  const currentSet = $derived<RadialSet>(
    activeSetKey === "__default__"
      ? draft.defaultSet
      : (draft.gameSets[activeSetKey] ?? draft.defaultSet),
  );

  // 若当前选中的游戏覆盖被删除，回退到全局轮盘
  $effect(() => {
    if (activeSetKey !== "__default__" && !(activeSetKey in draft.gameSets)) {
      activeSetKey = "__default__";
      editingSubmenuIdx = null;
      selectedIdx = 0;
    }
  });

  const activeSubmenu = $derived.by(() => {
    if (editingSubmenuIdx === null) return null;
    const slot = currentSet.slots[editingSubmenuIdx];
    if (!slot || slot.action.type !== "submenu") return null;
    return slot.action;
  });

  $effect(() => {
    if (editingSubmenuIdx !== null && !activeSubmenu) {
      editingSubmenuIdx = null;
      selectedIdx = 0;
    }
  });

  type DisplaySlot = {
    id: string;
    label: string;
    icon: string;
    kind: RadialAction["type"];
    subtitle: string;
  };

  function actionSubtitle(action: RadialAction): string {
    switch (action.type) {
      case "empty":
        return "";
      case "ask":
        return action.text.trim();
      case "automation":
        return automations.find((a) => a.id === action.id)?.name ?? action.id;
      case "tool":
        return bindableTools.find((t) => t.name === action.name)?.title ?? action.name;
      case "submenu":
        return m.radial_submenu_hint({
          count: action.slots.filter((s) => s.action.type !== "empty").length,
        });
    }
  }

  const displayedSlots = $derived.by((): DisplaySlot[] => {
    if (activeSubmenu) {
      return Array.from({ length: activeSubmenu.slotCount }, (_, i) => {
        const sub = activeSubmenu.slots[i] ?? emptyRadialSubSlot(i);
        return {
          id: sub.id || `sub-${i + 1}`,
          label: sub.label.trim() || actionSubtitle(sub.action),
          icon: sub.icon,
          kind: sub.action.type,
          subtitle: actionSubtitle(sub.action),
        };
      });
    }
    return Array.from({ length: currentSet.slotCount }, (_, i) => {
      const slot = currentSet.slots[i];
      if (!slot) {
        return {
          id: `slot-${i + 1}`,
          label: "",
          icon: "",
          kind: "empty",
          subtitle: "",
        };
      }
      return {
        id: slot.id || `slot-${i + 1}`,
        label: slot.label.trim() || actionSubtitle(slot.action),
        icon: slot.icon,
        kind: slot.action.type,
        subtitle: actionSubtitle(slot.action),
      };
    });
  });

  const activeSlotCount = $derived<RadialSlotCount>(
    activeSubmenu ? activeSubmenu.slotCount : currentSet.slotCount,
  );

  const selectedRootSlot = $derived<RadialSlot | null>(
    editingSubmenuIdx === null ? (currentSet.slots[selectedIdx] ?? null) : null,
  );
  const selectedSubSlot = $derived<RadialSubSlot | null>(
    activeSubmenu ? (activeSubmenu.slots[selectedIdx] ?? null) : null,
  );
  const selectedSlot = $derived<RadialSlot | RadialSubSlot | null>(
    activeSubmenu ? selectedSubSlot : selectedRootSlot,
  );

  const selectedToolInfo = $derived.by(() => {
    const action = selectedSlot?.action;
    if (!action || action.type !== "tool") return null;
    return bindableTools.find((t) => t.name === action.name) ?? null;
  });

  const automationOptions = $derived(
    automations.filter(canBindManually).map((a) => ({ value: a.id, label: a.name })),
  );
  const selectedEventOnly = $derived.by(() => {
    const action = selectedSlot?.action;
    return action?.type === "automation" && automations.some((a) => a.id === action.id && !canBindManually(a));
  });
  const toolOptions = $derived(
    bindableTools.map((t) => ({
      value: t.name,
      label: t.title && t.title !== t.name ? `${t.title} (${t.name})` : t.name,
    })),
  );

  async function persistConfig(next: RadialMenuConfig, message = m.radial_saved_toast()) {
    if (saving) return;
    saving = true;
    try {
      const updated = await updateSettings({ radialMenu: cloneRadialData(next) });
      settingsStore.set(updated);
      if (updated.radialMenu) draft = cloneRadialData(updated.radialMenu);
      dirty = false;
      toast(true, message);
    } catch (error) {
      toast(false, errText(error));
    } finally {
      saving = false;
    }
  }

  function mutateCurrentSet(transform: (set: RadialSet) => RadialSet) {
    if (activeSetKey === "__default__") {
      draft = { ...draft, defaultSet: transform(draft.defaultSet) };
    } else if (draft.gameSets[activeSetKey]) {
      draft = {
        ...draft,
        gameSets: {
          ...draft.gameSets,
          [activeSetKey]: transform(draft.gameSets[activeSetKey]),
        },
      };
    }
  }

  function mutateSelectedSlot(updater: (slot: RadialSlot) => RadialSlot) {
    mutateCurrentSet((set) => {
      const normalized = resizeRadialSet(set, set.slotCount);
      normalized.slots[selectedIdx] = updater(cloneRadialData(normalized.slots[selectedIdx]));
      return normalized;
    });
    dirty = true;
  }

  function mutateSelectedSubSlot(updater: (sub: RadialSubSlot) => RadialSubSlot) {
    if (editingSubmenuIdx === null) return;
    const parentIdx = editingSubmenuIdx;
    mutateCurrentSet((set) => {
      const normalized = resizeRadialSet(set, set.slotCount);
      const parent = cloneRadialData(normalized.slots[parentIdx]);
      if (parent.action.type !== "submenu") return normalized;
      const subSlots = resizeSubSlots(parent.action.slots, parent.action.slotCount);
      subSlots[selectedIdx] = updater(cloneRadialData(subSlots[selectedIdx]));
      parent.action = { ...parent.action, slots: subSlots };
      normalized.slots[parentIdx] = parent;
      return normalized;
    });
    dirty = true;
  }

  function updateSlotField(patch: { label?: string; icon?: string }) {
    if (activeSubmenu) {
      mutateSelectedSubSlot((sub) => ({ ...sub, ...patch }));
    } else {
      mutateSelectedSlot((slot) => ({ ...slot, ...patch }));
    }
  }

  function setActionKind(kind: RadialAction["type"]) {
    if (activeSubmenu) {
      const leafKind = kind === "submenu" ? "empty" : kind;
      mutateSelectedSubSlot((sub) => {
        if (sub.action.type === leafKind) return sub;
        const nextAction: RadialLeafAction =
          leafKind === "ask"
            ? { type: "ask", text: "" }
            : leafKind === "automation"
              ? { type: "automation", id: automationOptions[0]?.value ?? "", args: {} }
              : leafKind === "tool"
                ? { type: "tool", name: bindableTools[0]?.name ?? "", args: {} }
                : { type: "empty" };
        return { ...sub, action: nextAction };
      });
      return;
    }

    mutateSelectedSlot((slot) => {
      if (slot.action.type === kind) return slot;
      const nextAction: RadialAction =
        kind === "ask"
          ? { type: "ask", text: "" }
          : kind === "automation"
            ? { type: "automation", id: automationOptions[0]?.value ?? "", args: {} }
            : kind === "tool"
              ? { type: "tool", name: bindableTools[0]?.name ?? "", args: {} }
              : kind === "submenu"
                ? {
                    type: "submenu",
                    title: slot.label.trim() || m.radial_kind_submenu(),
                    slotCount: 4,
                    slots: Array.from({ length: 4 }, (_, i) => emptyRadialSubSlot(i)),
                  }
                : { type: "empty" };
      return { ...slot, action: nextAction };
    });
  }

  function changeSlotCount(count: RadialSlotCount) {
    if (activeSubmenu && editingSubmenuIdx !== null) {
      const parentIdx = editingSubmenuIdx;
      mutateCurrentSet((set) => {
        const normalized = resizeRadialSet(set, set.slotCount);
        const parent = cloneRadialData(normalized.slots[parentIdx]);
        if (parent.action.type !== "submenu") return normalized;
        parent.action = {
          ...parent.action,
          slotCount: count,
          slots: resizeSubSlots(parent.action.slots, count),
        };
        normalized.slots[parentIdx] = parent;
        return normalized;
      });
      if (selectedIdx >= count) selectedIdx = 0;
      dirty = true;
      return;
    }

    mutateCurrentSet((set) => resizeRadialSet(set, count));
    if (selectedIdx >= count) selectedIdx = 0;
    dirty = true;
  }

  function applyStarterPreset() {
    editingSubmenuIdx = null;
    selectedIdx = 0;
    mutateCurrentSet((set) => createStarterRadialSet(set.slotCount, set.name));
    void persistConfig(draft, m.radial_preset_applied());
  }

  function addGameOverride() {
    const gid = newGameId.trim();
    if (!gid) return;
    if (gid in draft.gameSets) {
      activeSetKey = gid;
      newGameId = "";
      editingSubmenuIdx = null;
      selectedIdx = 0;
      return;
    }
    const seeded = resizeRadialSet(
      { ...cloneRadialData(draft.defaultSet), name: gid },
      draft.defaultSet.slotCount,
    );
    draft = {
      ...draft,
      gameSets: {
        ...draft.gameSets,
        [gid]: seeded,
      },
    };
    activeSetKey = gid;
    newGameId = "";
    editingSubmenuIdx = null;
    selectedIdx = 0;
    void persistConfig(draft);
  }

  function removeGameOverride() {
    if (activeSetKey === "__default__") return;
    const nextSets = { ...draft.gameSets };
    delete nextSets[activeSetKey];
    draft = { ...draft, gameSets: nextSets };
    activeSetKey = "__default__";
    editingSubmenuIdx = null;
    selectedIdx = 0;
    void persistConfig(draft);
  }

  function enterSubmenuEditor() {
    if (!selectedRootSlot || selectedRootSlot.action.type !== "submenu") return;
    editingSubmenuIdx = selectedIdx;
    selectedIdx = 0;
  }

  function backToRootEditor() {
    if (editingSubmenuIdx !== null) selectedIdx = editingSubmenuIdx;
    editingSubmenuIdx = null;
  }

  function togglePreview() {
    previewMode = !previewMode;
    previewHoveredIdx = null;
    previewConfirmedIdx = null;
    previewDistancePx = 0;
    if (previewMode && draft.soundEnabled) {
      playRadialOpen(draft.soundVolume);
    }
  }

  function handleWheelPointerMove(event: PointerEvent) {
    if (!previewMode || !wheelSvgEl) return;
    const rect = wheelSvgEl.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const scaleX = EDITOR_SIZE / rect.width;
    const scaleY = EDITOR_SIZE / rect.height;
    const dx = (event.clientX - rect.left) * scaleX - EDITOR_HALF;
    const dy = (event.clientY - rect.top) * scaleY - EDITOR_HALF;
    const hit = radialHitTest(dx, dy, activeSlotCount, draft.deadzonePx);
    previewAngleDeg = hit.angleDeg;
    previewDistancePx = hit.distancePx;
    if (hit.hovered !== previewHoveredIdx) {
      previewHoveredIdx = hit.hovered;
      if (hit.hovered !== null && draft.soundEnabled) {
        playRadialTick(draft.soundVolume);
      }
    }
  }

  function handleWheelPointerLeave() {
    if (!previewMode) return;
    previewHoveredIdx = null;
    previewDistancePx = 0;
  }

  function handleWheelClick() {
    if (!previewMode || previewHoveredIdx === null) return;
    previewConfirmedIdx = previewHoveredIdx;
    if (draft.soundEnabled) playRadialConfirm(draft.soundVolume);
    if (previewFlashTimer !== undefined) clearTimeout(previewFlashTimer);
    previewFlashTimer = setTimeout(() => {
      previewConfirmedIdx = null;
      previewFlashTimer = undefined;
    }, 140);
  }

  const previewCenterText = $derived.by(() => {
    if (previewMode) {
      const idx = previewConfirmedIdx ?? previewHoveredIdx;
      if (idx === null) return m.radial_release_cancel();
      const slot = displayedSlots[idx];
      return slot?.label || slot?.subtitle || m.radial_empty_slot();
    }
    const sel = displayedSlots[selectedIdx];
    return sel?.label || sel?.subtitle || m.radial_slot_heading({ index: selectedIdx + 1 });
  });

  const previewCenterSub = $derived.by(() => {
    if (previewMode) {
      const idx = previewConfirmedIdx ?? previewHoveredIdx;
      if (idx === null) return activeSubmenu?.title || currentSet.name;
      const slot = displayedSlots[idx];
      if (!slot || slot.kind === "empty") return "";
      return slot.subtitle !== slot.label ? slot.subtitle : "";
    }
    return activeSubmenu ? activeSubmenu.title : currentSet.name;
  });

  const availableActionKinds = $derived(
    editingSubmenuIdx === null
      ? (["empty", "ask", "automation", "tool", "submenu"] as const)
      : (["empty", "ask", "automation", "tool"] as const),
  );

  function kindLabel(kind: RadialAction["type"]): string {
    switch (kind) {
      case "empty":
        return m.radial_kind_empty();
      case "ask":
        return m.radial_kind_ask({ name: $companionName });
      case "automation":
        return m.radial_kind_automation();
      case "tool":
        return m.radial_kind_tool();
      case "submenu":
        return m.radial_kind_submenu();
    }
  }
</script>

<SettingsSection
  title={m.radial_section_title()}
  description={m.radial_section_desc()}
  testid="radial-menu-editor"
>
  <ToggleField
    label={m.radial_enabled_label()}
    desc={m.radial_enabled_desc()}
    checked={draft.enabled}
    testid="radial-enabled"
    onchange={(enabled) => {
      draft = { ...draft, enabled };
      void persistConfig(draft);
    }}
  />

  <SettingsRow label={m.radial_hotkey_label()} description={m.radial_hotkey_desc()} stacked>
    {#snippet control()}
      <HotkeyField
        id="kotone.radial"
        statusId="radial-menu"
        title={m.radial_hotkey_label()}
        value={draft.hotkey}
        compact
        onSave={async (key) => {
          draft = { ...draft, hotkey: key };
          const updated = await updateSettings({ radialMenu: { hotkey: key } });
          settingsStore.set(updated);
          if (updated.radialMenu) draft = cloneRadialData(updated.radialMenu);
        }}
      />
    {/snippet}
  </SettingsRow>

  <ToggleField
    label={m.radial_sound_label()}
    desc={m.radial_sound_desc()}
    checked={draft.soundEnabled}
    testid="radial-sound-enabled"
    onchange={(soundEnabled) => {
      draft = { ...draft, soundEnabled };
      void persistConfig(draft);
    }}
  />

  <SettingsRow label={m.radial_sound_volume_label()} hint={`${draft.soundVolume}%`}>
    {#snippet control()}
      <div class="flex items-center gap-3">
        <input
          type="range"
          min="0"
          max="100"
          step="1"
          data-testid="radial-sound-volume"
          aria-label={m.radial_sound_volume_label()}
          disabled={!draft.soundEnabled}
          value={draft.soundVolume}
          oninput={(e) => {
            draft = { ...draft, soundVolume: Number((e.currentTarget as HTMLInputElement).value) };
          }}
          onchange={() => void persistConfig(draft)}
          class="h-1.5 w-44 accent-primary disabled:opacity-40"
        />
      </div>
    {/snippet}
  </SettingsRow>

  <SettingsRow label={m.radial_deadzone_label()} hint={m.radial_deadzone_hint({ px: draft.deadzonePx })}>
    {#snippet control()}
      <div class="flex items-center gap-3">
        <input
          type="range"
          min="20"
          max="80"
          step="1"
          data-testid="radial-deadzone-px"
          aria-label={m.radial_deadzone_label()}
          value={draft.deadzonePx}
          oninput={(e) => {
            draft = { ...draft, deadzonePx: Number((e.currentTarget as HTMLInputElement).value) };
          }}
          onchange={() => void persistConfig(draft)}
          class="h-1.5 w-44 accent-primary"
        />
      </div>
    {/snippet}
  </SettingsRow>

  <!-- 方案切换（全局默认 / 按游戏覆盖） -->
  <div class="space-y-3 py-3.5" data-testid="radial-sets-bar">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <span class="text-[13px] font-medium text-foreground">{m.radial_set_label()}</span>
      <div class="flex flex-wrap items-center gap-1.5">
        <button
          type="button"
          data-testid="radial-set-default"
          class="h-7 rounded-lg border px-2.5 text-xs font-medium transition-colors {activeSetKey === '__default__' ? 'border-primary/60 bg-primary/15 text-primary' : 'border-hairline bg-background/60 text-foreground hover:bg-muted'}"
          onclick={() => {
            activeSetKey = "__default__";
            editingSubmenuIdx = null;
            selectedIdx = 0;
          }}
        >
          {m.radial_set_default()}
        </button>
        {#each gameSetKeys as gid (gid)}
          <button
            type="button"
            data-testid={`radial-set-game-${gid}`}
            class="h-7 rounded-lg border px-2.5 text-xs font-medium transition-colors {activeSetKey === gid ? 'border-primary/60 bg-primary/15 text-primary' : 'border-hairline bg-background/60 text-foreground hover:bg-muted'}"
            onclick={() => {
              activeSetKey = gid;
              editingSubmenuIdx = null;
              selectedIdx = 0;
            }}
          >
            {m.radial_set_game({ id: gid })}
          </button>
        {/each}
      </div>
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <Input
        class="h-8 w-52 text-xs"
        list="radial-known-games"
        bind:value={newGameId}
        placeholder={m.radial_set_add_game_placeholder()}
        aria-label={m.radial_set_add_game()}
        data-testid="radial-add-game-input"
      />
      <datalist id="radial-known-games">
        {#each gameList as g (g.id)}
          <option value={g.id}>{g.name}</option>
        {/each}
      </datalist>
      <Button
        size="sm"
        variant="outline"
        disabled={!newGameId.trim() || saving}
        data-testid="radial-add-game-btn"
        onclick={addGameOverride}
      >
        <Plus class="size-3.5" />{m.radial_set_add_confirm()}
      </Button>
      {#if activeSetKey !== "__default__"}
        <Button
          size="sm"
          variant="ghost"
          class="text-destructive hover:bg-destructive/10 hover:text-destructive"
          disabled={saving}
          data-testid="radial-remove-game-btn"
          onclick={removeGameOverride}
        >
          <Trash2 class="size-3.5" />{m.radial_set_remove_game()}
        </Button>
      {/if}
    </div>
    {#if activeSetKey !== "__default__"}
      <p
        class="m-0 rounded-xl border border-warning/35 bg-warning/10 px-3 py-2 text-xs leading-relaxed text-foreground/90"
        data-testid="radial-game-scope-hint"
      >
        {m.radial_game_scope_hint({ game: activeGameName })}
      </p>
    {/if}
  </div>

  <!-- 所见即所得轮盘编辑器主体 -->
  <div class="space-y-4 py-4">
    <!-- 工具栏：格数切换 / 预设 / 试手感 / 保存 -->
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex flex-wrap items-center gap-2">
        <span class="text-xs text-muted-foreground">
          {editingSubmenuIdx === null ? m.radial_slot_count_label() : m.radial_submenu_count_label()}
        </span>
        <div class="inline-flex rounded-lg border border-hairline bg-background/60 p-0.5">
          {#each SLOT_COUNTS as count (count)}
            <button
              type="button"
              data-testid={`radial-count-${count}`}
              class="h-7 rounded-md px-2.5 text-xs font-medium transition-colors {activeSlotCount === count ? 'bg-primary/20 text-primary' : 'text-muted-foreground hover:text-foreground'}"
              onclick={() => changeSlotCount(count)}
            >
              {m.radial_slot_count_option({ count })}
            </button>
          {/each}
        </div>
        <Button
          size="sm"
          variant="outline"
          disabled={saving}
          data-testid="radial-preset-btn"
          onclick={applyStarterPreset}
        >
          <RotateCcw class="size-3.5" />{m.radial_preset_apply()}
        </Button>
      </div>

      <div class="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          variant={previewMode ? "default" : "outline"}
          data-testid="radial-preview-toggle"
          onclick={togglePreview}
        >
          <Play class="size-3.5" />
          {previewMode ? m.radial_preview_active() : m.radial_preview_toggle()}
        </Button>
        <Button
          size="sm"
          disabled={saving || !dirty}
          data-testid="radial-save"
          onclick={() =>
            void persistConfig(
              draft,
              activeSetKey === "__default__"
                ? m.radial_saved_toast()
                : m.radial_saved_game_toast({ game: activeGameName }),
            )}
        >
          <Save class="size-3.5" />{m.radial_save_button()}
        </Button>
      </div>
    </div>

    {#if activeSubmenu}
      <div class="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-primary/30 bg-primary/10 px-3 py-2" data-testid="radial-submenu-banner">
        <span class="flex items-center gap-1.5 text-xs font-medium text-primary">
          <Layers class="size-3.5" />
          {m.radial_submenu_editing({ title: activeSubmenu.title || m.radial_kind_submenu() })}
        </span>
        <Button size="sm" variant="ghost" data-testid="radial-back-root" onclick={backToRootEditor}>
          <ArrowLeft class="size-3.5" />{m.radial_submenu_back()}
        </Button>
      </div>
    {/if}

    <!-- 左右分栏：左 SVG 轮盘，右槽位面板 -->
    <div class="grid gap-5 md:grid-cols-[340px_minmax(0,1fr)]">
      <!-- 左侧交互 SVG 轮盘 -->
      <div class="flex flex-col items-center justify-center rounded-2xl border border-hairline bg-background/50 p-3">
        <div class="relative" style:width={`${EDITOR_SIZE}px`} style:height={`${EDITOR_SIZE}px`}>
          <svg
            bind:this={wheelSvgEl}
            width={EDITOR_SIZE}
            height={EDITOR_SIZE}
            viewBox={`0 0 ${EDITOR_SIZE} ${EDITOR_SIZE}`}
            role="group"
            aria-label={m.radial_section_title()}
            class="select-none overflow-visible"
            data-testid="radial-editor-svg"
            onpointermove={handleWheelPointerMove}
            onpointerleave={handleWheelPointerLeave}
          >
            {#each displayedSlots as slot, i (slot.id || i)}
              {@const isActive = previewMode ? previewHoveredIdx === i : selectedIdx === i}
              {@const isConfirmed = previewMode && previewConfirmedIdx === i}
              {@const pop = isActive || isConfirmed ? sectorBisectorOffset(i, activeSlotCount, RADIAL_POP_PX) : { x: 0, y: 0 }}
              {@const path = radialSlotPath(EDITOR_HALF, EDITOR_HALF, i, activeSlotCount, RADIAL_INNER_R, RADIAL_OUTER_R)}
              {@const anchor = sectorContentAnchor(EDITOR_HALF, EDITOR_HALF, i, activeSlotCount)}
              {@const Icon = radialIconComponent(slot.icon)}
              {@const shortText = slot.kind === "empty" ? m.radial_empty_slot() : (slot.label || slot.subtitle)}

              <g
                role="button"
                tabindex="0"
                data-testid={`radial-editor-sector-${i}`}
                data-selected={selectedIdx === i ? "true" : "false"}
                data-preview-active={isActive ? "true" : "false"}
                class="cursor-pointer transition-transform duration-100"
                style:transform={`translate3d(${pop.x.toFixed(2)}px, ${pop.y.toFixed(2)}px, 0)`}
                onclick={(e) => {
                  e.stopPropagation();
                  if (previewMode) {
                    handleWheelClick();
                    return;
                  }
                  selectedIdx = i;
                }}
                onkeydown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    e.stopPropagation();
                    if (previewMode) {
                      handleWheelClick();
                      return;
                    }
                    selectedIdx = i;
                  }
                }}
              >
                <path
                  d={path}
                  fill={isConfirmed
                    ? "rgba(56, 189, 248, 0.35)"
                    : isActive
                      ? "rgba(30, 44, 72, 0.94)"
                      : "rgba(14, 17, 25, 0.84)"}
                  stroke={isActive ? "var(--primary, #60a5fa)" : "rgba(255, 255, 255, 0.16)"}
                  stroke-width={isActive ? "2" : "1"}
                />
                {#if slot.kind !== "empty"}
                  <g transform={`translate(${anchor.x.toFixed(2)}, ${anchor.y.toFixed(2)})`} class="pointer-events-none">
                    <svg x="-9" y="-19" width="18" height="18" class={isActive ? "text-primary" : "text-slate-100"}>
                      <Icon size={18} strokeWidth={2} />
                    </svg>
                    <text
                      x="0"
                      y="13"
                      text-anchor="middle"
                      fill="#f1f5f9"
                      font-size="11"
                      font-weight="600"
                    >
                      {shortText.length > 6 ? `${shortText.slice(0, 5)}…` : shortText}
                    </text>
                    {#if slot.kind === "submenu"}
                      <circle cx="0" cy="22" r="2.2" fill="var(--primary, #60a5fa)" />
                    {/if}
                  </g>
                {:else}
                  <text
                    x={anchor.x}
                    y={anchor.y + 4}
                    text-anchor="middle"
                    fill="rgba(226, 232, 240, 0.42)"
                    font-size="10"
                    class="pointer-events-none"
                  >
                    {i + 1}
                  </text>
                {/if}
              </g>
            {/each}

            <!-- 中心死区环 + 试手感方向指示弧 -->
            <g transform={`translate(${EDITOR_HALF}, ${EDITOR_HALF})`} class="pointer-events-none">
              <circle
                cx="0"
                cy="0"
                r={draft.deadzonePx}
                fill="rgba(14, 17, 25, 0.92)"
                stroke="rgba(255, 255, 255, 0.2)"
                stroke-width="1.2"
              />
              {#if previewMode}
                <g
                  style:transform={`rotate(${previewAngleDeg.toFixed(2)}deg)`}
                  style:opacity={previewDistancePx >= 6 ? 1 : 0.4}
                >
                  <path
                    d={directionalArcPath(0, 0, draft.deadzonePx + 3, 46)}
                    fill="none"
                    stroke="var(--primary, #60a5fa)"
                    stroke-width="3"
                    stroke-linecap="round"
                  />
                </g>
              {/if}
            </g>
          </svg>

          <!-- 中心文字 -->
          <div
            class="pointer-events-none absolute top-1/2 left-1/2 flex -translate-x-1/2 -translate-y-1/2 flex-col items-center justify-center px-1 text-center"
            style:width={`${draft.deadzonePx * 2 - 8}px`}
            data-testid="radial-editor-center"
          >
            <span class="max-w-full truncate text-[11px] font-semibold text-slate-100">{previewCenterText}</span>
            {#if previewCenterSub}
              <span class="max-w-full truncate text-[9px] text-slate-300/80">{previewCenterSub}</span>
            {/if}
          </div>
        </div>
      </div>

      <!-- 右侧扇区检查器 -->
      {#if selectedSlot}
        <div class="space-y-3 rounded-2xl border border-hairline bg-background/40 p-4" data-testid="radial-slot-inspector">
          <div class="flex items-center justify-between gap-2">
            <h3 class="m-0 text-sm font-semibold text-foreground">
              {m.radial_slot_heading({ index: selectedIdx + 1 })}
            </h3>
            {#if selectedRootSlot?.action.type === "submenu"}
              <Button
                size="sm"
                variant="outline"
                data-testid="radial-edit-submenu"
                onclick={enterSubmenuEditor}
              >
                {m.radial_submenu_edit_children()}<ChevronRight class="size-3.5" />
              </Button>
            {/if}
          </div>

          <!-- 动作类型 -->
          <div class="space-y-1.5">
            <span class="text-xs font-medium text-muted-foreground">{m.radial_slot_kind()}</span>
            <div class="flex flex-wrap gap-1.5" role="radiogroup" aria-label={m.radial_slot_kind()}>
              {#each availableActionKinds as kind (kind)}
                <button
                  type="button"
                  role="radio"
                  aria-checked={selectedSlot.action.type === kind}
                  data-testid={`radial-kind-${kind}`}
                  class="h-7 rounded-lg border px-2.5 text-xs font-medium transition-colors {selectedSlot.action.type === kind ? 'border-primary/60 bg-primary/15 text-primary' : 'border-hairline bg-background/60 text-foreground hover:bg-muted'}"
                  onclick={() => setActionKind(kind)}
                >
                  {kindLabel(kind)}
                </button>
              {/each}
            </div>
          </div>

          {#if selectedSlot.action.type !== "empty"}
            <!-- 短标签 -->
            <label class="block space-y-1">
              <span class="text-xs font-medium text-muted-foreground">{m.radial_slot_label()}</span>
              <Input
                class="h-8 text-[13px]"
                maxlength={24}
                placeholder={m.radial_slot_label_placeholder()}
                data-testid="radial-slot-label"
                value={selectedSlot.label}
                oninput={(e) => updateSlotField({ label: (e.currentTarget as HTMLInputElement).value })}
              />
            </label>

            <!-- 图标选择器 -->
            <div class="space-y-1.5">
              <span class="text-xs font-medium text-muted-foreground">{m.radial_slot_icon()}</span>
              <div class="grid grid-cols-8 gap-1.5">
                {#each RADIAL_ICON_OPTIONS as opt (opt.key)}
                  {@const OptIcon = opt.component}
                  <button
                    type="button"
                    data-testid={`radial-icon-${opt.key}`}
                    class="flex h-8 items-center justify-center rounded-lg border transition-colors {selectedSlot.icon === opt.key ? 'border-primary/70 bg-primary/15 text-primary' : 'border-hairline bg-background/60 text-muted-foreground hover:text-foreground'}"
                    onclick={() => updateSlotField({ icon: opt.key })}
                  >
                    <OptIcon size={15} />
                  </button>
                {/each}
              </div>
            </div>
          {/if}

          <!-- 动态目标区 -->
          {#if selectedSlot.action.type === "ask"}
            {@const askText = selectedSlot.action.text}
            <label class="block space-y-1">
              <span class="text-xs font-medium text-muted-foreground">
                {m.radial_ask_label({ name: $companionName })}
              </span>
              <Input
                class="h-8 text-[13px]"
                maxlength={200}
                placeholder={m.radial_ask_placeholder()}
                data-testid="radial-ask-text"
                value={askText}
                oninput={(e) => {
                  const text = (e.currentTarget as HTMLInputElement).value;
                  if (activeSubmenu) {
                    mutateSelectedSubSlot((sub) => ({ ...sub, action: { type: "ask", text } }));
                  } else {
                    mutateSelectedSlot((slot) => ({ ...slot, action: { type: "ask", text } }));
                  }
                }}
              />
            </label>
          {:else if selectedSlot.action.type === "automation"}
            {#if selectedEventOnly}
              <p class="m-0 text-xs text-destructive" role="alert">{m.hotkeys_event_only()}</p>
            {/if}
            {#if automationOptions.length}
              <div class="space-y-1">
                <span class="text-xs font-medium text-muted-foreground">{m.radial_automation_label()}</span>
                <SelectField
                  ariaLabel={m.radial_automation_label()}
                  testid="radial-automation-select"
                  value={selectedSlot.action.id}
                  options={automationOptions}
                  onchange={(id) => {
                    if (activeSubmenu) {
                      mutateSelectedSubSlot((sub) => ({ ...sub, action: { type: "automation", id, args: {} } }));
                    } else {
                      mutateSelectedSlot((slot) => ({ ...slot, action: { type: "automation", id, args: {} } }));
                    }
                  }}
                />
              </div>
            {:else}
              <p class="m-0 text-xs text-muted-foreground">{m.radial_automation_empty()}</p>
            {/if}
          {:else if selectedSlot.action.type === "tool"}
            {#if toolOptions.length}
              <div class="space-y-2">
                <span class="text-xs font-medium text-muted-foreground">{m.radial_tool_label()}</span>
                <SelectField
                  ariaLabel={m.radial_tool_label()}
                  testid="radial-tool-select"
                  value={selectedSlot.action.name}
                  options={toolOptions}
                  onchange={(name) => {
                    if (activeSubmenu) {
                      mutateSelectedSubSlot((sub) => ({ ...sub, action: { type: "tool", name, args: {} } }));
                    } else {
                      mutateSelectedSlot((slot) => ({ ...slot, action: { type: "tool", name, args: {} } }));
                    }
                  }}
                />
                {#if selectedToolInfo}
                  <div class="flex flex-wrap items-center gap-2 text-xs" data-testid="radial-tool-status">
                    <span
                      class="rounded-md border px-2 py-0.5 font-medium {selectedToolInfo.state === 'ready'
                        ? 'border-success/40 bg-success/10 text-success'
                        : 'border-warning/40 bg-warning/10 text-warning'}"
                    >
                      {selectedToolInfo.state === "ready"
                        ? m.radial_tool_badge_ready()
                        : selectedToolInfo.state === "off"
                          ? m.radial_tool_badge_off()
                          : selectedToolInfo.state === "blocked"
                            ? m.radial_tool_badge_blocked()
                            : m.radial_tool_badge_confirm()}
                    </span>
                    {#if selectedToolInfo.reason}
                      <span class="text-muted-foreground">{selectedToolInfo.reason}</span>
                    {/if}
                  </div>
                {/if}
              </div>
            {:else}
              <p class="m-0 text-xs text-muted-foreground">{m.radial_tool_empty()}</p>
            {/if}
          {:else if selectedRootSlot?.action.type === "submenu"}
            {@const subAction = selectedRootSlot.action}
            <div class="space-y-3">
              <label class="block space-y-1">
                <span class="text-xs font-medium text-muted-foreground">{m.radial_submenu_title_label()}</span>
                <Input
                  class="h-8 text-[13px]"
                  maxlength={24}
                  placeholder={m.radial_submenu_title_placeholder()}
                  data-testid="radial-submenu-title"
                  value={subAction.title}
                  oninput={(e) => {
                    const title = (e.currentTarget as HTMLInputElement).value;
                    mutateSelectedSlot((slot) =>
                      slot.action.type === "submenu"
                        ? { ...slot, action: { ...slot.action, title } }
                        : slot,
                    );
                  }}
                />
              </label>

              <div class="flex items-center justify-between gap-2">
                <span class="text-xs font-medium text-muted-foreground">{m.radial_submenu_count_label()}</span>
                <div class="inline-flex rounded-lg border border-hairline bg-background/60 p-0.5">
                  {#each SLOT_COUNTS as count (count)}
                    <button
                      type="button"
                      data-testid={`radial-submenu-count-${count}`}
                      class="h-7 rounded-md px-2.5 text-xs font-medium transition-colors {subAction.slotCount === count ? 'bg-primary/20 text-primary' : 'text-muted-foreground hover:text-foreground'}"
                      onclick={() => {
                        mutateSelectedSlot((slot) =>
                          slot.action.type === "submenu"
                            ? {
                                ...slot,
                                action: {
                                  ...slot.action,
                                  slotCount: count,
                                  slots: resizeSubSlots(slot.action.slots, count),
                                },
                              }
                            : slot,
                        );
                      }}
                    >
                      {m.radial_slot_count_option({ count })}
                    </button>
                  {/each}
                </div>
              </div>
            </div>
          {/if}
        </div>
      {/if}
    </div>
  </div>
</SettingsSection>
