<script lang="ts">
  // 「自动化 → 概览」Dashboard：核心指标卡 + 快捷动作 + 4 类触发方式自然引导 + 最近活动 / 常用规则双栏预览。
  import {
    Activity, ArrowRight, CheckCircle2, ChevronRight, Clock, Gamepad2, Gauge,
    Keyboard, Plus, ShieldAlert, ShieldQuestionMark, Square, Zap,
  } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { Switch } from "$lib/components/ui/switch";
  import HelpTip from "$lib/components/settings/HelpTip.svelte";
  import {
    getAutomation, isStateTrigger, reminderOf, runTitle, saveAutomation, setPluginAutomation, toolReason,
    type Automation, type AutomationRun,
  } from "../../../../lib/automation";
  import type { GameEventInfo } from "../../../../lib/automationTriggers";
  import { hotkeyLabel } from "../../../../lib/hotkeyCombo";
  import { listSeparator } from "$lib/locale";
  import { getLocale } from "$lib/paraglide/runtime.js";
  import { errText, toast } from "../../../../lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  export type GuideKind = "event" | "state" | "hotkey" | "schedule";

  let {
    automations,
    runs,
    now,
    busyId,
    hotkeyBindings,
    onNew,
    onBrowseRules,
    onOpenActivity,
    onOpenConfirm,
    onShowRule,
    onStop,
    onChanged,
    onGuidePick,
  }: {
    automations: Automation[];
    runs: AutomationRun[];
    now: number;
    busyId: string;
    hotkeyBindings: Map<string, string[]>;
    profileNames?: Record<string, string>;
    catalog?: GameEventInfo[];
    onNew: () => void;
    onBrowseRules: () => void;
    onOpenActivity: () => void;
    onOpenConfirm: () => void;
    onShowRule: (id: string) => void;
    onStop: (run: AutomationRun) => void;
    onChanged: () => void;
    onGuidePick: (kind: GuideKind) => void;
  } = $props();

  let togglingId = $state("");

  function isRuleEnabled(a: Automation): boolean {
    if (a.instance) return a.instance.enabled && !a.instance.blocked;
    return Boolean(a.schedule?.enabled || a.on?.enabled || hotkeyBindings.has(a.id));
  }

  function needsAttention(a: Automation): boolean {
    return a.needsConfirm || a.instance?.blocked === "needsPermission";
  }

  const ordinaryCount = $derived(automations.filter((a) => !a.instance).length);
  const pluginCount = $derived(automations.filter((a) => !!a.instance).length);
  const enabledCount = $derived(automations.filter(isRuleEnabled).length);
  const waiting = $derived(automations.filter((a) => a.needsConfirm));
  const reviewCount = $derived(automations.filter(needsAttention).length);

  const activeRuns = $derived(runs.filter((r) => r.status === "running"));
  const pendingRuns = $derived(runs.filter((r) => r.status === "pending"));
  const finishedCount = $derived(runs.filter((r) => r.status === "finished").length);
  const failedCount = $derived(runs.filter((r) => r.status === "failed").length);

  // 最新 4 条活动：进行中/等待中优先，再按完成时间倒序
  const recentPreview = $derived.by(() => {
    const open = runs
      .filter((r) => r.status === "running" || r.status === "pending")
      .sort((a, b) => (a.status === b.status ? a.dueAtMs - b.dueAtMs : a.status === "running" ? -1 : 1));
    const done = runs
      .filter((r) => r.status !== "running" && r.status !== "pending")
      .sort((a, b) => (b.finishedAtMs ?? b.dueAtMs) - (a.finishedAtMs ?? a.dueAtMs));
    return [...open, ...done].slice(0, 4);
  });

  // 常用规则预览（4–5 条）：待确认 > 热键/已启用 > 其余
  const featuredRules = $derived.by(() => {
    const score = (a: Automation) => {
      let s = 0;
      if (needsAttention(a)) s += 100;
      if (hotkeyBindings.has(a.id)) s += 40;
      if (isRuleEnabled(a)) s += 20;
      if (!a.instance) s += 5;
      return s;
    };
    return [...automations]
      .sort((a, b) => score(b) - score(a) || a.name.localeCompare(b.name, getLocale()))
      .slice(0, 5);
  });

  const guides: { kind: GuideKind; icon: typeof Gamepad2; title: () => string; desc: () => string; tint: string }[] = [
    { kind: "event", icon: Gamepad2, title: m.auto_guide_event_title, desc: m.auto_guide_event_desc, tint: "bg-primary/10 text-primary" },
    { kind: "state", icon: Gauge, title: m.auto_guide_state_title, desc: m.auto_guide_state_desc, tint: "bg-brand-pink/12 text-brand-pink" },
    { kind: "hotkey", icon: Keyboard, title: m.auto_guide_hotkey_title, desc: m.auto_guide_hotkey_desc, tint: "bg-warning/12 text-warning" },
    { kind: "schedule", icon: Clock, title: m.auto_guide_schedule_title, desc: m.auto_guide_schedule_desc, tint: "bg-success/12 text-success" },
  ];

  function canQuickToggle(item: Automation): boolean {
    if (item.needsConfirm) return false;
    if (item.instance) return !item.instance.blocked;
    return Boolean(item.schedule || item.on);
  }

  function quickChecked(item: Automation): boolean {
    if (item.instance) return item.instance.enabled;
    return Boolean(item.schedule?.enabled || item.on?.enabled);
  }

  async function toggleRule(item: Automation, checked: boolean) {
    if (togglingId) return;
    togglingId = item.id;
    try {
      if (item.instance) {
        await setPluginAutomation(item.id, { enabled: checked });
        toast(true, checked ? m.auto_plugin_turned_on({ name: item.name }) : m.auto_plugin_turned_off({ name: item.name }));
      } else {
        const full = await getAutomation(item.id);
        await saveAutomation({
          id: full.id,
          name: full.name,
          description: full.description,
          params: full.params,
          action: { kind: "program", source: full.action.source ?? "" },
          schedule: full.schedule ? { ...full.schedule, enabled: checked } : null,
          on: full.on ? { ...full.on, enabled: checked } : null,
        });
        toast(true, checked ? m.auto_overview_rule_enabled({ name: item.name }) : m.auto_overview_rule_paused({ name: item.name }));
      }
      onChanged();
    } catch (error) {
      toast(false, m.auto_list_save_failed({ error: errText(error) }));
    } finally {
      togglingId = "";
    }
  }

  function ruleKindBadge(item: Automation): string {
    if (item.needsConfirm) return m.auto_list_waiting_badge();
    if (hotkeyBindings.has(item.id)) {
      const keys = hotkeyBindings.get(item.id) ?? [];
      return m.auto_hotkey_bound({ keys: keys.map(hotkeyLabel).join(" / ") });
    }
    if (item.on) return isStateTrigger(item.on) ? m.auto_badge_state() : m.auto_badge_event();
    if (item.schedule) return m.auto_badge_schedule();
    return m.auto_badge_manual();
  }

  function dotClass(status: AutomationRun["status"]): string {
    switch (status) {
      case "running": return "bg-primary animate-pulse";
      case "pending": return "bg-warning";
      case "finished": return "bg-success";
      case "failed": return "bg-destructive";
      default: return "bg-muted-foreground/50";
    }
  }

  function runStatusText(run: AutomationRun): string {
    switch (run.status) {
      case "running": return m.auto_run_status_running();
      case "pending": return m.auto_run_status_pending();
      case "finished": return m.auto_run_status_finished();
      case "failed": return m.auto_run_status_failed();
      case "cancelled": return m.auto_run_status_cancelled();
      case "missed": return m.auto_run_status_missed();
    }
  }

  function shortTime(run: AutomationRun): string {
    const ms = run.finishedAtMs ?? run.startedAtMs ?? run.dueAtMs;
    const d = new Date(ms);
    const sameDay = d.toDateString() === new Date(now).toDateString();
    const hm = d.toLocaleTimeString(getLocale(), { hour: "2-digit", minute: "2-digit" });
    return sameDay ? hm : `${d.getMonth() + 1}/${d.getDate()} ${hm}`;
  }
</script>

<div class="space-y-5" data-testid="automation-overview">
  <!-- 核心指标卡 + 快捷动作 -->
  <section class="space-y-3" data-testid="automation-metrics">
    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
      <!-- 指标 1：已启用规则 -->
      <button type="button"
        class="group flex flex-col justify-between rounded-2xl border border-hairline bg-card/70 p-4 text-left transition-colors hover:border-primary/35 hover:bg-card"
        onclick={onBrowseRules} data-testid="automation-metric-rules">
        <div class="flex items-center justify-between gap-2">
          <span class="text-xs font-medium text-muted-foreground">{m.auto_metric_rules_title()}</span>
          <Zap class="size-3.5 text-muted-foreground/70 transition-colors group-hover:text-primary" aria-hidden="true" />
        </div>
        <div class="mt-2 flex items-baseline gap-1.5 tabular-nums">
          <span class="text-2xl font-semibold tracking-tight text-foreground">{enabledCount}</span>
          <span class="text-xs text-muted-foreground">/ {automations.length}</span>
        </div>
        <p class="mt-1.5 mb-0 truncate text-[11px] text-muted-foreground">
          {m.auto_metric_rules_breakdown({ mine: ordinaryCount, plugin: pluginCount })}
        </p>
      </button>

      <!-- 指标 2：近期运行 -->
      <button type="button"
        class="group flex flex-col justify-between rounded-2xl border border-hairline bg-card/70 p-4 text-left transition-colors hover:border-primary/35 hover:bg-card"
        onclick={onOpenActivity} data-testid="automation-metric-runs">
        <div class="flex items-center justify-between gap-2">
          <span class="text-xs font-medium text-muted-foreground">{m.auto_metric_runs_title()}</span>
          <Activity class="size-3.5 {activeRuns.length ? 'text-primary' : 'text-muted-foreground/70 group-hover:text-primary'} transition-colors" aria-hidden="true" />
        </div>
        <div class="mt-2 flex items-baseline gap-1.5 tabular-nums">
          <span class="text-2xl font-semibold tracking-tight text-foreground">{runs.length}</span>
        </div>
        <p class="mt-1.5 mb-0 truncate text-[11px] {failedCount > 0 ? 'text-destructive' : activeRuns.length > 0 ? 'text-primary' : 'text-muted-foreground'}">
          {#if activeRuns.length > 0 || pendingRuns.length > 0}
            {m.auto_metric_runs_running({ running: activeRuns.length, pending: pendingRuns.length })}
          {:else if runs.length > 0}
            {m.auto_metric_runs_summary({ ok: finishedCount, failed: failedCount })}
          {:else}
            {m.auto_metric_runs_empty()}
          {/if}
        </p>
      </button>

      <!-- 指标 3：待处理 / 需确认 -->
      <button type="button"
        class="group flex flex-col justify-between rounded-2xl border p-4 text-left transition-colors {reviewCount > 0
          ? 'border-warning/45 bg-warning/8 hover:border-warning/70 hover:bg-warning/12'
          : 'border-hairline bg-card/70 hover:border-primary/35 hover:bg-card'}"
        onclick={reviewCount > 0 ? onOpenConfirm : onBrowseRules} data-testid="automation-metric-review" data-attention={reviewCount > 0 ? "true" : "false"}>
        <div class="flex items-center justify-between gap-2">
          <span class="text-xs font-medium {reviewCount > 0 ? 'text-warning' : 'text-muted-foreground'}">{m.auto_metric_review_title()}</span>
          {#if reviewCount > 0}
            <ShieldAlert class="size-3.5 text-warning" aria-hidden="true" />
          {:else}
            <CheckCircle2 class="size-3.5 text-success" aria-hidden="true" />
          {/if}
        </div>
        <div class="mt-2 flex items-baseline gap-1.5">
          {#if reviewCount > 0}
            <span class="text-lg font-semibold tracking-tight text-warning tabular-nums">{m.auto_metric_review_pending({ count: reviewCount })}</span>
          {:else}
            <span class="text-lg font-semibold tracking-tight text-foreground">{m.auto_metric_review_ok()}</span>
          {/if}
        </div>
        <p class="mt-1.5 mb-0 truncate text-[11px] {reviewCount > 0 ? 'text-warning/90' : 'text-muted-foreground'}">
          {reviewCount > 0 ? m.auto_metric_review_hint() : m.auto_metric_review_ok_hint()}
        </p>
      </button>
    </div>

    <!-- 快捷动作条 -->
    <div class="flex flex-wrap items-center justify-between gap-2.5 rounded-2xl border border-hairline bg-card/55 px-4 py-2.5" data-testid="automation-quick-actions">
      <div class="flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
        <span class="size-2 shrink-0 rounded-full {activeRuns.length > 0 ? 'bg-primary animate-pulse' : 'bg-success/80'}" aria-hidden="true"></span>
        <span class="truncate">
          {activeRuns.length > 0 ? m.auto_quick_running({ count: activeRuns.length }) : m.auto_quick_idle()}
        </span>
        <HelpTip content={m.auto_quick_help()} testid="automation-quick-help" />
      </div>
      <div class="flex shrink-0 items-center gap-2">
        <Button variant="outline" size="sm" onclick={onBrowseRules} data-testid="automation-overview-browse">
          {m.auto_quick_browse()}
        </Button>
        <Button size="sm" onclick={onNew} data-testid="automation-overview-new">
          <Plus class="size-3.5" />{m.auto_quick_new()}
        </Button>
      </div>
    </div>
  </section>

  <!-- 待确认提醒条（有需要允许的工具时直达对应规则） -->
  {#if waiting.length}
    <section class="overflow-hidden rounded-2xl border border-warning/35 bg-warning/6" data-testid="automation-waiting">
      <h2 class="m-0 flex items-center gap-2 px-4 pt-3.5 pb-1.5 text-xs font-semibold text-warning">
        <ShieldQuestionMark class="size-4" />{m.auto_home_waiting()}
      </h2>
      <div class="divide-y divide-warning/15">
        {#each waiting as item (item.id)}
          <button type="button" class="flex w-full items-center gap-3 px-4 py-2.5 text-left transition-colors hover:bg-warning/10"
            onclick={() => onShowRule(item.id)} data-testid="automation-waiting-item">
            <span class="min-w-0 flex-1">
              <strong class="block truncate text-[13px] font-medium text-foreground">{item.name}</strong>
              <span class="block truncate text-xs text-muted-foreground">{item.tools.filter((t) => t.state === "confirm").map(toolReason).join(listSeparator())}</span>
            </span>
            <ChevronRight class="size-4 shrink-0 text-muted-foreground" />
          </button>
        {/each}
      </div>
    </section>
  {/if}

  <!-- 自然能力引导：4 类触发方式 -->
  <section class="space-y-2.5" data-testid="automation-guides">
    <div class="flex items-center gap-1.5 px-0.5">
      <h2 class="m-0 text-sm font-semibold text-foreground">{m.auto_guide_title()}</h2>
      <HelpTip content={m.auto_guide_help()} testid="automation-guides-help" />
    </div>
    <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
      {#each guides as guide (guide.kind)}
        {@const Icon = guide.icon}
        <button type="button"
          class="group flex items-start gap-3 rounded-2xl border border-hairline bg-card/65 p-3.5 text-left transition-colors hover:border-primary/35 hover:bg-card"
          onclick={() => onGuidePick(guide.kind)} data-testid={`automation-guide-${guide.kind}`}>
          <span class="flex size-8 shrink-0 items-center justify-center rounded-xl {guide.tint}">
            <Icon class="size-4" aria-hidden="true" />
          </span>
          <span class="min-w-0 flex-1">
            <span class="flex items-center justify-between gap-2 text-[13px] font-medium text-foreground">
              <span class="truncate">{guide.title()}</span>
              <ArrowRight class="size-3.5 shrink-0 text-muted-foreground/60 transition-transform group-hover:translate-x-0.5 group-hover:text-primary" aria-hidden="true" />
            </span>
            <span class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">{guide.desc()}</span>
          </span>
        </button>
      {/each}
    </div>
  </section>

  <!-- 双栏摘要预览：最近活动 + 常用规则 -->
  <div class="grid grid-cols-1 gap-4 md:grid-cols-2">
    <!-- 最近活动预览 -->
    <section class="flex min-w-0 flex-col rounded-2xl border border-hairline bg-card/70" data-testid="automation-overview-activity">
      <div class="flex items-center justify-between gap-2 border-b border-hairline px-4 py-3">
        <h2 class="m-0 text-[13px] font-semibold text-foreground">{m.auto_overview_recent_title()}</h2>
        <button type="button"
          class="inline-flex items-center gap-1 text-xs font-medium text-primary hover:underline"
          onclick={onOpenActivity} data-testid="automation-overview-view-activity">
          {m.auto_overview_view_all()}<ArrowRight class="size-3" aria-hidden="true" />
        </button>
      </div>
      {#if recentPreview.length}
        <ul class="m-0 list-none divide-y divide-hairline p-0">
          {#each recentPreview as run (run.id)}
            {@const isOpen = run.status === "running" || run.status === "pending"}
            <li class="flex items-center gap-2.5 px-4 py-2.5 text-xs" data-testid="automation-overview-run" data-status={run.status}>
              <span class="size-2 shrink-0 rounded-full {dotClass(run.status)}" aria-hidden="true"></span>
              <button type="button" class="min-w-0 flex-1 text-left hover:text-primary" onclick={onOpenActivity}>
                <span class="block truncate font-medium text-foreground">{runTitle(run)}</span>
                <span class="mt-0.5 block truncate text-[11px] text-muted-foreground">
                  {runStatusText(run)} · {shortTime(run)}{#if reminderOf(run)} · {m.auto_list_loose_reminder()}{/if}
                </span>
              </button>
              {#if isOpen}
                <Button size="sm" variant="ghost" class="h-6 px-2 text-[11px]"
                  aria-label={run.status === "running" ? m.auto_list_stop_aria({ name: runTitle(run) }) : m.auto_list_cancel_aria({ name: runTitle(run) })}
                  disabled={busyId === run.id} onclick={() => onStop(run)}>
                  {#if run.status === "running"}<Square class="size-3 fill-current" />{:else}{m.auto_action_cancel()}{/if}
                </Button>
              {/if}
            </li>
          {/each}
        </ul>
      {:else}
        <p class="m-0 px-4 py-8 text-center text-xs text-muted-foreground">{m.auto_page_history_empty()}</p>
      {/if}
    </section>

    <!-- 常用规则预览 -->
    <section class="flex min-w-0 flex-col rounded-2xl border border-hairline bg-card/70" data-testid="automation-overview-rules">
      <div class="flex items-center justify-between gap-2 border-b border-hairline px-4 py-3">
        <h2 class="m-0 text-[13px] font-semibold text-foreground">{m.auto_overview_rules_title()}</h2>
        <button type="button"
          class="inline-flex items-center gap-1 text-xs font-medium text-primary hover:underline"
          onclick={onBrowseRules} data-testid="automation-overview-view-rules">
          {m.auto_overview_manage_all()}<ArrowRight class="size-3" aria-hidden="true" />
        </button>
      </div>
      {#if featuredRules.length}
        <ul class="m-0 list-none divide-y divide-hairline p-0">
          {#each featuredRules as item (item.id)}
            <li class="flex items-center gap-2.5 px-4 py-2.5 text-xs" data-testid="automation-overview-rule" data-automation-id={item.id}>
              <button type="button" class="min-w-0 flex-1 text-left" onclick={() => onShowRule(item.id)}>
                <span class="block truncate font-medium text-foreground hover:text-primary">{item.name}</span>
                <span class="mt-0.5 inline-flex items-center gap-1.5 text-[11px] {item.needsConfirm ? 'text-warning' : 'text-muted-foreground'}">
                  <span>{ruleKindBadge(item)}</span>
                </span>
              </button>
              {#if canQuickToggle(item)}
                <Switch size="sm" checked={quickChecked(item)} disabled={togglingId === item.id}
                  aria-label={m.auto_overview_toggle_aria({ name: item.name })}
                  data-testid="automation-overview-rule-toggle"
                  onCheckedChange={(checked) => void toggleRule(item, checked)} />
              {:else}
                <button type="button" class="rounded-md p-1 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                  aria-label={item.name} onclick={() => onShowRule(item.id)}>
                  <ChevronRight class="size-3.5" aria-hidden="true" />
                </button>
              {/if}
            </li>
          {/each}
        </ul>
      {:else}
        <p class="m-0 px-4 py-8 text-center text-xs text-muted-foreground">{m.auto_overview_rules_empty()}</p>
      {/if}
    </section>
  </div>
</div>
