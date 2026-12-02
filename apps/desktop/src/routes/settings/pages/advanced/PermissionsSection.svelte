<script lang="ts">
  // 「设置 → 权限」（ADR 059 第 3 期）：一张权限表。上面一张总表：每个调用方 × 四档（只读 / 动本机 / 动游戏 / 对外），每一格是
  // 后端照真实的判断数出来的（不会页面写“允许”实际“先问”）。下面是能改的：她那一行（模式、按工具，原来在角色页 → 权限）、
  // 按游戏的两个开关（原来在「游戏列表」里）、同意过的网站、外部 Agent 每条连接的完全信任。
  import { onMount } from "svelte";
  import { ChevronRight } from "@lucide/svelte";
  import { m } from "$lib/paraglide/messages.js";
  import { companionName } from "$lib/stores/companion";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import SettingsRow from "$lib/components/settings/SettingsRow.svelte";
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import { Switch } from "$lib/components/ui/switch";
  import { Button } from "$lib/components/ui/button";
  import {
    agentSetPermissions, agentTools, toolGroupLabel, toolLabel,
    type AgentTool, type PermissionMode, type PermissionRule, type Permissions,
  } from "../../../../lib/agent";
  import {
    EFFECTS, externalAgents, permissionsOverview, revokeSite, setExternalTrust, setGamePermissions,
    type CallerRow, type Effect, type EffectCounts, type ExternalAgentRow, type GamePermissions, type OverviewRow,
  } from "../../../../lib/permissions";
  import { errText, settingsStore, toast } from "../../../../lib/stores/ui";
  import { pluginToolLabel } from "$lib/pluginUi";
  import PluginGrantPanel from "$lib/components/plugins/PluginGrantPanel.svelte";
  import { allPluginGrants, setPluginGrant, type PluginGrants } from "$lib/pluginGrants";

  const name = $derived($companionName);
  /** 工具的名字：插件的工具用插件给的。 */
  const label = (tool: string) => pluginToolLabel(tool) ?? toolLabel(tool);

  const effectNames: Record<Effect, string> = {
    read: m.system_permissions_effect_read(), local: m.system_permissions_effect_local(),
    game: m.system_permissions_effect_game(), external: m.system_permissions_effect_external(),
  };
  const callerName = (row: CallerRow): string => ({
    companion: name,
    automationPlayer: m.system_permissions_row_automation_player(),
    automationCompanion: m.system_permissions_row_automation_companion({ name }),
    automationPlugin: m.system_permissions_row_automation_plugin(),
    externalAgent: m.system_permissions_row_external(),
  })[row];

  const modes = $derived<{ id: PermissionMode; name: string; description: string }[]>([
    { id: "default", name: m.companion_agent_mode_default_name(), description: m.companion_agent_mode_default_desc() },
    { id: "allow-all", name: m.companion_agent_mode_allow_all_name(), description: m.companion_agent_mode_allow_all_desc() },
    { id: "read-only", name: m.companion_agent_mode_read_only_name(), description: m.companion_agent_mode_read_only_desc() },
  ]);
  const ruleNames: Record<PermissionRule | "default", string> = {
    default: m.companion_agent_rule_default(), allow: m.companion_agent_rule_allow(), ask: m.companion_agent_rule_ask(), deny: m.companion_agent_rule_deny(),
  };
  const actOptions = [
    { value: "ask", label: m.game_computer_use_ask(), description: m.game_computer_use_ask_desc() },
    { value: "allow", label: m.game_computer_use_allow(), description: m.game_computer_use_allow_desc() },
    { value: "deny", label: m.game_computer_use_deny(), description: m.game_computer_use_deny_desc() },
  ];

  let rows = $state<OverviewRow[]>([]);
  let permissions = $state<Permissions | null>(null);
  let games = $state<GamePermissions[]>([]);
  let sites = $state<string[]>([]);
  let agents = $state<ExternalAgentRow[]>([]);
  /** 插件带的自动化，每个插件一行（ADR 067 第 3 期；和插件页弹出来的说明同一份）。 */
  let pluginRows = $state<PluginGrants[]>([]);
  let tools = $state<AgentTool[]>([]);
  let loadError = $state("");
  let toolsError = $state("");
  let saving = $state(false);

  /** 一格怎么写：都一样就是那个结论；混着的写“按工具”（悬停看数）；没有能力的写“—”。自动化要问的是“保存时问”，插件带的是“要你确认”。 */
  function cell(counts: EffectCounts, saved: boolean, plugin = false): { text: string; kind: string } {
    const scoped = counts.scoped ?? 0;
    const kinds = [counts.allow > 0, counts.ask > 0, counts.deny > 0, scoped > 0].filter(Boolean).length;
    if (kinds === 0) return { text: m.system_permissions_cell_none(), kind: "none" };
    if (kinds > 1) return { text: m.system_permissions_cell_mixed(), kind: "mixed" };
    if (scoped > 0) return { text: m.system_permissions_cell_scoped(), kind: "scoped" };
    if (counts.allow > 0) return { text: m.system_permissions_cell_allow(), kind: "allow" };
    if (counts.ask > 0) return { text: plugin ? m.system_permissions_cell_plugin() : saved ? m.system_permissions_cell_saved() : m.system_permissions_cell_ask(), kind: "ask" };
    return { text: m.system_permissions_cell_deny(), kind: "deny" };
  }

  const groups = $derived.by(() => {
    const known = new Set(tools.map((tool) => tool.name));
    const extra: AgentTool[] = Object.keys(permissions?.rules ?? {}).filter((tool) => !known.has(tool)).map((tool) => ({
      name: tool, group: "app", description: m.companion_agent_tool_unavailable_desc(), sideEffects: [], defaultRule: "ask", rule: null, core: false,
    }));
    const map = new Map<string, AgentTool[]>();
    for (const tool of [...tools, ...extra]) {
      const list = map.get(tool.group) ?? [];
      list.push(tool);
      map.set(tool.group, list);
    }
    return [...map.entries()].map(([group, list]) => ({
      group, tools: list.sort((a, b) => Number(b.core) - Number(a.core) || a.name.localeCompare(b.name)),
    }));
  });
  const ruleCount = $derived(Object.keys(permissions?.rules ?? {}).length);

  /** 读整张表。`keepCompanion`：她那一行刚存过，用存完回来的那份，不拿表里的覆盖（总表照新的规则重算）。 */
  async function reload(keepCompanion = false) {
    try {
      const overview = await permissionsOverview();
      rows = overview.rows;
      if (!keepCompanion) permissions = overview.companion;
      games = overview.games;
      sites = overview.sites;
      agents = await externalAgents();
      pluginRows = await allPluginGrants();
      loadError = "";
    } catch (error) {
      loadError = m.companion_agent_permissions_load_failed({ error: errText(error) });
    }
  }

  onMount(() => {
    let disposed = false;
    void reload();
    void agentTools().then((list) => { if (!disposed) tools = list; })
      .catch((error) => { if (!disposed) toolsError = m.companion_agent_tools_load_failed({ error: errText(error) }); });
    return () => { disposed = true; };
  });

  async function savePermissions(next: Permissions, message: string) {
    if (saving) return;
    saving = true;
    try {
      permissions = await agentSetPermissions(next);
      const saved = permissions;
      settingsStore.update((s) => s && { ...s, agent: { hiddenAutomations: [], ...s.agent, permissions: saved } });
      toast(true, message);
      void reload(true);
    } catch (error) {
      toast(false, m.companion_save_failed({ error: errText(error) }));
    } finally {
      saving = false;
    }
  }

  function setMode(mode: PermissionMode) {
    if (!permissions || permissions.mode === mode) return;
    void savePermissions({ ...$state.snapshot(permissions), mode }, m.companion_agent_mode_saved({ mode: String(modes.find((item) => item.id === mode)?.name) }));
  }

  function setRule(tool: string, value: string) {
    if (!permissions) return;
    const current = $state.snapshot(permissions);
    const rules = { ...current.rules };
    if (value === "default") delete rules[tool];
    else rules[tool] = value as PermissionRule;
    void savePermissions({ ...current, rules }, m.companion_agent_rule_saved({ tool: label(tool), rule: ruleNames[value as PermissionRule | "default"] }));
  }

  async function saveGame(game: GamePermissions, change: Partial<GamePermissions>) {
    const next = { ...game, ...change };
    try {
      await setGamePermissions(next.id, next.automationInput, next.act);
      games = games.map((g) => (g.id === next.id ? next : g));
      toast(true, m.system_permissions_game_saved({ game: next.name }));
    } catch (error) {
      toast(false, m.companion_save_failed({ error: errText(error) }));
    }
  }

  async function revoke(site: string) {
    try {
      await revokeSite(site);
      sites = sites.filter((s) => s !== site);
      toast(true, m.system_permissions_site_revoked({ site }));
    } catch (error) {
      toast(false, m.companion_save_failed({ error: errText(error) }));
    }
  }

  async function trust(row: ExternalAgentRow, trusted: boolean) {
    try {
      await setExternalTrust(row.connection, row.agent, trusted);
      agents = agents.map((a) => (a.connection === row.connection ? { ...a, fullTrust: trusted } : a));
      toast(true, trusted ? m.system_permissions_trust_on({ agent: row.agent }) : m.system_permissions_trust_off({ agent: row.agent }));
    } catch (error) {
      toast(false, m.companion_save_failed({ error: errText(error) }));
    }
  }

  function seen(ms: number | null): string {
    return ms ? new Date(ms).toLocaleString() : "";
  }
</script>

<div class="space-y-6" data-testid="permissions-page">
  <SettingsSection title={m.system_permissions_title()} description={m.system_permissions_description()} id="permissions-overview-title">
    {#if loadError}<p role="alert" class="my-3 text-xs text-destructive">{loadError}</p>{/if}
    <div class="overflow-x-auto py-2">
      <table class="w-full min-w-[34rem] border-collapse text-left text-[13px]" data-testid="permissions-overview">
        <thead>
          <tr class="text-xs text-muted-foreground">
            <th class="py-1.5 pr-3 font-medium">{m.system_permissions_col_caller()}</th>
            {#each EFFECTS as effect (effect)}<th class="px-2 py-1.5 font-medium">{effectNames[effect]}</th>{/each}
          </tr>
        </thead>
        <tbody>
          {#each rows as row (row.caller)}
            <tr class="border-t border-hairline" data-testid={`permissions-row-${row.caller}`}>
              <th scope="row" class="py-2 pr-3 font-medium text-foreground">{callerName(row.caller)}</th>
              {#each EFFECTS as effect (effect)}
                {@const c = cell(row.effects[effect], row.note === "saved", row.note === "plugin")}
                <td class="px-2 py-2" data-testid={`permissions-cell-${row.caller}-${effect}`} data-kind={c.kind}
                  title={m.system_permissions_cell_counts({ allow: row.effects[effect].allow, ask: row.effects[effect].ask, deny: row.effects[effect].deny, scoped: row.effects[effect].scoped ?? 0 })}>
                  <span class={c.kind === "deny" ? "text-destructive" : c.kind === "allow" ? "text-foreground" : "text-muted-foreground"}>{c.text}</span>
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <p class="mt-1 mb-2 text-[11px] leading-relaxed text-muted-foreground">{m.system_permissions_overview_note({ name })}</p>
  </SettingsSection>

  {#if permissions}
    {@const current = permissions}
    <SettingsSection title={m.system_permissions_companion_title({ name })} description={m.system_permissions_companion_desc({ name })} id="permissions-companion">
      <div data-testid="permissions-companion">
        <SettingsRow label={m.companion_agent_permission_mode_label()} description={m.companion_agent_permission_mode_desc()} stacked>
          {#snippet control()}
            <div class="grid grid-cols-1 gap-2 sm:grid-cols-3" role="group" aria-label={m.companion_agent_permission_mode_label()}>
              {#each modes as mode (mode.id)}
                {@const active = current.mode === mode.id}
                <button type="button" data-testid={`agent-mode-${mode.id}`} aria-pressed={active} disabled={saving}
                  class="rounded-xl border px-3 py-2.5 text-left transition-colors hover:bg-muted/60 disabled:opacity-60 {active ? 'border-primary bg-primary/8' : 'border-hairline'}"
                  onclick={() => setMode(mode.id)}>
                  <p class="m-0 text-[13px] font-semibold {active ? 'text-primary' : 'text-foreground'}">{mode.name}</p>
                  <p class="mt-1 mb-0 text-[11px] leading-relaxed text-muted-foreground">{mode.description}</p>
                </button>
              {/each}
            </div>
          {/snippet}
        </SettingsRow>
        <details class="group/rules py-2" data-testid="agent-rules">
          <summary class="flex cursor-pointer list-none items-center gap-1.5 text-sm font-semibold text-foreground">
            <ChevronRight class="size-4 text-muted-foreground transition-transform group-open/rules:rotate-90" />
            {m.companion_agent_rules_title()}
            <span class="ml-1 text-xs font-normal text-muted-foreground">{m.companion_agent_rules_custom_count({ count: ruleCount })}</span>
          </summary>
          <p class="mt-1.5 mb-3 text-xs leading-relaxed text-muted-foreground">{m.companion_agent_rules_hint()}</p>
          {#if toolsError}<p role="alert" class="mb-3 text-xs text-destructive">{toolsError}</p>{/if}
          <div class="space-y-4">
            {#each groups as group (group.group)}
              <SettingsSection title={toolGroupLabel(group.group)} id={`agent-tools-${group.group}`}>
                {#each group.tools as tool (tool.name)}
                  {@const value = current.rules[tool.name] ?? "default"}
                  <div class="flex items-center justify-between gap-4 py-2.5" data-testid="agent-rule" data-tool={tool.name}>
                    <div class="min-w-0">
                      <p class="m-0 flex flex-wrap items-baseline gap-x-2 text-[13px]">
                        <span class="font-medium text-foreground">{label(tool.name)}</span>
                        <span class="font-mono text-[11px] text-muted-foreground">{tool.name}</span>
                        {#if !tool.core}<span class="rounded border border-hairline px-1 text-[10px] text-muted-foreground" title={m.companion_agent_tool_on_demand_title()}>{m.companion_agent_tool_on_demand()}</span>{/if}
                      </p>
                      {#if tool.description}<p class="mt-0.5 mb-0 line-clamp-2 text-xs text-muted-foreground">{tool.description}</p>{/if}
                    </div>
                    <div class="flex shrink-0 items-center gap-2">
                      <span class="hidden text-[11px] text-muted-foreground sm:inline" data-testid="agent-rule-default">{m.companion_agent_rule_default_value({ rule: ruleNames[tool.defaultRule] })}</span>
                      <SelectField class="w-28" size="sm" ariaLabel={m.companion_agent_rule_aria({ tool: label(tool.name) })} {value} disabled={saving}
                        options={(["default", "allow", "ask", "deny"] as const).map((option) => ({ value: option, label: ruleNames[option] }))}
                        onchange={(next) => setRule(tool.name, next)} />
                    </div>
                  </div>
                {/each}
              </SettingsSection>
            {/each}
          </div>
        </details>
      </div>
    </SettingsSection>
  {/if}

  <SettingsSection title={m.system_permissions_games_title()} description={m.system_permissions_games_desc({ name })} id="permissions-games">
    {#each games as game (game.id)}
      <div class="flex flex-wrap items-center justify-between gap-3 py-2.5" data-testid={`permissions-game-${game.id}`}>
        <span class="min-w-0 flex-1 text-[13px] font-medium text-foreground">{game.name}</span>
        <label class="flex items-center gap-2 text-xs text-muted-foreground" title={m.game_allow_automation_input_desc()}>
          {m.game_allow_automation_input()}
          <Switch data-testid="permissions-game-input" checked={game.automationInput}
            aria-label={m.system_permissions_game_input_aria({ game: game.name })}
            onCheckedChange={(checked) => void saveGame(game, { automationInput: checked })} />
        </label>
        <label class="flex items-center gap-2 text-xs text-muted-foreground" title={m.game_computer_use_help()}>
          {m.game_computer_use_label({ companion: name })}
          <SelectField class="w-28" size="sm" testid="permissions-game-act" ariaLabel={m.system_permissions_game_act_aria({ game: game.name, companion: name })}
            value={game.act} options={actOptions} disabled={!game.automationInput} onchange={(v) => void saveGame(game, { act: v as PermissionRule })} />
        </label>
        {#if !game.automationInput}
          <!-- “允许自动化输入”关着时谁都不能往里按键，“让她操作”这一项不起作用（判断不变，只是标出来） -->
          <p class="m-0 w-full text-right text-[11px] text-muted-foreground" data-testid="permissions-game-act-off">{m.system_permissions_game_act_off({ companion: name })}</p>
        {/if}
      </div>
    {/each}
  </SettingsSection>

  <SettingsSection title={m.system_permissions_sites_title()} description={m.system_permissions_sites_desc({ name })} id="permissions-sites">
    {#if sites.length === 0}
      <p class="my-3 text-xs text-muted-foreground" data-testid="permissions-sites-empty">{m.system_permissions_sites_empty()}</p>
    {/if}
    {#each sites as site (site)}
      <div class="flex items-center justify-between gap-3 py-2" data-testid="permissions-site" data-site={site}>
        <span class="font-mono text-[13px] text-foreground">{site}</span>
        <Button size="sm" variant="ghost" class="text-muted-foreground" data-testid="permissions-site-revoke" onclick={() => void revoke(site)}>{m.system_permissions_site_revoke()}</Button>
      </div>
    {/each}
  </SettingsSection>

  <SettingsSection title={m.system_permissions_plugins_title()} description={m.system_permissions_plugins_desc({ name })} id="permissions-plugins">
    {#if pluginRows.length === 0}
      <p class="my-3 text-xs text-muted-foreground" data-testid="permissions-plugins-empty">{m.system_permissions_plugins_empty()}</p>
    {/if}
    {#each pluginRows as row, i (row.plugin)}
      <div class="space-y-2 py-3" data-testid="permissions-plugin" data-plugin-id={row.plugin}>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <p class="m-0 text-[13px] font-medium text-foreground">
            {row.name}
            <span class="ml-1 text-[11px] font-normal text-muted-foreground">{row.builtin ? m.system_grants_builtin() : m.system_grants_third_party()}{#if row.automations.length} · {m.system_grants_count({ count: row.automations.length })}{/if}</span>
          </p>
          {#if !row.accepted && !row.builtin}
            <Button size="sm" class="h-7 px-2 text-xs" data-testid="permissions-plugin-accept"
              onclick={() => void setPluginGrant(row.plugin, { accept: true }).then((next) => (pluginRows[i] = next)).catch((error) => toast(false, m.system_grants_failed({ error: errText(error) })))}>{m.system_grants_accept()}</Button>
          {:else if !row.builtin}
            <span class="text-[11px] text-muted-foreground">{m.system_grants_accepted()}</span>
          {/if}
        </div>
        <PluginGrantPanel grants={row} compact onchange={(next) => (pluginRows[i] = next)} />
      </div>
    {/each}
  </SettingsSection>

  <SettingsSection title={m.system_permissions_external_title()} description={m.system_permissions_external_desc()} id="permissions-external">
    {#if agents.length === 0}
      <p class="my-3 text-xs text-muted-foreground" data-testid="permissions-external-empty">{m.system_permissions_external_empty()}</p>
    {/if}
    {#each agents as agent (agent.connection)}
      <div class="flex items-center justify-between gap-3 py-2.5" data-testid="permissions-external-agent" data-connection={agent.connection}>
        <div class="min-w-0">
          <p class="m-0 text-[13px] font-medium text-foreground">{agent.agent}</p>
          <p class="mt-0.5 mb-0 text-[11px] text-muted-foreground">
            <span class="font-mono">{agent.connection}</span>{#if agent.lastSeenMs} · {m.system_permissions_external_last_seen({ time: seen(agent.lastSeenMs) })}{/if} · {agent.kept ? m.system_permissions_external_kept() : m.system_permissions_external_session_only()}
          </p>
        </div>
        <label class="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
          {m.system_permissions_external_trust()}
          <Switch data-testid="permissions-external-trust" checked={agent.fullTrust}
            aria-label={m.system_permissions_external_trust_aria({ agent: agent.agent, connection: agent.connection })}
            onCheckedChange={(checked) => void trust(agent, checked)} />
        </label>
      </div>
    {/each}
  </SettingsSection>
</div>
