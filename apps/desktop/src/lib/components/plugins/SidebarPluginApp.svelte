<script lang="ts">
  // 左侧栏底部的固定位置（ADR 066 第 3 期）：插件清单 `[sidebar]` 声明的小页面（MCP App），很小的 inline 尺寸。同一时间只给
  // 一个插件（$lib/sidebarApp：玩家选的，不然先开的那个）。和别处的 App 同一个 McpAppFrame：宿主信息、换主题通知、关掉前
  // teardown、页面调工具（只调这个插件的、给页面的，记为玩家）、CSP 都一样。上面一行小字是它是谁（第三方插件的东西标出来源），
  // 点了打开它的插件页。打不开（插件起不来）时整块不显示。左侧栏收成图标栏时不显示（只有 56px 宽）。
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
  let failed = $state(false);
</script>

{#if holder && !rail}
  {#key `${id} ${holder.uri}`}
    <div class="mb-1 overflow-hidden rounded-xl border border-hairline bg-sidebar-accent/40" hidden={failed}
      data-testid="sidebar-plugin-app" data-plugin={id} data-uri={holder.uri} role="region" aria-label={m.shell_sidebar_app_label({ name })}>
      <button type="button" class="flex w-full items-center gap-1.5 px-2 pt-1 text-left text-[10px] text-sidebar-foreground/55 hover:text-foreground"
        title={m.shell_sidebar_app_open({ name })} data-testid="sidebar-plugin-app-source" onclick={() => onOpen(id)}>
        <span class="truncate">{name}</span>
        <span class="shrink-0 rounded bg-muted px-1 text-[9px]">{m.system_mcp_badge()}</span>
      </button>
      <McpAppFrame uri={holder.uri} pluginId={id} displayMode="inline" minHeight={MIN} maxHeight={MAX}
        onRequestFullscreen={() => onOpen(id)} onOpenPage={() => onOpen(id)}
        onPhase={(phase) => (failed = phase === "failed")} />
    </div>
  {/key}
{/if}
