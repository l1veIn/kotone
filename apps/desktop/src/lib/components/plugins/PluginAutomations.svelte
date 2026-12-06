<script lang="ts">
  // 插件页「设置」里“这个插件带的自动化”（ADR 067 第 2 期；066 第 2 期给它留的位置，在清单声明的设置表单下面）：和「自动化」页
  // 按插件分组那一块是同一份列表（`automation_saved_list` 里带 `instance` 的），每条能开关、能调参数。看源码、改源码去「自动化」页。
  // 这个插件不带自动化时整块不显示（位置还在，`plugin-automations-slot` 藏着）。
  import { onMount } from "svelte";
  import { ArrowRight } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import PluginAutomationItem from "$lib/components/plugins/PluginAutomationItem.svelte";
  import { listSaved, pluginAutomations, subscribeAutomations, type Automation } from "$lib/automation";
  import PluginGrantPanel from "$lib/components/plugins/PluginGrantPanel.svelte";
  import { pluginGrants, setPluginGrant, type PluginGrants } from "$lib/pluginGrants";
  import { errText, toast } from "$lib/stores/ui";
  import { openTarget } from "$lib/stores/navigation";
  import { m } from "$lib/paraglide/messages.js";

  let { plugin }: { plugin: string } = $props();
  let items = $state<Automation[]>([]);
  /** 它带的自动化能做什么（ADR 067 第 3 期：和弹出来的说明、「设置 → 权限」那一行同一份）。 */
  let grants = $state<PluginGrants | null>(null);
  let version = 0;

  async function refresh() {
    const current = ++version;
    try {
      const saved = await listSaved();
      if (current === version) items = pluginAutomations(saved.automations, plugin);
    } catch {
      if (current === version) items = [];
    }
    try {
      const next = await pluginGrants(plugin);
      if (current === version) grants = next;
    } catch {
      if (current === version) grants = null;
    }
  }

  async function accept() {
    if (!grants) return;
    try {
      grants = await setPluginGrant(grants.plugin, { accept: true });
    } catch (error) {
      toast(false, m.system_grants_failed({ error: errText(error) }));
    }
  }

  $effect(() => {
    void plugin;
    void refresh();
  });

  onMount(() => {
    let off: (() => void) | null = null;
    let disposed = false;
    void subscribeAutomations(() => void refresh()).then((fn) => { if (disposed) fn(); else off = fn; });
    return () => { disposed = true; version++; off?.(); };
  });
</script>

<div data-testid="plugin-automations-slot" hidden={!items.length}>
  {#if items.length}
    <section class="ui-scope mx-auto w-full max-w-3xl space-y-2 px-6 pt-6 text-foreground" data-testid="plugin-automations" data-plugin-id={plugin}>
      <div class="flex flex-wrap items-end justify-between gap-2">
        <div>
          <h2 class="m-0 text-sm font-semibold text-foreground">{m.system_plugin_automations_title()}</h2>
          <p class="mt-0.5 mb-0 text-xs text-muted-foreground">{m.system_plugin_automations_hint()}</p>
        </div>
        <Button size="sm" variant="ghost" class="h-7 gap-1 px-2 text-xs" data-testid="plugin-automations-open"
          onclick={() => openTarget({ page: "automation", tab: "rules", anchor: `plugin:${plugin}` })}>{m.system_plugin_automations_open()}<ArrowRight class="size-3.5" /></Button>
      </div>
      <ul class="m-0 list-none divide-y divide-hairline overflow-hidden rounded-2xl border border-hairline bg-card/70 p-0">
        {#each items as item (item.id)}
          <PluginAutomationItem {item} onChanged={() => void refresh()} />
        {/each}
      </ul>
      {#if grants}
        <!-- 它们能做什么：两档、叫她每天最多几次 · 今天叫了几次、要确认的工具（和「设置 → 权限」那一行一样） -->
        <div class="rounded-2xl border border-hairline bg-card/70 px-4 py-3" data-testid="plugin-automations-grants">
          <div class="mb-2 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
            <span data-testid="plugin-grants-state">{grants.accepted || grants.builtin ? m.system_grants_accepted() : m.system_grants_not_accepted()}</span>
            {#if !grants.accepted && !grants.builtin}
              <Button size="sm" class="h-7 px-2 text-xs" data-testid="plugin-grants-accept" onclick={() => void accept()}>{m.system_grants_accept()}</Button>
            {/if}
          </div>
          <PluginGrantPanel {grants} onchange={(next) => (grants = next)} />
        </div>
      {/if}
    </section>
  {/if}
</div>
