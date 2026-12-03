<script lang="ts">
  // 左侧栏底部的固定位置（ADR 066 第 3 期）：插件清单 `[sidebar]` 声明的小页面（MCP App），很小的 inline 尺寸。同一时间只给
  // 一个插件（$lib/sidebarApp：玩家选的，不然先开的那个）。和别处的 App 同一个 McpAppFrame：宿主信息、换主题通知、关掉前
  // teardown、页面调工具（只调这个插件的、给页面的，记为玩家）、CSP 都一样。上面一行小字是它是谁（第三方插件的东西标出来源），
  // 点了打开它的插件页。打不开（插件起不来）时整块不显示。左侧栏收成图标栏时第三方的不显示（只有 56px 宽）。
  // Kotone 自己带的插件（第 4 步 4b：网易云的小播放条，以前外壳里画的那一块）：不标来源（和以前的小播放条一样只有它自己），
  // 一放上就加载（不等进入可视区），报了高度才显示、报 0 就收起来（网易云没在放歌时什么都不画）；App 请求 fullscreen（点歌名）
  // 打开它的插件页。图标栏里照旧有它（以前的“正在放”按钮）：同一个 App，宿主信息的 `containerDimensions.width` 只有 40px，
  // App 自己画成一个小按钮（悬停看歌名，点了去插件页），iframe 不重新加载。
  import McpAppFrame from "./McpAppFrame.svelte";
  import { sidebarHolder } from "$lib/sidebarApp";
  import { pluginsStore } from "$lib/plugins";
  import { settingsStore } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  let { rail = false, onOpen }: {
    rail?: boolean;
    /** 打开这个插件的插件页。 */
    onOpen: (plugin: string) => void;
  } = $props();

  /** 很小：最矮一行字，最高约四行（超出的截掉）。 */
  const MIN = 28;
  const MAX = 96;

  const holder = $derived(sidebarHolder($pluginsStore, $settingsStore));
  const id = $derived(holder?.plugin.manifest.id ?? "");
  const name = $derived(holder?.plugin.manifest.name ?? "");
  const builtin = $derived(holder?.builtin ?? false);
  let failed = $state(false);
  /** App 报的高度（内置插件的：0 = 没东西要显示，整块收起来；还没报也先不显示）。 */
  let reported = $state(0);
  /** 内置插件的小页面没东西可显示：收起来（高度 0，不挡、读屏不念）。 */
  const collapsed = $derived(builtin && reported <= 0);
  // 换了一个插件（或换了小页面）：等新的报。只看这两个字（holder 每次设置变了都是新的对象，看它会把报过的高度清掉、
  // 小播放条在放歌时收起来）
  const which = $derived(`${id} ${holder?.uri ?? ""}`);
  $effect(() => {
    void which;
    reported = 0;
  });
</script>

{#if holder && (!rail || builtin)}
  {#key which}
    <!-- 收起来用高度 0（不用 hidden）：display: none 里的 iframe 量不出自己多高，就一直报 0 -->
    <!-- 图标栏里（只有内置插件的）：不画框，App 自己是一个小按钮 -->
    <div class="overflow-hidden {rail ? 'rounded-lg' : 'rounded-xl bg-sidebar-accent/40'} {collapsed ? 'h-0 border-0' : rail ? 'mb-1' : 'mb-1 border border-hairline'}" hidden={failed}
      data-rail={rail}
      inert={collapsed} aria-hidden={collapsed ? "true" : undefined}
      data-testid="sidebar-plugin-app" data-plugin={id} data-uri={holder.uri} data-builtin={builtin} role="region" aria-label={m.shell_sidebar_app_label({ name })}>
      {#if !builtin}
        <button type="button" class="flex w-full items-center gap-1.5 px-2 pt-1 text-left text-[10px] text-sidebar-foreground/55 hover:text-foreground"
          title={m.shell_sidebar_app_open({ name })} data-testid="sidebar-plugin-app-source" onclick={() => onOpen(id)}>
          <span class="truncate">{name}</span>
          <span class="shrink-0 rounded bg-muted px-1 text-[9px]">{m.system_mcp_badge()}</span>
        </button>
      {/if}
      <McpAppFrame uri={holder.uri} pluginId={id} displayMode="inline" minHeight={builtin ? 0 : MIN} maxHeight={MAX} eager={builtin}
        onRequestFullscreen={() => onOpen(id)} onOpenPage={() => onOpen(id)}
        onPhase={(phase) => (failed = phase === "failed")} onSize={(h) => (reported = h)} />
    </div>
  {/key}
{/if}
