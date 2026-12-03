<script lang="ts">
  // 走插件桥的内置插件点开以后（ADR 066、ADR 069 第 4 期：游戏库是第一个）：整块放它清单里的页面（MCP App，fullscreen；
  // 页面从插件 crate 里读，宿主按 iframe 绑定这个插件，页面调工具记为玩家在页面上点的）。有好几页时上面一排切换。
  // 插件关着时一句话指到「插件」里的开关（和第三方插件一样）。左侧栏的「游戏列表」也用它放游戏库的页面（GameLibraryPage.svelte）。
  // 页面里的“改设置”（`ui/open-link` 到 `ui://kotone/<插件>/settings`，ADR 070 第 1 期：语音输入的两页）打开插件页的设置；
  // 链到本插件另一页的切到那一页。打开时带了 `page`（设置里点了“重新登录”、清单写了登录页，第 4 步 4b）也切到那一页。
  // 数据开关开着、插件却报它现在用不了（新宿主的 `sources`，插件经桥的 `source_status` 报的，第 4 步 5b：原神没找到 BetterGI、
  // 开不了接收通知的端口）：页面上面一行写明哪个用不了、为什么（插件写的字照它的翻译换；“一句（细节）”只换括号前面的）。插件好了会再报，
  // 这一行跟着消失。没动过的数据开关照清单的默认算开没开（默认关的不算开着）。
  import { onMount } from "svelte";
  import McpAppFrame from "./McpAppFrame.svelte";
  import { listPluginHost, onPluginHostStatus, pluginEnabled, sourceEnabled, type PluginHostStatus } from "$lib/plugins";
  import { pluginMessagesOf, sourceReasonText } from "$lib/pluginI18n";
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

  /** 新宿主报的这个插件的状态（数据开关可用不可用）。 */
  let host = $state<PluginHostStatus | null>(null);
  /** 开着、却用不了的数据开关：（名字，原因）。开没开照设置（没动过的照清单的默认，默认关的不算开着）。 */
  const unavailable = $derived((host?.sources ?? [])
    .filter((s) => !s.available && sourceEnabled($settingsStore, plugin.manifest, s.source))
    .map((s) => {
      const name = plugin.manifest.sources.find((d) => d.id === s.source)?.name ?? s.source;
      return { source: s.source, name, reason: s.reason ? sourceReasonText(pluginMessagesOf(plugin), s.reason) : "" };
    }));
  onMount(() => {
    let gone = false;
    void listPluginHost().then((list) => { if (!gone) host = list.find((h) => h.id === id) ?? null; }).catch(() => {});
    const unlisten = onPluginHostStatus((next) => { if (next.id === id) host = next; });
    return () => {
      gone = true;
      void unlisten.then((stop) => stop());
    };
  });
</script>

<div class="flex min-h-full flex-col" data-testid="bridge-plugin-page" data-plugin-id={id}>
  {#if !on}
    <p class="m-0 px-6 py-8 text-sm text-muted-foreground" data-testid="bridge-plugin-off">{m.system_mcp_off_note()}</p>
  {:else if shown}
    {#each unavailable as source (source.source)}
      <p class="m-0 mx-4 mt-3 rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-xs text-foreground"
        role="status" data-testid="bridge-plugin-source-unavailable" data-source={source.source}>
        {source.reason ? m.system_plugin_source_unavailable({ source: source.name, reason: source.reason }) : m.system_plugin_source_unavailable_plain({ source: source.name })}
      </p>
    {/each}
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
