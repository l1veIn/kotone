<script lang="ts">
  // 「自动化 → 触发规则」：分类筛选胶囊（全部 / 我创建的 / 插件自带 / 已启用 / 需确认）+ 关键词过滤 + 规则列表 + 插件自带自动化分组。
  import { companionName } from "$lib/stores/companion";
  import { ChevronRight, CircleAlert, Clock, Gamepad2, Gauge, Keyboard, LoaderCircle, MessageSquare, Play, Plus, Search, Square, X, Zap } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { Switch } from "$lib/components/ui/switch";
  import HelpTip from "$lib/components/settings/HelpTip.svelte";
  import {
    ASKS_PER_MATCH, confirmAutomation, deleteAutomation, describeSchedule, getAutomation, reminderOf,
    isStateTrigger, runAutomation, runTitle, unusableTools, type Automation, type AutomationRun,
  } from "../../../../lib/automation";
  import { agentSetAutomationHidden } from "../../../../lib/agent";
  import { describeTrigger, eventCatalog, triggerOff } from "../../../../lib/automationTriggers";
  import { hotkeyLabel } from "../../../../lib/hotkeyCombo";
  import { pluginName, pluginsStore } from "../../../../lib/plugins";
  import { pluginMessagesOf, thirdPartyText } from "$lib/pluginI18n";
  import { knownGames } from "../../../../lib/ipc";
  import { onMount, tick } from "svelte";
  import { errText, settingsStore, toast } from "../../../../lib/stores/ui";
  import ArgsForm from "./ArgsForm.svelte";
  import RunList from "./RunList.svelte";
  import ProgramTools from "./ProgramTools.svelte";
  import PluginAutomationItem from "$lib/components/plugins/PluginAutomationItem.svelte";
  import { m } from "$lib/paraglide/messages.js";
  import { listSeparator } from "$lib/locale";
  import { getLocale } from "$lib/paraglide/runtime.js";

  export type RuleFilter = "all" | "mine" | "plugin" | "enabled" | "confirm";

  let {
    expanded = $bindable(""),
    filter = $bindable<RuleFilter>("all"),
    query = $bindable(""),
    focusRequest = null,
    automations,
    runs,
    now,
    busyId,
    hotkeyBindings,
    onNew,
    onEdit,
    onCopy,
    onStop,
    onChanged,
  }: {
    expanded?: string;
    filter?: RuleFilter;
    query?: string;
    focusRequest?: { target: string; n: number } | null;
    automations: Automation[];
    runs: AutomationRun[];
    now: number;
    busyId: string;
    hotkeyBindings: Map<string, string[]>;
    onNew: () => void;
    onEdit: (automation: Automation) => void;
    onCopy: (automation: Automation) => void;
    onStop: (run: AutomationRun) => void;
    onChanged: () => void;
  } = $props();

  let runPanel = $state("");
  let runArgs = $state<Record<string, unknown>>({});
  let switchSeconds = $state(3);
  let starting = $state("");
  let confirmDelete = $state("");
  let offering = $state("");

  // 游戏配置 id → 名字（触发说明里用）
  let profileNames = $state<Record<string, string>>({});
  onMount(async () => {
    if (expanded) document.getElementById(`program-toggle-${expanded}`)?.focus();
    try { profileNames = Object.fromEntries((await knownGames()).map((p) => [p.id, p.name])); } catch { profileNames = {}; }
  });

  // 深度链接定位某条规则或插件分组
  $effect(() => {
    const req = focusRequest;
    if (!req) return;
    void tick().then(() => requestAnimationFrame(() => {
      if (req.target.startsWith("plugin:")) {
        const pluginId = req.target.slice("plugin:".length);
        document.querySelector(`[data-testid="automation-plugin-group"][data-plugin="${CSS.escape(pluginId)}"]`)?.scrollIntoView({ block: "start" });
        return;
      }
      const toggleEl = document.getElementById(`program-toggle-${req.target}`);
      if (toggleEl) {
        toggleEl.scrollIntoView({ block: "center" });
        toggleEl.focus();
        return;
      }
      document.querySelector(`[data-automation-id="${CSS.escape(req.target)}"]`)?.scrollIntoView({ block: "center" });
    }));
  });

  const gameName = (id: string) => profileNames[id] ?? id;
  const catalog = $derived(eventCatalog($pluginsStore, $settingsStore));

  function doesText(item: Automation): string {
    return [
      m.auto_list_detail_program(),
      item.usesWindow ? m.auto_list_detail_window() : m.auto_list_detail_no_window(),
      ...(item.asks ? [m.auto_list_detail_asks({ name: $companionName, max: ASKS_PER_MATCH })] : []),
    ].join(" · ");
  }

  const by: Record<Automation["createdBy"], string> = $derived({ user: m.auto_created_by_user(), companion: m.auto_created_by_companion(), agent: $companionName });
  const hiddenFromAgent = $derived(new Set($settingsStore?.agent?.hiddenAutomations ?? []));
  const open = (r: AutomationRun) => r.status === "pending" || r.status === "running";
  const automationOf = (r: AutomationRun) => r.action.automationId ?? null;

  function isRuleEnabled(a: Automation): boolean {
    if (a.instance) return a.instance.enabled && !a.instance.blocked;
    return Boolean(a.schedule?.enabled || a.on?.enabled || hotkeyBindings.has(a.id));
  }
  function isRuleConfirm(a: Automation): boolean {
    return a.needsConfirm || a.instance?.blocked === "needsPermission";
  }

  const normalizedQuery = $derived(query.trim().toLowerCase());
  function matchesQuery(a: Automation): boolean {
    if (!normalizedQuery) return true;
    const parts = [
      a.name,
      a.description,
      a.instance?.pluginName ?? "",
      a.instance?.plugin ?? "",
      a.on ? describeTrigger(a.on, catalog, gameName) : "",
      a.schedule ? describeSchedule(a.schedule.cron) : "",
      ...(hotkeyBindings.get(a.id) ?? []).map(hotkeyLabel),
    ];
    return parts.some((p) => p.toLowerCase().includes(normalizedQuery));
  }

  function matchesFilter(a: Automation): boolean {
    switch (filter) {
      case "mine": return !a.instance;
      case "plugin": return !!a.instance;
      case "enabled": return isRuleEnabled(a);
      case "confirm": return isRuleConfirm(a);
      default: return true;
    }
  }

  const filterCounts = $derived({
    all: automations.length,
    mine: automations.filter((a) => !a.instance).length,
    plugin: automations.filter((a) => !!a.instance).length,
    enabled: automations.filter(isRuleEnabled).length,
    confirm: automations.filter(isRuleConfirm).length,
  });

  const FILTER_TABS: { id: RuleFilter; label: () => string }[] = [
    { id: "all", label: m.auto_filter_all },
    { id: "mine", label: m.auto_filter_mine },
    { id: "plugin", label: m.auto_filter_plugin },
    { id: "enabled", label: m.auto_filter_enabled },
    { id: "confirm", label: m.auto_filter_confirm },
  ];

  const isFiltered = $derived(filter !== "all" || normalizedQuery.length > 0);
  const visibleAutomations = $derived(automations.filter((a) => matchesFilter(a) && matchesQuery(a)));

  /** 不属于已保存自动化的、还没结束的执行（仅在未筛选或“全部”时展示）。 */
  const loose = $derived(
    filter === "all" && !normalizedQuery
      ? runs.filter((r) => open(r) && !automations.some((a) => a.id === automationOf(r))).sort((a, b) => a.dueAtMs - b.dueAtMs)
      : [],
  );
  /** 玩家库里的普通自动化（插件带的在下面按插件分组）。 */
  const ordinary = $derived(visibleAutomations.filter((a) => !a.instance));
  const sorted = $derived([...ordinary].sort((a, b) => a.name.localeCompare(b.name, getLocale())));
  /** 插件带的自动化，按插件分组（插件名、版本）。 */
  const byPlugin = $derived.by(() => {
    const groups = new Map<string, Automation[]>();
    for (const item of visibleAutomations) {
      if (!item.instance) continue;
      groups.set(item.instance.plugin, [...(groups.get(item.instance.plugin) ?? []), item]);
    }
    return [...groups.entries()].map(([plugin, items]) => ({ plugin, items }));
  });
  const pluginLabel = (items: Automation[]) => {
    const view = items[0].instance!;
    const known = $pluginsStore.find((p) => p.manifest.id === view.plugin);
    return m.auto_plugin_group({ plugin: known ? pluginName(known.manifest) : view.pluginName, version: view.pluginVersion });
  };

  function activeRuns(item: Automation): AutomationRun[] {
    return runs.filter((r) => r.status === "running" && automationOf(r) === item.id);
  }
  function pendingRuns(item: Automation): AutomationRun[] {
    return runs.filter((r) => r.status === "pending" && automationOf(r) === item.id).sort((a, b) => a.dueAtMs - b.dueAtMs);
  }
  function recentRuns(item: Automation): AutomationRun[] {
    return runs.filter((r) => !open(r) && automationOf(r) === item.id).slice(0, 5);
  }
  function lastRun(item: Automation): AutomationRun | undefined {
    return runs.find((r) => !open(r) && automationOf(r) === item.id);
  }
  function clock(ms: number): string {
    const d = new Date(ms);
    const sameDay = d.toDateString() === new Date(now).toDateString();
    const hm = d.toLocaleTimeString(getLocale(), { hour: "2-digit", minute: "2-digit" });
    return sameDay ? hm : `${d.getMonth() + 1}/${d.getDate()} ${hm}`;
  }
  function left(ms: number): string {
    const s = Math.max(0, Math.ceil((ms - now) / 1000));
    return s >= 3600 ? `${m.auto_duration_hours({ hours: Math.floor(s / 3600) })} ${m.auto_duration_minutes({ minutes: Math.floor((s % 3600) / 60) })}`
      : s >= 60 ? `${m.auto_duration_minutes({ minutes: Math.floor(s / 60) })} ${m.auto_duration_seconds({ seconds: s % 60 })}`
      : m.auto_duration_seconds({ seconds: s });
  }
  function lastStatusText(run: AutomationRun): string {
    return run.status === "finished" ? m.auto_run_status_finished() : run.status === "failed" ? m.auto_run_status_failed()
      : run.status === "cancelled" ? m.auto_list_last_stopped() : m.auto_list_last_missed();
  }

  // 等你确认的：点开时读一份程序给你看（列表里不带源码），“允许”核对的就是这份；她改了（updatedAtMs 变了）就重读
  let seen = $state<Record<string, { source: string | null; at: number }>>({});
  let allowing = $state("");
  $effect(() => {
    const item = automations.find((a) => a.id === expanded);
    if (!item?.needsConfirm || seen[item.id]?.at === item.updatedAtMs) return;
    const { id, updatedAtMs: at } = item;
    seen[id] = { source: null, at };
    getAutomation(id)
      .then((full) => { if (seen[id]?.at === at) seen[id] = { source: full.action.source ?? "", at }; })
      .catch((error) => { toast(false, m.auto_list_read_failed({ error: errText(error) })); });
  });
  async function allow(item: Automation) {
    const source = seen[item.id]?.source;
    if (allowing || source == null) return;
    allowing = item.id;
    try {
      await confirmAutomation(item.id, source);
      toast(true, m.auto_tools_allowed({ name: item.name }));
      onChanged();
    } catch (error) {
      toast(false, m.auto_tools_allow_failed({ error: errText(error) }));
      delete seen[item.id];
      onChanged();
    } finally {
      allowing = "";
    }
  }

  function play(item: Automation) {
    if (item.needsConfirm) {
      expanded = item.id;
      return;
    }
    if (item.params.length) {
      runPanel = runPanel === item.id ? "" : item.id;
      runArgs = {};
      return;
    }
    void start(item);
  }
  async function start(item: Automation) {
    if (starting) return;
    starting = item.id;
    try {
      const result = await runAutomation(item.id, runArgs, switchSeconds);
      toast(true, result.status === "countdown" ? m.auto_list_run_countdown({ seconds: result.seconds })
        : result.status === "scheduled" ? m.auto_list_scheduled() : m.auto_list_started());
      runPanel = "";
      onChanged();
    } catch (error) {
      toast(false, m.auto_list_run_failed({ error: errText(error) }));
    } finally {
      starting = "";
    }
  }
  async function openEditor(item: Automation, mode: "edit" | "copy") {
    try {
      const full = await getAutomation(item.id);
      if (mode === "edit") onEdit(full);
      else onCopy(full);
    } catch (error) {
      toast(false, m.auto_list_read_failed({ error: errText(error) }));
    }
  }
  async function remove(item: Automation) {
    if (confirmDelete !== item.id) { confirmDelete = item.id; return; }
    confirmDelete = "";
    try { await deleteAutomation(item.id); toast(true, m.auto_list_deleted()); onChanged(); }
    catch (error) { toast(false, m.auto_list_delete_failed({ error: errText(error) })); }
  }
  async function setOffered(item: Automation, offered: boolean) {
    if (offering) return;
    offering = item.id;
    try {
      const hiddenAutomations = await agentSetAutomationHidden(item.id, !offered);
      settingsStore.update((s) => s && { ...s, agent: { permissions: { mode: "default", rules: {} }, ...s.agent, hiddenAutomations } });
      toast(true, offered ? m.auto_list_offered({ name: item.name, companion: $companionName }) : m.auto_list_not_offered({ name: item.name, companion: $companionName }));
    } catch (error) { toast(false, m.auto_list_save_failed({ error: errText(error) })); }
    finally { offering = ""; }
  }
  function resetFilters() {
    filter = "all";
    query = "";
  }

  // 原版可能关着或被筛选隐藏。只认复制时记下的来源和插件明确列出的版本，不按名字或源码猜。
  function originalUpdate(copy: Automation) {
    const source = copy.forkedFrom;
    if (!source) return;
    const original = automations.find(({ instance }) =>
      instance?.plugin === source.plugin && instance.automation === source.automation);
    const view = original?.instance;
    if (!original || !view?.update || view.pluginVersion === source.pluginVersion ||
        !view.update.from.includes(source.pluginVersion) || !view.update.note.trim()) return;
    const messages = pluginMessagesOf($pluginsStore.find((p) => p.manifest.id === view.plugin));
    return {
      id: original.id, version: view.pluginVersion,
      name: thirdPartyText(messages, original.name), note: thirdPartyText(messages, view.update.note),
    };
  }

  async function viewOriginal(id: string) {
    if (!visibleAutomations.some((a) => a.id === id)) resetFilters();
    await tick();
    const row = document.querySelector<HTMLElement>(`[data-testid="plugin-automation"][data-automation-id="${CSS.escape(id)}"]`);
    row?.focus({ preventScroll: true });
    row?.scrollIntoView({ block: "center" });
  }
</script>

<div class="space-y-4">
  <!-- 顶部筛选胶囊 + 关键词过滤 + 新建按钮 -->
  <div class="flex flex-col gap-2.5" data-testid="automation-rules-toolbar">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex flex-wrap items-center gap-1" role="group" data-testid="automation-rules-filters">
        {#each FILTER_TABS as tab (tab.id)}
          {@const active = filter === tab.id}
          {@const count = filterCounts[tab.id]}
          <button type="button"
            data-testid={`automation-filter-${tab.id}`}
            aria-pressed={active}
            class="inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium transition-colors {active
              ? 'border-primary/40 bg-primary/12 text-primary'
              : 'border-hairline bg-card/50 text-muted-foreground hover:bg-muted/60 hover:text-foreground'}"
            onclick={() => { filter = tab.id; }}>
            <span>{tab.label()}</span>
            {#if count > 0}
              <span class="tabular-nums text-[10px] {tab.id === 'confirm' && !active ? 'text-warning font-semibold' : 'opacity-75'}">{count}</span>
            {/if}
          </button>
        {/each}
      </div>
      <Button size="sm" onclick={onNew} data-testid="automation-new"><Plus class="size-3.5" />{m.auto_list_new()}</Button>
    </div>

    <div class="relative">
      <Search class="pointer-events-none absolute top-1/2 left-3 size-3.5 -translate-y-1/2 text-muted-foreground" aria-hidden="true" />
      <input
        type="text"
        bind:value={query}
        placeholder={m.auto_rules_search_placeholder()}
        aria-label={m.auto_rules_search_placeholder()}
        data-testid="automation-rules-search"
        class="h-8 w-full rounded-xl border border-input bg-card/60 pr-8 pl-8.5 text-xs text-foreground outline-none transition-colors placeholder:text-muted-foreground focus:border-ring focus:ring-3 focus:ring-ring/25"
      />
      {#if query}
        <button type="button" aria-label={m.auto_rules_search_clear()} data-testid="automation-rules-search-clear"
          class="absolute top-1/2 right-2 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground"
          onclick={() => { query = ""; }}>
          <X class="size-3.5" />
        </button>
      {/if}
    </div>
  </div>

  {#if isFiltered && !ordinary.length && !byPlugin.length}
    <div class="rounded-2xl border border-hairline bg-card/60 px-4 py-10 text-center" data-testid="automation-rules-filtered-empty">
      <CircleAlert class="mx-auto mb-2 size-4 text-muted-foreground" />
      <p class="m-0 text-xs text-muted-foreground">{m.auto_rules_filtered_empty()}</p>
      <Button variant="outline" size="sm" class="mt-3" onclick={resetFilters} data-testid="automation-rules-reset">
        {m.auto_rules_reset_filters()}
      </Button>
    </div>
  {:else}
    {#if filter !== "plugin" && (ordinary.length > 0 || loose.length > 0 || !byPlugin.length)}
      <section class="min-w-0" data-testid="automation-list">
        <div class="mb-2 flex items-center gap-1.5 px-1">
          <h2 class="m-0 text-sm font-semibold text-foreground">{m.auto_list_title({ count: ordinary.length })}</h2>
          <HelpTip content={m.auto_list_hint({ companion: $companionName })} testid="automation-list-help" />
        </div>
        <ul class="m-0 list-none divide-y divide-hairline overflow-hidden rounded-2xl border border-hairline bg-card/70 p-0">
          {#each loose as run (run.id)}
            <li class="flex items-center gap-3 px-4 py-3" data-testid="automation-loose" data-run-id={run.id}>
              <span class="flex size-8 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground">
                {#if reminderOf(run)}<MessageSquare class="size-4" />{:else}<Zap class="size-4" />{/if}
              </span>
              <div class="min-w-0 flex-1">
                <p class="m-0 truncate text-[13px] font-medium">{runTitle(run)}</p>
                <p class="m-0 mt-0.5 text-[11px] text-muted-foreground">
                  {reminderOf(run) ? m.auto_list_loose_reminder() : m.auto_list_loose_program()} ·
                  {#if run.status === "running"}<span class="text-primary">{m.auto_run_status_running()}</span>{:else}{m.auto_list_loose_due({ time: clock(run.dueAtMs), left: left(run.dueAtMs) })}{/if}
                </p>
              </div>
              <Button size="sm" variant="ghost" aria-label={m.auto_list_stop_aria({ name: runTitle(run) })} disabled={busyId === run.id} onclick={() => onStop(run)} data-testid="automation-stop">
                <Square class="size-3.5 fill-current" />
              </Button>
            </li>
          {/each}
          {#each sorted as item (item.id)}
            {@const update = originalUpdate(item)}
            {@const active = activeRuns(item)}
            {@const pending = pendingRuns(item)}
            {@const last = lastRun(item)}
            {@const isOpen = expanded === item.id}
            {@const keys = hotkeyBindings.get(item.id) ?? []}
            <li class="transition-colors hover:bg-muted/20" data-testid="automation-item" data-automation-id={item.id}>
              <div class="flex items-center gap-3 px-4 py-3">
                {#if active.length}
                  <Button size="sm" variant="outline" class="size-8 shrink-0 rounded-full p-0 text-primary" aria-label={m.auto_list_stop_aria({ name: item.name })}
                    disabled={busyId === active[0].id} onclick={() => active.forEach(onStop)} data-testid="automation-item-stop">
                    <Square class="size-3.5 fill-current" />
                  </Button>
                {:else}
                  <Button size="sm" variant="outline" class="size-8 shrink-0 rounded-full p-0" aria-label={m.auto_list_run_aria({ name: item.name })}
                    disabled={starting === item.id} onclick={() => play(item)} data-testid="automation-item-play">
                    {#if starting === item.id}<LoaderCircle class="size-3.5 animate-spin" />{:else}<Play class="size-3.5 fill-current" />{/if}
                  </Button>
                {/if}
                <button type="button" class="min-w-0 flex-1 text-left" id={`program-toggle-${item.id}`} aria-expanded={isOpen} onclick={() => { expanded = isOpen ? "" : item.id; }} data-testid="automation-item-toggle">
                  <p class="m-0 flex flex-wrap items-center gap-1.5 text-[13px] font-medium text-foreground">
                    <span class="truncate">{item.name}</span>
                    {#if item.forkedFrom}<span class="rounded bg-muted px-1.5 py-px text-[10px] font-normal text-muted-foreground" data-testid="automation-item-forked"
                      title={m.auto_plugin_forked_title({ plugin: item.forkedFrom.plugin })}>{m.auto_plugin_forked_badge()}</span>{/if}
                    {#if item.asks}<span class="rounded bg-brand-pink/12 px-1.5 py-px text-[10px] font-normal text-brand-pink" title={m.auto_list_asks_cost()}
                      data-testid="automation-item-asks">{m.auto_list_asks_badge({ name: $companionName })}</span>{/if}
                    {#if item.needsConfirm}<span class="rounded bg-warning/15 px-1.5 py-px text-[10px] font-normal text-warning"
                      data-testid="automation-item-waiting">{m.auto_list_waiting_badge()}</span>{/if}
                    {#if unusableTools(item.tools ?? []).length}<span class="rounded bg-destructive/10 px-1.5 py-px text-[10px] font-normal text-destructive"
                      data-testid="automation-item-unusable">{m.auto_list_unusable_badge()}</span>{/if}
                  </p>
                  <p class="m-0 mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px] text-muted-foreground">
                    <span class="rounded bg-muted/70 px-1.5 py-px text-[10px] text-muted-foreground">{by[item.createdBy]}</span>
                    {#if item.usesWindow}<span data-testid="automation-item-window">{m.auto_list_uses_window()}</span>{/if}
                    {#if active.length}<span class="font-medium text-primary" data-testid="automation-item-running">{m.auto_run_status_running()}</span>{/if}
                    {#if keys.length}
                      <span class="inline-flex items-center gap-1 text-foreground/80" data-testid="automation-item-hotkey">
                        <Keyboard class="size-3" />{m.auto_hotkey_bound({ keys: keys.map(hotkeyLabel).join(" / ") })}
                      </span>
                    {/if}
                    {#if item.on?.enabled}
                      {@const off = triggerOff(item.on, catalog)}
                      <span class="inline-flex items-center gap-1 text-foreground/80" data-testid="automation-item-trigger">
                        {#if isStateTrigger(item.on)}<Gauge class="size-3" />{:else}<Gamepad2 class="size-3" />{/if}
                        {describeTrigger(item.on, catalog, gameName)}
                      </span>
                      {#if off}<span class="text-warning" data-testid="automation-item-trigger-off">{m.auto_editor_on_event_off({ reason: off })}</span>{/if}
                    {/if}
                    {#if item.schedule?.enabled}
                      <span class="inline-flex items-center gap-1 text-foreground/80" data-testid="automation-item-schedule"><Clock class="size-3" />{describeSchedule(item.schedule.cron)}{#if item.nextRunAtMs}{` · ${m.auto_list_next_run({ time: clock(item.nextRunAtMs) })}`}{/if}</span>
                    {/if}
                    {#if last && !active.length && !pending.length}
                      <span class:text-destructive={last.status === "failed"}>{m.auto_list_last_run({ status: lastStatusText(last), time: clock(last.finishedAtMs ?? last.dueAtMs) })}</span>
                    {/if}
                  </p>
                </button>
                <ChevronRight class="size-4 shrink-0 text-muted-foreground transition-transform {isOpen ? 'rotate-90' : ''}" aria-hidden="true" />
              </div>

              {#if update}
                <div class="mr-4 mb-3 ml-[3.75rem] flex flex-wrap items-center gap-2 rounded-lg bg-primary/5 px-3 py-2 text-xs"
                  data-testid="automation-item-update">
                  <div class="min-w-0 flex-1 basis-60 wrap-anywhere">
                    <p class="m-0 font-medium text-primary">{m.auto_plugin_fork_update({ name: update.name, version: update.version })}</p>
                    <p class="m-0 mt-1 text-foreground">{update.note}</p>
                    <p class="m-0 mt-1 text-muted-foreground">{m.auto_plugin_fork_update_hint()}</p>
                  </div>
                  <Button size="sm" variant="outline" class="h-7 gap-1 px-2 text-xs" data-testid="automation-item-view-original"
                    onclick={() => void viewOriginal(update.id)}>{m.auto_plugin_view_original()}<ChevronRight class="size-3.5" /></Button>
                </div>
              {/if}

              {#each pending as run (run.id)}
                {@const reminder = reminderOf(run)}
                <div class="-mt-1.5 flex items-center gap-2 py-1.5 pr-4 pl-[3.75rem] text-[11px] text-muted-foreground" data-testid="automation-item-pending" data-run-id={run.id}>
                  <Clock class="size-3 shrink-0" />
                  <span class="min-w-0 truncate text-foreground/85">{reminder ? reminder.text : m.auto_run_status_pending()}</span>
                  <span class="shrink-0">· {m.auto_list_loose_due({ time: clock(run.dueAtMs), left: left(run.dueAtMs) })}</span>
                  <Button size="sm" variant="ghost" class="ml-auto h-6 px-2 text-[11px]" aria-label={m.auto_list_cancel_aria({ name: runTitle(run) })}
                    disabled={busyId === run.id} onclick={() => onStop(run)} data-testid="automation-item-pending-cancel">{m.auto_action_cancel()}</Button>
                </div>
              {/each}

              {#if runPanel === item.id}
                <div class="mx-4 mb-3 rounded-xl border border-hairline bg-muted/40 p-3" data-testid="automation-run-panel">
                  <ArgsForm params={item.params} values={runArgs} prefix={`${item.name} `} onchange={(values) => { runArgs = values; }} />
                  <div class="mt-3 flex flex-wrap items-center justify-end gap-3">
                    {#if item.usesWindow}
                      <label class="flex items-center gap-1.5 text-xs text-muted-foreground">
                        {m.auto_list_countdown_before()}
                        <input class="h-7 w-14 rounded-lg border border-input bg-background/60 px-2 text-xs text-foreground outline-none focus:border-ring" type="number" min="1" max="30" bind:value={switchSeconds} aria-label={m.auto_list_countdown_aria()} />
                        {m.auto_list_countdown_after()}
                      </label>
                    {/if}
                    <Button size="sm" variant="ghost" onclick={() => { runPanel = ""; }}>{m.auto_action_cancel()}</Button>
                    <Button size="sm" disabled={!!starting} onclick={() => void start(item)} data-testid="automation-run-start">{starting ? m.auto_list_starting() : m.auto_list_start()}</Button>
                  </div>
                </div>
              {/if}

              {#if isOpen}
                <div class="mx-4 mb-3.5 space-y-3 rounded-xl border border-hairline bg-background/50 p-3.5 text-xs" data-testid="automation-details">
                  {#if item.description}<p class="m-0 leading-relaxed text-muted-foreground">{item.description}</p>{/if}
                  <dl class="m-0 grid grid-cols-[5rem_1fr] gap-x-3 gap-y-1.5">
                    <dt class="text-muted-foreground">{m.auto_field_action()}</dt>
                    <dd class="m-0" data-testid="automation-detail-does">{doesText(item)}</dd>
                    <dt class="text-muted-foreground">{m.auto_field_params()}</dt>
                    <dd class="m-0">{item.params.length ? item.params.map((p) => p.label || p.name).join(listSeparator()) : m.auto_list_params_none()}</dd>
                    <dt class="text-muted-foreground">{m.auto_field_schedule()}</dt>
                    <dd class="m-0">{#if item.schedule}{m.auto_list_schedule_detail({ schedule: item.schedule.enabled ? describeSchedule(item.schedule.cron) : m.auto_list_schedule_paused(), cron: item.schedule.cron })}{:else}{m.auto_list_unscheduled({ companion: $companionName })}{/if}</dd>
                    <dt class="text-muted-foreground">{isStateTrigger(item.on) ? m.auto_field_state_trigger() : m.auto_field_trigger()}</dt>
                    <dd class="m-0" data-testid="automation-detail-trigger">{#if item.on}{item.on.enabled ? describeTrigger(item.on, catalog, gameName) : m.auto_list_trigger_paused({ trigger: describeTrigger(item.on, catalog, gameName) })}{:else}{m.auto_list_no_trigger()}{/if}</dd>
                    <dt class="text-muted-foreground">{m.auto_list_created()}</dt>
                    <dd class="m-0">{by[item.createdBy]} · {new Date(item.createdAtMs).toLocaleDateString()}</dd>
                  </dl>
                  <ProgramTools tools={item.tools ?? []} source={item.needsConfirm ? (seen[item.id]?.source ?? undefined) : null}
                    busy={allowing === item.id} onAllow={() => void allow(item)} />
                  <div>
                    <p class="m-0 mb-1.5 text-muted-foreground">{m.auto_list_recent_runs()}</p>
                    {#if recentRuns(item).length}
                      <div class="overflow-hidden rounded-lg border border-hairline"><RunList runs={recentRuns(item)} {now} mode="history" /></div>
                    {:else}<p class="m-0 text-muted-foreground/80">{m.auto_list_no_runs()}</p>{/if}
                  </div>
                  <div class="flex flex-wrap items-center gap-2 border-t border-hairline/70 pt-2.5">
                    <!-- 会叫她的自动化不当工具交给她（ADR 045：免得她调用它再叫她自己） -->
                    <label class="mr-auto flex cursor-pointer items-center gap-1.5 text-muted-foreground" class:invisible={item.asks}>
                      <Switch size="sm" data-testid="saved-automation-agent" checked={!hiddenFromAgent.has(item.id)} disabled={offering === item.id}
                        aria-label={m.auto_list_offer_aria({ name: item.name, companion: $companionName })} onCheckedChange={(checked) => void setOffered(item, checked)} />
                      {m.auto_list_offer({ companion: $companionName })}
                    </label>
                    <Button variant="outline" size="sm" onclick={() => openEditor(item, "edit")} data-testid="automation-edit">{m.auto_list_edit()}</Button>
                    <Button variant="ghost" size="sm" onclick={() => openEditor(item, "copy")} data-testid="automation-copy">{m.auto_list_copy()}</Button>
                    <Button variant={confirmDelete === item.id ? "destructive" : "ghost"} size="sm"
                      class={confirmDelete === item.id ? "" : "text-muted-foreground hover:text-destructive"}
                      onclick={() => remove(item)} data-testid="automation-delete">{confirmDelete === item.id ? m.auto_list_confirm_delete() : m.auto_action_delete()}</Button>
                  </div>
                </div>
              {/if}
            </li>
          {/each}
          {#if !ordinary.length && !loose.length}
            <li class="px-4 py-8 text-center text-[13px] text-muted-foreground"><CircleAlert class="mx-auto mb-1 size-4" />{m.auto_list_empty()}</li>
          {/if}
        </ul>
      </section>
    {/if}

    {#if byPlugin.length}
      <section class="min-w-0" data-testid="automation-plugin-section">
        <div class="mb-2 flex items-center gap-1.5 px-1">
          <h2 class="m-0 text-sm font-semibold text-foreground">{m.auto_plugin_section_title()}</h2>
          <HelpTip content={m.auto_plugin_section_hint()} testid="automation-plugin-help" />
        </div>
        {#each byPlugin as group (group.plugin)}
          <div class="mb-3" data-testid="automation-plugin-group" data-plugin={group.plugin}>
            <h3 class="m-0 mb-1.5 px-1 text-xs font-medium text-muted-foreground">{pluginLabel(group.items)}</h3>
            <ul class="m-0 list-none divide-y divide-hairline overflow-hidden rounded-2xl border border-hairline bg-card/70 p-0">
              {#each group.items as item (item.id)}
                <PluginAutomationItem {item} onEdit={(target) => void openEditor(target, "edit")} {onChanged} />
              {/each}
            </ul>
          </div>
        {/each}
      </section>
    {/if}
  {/if}
</div>
