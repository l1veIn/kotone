<script lang="ts">
  // 「自动化」页：顶部分段导航栏（概览 / 触发规则 / 最近活动），风格与 AdvancedPage 一致。
  import { companionName } from "$lib/stores/companion";
  import { onMount } from "svelte";
  import {
    clearHistoryRuns, getHistoryClearedBefore, listRuns, listSaved, stopRuns, subscribeAutomations,
    type Automation, type AutomationRun, type AutomationTemplate, type RunsSnapshot,
  } from "../../../lib/automation";
  import { eventCatalog } from "$lib/automationTriggers";
  import { pluginsStore } from "$lib/plugins";
  import type { AutomationTab } from "$lib/stores/navigation";
  import { isTauri, knownGames } from "../../../lib/ipc";
  import { errText, settingsStore, toast } from "../../../lib/stores/ui";
  import AutomationOverview, { type GuideKind } from "./automation/AutomationOverview.svelte";
  import AutomationList, { type RuleFilter } from "./automation/AutomationList.svelte";
  import AutomationEditor from "./automation/AutomationEditor.svelte";
  import RunList from "./automation/RunList.svelte";
  import { Activity, Clock, RefreshCw, Square, Trash2 } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import SettingsPage from "$lib/components/settings/SettingsPage.svelte";
  import { m } from "$lib/paraglide/messages.js";

  type ActivityFilter = "all" | "running" | "success" | "failed";
  type EditorState =
    | { mode: "new"; presetTrigger: GuideKind | null; returnTab: AutomationTab }
    | { mode: "edit" | "copy"; automation: Automation; returnTab: AutomationTab };

  let {
    open = null,
    onOpenHotkeys,
    onOpenHotkeyBindings,
  }: {
    open?: { tab?: AutomationTab; anchor?: string; n: number } | null;
    onOpenHotkeys: () => void;
    onOpenHotkeyBindings?: () => void;
  } = $props();

  let snapshot = $state<RunsSnapshot | null>(null);
  let automations = $state<Automation[]>([]);
  let templates = $state<AutomationTemplate[]>([]);
  let loadError = $state("");
  let now = $state(Date.now());
  let busyId = $state("");
  let clearing = $state(false);
  let clearedBeforeMs = $state(getHistoryClearedBefore());
  let disposed = false;
  let version = 0;

  let activeTab = $state<AutomationTab>("overview");
  let historyCount = $state(10);
  let expanded = $state("");
  let ruleFilter = $state<RuleFilter>("all");
  let ruleQuery = $state("");
  let activityFilter = $state<ActivityFilter>("all");
  let editing = $state<EditorState | null>(null);
  let focusRequest = $state<{ target: string; n: number } | null>(null);
  let focusSeq = 0;
  let profileNames = $state<Record<string, string>>({});

  const catalog = $derived(eventCatalog($pluginsStore, $settingsStore));

  // 规则 id → 绑定的热键列表（来自热键表）
  const hotkeyBindings = $derived.by(() => {
    const map = new Map<string, string[]>();
    for (const b of $settingsStore?.hotkeys?.bindings ?? []) {
      const id = b.automation;
      if (!id || !b.key) continue;
      map.set(id, [...(map.get(id) ?? []), b.key]);
    }
    return map;
  });

  // 深度链接或外部跳转进入时同步目标子视图与聚焦项
  $effect(() => {
    const req = open;
    if (!req) return;
    editing = null;
    if (req.anchor) {
      activeTab = "rules";
      ruleFilter = "all";
      ruleQuery = "";
      if (!req.anchor.startsWith("plugin:")) expanded = req.anchor;
      focusRequest = { target: req.anchor, n: ++focusSeq };
    } else if (req.tab) {
      activeTab = req.tab;
    }
  });

  const allRuns = $derived.by(() => {
    const raw = snapshot?.runs ?? [];
    if (!clearedBeforeMs) return raw;
    return raw.filter((r) => r.status === "pending" || r.status === "running" || (r.finishedAtMs ?? r.dueAtMs) > clearedBeforeMs);
  });

  const openRuns = $derived(
    allRuns.filter((r) => r.status === "pending" || r.status === "running").sort((a, b) => a.dueAtMs - b.dueAtMs),
  );
  const active = $derived(openRuns.filter((r) => r.status === "running"));
  const pending = $derived(openRuns.filter((r) => r.status === "pending"));
  const history = $derived(
    allRuns
      .filter((r) => r.status !== "pending" && r.status !== "running")
      .sort((a, b) => (b.finishedAtMs ?? b.dueAtMs) - (a.finishedAtMs ?? a.dueAtMs)),
  );
  const filteredHistory = $derived.by(() => {
    if (activityFilter === "success") return history.filter((r) => r.status === "finished");
    if (activityFilter === "failed") return history.filter((r) => r.status === "failed");
    return history;
  });
  const attentionCount = $derived(automations.filter((a) => a.needsConfirm || a.instance?.blocked === "needsPermission").length);
  // 停下（ADR 045 D6）停掉运行中的、取消等待中绑了游戏窗口的；只剩等待中的提醒时没什么可停
  const stoppable = $derived(openRuns.some((r) => r.status === "running" || !!r.action.target));
  const stopHotkey = $derived($settingsStore?.automationStopHotkey ?? "");

  const NAV_TABS: { id: AutomationTab; label: () => string }[] = [
    { id: "overview", label: m.auto_nav_overview },
    { id: "rules", label: m.auto_nav_rules },
    { id: "activity", label: m.auto_nav_activity },
  ];

  const ACTIVITY_FILTERS: { id: ActivityFilter; label: () => string }[] = [
    { id: "all", label: m.auto_activity_filter_all },
    { id: "running", label: m.auto_activity_filter_running },
    { id: "success", label: m.auto_activity_filter_success },
    { id: "failed", label: m.auto_activity_filter_failed },
  ];

  const activityCounts = $derived({
    all: allRuns.length,
    running: openRuns.length,
    success: history.filter((r) => r.status === "finished").length,
    failed: history.filter((r) => r.status === "failed").length,
  });

  function switchTab(next: AutomationTab) {
    editing = null;
    if (next !== activeTab) expanded = "";
    activeTab = next;
  }

  function showRule(id: string) {
    editing = null;
    ruleFilter = "all";
    ruleQuery = "";
    expanded = id;
    activeTab = "rules";
    focusRequest = { target: id, n: ++focusSeq };
  }

  function openConfirmRules() {
    editing = null;
    ruleFilter = "confirm";
    ruleQuery = "";
    activeTab = "rules";
  }

  function startNew(presetTrigger: GuideKind | null = null) {
    editing = { mode: "new", presetTrigger, returnTab: activeTab };
  }

  async function refresh() {
    const current = ++version;
    try {
      const [runs, saved] = await Promise.all([listRuns(), listSaved()]);
      if (disposed || current !== version) return;
      snapshot = runs;
      automations = saved.automations;
      templates = saved.templates ?? [];
      loadError = "";
    } catch (error) {
      if (!disposed && current === version) loadError = m.auto_page_load_failed({ error: errText(error) });
    }
  }

  onMount(() => {
    let unlisten: (() => void) | null = null;
    void subscribeAutomations(() => { void refresh(); })
      .then((fn) => { if (disposed) fn(); else unlisten = fn; })
      .catch((error) => { loadError = m.auto_page_subscribe_failed({ error: errText(error) }); });
    void knownGames().then((games) => { if (!disposed) profileNames = Object.fromEntries(games.map((g) => [g.id, g.name])); }).catch(() => {});
    void refresh();
    const timer = setInterval(() => { now = Date.now(); }, 1000);
    return () => { disposed = true; version++; clearInterval(timer); unlisten?.(); };
  });

  async function stop(run: AutomationRun) {
    busyId = run.id;
    try {
      const count = await stopRuns(run.id);
      if (!count) toast(false, m.auto_page_state_changed());
      await refresh();
    } catch (error) { toast(false, m.auto_page_action_failed({ error: errText(error) })); }
    finally { busyId = ""; }
  }

  async function stopAll() {
    try {
      const count = await stopRuns();
      toast(true, count ? m.auto_page_stopped_count({ count }) : m.auto_page_nothing_to_stop());
      await refresh();
    } catch (error) { toast(false, m.auto_page_stop_failed({ error: errText(error) })); }
  }

  async function clearHistory() {
    if (clearing || !history.length) return;
    clearing = true;
    try {
      const removed = await clearHistoryRuns(history.length);
      clearedBeforeMs = getHistoryClearedBefore();
      toast(true, m.auto_activity_cleared({ count: removed }));
      await refresh();
    } catch (error) {
      toast(false, m.auto_page_action_failed({ error: errText(error) }));
    } finally {
      clearing = false;
    }
  }
</script>

<SettingsPage
  title={m.auto_page_title()}
  description={m.auto_page_description({ companion: $companionName })}
  testid="automation-page"
>
  {#snippet actions()}
    <Button variant="ghost" size="sm" aria-label={m.auto_page_refresh()} title={m.auto_page_refresh()} onclick={refresh}>
      <RefreshCw class="size-3.5" />
    </Button>
  {/snippet}

  <!-- 顶部分段导航栏（与 AdvancedPage 风格一致） -->
  <div class="-mt-3 flex flex-wrap items-center gap-2">
    <nav class="flex w-fit max-w-full flex-wrap gap-0.5 rounded-xl bg-muted/70 p-1" aria-label={m.auto_nav_label()} data-testid="automation-nav">
      {#each NAV_TABS as tab (tab.id)}
        {@const activeNav = !editing && activeTab === tab.id}
        <button
          type="button"
          data-testid={`automation-nav-${tab.id}`}
          aria-current={activeNav ? "page" : undefined}
          class="inline-flex h-7 items-center gap-1.5 rounded-lg px-3 text-xs font-medium transition-colors {activeNav
            ? 'bg-background text-foreground shadow-sm'
            : 'text-muted-foreground hover:text-foreground'}"
          onclick={() => switchTab(tab.id)}
        >
          <span>{tab.label()}</span>
          {#if tab.id === "rules" && attentionCount > 0}
            <span class="size-1.5 rounded-full bg-warning" aria-hidden="true"></span>
          {:else if tab.id === "activity" && active.length > 0}
            <span class="rounded-full bg-primary/15 px-1.5 text-[10px] font-semibold tabular-nums text-primary">{active.length}</span>
          {/if}
        </button>
      {/each}
    </nav>
  </div>

  {#if loadError}<p role="alert" class="m-0 text-xs text-destructive">{loadError}</p>{/if}

  {#if !snapshot}
    <p class="text-sm text-muted-foreground">{m.auto_page_loading()}</p>
  {:else if editing}
    <AutomationEditor
      automation={editing.mode === "edit" ? editing.automation : null}
      copyOf={editing.mode === "copy" ? editing.automation : null}
      presetTrigger={editing.mode === "new" ? editing.presetTrigger : null}
      {templates}
      onOpenHotkeyBindings={onOpenHotkeyBindings ?? null}
      onSaved={() => {
        const back = editing?.returnTab ?? "rules";
        editing = null;
        activeTab = back;
        void refresh();
      }}
      onCancel={() => {
        const back = editing?.returnTab ?? "overview";
        editing = null;
        activeTab = back;
      }}
    />
  {:else if activeTab === "overview"}
    <AutomationOverview
      {automations}
      runs={allRuns}
      {now}
      {busyId}
      {hotkeyBindings}
      {profileNames}
      {catalog}
      onNew={() => startNew(null)}
      onBrowseRules={() => switchTab("rules")}
      onOpenActivity={() => switchTab("activity")}
      onOpenConfirm={openConfirmRules}
      onShowRule={showRule}
      onStop={stop}
      onChanged={refresh}
      onGuidePick={(kind) => startNew(kind)}
    />
  {:else if activeTab === "rules"}
    <AutomationList
      bind:expanded
      bind:filter={ruleFilter}
      bind:query={ruleQuery}
      {focusRequest}
      {automations}
      runs={allRuns}
      {now}
      {busyId}
      {hotkeyBindings}
      onNew={() => startNew(null)}
      onEdit={(automation) => { editing = { mode: "edit", automation, returnTab: "rules" }; }}
      onCopy={(automation) => { editing = { mode: "copy", automation, returnTab: "rules" }; }}
      onStop={stop}
      onChanged={refresh}
    />
  {:else}
    <!-- 最近活动（独立子视图） -->
    <div class="space-y-4" data-testid="automation-activity-view">
      <div class="flex flex-wrap items-center justify-between gap-2" data-testid="automation-activity-toolbar">
        <div class="flex flex-wrap items-center gap-1" role="group" data-testid="automation-activity-filters">
          {#each ACTIVITY_FILTERS as f (f.id)}
            {@const selected = activityFilter === f.id}
            {@const count = activityCounts[f.id]}
            <button type="button"
              data-testid={`automation-activity-filter-${f.id}`}
              aria-pressed={selected}
              class="inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium transition-colors {selected
                ? 'border-primary/40 bg-primary/12 text-primary'
                : 'border-hairline bg-card/50 text-muted-foreground hover:bg-muted/60 hover:text-foreground'}"
              onclick={() => { activityFilter = f.id; }}>
              <span>{f.label()}</span>
              {#if count > 0}<span class="tabular-nums text-[10px] opacity-75">{count}</span>{/if}
            </button>
          {/each}
        </div>
        <Button variant="ghost" size="sm" class="h-7 gap-1.5 text-xs text-muted-foreground hover:text-destructive"
          disabled={clearing || !history.length} onclick={clearHistory} data-testid="automation-activity-clear">
          <Trash2 class="size-3.5" />{m.auto_activity_clear()}
        </Button>
      </div>

      {#if activityFilter === "all" || activityFilter === "running"}
        {#if active.length}
          <section class="overflow-hidden rounded-2xl border border-primary/25 bg-primary/5" data-testid="automation-active">
            <h2 class="m-0 flex items-center gap-2 border-b border-primary/15 px-4 py-3 text-xs font-semibold text-primary">
              <Activity class="size-4" />{m.auto_home_running()}
            </h2>
            <RunList runs={active} {now} mode="open" {busyId} onStop={stop} />
          </section>
        {/if}
        {#if pending.length}
          <section class="overflow-hidden rounded-2xl border border-hairline bg-card/70" data-testid="automation-pending">
            <h2 class="m-0 flex items-center gap-2 border-b border-hairline px-4 py-3 text-xs font-semibold text-foreground">
              <Clock class="size-4 text-warning" />{m.auto_home_pending()}
            </h2>
            <RunList runs={pending} {now} mode="open" {busyId} onStop={stop} />
          </section>
        {/if}
        {#if activityFilter === "running" && !active.length && !pending.length}
          <p class="rounded-2xl border border-hairline bg-card/60 px-4 py-8 text-center text-xs text-muted-foreground" data-testid="automation-activity-empty">
            {m.auto_activity_running_empty()}
          </p>
        {/if}
      {/if}

      {#if activityFilter !== "running"}
        <section data-testid="automation-history">
          <h2 class="m-0 mb-2 px-0.5 text-sm font-semibold text-foreground">{m.auto_page_history_title()}</h2>
          {#if filteredHistory.length}
            <div class="overflow-hidden rounded-2xl border border-hairline bg-card/70">
              <RunList runs={filteredHistory.slice(0, historyCount)} {now} mode="history" />
            </div>
            {#if filteredHistory.length > historyCount}
              <div class="mt-2">
                <Button variant="ghost" size="sm" onclick={() => { historyCount += 10; }}>{m.auto_home_older()}</Button>
              </div>
            {/if}
          {:else}
            <p class="m-0 rounded-2xl border border-hairline bg-card/60 px-4 py-8 text-center text-xs text-muted-foreground" data-testid="automation-activity-empty">
              {activityFilter === "all" ? m.auto_page_history_empty() : m.auto_activity_filtered_empty()}
            </p>
          {/if}
        </section>
      {/if}
    </div>
  {/if}

  <div class="flex flex-wrap items-center gap-2 border-t border-hairline pt-4 text-xs text-muted-foreground" data-testid="automation-status">
    <span class="mr-auto">
      {#if stopHotkey}{m.auto_page_stop_hotkey_before()} <span class="rounded bg-primary/12 px-1.5 py-0.5 font-mono text-primary">{stopHotkey}</span> {m.auto_page_stop_hotkey_after()}{:else}{m.auto_page_stop_hotkey_unset()}{/if}
      <button type="button" class="ml-1 text-primary hover:underline" onclick={onOpenHotkeys}>{m.auto_page_change_hotkey()}</button>
    </span>
    <Button variant="outline" size="sm" disabled={!stoppable}
      onclick={stopAll} data-testid="automation-stop-all"><Square class="size-3 fill-current" />{m.auto_page_stop_all()}</Button>
  </div>
  {#if !isTauri}<p class="text-xs text-muted-foreground" role="status">{m.auto_page_preview_notice()}</p>{/if}
</SettingsPage>
