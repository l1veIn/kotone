<script lang="ts">
  // 插件带的自动化能做什么（ADR 067 第 3 期）：插件页弹出来的说明（PluginGrantDialog）、插件页「设置」里那一块、「设置 → 权限」里
  // 每个插件那一行都是这一个组件，照后端同一份数据画（`plugin_automation_grants`），所以三处内容一样：
  //   这个插件带 N 条自动化，会用到：
  //     · 说一句、弹卡片 …… 装上就允许（内置：允许）
  //     · 发到游戏聊天 …… 默认关 [打开]（内置：默认开 [关掉]）
  //     · 叫{名字}（会花钱，每天最多 N 次）…… 默认关 [打开]；每天最多 [20] 次 · 今天已经叫了 N 次
  //   它带的自动化还要用这些，要你一条条确认：工具名 [确认]
  //   它还带 N 个技能……（有才显示）／它会连这些网站（Kotone 管不住）：……（有才显示）
  import { m } from "$lib/paraglide/messages.js";
  import { companionName } from "$lib/stores/companion";
  import { errText, toast } from "$lib/stores/ui";
  import { Button } from "$lib/components/ui/button";
  import { Switch } from "$lib/components/ui/switch";
  import {
    PROGRAM_INPUT, setPluginGrant, type FirstTierOutput, type GrantChange, type PluginGrants, type SecondTierOutput,
  } from "$lib/pluginGrants";

  let { grants, onchange, compact = false }: {
    grants: PluginGrants;
    onchange?: (next: PluginGrants) => void;
    /** 「设置 → 权限」里：标题行不重复写插件名。 */
    compact?: boolean;
  } = $props();

  const name = $derived($companionName);
  let saving = $state(false);
  let limitDraft = $state<number | null>(null);

  const firstNames: Record<FirstTierOutput, () => string> = {
    say: () => m.system_grants_output_say(),
    danmaku: () => m.system_grants_output_danmaku(),
    card: () => m.system_grants_output_card(),
    ask_player: () => m.system_grants_output_ask_player(),
    "overlay.draw": () => m.system_grants_output_overlay(),
  };
  function secondName(output: SecondTierOutput): string {
    if (output === "game_chat.send") return m.system_grants_output_game_chat();
    if (output === "game_voice.say") return m.system_grants_output_game_voice();
    return m.system_grants_output_ask({ name, limit: grants.asks.limit });
  }
  const firstLine = $derived(grants.firstTier.map((f) => firstNames[f.output]?.() ?? f.output).join(" · "));

  async function change(next: GrantChange) {
    if (saving) return;
    saving = true;
    try {
      const updated = await setPluginGrant(grants.plugin, next);
      onchange?.(updated);
      if (next.asksPerDay !== undefined) toast(true, m.system_grants_asks_saved({ limit: updated.asks.limit }));
    } catch (error) {
      toast(false, m.system_grants_failed({ error: errText(error) }));
    } finally {
      saving = false;
    }
  }

  function saveLimit() {
    const value = limitDraft;
    limitDraft = null;
    if (value === null || !Number.isFinite(value)) return;
    const limit = Math.max(0, Math.min(grants.asks.max, Math.round(value)));
    if (limit !== grants.asks.limit) void change({ asksPerDay: limit });
  }

  const toolName = (tool: { name: string; title: string }) =>
    tool.name === PROGRAM_INPUT ? m.system_grants_program_input() : tool.title || tool.name;
</script>

<div class="space-y-2 text-[13px] text-foreground" data-testid="plugin-grants" data-plugin-id={grants.plugin}
  data-accepted={grants.accepted ? "true" : "false"}>
  {#if !compact || !grants.automations.length}
    <p class="m-0 font-medium" data-testid="plugin-grants-count">{grants.automations.length ? m.system_grants_count({ count: grants.automations.length }) : m.system_grants_no_automations()}</p>
  {/if}
  <ul class="m-0 list-none space-y-1.5 p-0">
    {#if grants.firstTier.length}
      <li class="flex flex-wrap items-center justify-between gap-2" data-testid="plugin-grants-first">
        <span>· {firstLine}</span>
        <span class="text-xs text-muted-foreground">{grants.builtin ? m.system_grants_first_tier_builtin() : m.system_grants_first_tier_third()}</span>
      </li>
    {/if}
    {#each grants.secondTier as item (item.output)}
      <li class="flex flex-wrap items-center justify-between gap-2" data-testid="plugin-grants-second" data-output={item.output}
        data-on={item.on ? "true" : "false"} title={m.system_grants_by({ automations: item.automations.join(" · ") })}>
        <span>· {secondName(item.output)}</span>
        <span class="flex items-center gap-2 text-xs text-muted-foreground">
          <span data-testid="plugin-grants-default">{item.default ? m.system_grants_default_on() : m.system_grants_default_off()}</span>
          <Switch data-testid="plugin-grants-toggle" checked={item.on} disabled={saving}
            aria-label={m.system_grants_open_aria({ plugin: grants.name, output: secondName(item.output) })}
            onCheckedChange={(on) => void change({ output: item.output, on })} />
        </span>
      </li>
      {#if grants.builtin}
        <!-- 内置插件：第二档默认开，开不开看每条自动化自己的开关（ADR 067：每条自动化自己定默认，写明） -->
        <li class="pl-3 text-xs text-muted-foreground" data-testid="plugin-grants-automation-defaults">
          {item.automations.map((n) => m.system_grants_automation_default({
            automation: n,
            state: grants.automations.find((a) => a.name === n)?.defaultEnabled ? m.system_grants_default_on() : m.system_grants_default_off(),
          })).join(" · ")}
        </li>
      {/if}
      {#if item.output === "ask"}
        <li class="flex flex-wrap items-center gap-2 pl-3 text-xs text-muted-foreground" data-testid="plugin-grants-asks">
          <label class="flex items-center gap-1.5">
            {m.system_grants_asks_limit({ name })}
            <input type="number" min="0" max={grants.asks.max} class="h-6 w-16 rounded-md border border-hairline bg-transparent px-1.5 text-xs text-foreground"
              data-testid="plugin-grants-asks-limit" value={limitDraft ?? grants.asks.limit} disabled={saving}
              oninput={(e) => (limitDraft = Number((e.currentTarget as HTMLInputElement).value))}
              onchange={saveLimit} />
            {m.system_grants_asks_unit()}
          </label>
          {#if grants.asks.broken}
            <span data-testid="plugin-grants-asks-today" data-broken="true">{m.system_grants_asks_broken({ name })}</span>
          {:else}
            <span data-testid="plugin-grants-asks-today">{m.system_grants_asks_today({ count: grants.asks.today })}</span>
          {/if}
        </li>
      {/if}
    {/each}
  </ul>
  {#if grants.methods}
    {@const games = [...new Set(grants.methods.entries.flatMap((e) => e.games))].join(" · ")}
    <!-- 第三方登记的入口方法：单独一个开关，默认关（ADR 067 第 3 期审查后，待玩家定） -->
    <div class="space-y-1 pt-1" data-testid="plugin-grants-methods" data-on={grants.methods.on ? "true" : "false"}>
      <div class="flex flex-wrap items-center justify-between gap-2">
        <span>· {m.system_grants_methods({ games })}</span>
        <span class="flex items-center gap-2 text-xs text-muted-foreground">
          <span>{m.system_grants_default_off()}</span>
          <Switch data-testid="plugin-grants-methods-toggle" checked={grants.methods.on} disabled={saving}
            aria-label={m.system_grants_methods_aria({ plugin: grants.name })}
            onCheckedChange={(on) => void change({ methods: on })} />
        </span>
      </div>
      <p class="m-0 pl-3 text-xs text-muted-foreground" data-testid="plugin-grants-methods-note">{m.system_grants_methods_note({ name })}</p>
    </div>
  {/if}
  {#if grants.tools.length}
    <p class="m-0 mt-2 text-xs text-muted-foreground">{m.system_grants_tools_title()}</p>
    <ul class="m-0 list-none space-y-1 p-0">
      {#each grants.tools as tool (tool.name)}
        <li class="flex flex-wrap items-center justify-between gap-2" data-testid="plugin-grants-tool" data-tool={tool.name} data-state={tool.state}
          title={m.system_grants_by({ automations: tool.automations.join(" · ") })}>
          <span>· {toolName(tool)} <span class="font-mono text-[11px] text-muted-foreground">{tool.name}</span></span>
          {#if tool.state === "allowed"}
            <span class="text-xs text-muted-foreground">{m.system_grants_tool_allowed()}</span>
          {:else if tool.state === "confirmed"}
            <span class="flex items-center gap-2 text-xs text-muted-foreground">
              {m.system_grants_tool_confirmed()}
              <Button size="sm" variant="ghost" class="h-6 px-2 text-xs" data-testid="plugin-grants-tool-revoke" disabled={saving}
                onclick={() => void change({ revokeTool: tool.name })}>{m.system_grants_tool_revoke()}</Button>
            </span>
          {:else}
            <Button size="sm" variant="outline" class="h-6 px-2 text-xs" data-testid="plugin-grants-tool-confirm" disabled={saving}
              onclick={() => void change({ confirmTool: tool.name })}>{m.system_grants_tool_confirm()}</Button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if grants.skills.length}
    <p class="m-0 mt-2 text-xs text-muted-foreground" data-testid="plugin-grants-skills">
      {m.system_grants_skills({ count: grants.skills.length, name })}{grants.skills.map((s) => s.name).join(" · ")}
    </p>
  {/if}
  {#if grants.network.length}
    <p class="m-0 text-xs text-muted-foreground" data-testid="plugin-grants-network">{m.system_grants_network()}{grants.network.join(" · ")}</p>
  {/if}
</div>
