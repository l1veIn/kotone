<script lang="ts">
  // 走插件桥的内置插件点开以后（ADR 066、ADR 069 第 4 期：游戏库是第一个）：整块放它清单里的页面（MCP App，fullscreen；
  // 页面从插件 crate 里读，宿主按 iframe 绑定这个插件，页面调工具记为玩家在页面上点的）。有好几页时上面一排切换。
  // 插件关着时一句话指到「插件」里的开关（和第三方插件一样）。左侧栏的「游戏库」也用它放游戏库的页面（GameLibraryPage.svelte）。
  // 页面里的“改设置”（`ui/open-link` 到 `ui://kotone/<插件>/settings`，ADR 070 第 1 期：语音输入的两页）打开插件页的设置；
  // 链到本插件另一页的切到那一页。打开时带了 `page`（设置里点了“重新登录”、清单写了登录页，第 4 步 4b）也切到那一页。
  // 数据开关开着、插件却报它现在用不了（新宿主的 `sources`，插件经桥的 `source_status` 报的，第 4 步 5b：原神没找到 BetterGI、
  // 开不了接收通知的端口）：页面上面一行写明哪个用不了、为什么（插件写的字照它的翻译换；“一句（细节）”只换括号前面的）。插件好了会再报，
  // 这一行跟着消失。没动过的数据开关照清单的默认算开没开（默认关的不算开着）。
  // 第 4 步 8e（英雄联盟交给这里）：清单写了 `[ui] app_nav`（页面自己带导航，几个页面是同一个 App）的不画那一排切换，先放第一页，
  // 别处要打开哪一页（设置里的入口、悬浮窗里点开的卡片、她的 `ui.open`，`open.params.page`）就放那一页（跟着插件页一起来的第一次
  // 直接从它开始，不先放第一页再换，8e 审查），每次打开都从那一页重新开始；
  // 要打开的页面要的数据开关（清单 `needs`）关着：不放一块打不开的页面，说要打开哪个、下面放数据开关（以前英雄联盟自己的插件页这样）。
  import { onMount, untrack } from "svelte";
  import McpAppFrame from "./McpAppFrame.svelte";
  import PluginSwitches from "./PluginSwitches.svelte";
  import { listPluginHost, onPluginHostStatus, pluginEnabled, sourceEnabled, sourceName, type PluginHostStatus } from "$lib/plugins";
  import { pluginMessagesOf, sourceReasonText } from "$lib/pluginI18n";
  import { bridgeOf, settingsUri, type PluginPageProps } from "$lib/pluginUi";
  import { settingsStore } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  let { plugin, open = null, openSettings }: PluginPageProps = $props();
  const id = $derived(plugin.manifest.id);
  const on = $derived(pluginEnabled($settingsStore, plugin.manifest));
  const pages = $derived(bridgeOf(plugin)?.pages ?? []);
  /** 页面自己带导航（清单 `[ui] app_nav`）：不画一排切换。 */
  const appNav = $derived(!!bridgeOf(plugin)?.appNav);
  /** 页面占满可视区并在内部自己滚（清单 `[ui] fill`）：外层宿主不滚动、避免双滚动条。 */
  const fill = $derived(!!bridgeOf(plugin)?.fill);
  /** 跟着插件页一起来的那一页（设置页的地址不算：那是打开设置）。 */
  function firstPage(): string | null {
    const want = open?.params.page;
    return typeof want === "string" && want !== settingsUri(id) ? want : null;
  }
  let pageUri = $state<string | null>(untrack(firstPage));
  /** 别处打开过几次（带导航的 App 每次都从要的那一页重新开始：App 里自己换过页，再从外面打开同一页也回到那一页；别的插件照旧只在换页时重开）。 */
  let opened = $state(0);
  const shownPage = $derived(pages.find((p) => p.uri === pageUri) ?? pages[0] ?? null);
  const shown = $derived(shownPage?.uri ?? null);
  /** 要打开的页面要的、关着的数据开关（名字）。 */
  const blocked = $derived((shownPage?.needs ?? [])
    .filter((source) => !sourceEnabled($settingsStore, plugin.manifest, source))
    .map((source) => {
      const spec = plugin.manifest.sources.find((d) => d.id === source);
      return spec ? sourceName(plugin.manifest, spec) : source;
    }));
  function openPage(uri: string) {
    if (uri === settingsUri(id)) openSettings?.();
    else if (pages.some((p) => p.uri === uri)) pageUri = uri;
  }
  /** 接过的最后一次“打开哪一页”（还没接过是 undefined）。 */
  let taken: PluginPageProps["open"] | undefined = undefined;
  $effect(() => {
    const now = open;
    if (now === taken) return;
    const first = taken === undefined;
    taken = now;
    const want = now?.params.page;
    if (typeof want !== "string") return;
    // 第一次跟着插件页一起来的，开头已经放着了（firstPage）；设置页的地址照旧打开设置
    if (first && want === pageUri) return;
    openPage(want);
    if (!first) opened = now?.n ?? 0;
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

<div class="flex {fill ? 'h-full min-h-0 flex-1 overflow-hidden' : 'min-h-full'} flex-col" data-testid="bridge-plugin-page" data-plugin-id={id}>
  {#if !on}
    <p class="m-0 px-6 py-8 text-sm text-muted-foreground" data-testid="bridge-plugin-off">{m.system_mcp_off_note()}</p>
  {:else if shown}
    {#each unavailable as source (source.source)}
      <p class="m-0 mx-4 mt-3 rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-xs text-foreground"
        role="status" data-testid="bridge-plugin-source-unavailable" data-source={source.source}>
        {source.reason ? m.system_plugin_source_unavailable({ source: source.name, reason: source.reason }) : m.system_plugin_source_unavailable_plain({ source: source.name })}
      </p>
    {/each}
    {#if pages.length > 1 && !appNav}
      <div class="flex flex-wrap gap-1 px-4 pt-2 text-xs" role="tablist">
        {#each pages as page (page.uri)}
          <button type="button" role="tab" aria-selected={page.uri === shown}
            data-testid="bridge-plugin-tab" data-uri={page.uri}
            class="rounded-md px-2 py-1 {page.uri === shown ? 'bg-muted font-medium text-foreground' : 'text-muted-foreground hover:text-foreground'}"
            onclick={() => (pageUri = page.uri)}>{page.title}</button>
        {/each}
      </div>
    {/if}
    {#if blocked.length}
      <!-- 这一页要的数据开关关着（读不到这一页）：说要打开哪个，下面就是数据开关 -->
      <section class="mx-auto w-full max-w-3xl space-y-2.5 px-6 py-6" data-testid="bridge-plugin-needs" data-uri={shown}>
        <p class="m-0 px-1 text-sm text-muted-foreground">
          {m.system_plugin_page_needs({ page: shownPage?.title ?? "", sources: blocked.join(m.system_mcp_manifest_separator()) })}</p>
        <PluginSwitches {plugin} showPluginSwitch={false} card />
      </section>
    {:else}
      {#key appNav ? `${shown}#${opened}` : shown}
        <div class="min-h-0 flex-1 {fill ? 'flex flex-col overflow-hidden' : ''}" data-testid="bridge-plugin-app" data-uri={shown}>
          <McpAppFrame uri={shown} pluginId={id} displayMode="fullscreen" {fill} onOpenPage={openPage} />
        </div>
      {/key}
    {/if}
  {/if}
</div>
