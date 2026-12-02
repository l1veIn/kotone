<script lang="ts">
  // 「琴音 → 用量」：今天 / 本月花了多少 token 和钱、前缀缓存命中多少（usage.jsonl）。
  // 命中率的算法与显示照 DeepSeek Harness（MIT）的 StatsPills / token-format：命中 ÷ 输入，没全中不显示 100%。
  // 费用是 Kotone 按价格表估的（DeepSeek 分高峰 / 空闲），以服务商账单为准。
  // 本月按来源（ADR 067）：伙伴、每个插件（含它带的自动化）、你写的 / 她写的自动化、每个外部 Agent……没记来源的旧记录单独一组。
  import { onMount } from "svelte";
  import { RefreshCw } from "@lucide/svelte";
  import { usageSummary, type UsageCaller, type UsageSourceGroup, type UsageSummary, type UsageTotals } from "../../../../lib/agent";
  import { listAutomations } from "../../../../lib/automation";
  import { pluginName, pluginsStore, pluginText } from "../../../../lib/plugins";
  import { companionName } from "$lib/stores/companion";
  import { formatCost, formatHitRate, formatTokens } from "../../../../lib/agentChat/timeline";
  import { errText, patchSettings, settingsStore } from "../../../../lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import SettingsRow from "$lib/components/settings/SettingsRow.svelte";
  import { Button } from "$lib/components/ui/button";

  let summary = $state<UsageSummary | null>(null);
  let error = $state("");
  let loading = $state(false);
  let savingCompact = $state(false);
  /** 自动化的 id → 名字（按来源那一节显示名字；读不到就显示 id）。 */
  let automationNames = $state<Record<string, string>>({});
  const compactAt = $derived($settingsStore?.agent?.compactAtTokens ?? 64000);

  async function load() {
    loading = true;
    listAutomations()
      .then((list) => { automationNames = Object.fromEntries(list.map((a) => [a.id, a.name])); })
      .catch(() => {});
    try { summary = await usageSummary(); error = ""; }
    catch (e) { error = m.companion_usage_load_failed({ error: errText(e) }); }
    finally { loading = false; }
  }
  onMount(() => { void load(); });

  function money(t: UsageTotals): string {
    const parts = Object.entries(t.cost).map(([currency, cost]) => formatCost(cost, currency));
    return parts.length ? parts.join(" + ") : "—";
  }
  function minutes(ms: number): string {
    return ms >= 60_000 ? m.companion_usage_minutes({ minutes: (ms / 60_000).toFixed(1) }) : m.companion_usage_seconds({ seconds: Math.round(ms / 1000) });
  }
  function details(t: UsageTotals): string {
    const parts: string[] = [];
    if (t.inputTokens || t.outputTokens) parts.push(m.companion_usage_tokens({ input: formatTokens(t.inputTokens), output: formatTokens(t.outputTokens) }));
    if (t.characters) parts.push(m.companion_usage_tts({ characters: formatTokens(t.characters) }));
    if (t.audioMs) parts.push(m.companion_usage_asr({ duration: minutes(t.audioMs) }));
    if (t.images) parts.push(m.companion_usage_ocr({ images: t.images }));
    return parts.join(" · ") || m.companion_usage_none();
  }
  /** 分不出是哪个外部 Agent 的两种写法：工具服务这一路（后端 `Caller::tool_service()`）、没报名字（`UNKNOWN_EXTERNAL_AGENT`）。 */
  const UNNAMED_AGENTS = new Set(["tool-service", "未知外部 Agent"]); // i18n-ignore：和后端记下的名字比对，不是界面文字
  /** 玩家设的热键直接调工具时记成的自动化（后端 `HOTKEY_AUTOMATION`）。 */
  const HOTKEY_AUTOMATION = "hotkey";
  /** 自动化库里没有的（临时程序、删掉了的）按作者合成的那一项（后端 `usage::ADHOC_AUTOMATION`）。 */
  const ADHOC_AUTOMATION = "adhoc";

  function pluginLabel(id: string): string {
    const plugin = $pluginsStore.find((p) => p.manifest.id === id);
    return plugin ? pluginName(plugin.manifest) : pluginText(id, "name", id);
  }
  function automationLabel(id: string): string {
    if (id === HOTKEY_AUTOMATION) return m.companion_usage_source_hotkey();
    if (id === ADHOC_AUTOMATION) return m.companion_usage_source_adhoc();
    return automationNames[id] ?? id;
  }
  function agentLabel(name: string): string {
    return UNNAMED_AGENTS.has(name) ? m.companion_usage_source_external_unnamed() : m.companion_usage_source_external({ agent: name });
  }
  function groupLabel(group: UsageSourceGroup["group"]): string {
    switch (group.kind) {
      case "companion": return m.companion_usage_source_companion({ name: $companionName });
      case "plugin": return m.companion_usage_source_plugin({ plugin: pluginLabel(group.id) });
      case "playerAutomations": return m.companion_usage_source_player_automations();
      case "companionAutomations": return m.companion_usage_source_companion_automations({ name: $companionName });
      case "externalAgent": return agentLabel(group.name);
      case "player": return m.companion_usage_source_player();
      case "kotone": return m.companion_usage_source_kotone();
      case "legacy": return m.companion_usage_source_legacy();
    }
  }
  /** 组里的一方（组里不止一方时列出来）。 */
  function itemLabel(group: UsageSourceGroup["group"], source: UsageCaller | null): string {
    if (!source) return m.companion_usage_source_legacy();
    switch (source.kind) {
      case "companion": return source.background ? m.companion_usage_source_companion_background() : m.companion_usage_source_companion_main();
      case "automation":
        return group.kind === "playerAutomations" || group.kind === "companionAutomations"
          ? automationLabel(source.id)
          : m.companion_usage_source_automation({ automation: automationLabel(source.id) });
      case "plugin":
      case "externalAgent":
        return m.companion_usage_source_itself();
      default: return groupLabel(group);
    }
  }
  const groupKey = (g: UsageSourceGroup["group"]) => JSON.stringify(g);
  /** 用量明细加费用；只有费用（例如只有搜索）时不写“还没有用量”。 */
  function withDetails(t: UsageTotals): string {
    const parts: string[] = [];
    if (t.inputTokens || t.outputTokens || t.characters || t.audioMs || t.images) parts.push(details(t));
    parts.push(money(t));
    return parts.join(" · ");
  }

  async function saveCompact(value: number) {
    if (savingCompact || !Number.isFinite(value) || value < 0) return;
    savingCompact = true;
    try { await patchSettings({ agent: { compactAtTokens: Math.round(value) } }, m.companion_saved()); }
    finally { savingCompact = false; }
  }
</script>

<div class="space-y-6" data-testid="usage-settings">
  <SettingsSection title={m.companion_usage_title()} id="companion-usage-title"
    description={m.companion_usage_desc()}>
    <div class="flex items-center justify-between gap-3 py-2">
      <p class="m-0 text-xs text-muted-foreground">{summary?.note ?? ""}</p>
      <Button size="sm" variant="ghost" disabled={loading} onclick={() => void load()} aria-label={m.companion_usage_refresh_aria()}><RefreshCw class="size-3.5" />{m.companion_usage_refresh()}</Button>
    </div>
    {#if error}<p class="m-0 text-xs text-destructive" role="alert">{error}</p>{/if}
    {#if summary}
      <div class="grid gap-3 py-2 sm:grid-cols-2">
        {#each [{ label: m.companion_usage_today(), t: summary.today, id: "today" }, { label: m.companion_usage_month(), t: summary.month, id: "month" }] as card (card.id)}
          <div class="rounded-xl border border-border/80 bg-muted/30 p-3" data-testid={`usage-${card.id}`}>
            <div class="flex items-baseline justify-between gap-2">
              <span class="text-xs text-muted-foreground">{card.label}</span>
              <span class="text-lg font-semibold tabular-nums">{money(card.t)}</span>
            </div>
            <p class="m-0 mt-1 text-xs tabular-nums text-muted-foreground">
              {m.companion_usage_cache_hit()} <span class="font-medium text-foreground" data-testid={`usage-${card.id}-hit`}>{formatHitRate(card.t.cacheHitTokens, card.t.inputTokens) || "—"}</span>
              {m.companion_usage_requests({ count: card.t.requests })}
            </p>
            <p class="m-0 mt-1 text-xs leading-relaxed text-muted-foreground">{details(card.t)}</p>
            {#if card.t.unpriced}<p class="m-0 mt-1 text-[11px] text-muted-foreground/80">{m.companion_usage_unpriced({ count: card.t.unpriced })}</p>{/if}
          </div>
        {/each}
      </div>
      {#if summary.byKind.length}
        <div class="py-2">
          <p class="m-0 mb-1.5 text-xs font-medium text-foreground/80">{m.companion_usage_by_kind()}</p>
          <ul class="m-0 list-none space-y-1 p-0 text-xs tabular-nums text-muted-foreground" data-testid="usage-by-kind">
            {#each summary.byKind as item (item.kind)}
              <li class="flex flex-wrap justify-between gap-2"><span class="text-foreground/85">{item.label}</span><span>{details(item.totals)}{item.totals.inputTokens ? ` · ${m.companion_usage_hit({ rate: formatHitRate(item.totals.cacheHitTokens, item.totals.inputTokens) })}` : ""} · {money(item.totals)}</span></li>
            {/each}
          </ul>
        </div>
      {/if}
      {#if summary.bySource?.length}
        <div class="py-2">
          <p class="m-0 mb-1.5 text-xs font-medium text-foreground/80">{m.companion_usage_by_source()}</p>
          <ul class="m-0 list-none space-y-1.5 p-0 text-xs tabular-nums text-muted-foreground" data-testid="usage-by-source">
            {#each summary.bySource as source (groupKey(source.group))}
              <li data-testid={`usage-source-${source.group.kind}`}>
                <div class="flex flex-wrap justify-between gap-2"><span class="text-foreground/85">{groupLabel(source.group)}</span><span>{withDetails(source.totals)}</span></div>
                {#if source.group.kind === "legacy"}<p class="m-0 text-[11px] text-muted-foreground/80">{m.companion_usage_source_legacy_note()}</p>{/if}
                {#if source.items.length > 1}
                  <ul class="m-0 mt-0.5 list-none space-y-0.5 border-l border-border/70 py-0 pl-3 pr-0">
                    {#each source.items as item (JSON.stringify(item.source))}
                      <li class="flex flex-wrap justify-between gap-2"><span>{itemLabel(source.group, item.source)}</span><span>{money(item.totals)}</span></li>
                    {/each}
                  </ul>
                {/if}
              </li>
            {/each}
          </ul>
        </div>
      {/if}
      <p class="m-0 py-2 text-[11px] leading-relaxed text-muted-foreground/80">{m.companion_usage_price_source({ source: summary.priceSource })}{#if summary.ledger}{m.companion_usage_ledger({ ledger: summary.ledger })}{/if}</p>
    {/if}
    <SettingsRow label={m.companion_usage_compact_label()} description={m.companion_usage_compact_desc()}>
      {#snippet control()}
        <input type="number" min="0" step="1000" class="h-8 w-32 rounded-md border border-input bg-background px-2 text-sm tabular-nums" aria-label={m.companion_usage_compact_aria()}
          value={compactAt} disabled={savingCompact} onchange={(e) => void saveCompact(Number(e.currentTarget.value))} />
      {/snippet}
    </SettingsRow>
  </SettingsSection>
</div>
