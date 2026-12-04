<script lang="ts">
  // 插件设置里去“操作客户端”那一页的一行（第 4 步 8d-3）：以前这里是外壳手画的整节偏好（自动接受、自动选 / 禁英雄），现在偏好在插件
  // 自己的 App 页 `ui://lol/control` 上（读写走 lol.control_get / lol.control_set），这里只留入口，接在数据开关下面（原来那一节的
  // 位置）。点“打开”回到插件页、打开那一页。插件关着时那一页打不开：照 8d-2b 的规矩只写一句插件关着（存着的偏好照旧在）。
  // 这一行和插件页（LolPage）一样是外壳里英雄联盟的特例，8e 交给通用插件页时换成清单的声明（待玩家定）。
  import { Button } from "$lib/components/ui/button";
  import { pluginEnabled } from "$lib/plugins";
  import type { PluginPageProps } from "$lib/pluginUi";
  import { openTarget } from "$lib/stores/navigation";
  import { settingsStore } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";
  import { BRIDGE_CONTROL } from "./types";

  let { plugin }: PluginPageProps = $props();
  const pluginOn = $derived(pluginEnabled($settingsStore, plugin.manifest));
</script>

<section class="ui-scope mx-auto w-full max-w-3xl min-w-0 space-y-2 px-6 pt-6 pb-10 text-foreground" data-testid="plugin-lol-control-section">
  <h2 class="m-0 text-sm font-semibold text-foreground">{m.plugin_lol_control_title()}</h2>
  {#if !pluginOn}
    <p class="m-0 rounded-xl border border-hairline bg-card/40 px-4 py-3 text-xs text-muted-foreground" data-testid="lol-control-plugin-off">
      {m.plugin_lol_control_plugin_off()}
    </p>
  {:else}
    <div class="flex flex-wrap items-center gap-2 rounded-xl border border-hairline px-3 py-2 text-xs">
      <span class="min-w-0 flex-1 text-muted-foreground">{m.plugin_lol_control_intro()}</span>
      <Button size="sm" variant="outline" class="h-7 text-xs" data-testid="plugin-lol-control-open"
        onclick={() => openTarget({ page: "plugin", id: plugin.manifest.id, params: { uri: BRIDGE_CONTROL } })}>{m.plugin_lol_control_open()}</Button>
    </div>
  {/if}
</section>
