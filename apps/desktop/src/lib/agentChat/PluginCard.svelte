<script lang="ts" module>
  /** 这个窗口里为卡片读过插件清单没有（只读一次：读回来是空的也不再读）。 */
  let listAsked = false;
</script>

<script lang="ts">
  // 聊天里插件工具结果的卡片（ADR 038 第 2 步，照 MCP Apps 的“嵌在对话里”）：页面的小尺寸版本，
  // 是她查的那一刻的样子（只读）；点一下在右侧栏打开完整页面，旁边接着和她聊。
  // 插件做成 MCP App 的页面（ADR 039 D5）：卡片里是同一个 App（inline，进入可视区才加载），点头上一行打开完整页面；
  // App 里能点，所以卡片本身不整块当按钮。
  // 悬浮窗的小窗里（ADR 043 D6）没有右侧栏：给了 `onOpen` 就交给它（打开 Kotone、定位到这张卡片）。
  //
  // 走插件桥的插件的卡片（ADR 066 第 1 期：`ui://<插件 id>/…`，不在 pluginUi.ts 的静态表里）：聊天里是 inline 的 MCP App，
  // 点头上一行在右侧栏打开 fullscreen；**悬浮窗（游戏里看到的就是它）里不放 iframe**，只显示卡片的摘要（`summary`），没有例外
  // （ADR 066；第 4 步 8e 审查删了清单的 `[[cards]] floating`：英雄联盟的开局战绩、她查的这局也一样，点开去清单 `page` 写的那一页）。
  // 迁过去的内置插件，以前对话里记着的旧地址（`ui://kotone/game-voice/said`）照插件给的 `bridge.oldPages` 换成现在的卡片（数据一样）。
  // 卡片的页面拿不到（插件关着、卸了、页面打不开）：退回显示存下的摘要（头上一行照旧是卡片的名字），不留一块“打不开”。
  // 没有摘要（以前的推送卡片有的是空的）又是插件关着：写一句“「CS2」插件关着”（第 4 步 7b 审查）。
  import { getContext } from "svelte";
  import { Maximize2 } from "@lucide/svelte";
  import { m } from "$lib/paraglide/messages.js";
  import type { PushTone, ToolDisplay } from "../agent";
  import type { BubbleCardMode } from "../ipc";
  import { listPlugins, pluginEnabled, pluginsStore } from "../plugins";
  import { settingsStore } from "../stores/ui";
  import PluginView from "../components/plugins/PluginView.svelte";
  import { FLOATING_PLUGIN_ACTIVE, FLOATING_PLUGIN_APP, bridgeAppTitle, isBridgeAppUri, movedPage, viewOf } from "../pluginUi";
  import { openPluginPage } from "../stores/pluginPages";
  import { openTarget } from "../stores/navigation";
  import { MARKET_MIGRATIONS } from "../pluginMigrations";

  let { display, onOpen, summary = "", title = "", plugin = null, tone }: {
    display: ToolDisplay;
    onOpen?: (uri: string) => void;
    /** 卡片的一句摘要（推送、卡片输出带的；工具结果是给她的那句文字的第一行）：悬浮窗里只显示它。 */
    summary?: string;
    /** 卡片的名字（推送带的）；没给就用插件给这个页面起的名字。 */
    title?: string;
    /** 哪个插件的卡片（推送的 `plugin`；她调工具的是工具名的前缀）：走插件桥的插件一路交给 PluginView / McpAppFrame、右侧栏，
     * 两个服务器给了同一个 `ui://` 地址时不出错。 */
    plugin?: string | null;
    /** 卡片的好坏（第 11b 期，`card` 的 `tone`）：摘要的字、卡片左边一道按它上色（和一行字的格同一套语义色）；没有 = 普通。 */
    tone?: PushTone;
  } = $props();
  /** 好坏 → 摘要的字色、卡片左边那一道的颜色（语义色：好 success、可以 info、不好 warning，和一行字的格一样）。 */
  const TONE_TEXT: Record<PushTone, string> = { good: "text-success", ok: "text-info", bad: "text-warning tone-text-bad" };
  const TONE_EDGE: Record<PushTone, string> = { good: "border-l-success", ok: "border-l-info", bad: "border-l-warning" };
  const summaryColor = $derived(tone ? TONE_TEXT[tone] : "text-foreground/85");
  const inFloating = getContext<boolean | undefined>(FLOATING_PLUGIN_APP);
  const getFloatingActive = getContext<(() => boolean) | undefined>(FLOATING_PLUGIN_ACTIVE);
  const cardMode = $derived<BubbleCardMode>($settingsStore?.output?.bubble?.cardMode ?? "full");
  const floatingSummaryOnly = $derived(!!inFloating && cardMode === "summary");
  const floatingActive = $derived(!inFloating || (getFloatingActive ? getFloatingActive() : true));
  /** 旧地址搬到了哪个插件的哪个地址（不是旧地址时 null）。 */
  const moved = $derived(movedPage(display.ui.uri, $pluginsStore));
  const uri = $derived(moved?.uri ?? display.ui.uri);
  const owner = $derived(moved?.plugin ?? plugin);
  const found = $derived(viewOf(uri));
  /** 走插件桥的插件的卡片（不在静态表里的 `ui://<插件>/…`）。 */
  const bridged = $derived(!found && isBridgeAppUri(uri));
  const migration = $derived(MARKET_MIGRATIONS.find(({ id }) => uri.startsWith(`ui://${id}/cards/`)));
  const bridgedTitle = $derived(title || bridgeAppTitle(uri, $pluginsStore) || migration?.name() || "");
  // 卡片的名字、插件关没关要插件清单（设置窗口、悬浮窗启动时读）：她调工具的结果卡片没带名字时在这里再读一次（7b 审查：
  // 悬浮窗里 cs2.state 的卡片头上一行是空的）
  // 以前对话里记着的旧地址（`ui://kotone/<插件>/…`）要插件清单里的 `bridge.oldPages` 才认得出（第 4 步 8d-2b：英雄联盟的旧地址
  // 不在静态表里了，悬浮窗里的开局战绩没读清单时一张也不显示）：认不出又没读过时也读一次
  const unresolved = $derived(!found && !bridged && display.ui.uri.startsWith("ui://kotone/"));
  $effect(() => {
    if (((bridged && !title) || unresolved) && !listAsked && !$pluginsStore.length) {
      listAsked = true;
      void listPlugins().catch(() => {});
    }
  });
  const params = $derived((display.ui.params ?? {}) as Record<string, unknown>);
  /** 走插件桥的卡片的页面拿不到（McpAppFrame 的 failed）。 */
  let appFailed = $state(false);
  $effect(() => {
    void uri;
    void floatingSummaryOnly;
    void floatingActive;
    appFailed = false;
  });
  /** 卡片是哪个插件的（推送、工具名前缀给的；没给时看地址 `ui://<插件 id>/…`）。 */
  const ownerInfo = $derived.by(() => {
    const id = owner ?? (bridged ? uri.slice("ui://".length).split("/")[0] : null);
    return id ? ($pluginsStore.find((p) => p.manifest.id === id) ?? null) : null;
  });
  /** 页面拿不到、没有摘要、插件关着：说插件关着。 */
  const offLine = $derived(appFailed && !summary && ownerInfo && !pluginEnabled($settingsStore, ownerInfo.manifest)
    ? m.chat_plugin_card_off({ plugin: ownerInfo.manifest.name }) : "");
  const missingLine = $derived(migration && !ownerInfo ? m.system_plugins_migration_missing({ name: migration.name() }) : "");
  const showSummary = $derived(appFailed && !!(summary || offLine || missingLine));
  /** 卡片自己带的名字（只有登记了 `cardTitle` 的视图用它：Kotone 自己画的一行一行的卡片，名字是她派后台的事时写的）。 */
  const cardTitle = $derived(found?.view.cardTitle ? title : "");

  function open() {
    if (onOpen) onOpen(uri);
    else if (appFailed && missingLine) openTarget({ page: "plugins" });
    else openPluginPage(uri, params, display.structuredContent ?? null, bridged ? owner : null, cardTitle || null);
  }
</script>

{#if bridged}
  <div class="my-1.5 max-w-[34rem] overflow-hidden rounded-xl border border-hairline bg-card/60 {tone ? `border-l-[3px] ${TONE_EDGE[tone]}` : ''}"
    data-testid="plugin-card" data-uri={uri} data-app="true" data-bridge="true" data-tone={tone ?? ""}>
    <button type="button" class="flex h-8 w-full items-center gap-2 border-b border-hairline px-3 text-left text-xs text-muted-foreground hover:text-foreground"
      data-testid="plugin-card-open" onclick={open}>
      <span class="min-w-0 flex-1 truncate font-medium text-foreground/85">{bridgedTitle}</span>
      <span class="shrink-0">{m.chat_plugin_card_open()}</span>
      <Maximize2 class="size-3 shrink-0" />
    </button>
    {#if floatingSummaryOnly}
      <!-- 悬浮窗设为「仅显示摘要」：不放 iframe，只显示最多两行摘要 -->
      {#if summary}
        <p class="summary m-0 px-3 py-2 text-[13px] {summaryColor}" data-testid="plugin-card-summary" data-tone={tone ?? ""}>{summary}</p>
      {/if}
    {:else if inFloating && !floatingActive}
      <!-- 悬浮窗收起或隐藏中：卸载 iframe 省内存，仅留静态摘要占位 -->
      {#if summary}
        <p class="summary m-0 px-3 py-2 text-[13px] {summaryColor}" data-testid="plugin-card-summary" data-tone={tone ?? ""}>{summary}</p>
      {/if}
    {:else}
      {#if showSummary}
        <!-- 页面拿不到（例如插件关着）：存下的摘要 -->
        <p class="summary m-0 px-3 py-2 text-[13px] {summaryColor}" data-testid="plugin-card-summary" data-fallback="true" data-tone={tone ?? ""}
          data-off={offLine ? "true" : undefined}>{summary || offLine || missingLine}</p>
      {/if}
      <div data-testid="plugin-card-body" hidden={showSummary}>
        <PluginView {uri} pluginId={owner} {params} data={display.structuredContent ?? null} compact onFullscreen={open}
          onPhase={(phase) => (appFailed = phase === "failed")} />
      </div>
    {/if}
  </div>
{:else if found?.view.card}
  <div class="my-1.5 max-w-[34rem] overflow-hidden rounded-xl border border-hairline bg-card/60 transition-colors hover:border-primary/40 {tone ? `border-l-[3px] ${TONE_EDGE[tone]}` : ''}"
    data-testid="plugin-card" data-uri={uri} data-tone={tone ?? ""}>
    <button type="button" class="flex h-8 w-full items-center gap-2 border-b border-hairline px-3 text-left text-xs text-muted-foreground hover:text-foreground"
      data-testid="plugin-card-open" onclick={open}>
      <span class="min-w-0 flex-1 truncate font-medium text-foreground/85" data-testid="plugin-card-title">{cardTitle || found.view.title()}</span>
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
  /* 摘要最多两行（悬浮窗的小窗里） */
  .summary {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
</style>
