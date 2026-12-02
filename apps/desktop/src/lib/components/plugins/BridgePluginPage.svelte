<script lang="ts">
  // 走插件桥的内置插件点开以后（ADR 066、ADR 069 第 4 期：游戏库是第一个）：整块放它清单里的页面（MCP App，fullscreen；
  // 页面从插件 crate 里读，宿主按 iframe 绑定这个插件，页面调工具记为玩家在页面上点的）。有好几页时上面一排切换。
  // 插件关着时一句话指到「插件」里的开关（和第三方插件一样）。左侧栏的「游戏列表」也用它放游戏库的页面（GameLibraryPage.svelte）。
  import McpAppFrame from "./McpAppFrame.svelte";
  import { pluginEnabled } from "$lib/plugins";
  import { bridgeOf, type PluginPageProps } from "$lib/pluginUi";
  import { settingsStore } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  let { plugin }: PluginPageProps = $props();
  const id = $derived(plugin.manifest.id);
  const on = $derived(pluginEnabled($settingsStore, plugin.manifest));
  const pages = $derived(bridgeOf(plugin)?.pages ?? []);
  let pageUri = $state<string | null>(null);
  const shown = $derived(pages.find((p) => p.uri === pageUri)?.uri ?? pages[0]?.uri ?? null);
</script>

<div class="flex min-h-full flex-col" data-testid="bridge-plugin-page" data-plugin-id={id}>
  {#if !on}
    <p class="m-0 px-6 py-8 text-sm text-muted-foreground" data-testid="bridge-plugin-off">{m.system_mcp_off_note()}</p>
  {:else if shown}
    {#if pages.length > 1}
      <div class="flex flex-wrap gap-1 px-4 pt-2 text-xs" role="tablist">
        {#each pages as page (page.uri)}
          <button type="button" role="tab" aria-selected={page.uri === shown}
            class="rounded-md px-2 py-1 {page.uri === shown ? 'bg-muted font-medium text-foreground' : 'text-muted-foreground hover:text-foreground'}"
            onclick={() => (pageUri = page.uri)}>{page.title}</button>
        {/each}
      </div>
    {/if}
    {#key shown}
      <div class="min-h-0 flex-1" data-testid="bridge-plugin-app" data-uri={shown}>
        <McpAppFrame uri={shown} pluginId={id} displayMode="fullscreen" />
      </div>
    {/key}
  {/if}
</div>
