<script lang="ts">
  // 走插件桥的内置插件点开以后（ADR 066、ADR 069 第 4 期：游戏库是第一个）：整块放它清单里的页面（MCP App，fullscreen；
  // 页面从插件 crate 里读，宿主按 iframe 绑定这个插件，页面调工具记为玩家在页面上点的）。有好几页时上面一排切换。
  // 插件关着时一句话指到「插件」里的开关（和第三方插件一样）。左侧栏的「游戏列表」也用它放游戏库的页面（GameLibraryPage.svelte）。
  // 页面里的“改设置”（`ui/open-link` 到 `ui://kotone/<插件>/settings`，ADR 070 第 1 期：语音输入的两页）打开插件页的设置；
  // 链到本插件另一页的切到那一页。打开时带了 `page`（设置里点了“重新登录”、清单写了登录页，第 4 步 4b）也切到那一页。
  import McpAppFrame from "./McpAppFrame.svelte";
  import { pluginEnabled } from "$lib/plugins";
  import { bridgeOf, settingsUri, type PluginPageProps } from "$lib/pluginUi";
  import { settingsStore } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  let { plugin, open = null, openSettings }: PluginPageProps = $props();
  const id = $derived(plugin.manifest.id);
  const on = $derived(pluginEnabled($settingsStore, plugin.manifest));
  const pages = $derived(bridgeOf(plugin)?.pages ?? []);
  let pageUri = $state<string | null>(null);
  const shown = $derived(pages.find((p) => p.uri === pageUri)?.uri ?? pages[0]?.uri ?? null);
  function openPage(uri: string) {
    if (uri === settingsUri(id)) openSettings?.();
    else if (pages.some((p) => p.uri === uri)) pageUri = uri;
  }
  $effect(() => {
    const want = open?.params.page;
    if (typeof want === "string") openPage(want);
  });
</script>

<div class="flex min-h-full flex-col" data-testid="bridge-plugin-page" data-plugin-id={id}>
  {#if !on}
    <p class="m-0 px-6 py-8 text-sm text-muted-foreground" data-testid="bridge-plugin-off">{m.system_mcp_off_note()}</p>
  {:else if shown}
    {#if pages.length > 1}
      <div class="flex flex-wrap gap-1 px-4 pt-2 text-xs" role="tablist">
        {#each pages as page (page.uri)}
          <button type="button" role="tab" aria-selected={page.uri === shown}
            data-testid="bridge-plugin-tab" data-uri={page.uri}
            class="rounded-md px-2 py-1 {page.uri === shown ? 'bg-muted font-medium text-foreground' : 'text-muted-foreground hover:text-foreground'}"
            onclick={() => (pageUri = page.uri)}>{page.title}</button>
        {/each}
      </div>
    {/if}
    {#key shown}
      <div class="min-h-0 flex-1" data-testid="bridge-plugin-app" data-uri={shown}>
        <McpAppFrame uri={shown} pluginId={id} displayMode="fullscreen" onOpenPage={openPage} />
      </div>
    {/key}
  {/if}
</div>
