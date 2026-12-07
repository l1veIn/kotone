<script lang="ts">
  // 插件自带自动化的权限配置面板（ADR 067 第 3 期）：弹窗（PluginGrantDialog）、插件页「设置」（PluginAutomations）、
  // 「设置 → 权限」（PermissionsSection）共用同一份数据与组件。
  // - 可折叠模式（collapsible）：已确认（accepted || builtin）默认折叠为紧凑卡片头（状态点 + 状态 + 摘要 + 展开按钮），
  //   未确认（新装第三方插件）默认展开并突出确认按钮；
  // - 展开态采用与 SettingsSection / SettingsRow 一致的卡片分层、divide-y divide-hairline 分隔、HelpTip ⓘ 气泡与等宽域名徽章。
  import { untrack } from "svelte";
  import { slide } from "svelte/transition";
  import { ChevronDown, Globe } from "@lucide/svelte";
  import { m } from "$lib/paraglide/messages.js";
  import { companionName } from "$lib/stores/companion";
  import { errText, toast } from "$lib/stores/ui";
  import { Button } from "$lib/components/ui/button";
  import { Switch } from "$lib/components/ui/switch";
  import HelpTip from "$lib/components/settings/HelpTip.svelte";
  import {
    PROGRAM_INPUT, setPluginGrant, type FirstTierOutput, type GrantChange, type PluginGrants, type SecondTierOutput,
  } from "$lib/pluginGrants";

  let {
    grants,
    onchange,
    compact = false,
    collapsible = false,
    title = "",
    badge = "",
    onAccept,
    acceptTestid = "plugin-grants-accept",
  }: {
    grants: PluginGrants;
    onchange?: (next: PluginGrants) => void;
    /** 「设置 → 权限」内嵌行：减少外层重边框，紧凑排布。 */
    compact?: boolean;
    /** 可折叠卡片模式：已确认默认折叠，未确认默认展开。弹窗内保持 false。 */
    collapsible?: boolean;
    /** 折叠头部的可选主标题（例如权限页的插件名）。 */
    title?: string;
    /** 折叠头部标题旁的次级标签（例如「Kotone 内置」「第三方」）。 */
    badge?: string;
    /** 未确认时的确认回调。 */
    onAccept?: () => Promise<void> | void;
    /** 确认按钮的 data-testid。 */
    acceptTestid?: string;
  } = $props();

  const name = $derived($companionName);
  const approved = $derived(grants.accepted || grants.builtin);
  let expanded = $state(untrack(() => !(grants.accepted || grants.builtin)));
  let prevPlugin = untrack(() => grants.plugin);
  $effect(() => {
    if (grants.plugin !== prevPlugin) {
      prevPlugin = grants.plugin;
      expanded = !(grants.accepted || grants.builtin);
    }
  });
  const isExpanded = $derived(!collapsible || expanded);

  let saving = $state(false);
  let accepting = $state(false);
  let limitDraft = $state<number | null>(null);

  const firstNames: Record<FirstTierOutput, () => string> = {
    say: () => m.system_grants_output_say(),
    danmaku: () => m.system_grants_output_danmaku(),
    card: () => m.system_grants_output_card(),
    ask_player: () => m.system_grants_output_ask_player(),
    "overlay.draw": () => m.system_grants_output_overlay(),
  };

  const asksUnlimited = $derived(grants.asks.unlimited ?? (grants.asks.limit === null || grants.asks.limit === 0));

  function secondName(output: SecondTierOutput): string {
    if (output === "game_chat.send") return m.system_grants_output_game_chat();
    if (output === "game_voice.say") return m.system_grants_output_game_voice();
    if (asksUnlimited) return m.system_grants_output_ask_unlimited({ name });
    return m.system_grants_output_ask({ name, limit: grants.asks.limit ?? grants.asks.default });
  }

  function secondHelp(item: { output: SecondTierOutput; automations: string[] }): string {
    const parts: string[] = [];
    if (item.output === "ask") parts.push(m.system_grants_output_ask_help());
    if (item.automations.length) parts.push(m.system_grants_by({ automations: item.automations.join(" · ") }));
    return parts.join(" ");
  }

  const firstLine = $derived(grants.firstTier.map((f) => firstNames[f.output]?.() ?? f.output).join(" · "));
  const elevatedOnCount = $derived(
    grants.secondTier.filter((item) => item.on).length + (grants.methods?.on ? 1 : 0),
  );
  const summaryText = $derived([
    grants.automations.length
      ? m.system_grants_summary_automations({ count: grants.automations.length })
      : m.system_grants_summary_no_automations(),
    elevatedOnCount > 0
      ? m.system_grants_summary_elevated({ count: elevatedOnCount })
      : m.system_grants_summary_no_elevated(),
  ].join(" · "));

  async function change(next: GrantChange) {
    if (saving) return;
    saving = true;
    try {
      const updated = await setPluginGrant(grants.plugin, next);
      onchange?.(updated);
      if (next.asksPerDay !== undefined) {
        const nowUnlimited = updated.asks.unlimited ?? (updated.asks.limit === null || updated.asks.limit === 0);
        toast(
          true,
          nowUnlimited
            ? m.system_grants_asks_saved_unlimited()
            : m.system_grants_asks_saved({ limit: updated.asks.limit ?? updated.asks.default }),
        );
      }
    } catch (error) {
      toast(false, m.system_grants_failed({ error: errText(error) }));
    } finally {
      saving = false;
    }
  }

  async function handleAccept() {
    if (accepting || !onAccept) return;
    accepting = true;
    try {
      await onAccept();
    } finally {
      accepting = false;
    }
  }

  function saveLimit() {
    const value = limitDraft;
    limitDraft = null;
    if (value === null || !Number.isFinite(value)) return;
    const limit = Math.max(0, Math.min(grants.asks.max, Math.round(value)));
    const current = asksUnlimited ? 0 : (grants.asks.limit ?? 0);
    if (limit !== current) void change({ asksPerDay: limit });
  }

  const toolName = (tool: { name: string; title: string }) =>
    tool.name === PROGRAM_INPUT ? m.system_grants_program_input() : tool.title || tool.name;
</script>

<div
  class="text-[13px] text-foreground"
  data-testid="plugin-grants"
  data-plugin-id={grants.plugin}
  data-accepted={grants.accepted ? "true" : "false"}
  data-approved={approved ? "true" : "false"}
  data-expanded={isExpanded ? "true" : "false"}
>
  {#if collapsible}
    <div class="flex items-center gap-2 {compact ? 'py-3' : 'px-4 py-3'}">
      <button
        type="button"
        class="group flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-3 rounded-lg text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        data-testid="plugin-grants-collapse-toggle"
        aria-expanded={expanded}
        aria-label={expanded ? m.system_grants_collapse_aria({ plugin: grants.name }) : m.system_grants_expand_aria({ plugin: grants.name })}
        onclick={() => (expanded = !expanded)}
      >
        <div class="flex min-w-0 flex-1 items-center gap-2.5">
          <span
            class="size-2 shrink-0 rounded-full {approved ? 'bg-emerald-500' : 'bg-amber-500'}"
            data-testid="plugin-grants-status-dot"
            aria-hidden="true"
          ></span>
          <div class="min-w-0 flex-1">
            <div class="flex flex-wrap items-center gap-x-2 gap-y-0.5">
              {#if title}
                <span class="truncate text-[13px] font-medium text-foreground">{title}</span>
              {/if}
              {#if badge}
                <span class="rounded-full bg-muted/70 px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">{badge}</span>
              {/if}
              <span
                class="{title ? 'text-xs text-muted-foreground' : 'text-[13px] font-medium text-foreground'}"
                data-testid="plugin-grants-state"
              >{approved ? m.system_grants_accepted() : m.system_grants_not_accepted()}</span>
            </div>
            <p class="mt-0.5 mb-0 truncate text-xs text-muted-foreground" data-testid="plugin-grants-summary">{summaryText}</p>
          </div>
        </div>
        <ChevronDown
          class="size-4 shrink-0 text-muted-foreground transition-transform duration-150 group-hover:text-foreground {expanded ? 'rotate-180' : ''}"
          aria-hidden="true"
        />
      </button>
      {#if !approved && onAccept}
        <Button
          size="sm"
          class="h-7 shrink-0 px-2.5 text-xs"
          disabled={accepting || saving}
          data-testid={acceptTestid}
          onclick={() => void handleAccept()}
        >{m.system_grants_accept()}</Button>
      {/if}
    </div>
  {/if}

  {#if isExpanded}
    <div
      transition:slide={{ duration: collapsible ? 150 : 0 }}
      data-testid="plugin-grants-body"
      class={collapsible
        ? (compact ? "mb-3 overflow-hidden rounded-xl border border-hairline bg-background/40 px-3.5" : "border-t border-hairline px-4")
        : "space-y-2.5"}
    >
      {#if !compact || !grants.automations.length}
        <p
          class="m-0 text-xs font-medium text-muted-foreground {collapsible ? 'pt-3 pb-1' : ''}"
          data-testid="plugin-grants-count"
        >{grants.automations.length ? m.system_grants_count({ count: grants.automations.length }) : m.system_grants_no_automations()}</p>
      {/if}

      <div class={collapsible ? "divide-y divide-hairline" : "divide-y divide-hairline rounded-xl border border-hairline bg-card/60 px-3.5"}>
        {#if grants.firstTier.length}
          <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1.5 py-3" data-testid="plugin-grants-first">
            <div class="min-w-0 flex-1">
              <p class="m-0 text-[13px] font-medium text-foreground">{m.system_grants_first_tier_label()}</p>
              <p class="mt-0.5 mb-0 text-xs text-muted-foreground">{firstLine}</p>
            </div>
            <span class="shrink-0 rounded-full bg-muted/70 px-2 py-0.5 text-[11px] text-muted-foreground">
              {grants.builtin ? m.system_grants_first_tier_builtin() : m.system_grants_first_tier_third()}
            </span>
          </div>
        {/if}

        {#each grants.secondTier as item (item.output)}
          {@const help = secondHelp(item)}
          <div
            class="py-3"
            data-testid="plugin-grants-second"
            data-output={item.output}
            data-on={item.on ? "true" : "false"}
          >
            <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
              <div class="min-w-0 flex-1">
                <div class="flex flex-wrap items-center gap-1.5">
                  <span class="text-[13px] font-medium text-foreground">{secondName(item.output)}</span>
                  {#if help}
                    <HelpTip content={help} testid={`plugin-grants-second-${item.output}-help`} />
                  {/if}
                  <span
                    class="rounded-full bg-muted/60 px-1.5 py-0.5 text-[10px] font-normal text-muted-foreground"
                    data-testid="plugin-grants-default"
                  >{item.default ? m.system_grants_default_on() : m.system_grants_default_off()}</span>
                </div>
              </div>
              <Switch
                data-testid="plugin-grants-toggle"
                checked={item.on}
                disabled={saving}
                aria-label={m.system_grants_open_aria({ plugin: grants.name, output: secondName(item.output) })}
                onCheckedChange={(on) => void change({ output: item.output, on })}
              />
            </div>

            {#if grants.builtin && item.automations.length}
              <!-- 内置插件：第二档默认开，展示各条自动化的默认状态标签 -->
              <div class="mt-2 flex flex-wrap gap-1.5" data-testid="plugin-grants-automation-defaults">
                {#each item.automations as automationName (automationName)}
                  {@const defaultOn = grants.automations.find((a) => a.name === automationName)?.defaultEnabled}
                  <span class="rounded-md border border-hairline/80 bg-muted/30 px-1.5 py-0.5 text-[11px] text-muted-foreground">
                    {m.system_grants_automation_default({
                      automation: automationName,
                      state: defaultOn ? m.system_grants_default_on() : m.system_grants_default_off(),
                    })}
                  </span>
                {/each}
              </div>
            {/if}

            {#if item.output === "ask"}
              <div class="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1.5 text-xs text-muted-foreground" data-testid="plugin-grants-asks">
                <label class="inline-flex items-center gap-1.5">
                  <span>{m.system_grants_asks_limit()}</span>
                  <input
                    type="number"
                    min="0"
                    max={grants.asks.max}
                    placeholder={m.system_grants_asks_unlimited()}
                    class="h-6 w-16 rounded-md border border-hairline bg-background/60 px-1.5 text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                    data-testid="plugin-grants-asks-limit"
                    value={limitDraft !== null ? limitDraft : (asksUnlimited ? "" : String(grants.asks.limit ?? ""))}
                    disabled={saving}
                    oninput={(e) => {
                      const raw = (e.currentTarget as HTMLInputElement).value.trim();
                      limitDraft = raw === "" ? null : Number(raw);
                    }}
                    onchange={saveLimit}
                  />
                  {#if asksUnlimited}
                    <span
                      class="rounded-full bg-muted/60 px-1.5 py-0.5 text-[11px] font-medium text-foreground"
                      data-testid="plugin-grants-asks-unlimited"
                    >{m.system_grants_asks_unlimited()}</span>
                  {:else}
                    <span>{m.system_grants_asks_unit()}</span>
                  {/if}
                </label>
                {#if !asksUnlimited}
                  <Button
                    size="sm"
                    variant="ghost"
                    class="h-6 px-2 text-xs"
                    data-testid="plugin-grants-asks-set-unlimited"
                    disabled={saving}
                    onclick={() => {
                      limitDraft = null;
                      void change({ asksPerDay: 0 });
                    }}
                  >{m.system_grants_asks_set_unlimited()}</Button>
                {/if}
                <span class="text-hairline" aria-hidden="true">·</span>
                {#if grants.asks.broken}
                  <span class="text-warning" data-testid="plugin-grants-asks-today" data-broken="true">{m.system_grants_asks_broken({ name })}</span>
                {:else}
                  <span data-testid="plugin-grants-asks-today">{m.system_grants_asks_today({ count: grants.asks.today })}</span>
                {/if}
              </div>
            {/if}
          </div>
        {/each}

        {#if grants.methods}
          {@const games = [...new Set(grants.methods.entries.flatMap((e) => e.games))].join(" · ")}
          <div class="py-3" data-testid="plugin-grants-methods" data-on={grants.methods.on ? "true" : "false"}>
            <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
              <div class="min-w-0 flex-1">
                <div class="flex flex-wrap items-center gap-1.5">
                  <span class="text-[13px] font-medium text-foreground">{m.system_grants_methods({ games })}</span>
                  <span class="rounded-full bg-muted/60 px-1.5 py-0.5 text-[10px] font-normal text-muted-foreground">{m.system_grants_default_off()}</span>
                </div>
                <p class="mt-0.5 mb-0 text-xs leading-relaxed text-muted-foreground" data-testid="plugin-grants-methods-note">
                  {m.system_grants_methods_note({ name })}
                </p>
              </div>
              <Switch
                data-testid="plugin-grants-methods-toggle"
                checked={grants.methods.on}
                disabled={saving}
                aria-label={m.system_grants_methods_aria({ plugin: grants.name })}
                onCheckedChange={(on) => void change({ methods: on })}
              />
            </div>
          </div>
        {/if}

        {#if grants.tools.length}
          <div class="space-y-2 py-3">
            <p class="m-0 text-xs font-medium text-muted-foreground">{m.system_grants_tools_title()}</p>
            <ul class="m-0 list-none space-y-1.5 p-0">
              {#each grants.tools as tool (tool.name)}
                <li
                  class="flex flex-wrap items-center justify-between gap-2"
                  data-testid="plugin-grants-tool"
                  data-tool={tool.name}
                  data-state={tool.state}
                >
                  <div class="flex min-w-0 flex-wrap items-center gap-1.5">
                    <span class="text-[13px] text-foreground">{toolName(tool)}</span>
                    <code class="rounded bg-muted/60 px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">{tool.name}</code>
                    {#if tool.automations.length}
                      <HelpTip content={m.system_grants_by({ automations: tool.automations.join(" · ") })} />
                    {/if}
                  </div>
                  {#if tool.state === "allowed"}
                    <span class="text-xs text-muted-foreground">{m.system_grants_tool_allowed()}</span>
                  {:else if tool.state === "confirmed"}
                    <span class="flex items-center gap-2 text-xs text-muted-foreground">
                      <span>{m.system_grants_tool_confirmed()}</span>
                      <Button
                        size="sm"
                        variant="ghost"
                        class="h-6 px-2 text-xs"
                        data-testid="plugin-grants-tool-revoke"
                        disabled={saving}
                        onclick={() => void change({ revokeTool: tool.name })}
                      >{m.system_grants_tool_revoke()}</Button>
                    </span>
                  {:else}
                    <Button
                      size="sm"
                      variant="outline"
                      class="h-6 px-2 text-xs"
                      data-testid="plugin-grants-tool-confirm"
                      disabled={saving}
                      onclick={() => void change({ confirmTool: tool.name })}
                    >{m.system_grants_tool_confirm()}</Button>
                  {/if}
                </li>
              {/each}
            </ul>
          </div>
        {/if}

        {#if grants.skills.length}
          <div class="space-y-1.5 py-3" data-testid="plugin-grants-skills">
            <div class="flex items-center gap-1.5">
              <span class="text-xs font-medium text-foreground">{m.system_grants_skills({ count: grants.skills.length })}</span>
              <HelpTip content={m.system_grants_skills_help({ name })} testid="plugin-grants-skills-help" />
            </div>
            <div class="flex flex-wrap gap-1.5">
              {#each grants.skills as skill (skill.name)}
                <span class="rounded-md border border-hairline bg-muted/40 px-2 py-0.5 text-[11px] text-foreground">{skill.name}</span>
              {/each}
            </div>
          </div>
        {/if}

        {#if grants.network.length}
          <div class="space-y-1.5 py-3" data-testid="plugin-grants-network">
            <div class="flex items-center gap-1.5">
              <Globe class="size-3.5 text-muted-foreground" aria-hidden="true" />
              <span class="text-xs font-medium text-foreground">{m.system_grants_network()}</span>
              <HelpTip content={m.system_grants_network_help()} testid="plugin-grants-network-help" />
            </div>
            <div class="flex flex-wrap gap-1.5">
              {#each grants.network as host (host)}
                <span
                  class="rounded-md border border-hairline bg-muted/50 px-2 py-0.5 font-mono text-[11px] text-foreground"
                  data-testid="plugin-grants-network-host"
                >{host}</span>
              {/each}
            </div>
          </div>
        {/if}
      </div>
    </div>
  {/if}
</div>
