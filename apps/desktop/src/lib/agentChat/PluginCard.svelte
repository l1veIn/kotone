<script lang="ts">
  // 聊天里插件工具结果的卡片（ADR 038 第 2 步，照 MCP Apps 的“嵌在对话里”）：页面的小尺寸版本，
  // 是她查的那一刻的样子（只读）；点一下在右侧栏打开完整页面，旁边接着和她聊。
  // 插件做成 MCP App 的页面（ADR 039 D5）：卡片里是同一个 App（inline，进入可视区才加载），点头上一行打开完整页面；
  // App 里能点，所以卡片本身不整块当按钮。
  // 悬浮窗的小窗里（ADR 043 D6）没有右侧栏：给了 `onOpen` 就交给它（打开 Kotone、定位到这张卡片）。
  //
  // 走插件桥的插件的卡片（ADR 066 第 1 期：`ui://<插件 id>/…`，不在 pluginUi.ts 的静态表里）：聊天里是 inline 的 MCP App，
  // 点头上一行在右侧栏打开 fullscreen；**悬浮窗（游戏里看到的就是它）里不放 iframe**，只显示卡片的摘要（`summary`）。
  // 还在静态表里的内置插件卡片照旧（英雄联盟的开局战绩在小窗里有专门的样子），ADR 068 迁它们时一起换。
  import { getContext } from "svelte";
  import { Maximize2 } from "@lucide/svelte";
  import { m } from "$lib/paraglide/messages.js";
  import { PAGE_MATCH } from "$plugins/lol/ui/types";
  import type { ToolDisplay } from "../agent";
  import { pluginsStore } from "../plugins";
  import PluginView from "../components/plugins/PluginView.svelte";
  import { FLOATING_PLUGIN_APP, bridgeAppTitle, isBridgeAppUri, viewOf } from "../pluginUi";
  import { openPluginPage } from "../stores/pluginPages";

  let { display, onOpen, summary = "", title = "", plugin = null }: {
    display: ToolDisplay;
    onOpen?: (uri: string) => void;
    /** 卡片的一句摘要（推送、卡片输出带的；工具结果是给她的那句文字的第一行）：悬浮窗里只显示它。 */
    summary?: string;
    /** 卡片的名字（推送带的）；没给就用插件给这个页面起的名字。 */
    title?: string;
    /** 哪个插件的卡片（推送的 `plugin`；她调工具的是工具名的前缀）：走插件桥的插件一路交给 PluginView / McpAppFrame、右侧栏，
     * 两个服务器给了同一个 `ui://` 地址时不出错。 */
    plugin?: string | null;
  } = $props();
  const inFloating = getContext<boolean | undefined>(FLOATING_PLUGIN_APP);
  const uri = $derived(display.ui.uri);
  const floatingMatch = $derived(inFloating && uri === PAGE_MATCH);
  const found = $derived(viewOf(uri));
  /** 走插件桥的插件的卡片（不在静态表里的 `ui://<插件>/…`）。 */
  const bridged = $derived(!found && isBridgeAppUri(uri));
  const bridgedTitle = $derived(title || bridgeAppTitle(uri, $pluginsStore) || "");
  const params = $derived((display.ui.params ?? {}) as Record<string, unknown>);

  function open() {
    if (onOpen) onOpen(uri);
    else openPluginPage(uri, params, display.structuredContent ?? null, bridged ? plugin : null);
  }
</script>

{#if bridged}
  <div class="my-1.5 max-w-[34rem] overflow-hidden rounded-xl border border-hairline bg-card/60" data-testid="plugin-card" data-uri={uri}
    data-app="true" data-bridge="true">
    <button type="button" class="flex h-8 w-full items-center gap-2 border-b border-hairline px-3 text-left text-xs text-muted-foreground hover:text-foreground"
      data-testid="plugin-card-open" onclick={open}>
      <span class="min-w-0 flex-1 truncate font-medium text-foreground/85">{bridgedTitle}</span>
      <span class="shrink-0">{m.chat_plugin_card_open()}</span>
      <Maximize2 class="size-3 shrink-0" />
    </button>
    {#if inFloating}
      <!-- 悬浮窗、游戏里：只有一句摘要，不放 iframe（ADR 066） -->
      {#if summary}
        <p class="summary m-0 px-3 py-2 text-[13px] text-foreground/85" data-testid="plugin-card-summary">{summary}</p>
      {/if}
    {:else}
      <div data-testid="plugin-card-body">
        <PluginView {uri} pluginId={plugin} {params} data={display.structuredContent ?? null} compact onFullscreen={open} />
      </div>
    {/if}
  </div>
{:else if found?.view.app}
  <div class={`my-1.5 max-w-[34rem] overflow-hidden ${floatingMatch ? "" : "rounded-xl border border-hairline bg-card/60"}`}
    class:floating-match={floatingMatch} data-testid="plugin-card" data-uri={uri} data-app="true">
    <button type="button" class="flex h-8 w-full items-center gap-2 border-b border-hairline px-3 text-left text-xs text-muted-foreground hover:text-foreground"
      data-testid="plugin-card-open" onclick={open}>
      <span class="min-w-0 flex-1 truncate font-medium text-foreground/85">{found.view.title()}</span>
      <span class="shrink-0">{m.chat_plugin_card_open()}</span>
      <Maximize2 class="size-3 shrink-0" />
    </button>
    <div data-testid="plugin-card-body">
      <PluginView {uri} {params} data={display.structuredContent ?? null} compact onFullscreen={open}
        onOpen={(next, nextParams) => (onOpen ? onOpen(next) : openPluginPage(next, nextParams ?? {}, null))} />
    </div>
  </div>
{:else if found?.view.card}
  <div class="my-1.5 max-w-[34rem] overflow-hidden rounded-xl border border-hairline bg-card/60 transition-colors hover:border-primary/40"
    data-testid="plugin-card" data-uri={uri}>
    <button type="button" class="flex h-8 w-full items-center gap-2 border-b border-hairline px-3 text-left text-xs text-muted-foreground hover:text-foreground"
      data-testid="plugin-card-open" onclick={open}>
      <span class="min-w-0 flex-1 truncate font-medium text-foreground/85">{found.view.title()}</span>
      <span class="shrink-0">{m.chat_plugin_card_open()}</span>
      <Maximize2 class="size-3 shrink-0" />
    </button>
    <!-- 卡片本身只读：点哪里都是打开完整页面 -->
    <div class="cursor-pointer px-3 py-2.5" role="button" tabindex="0" data-testid="plugin-card-body"
      onclick={open} onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); open(); } }}>
      <PluginView {uri} {params} data={display.structuredContent ?? null} compact />
    </div>
  </div>
{/if}

<style>
  .floating-match > button {
    height: 28px;
    padding-inline: 6px;
    border-color: var(--floating-line, var(--hairline, var(--border)));
  }
  .floating-match > button:not(:hover) { color: var(--floating-muted, var(--muted-foreground)); }
  .floating-match > button > span:first-child { color: var(--floating-ink, var(--foreground)); }
  /* 摘要最多两行（悬浮窗的小窗里） */
  .summary {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
</style>
