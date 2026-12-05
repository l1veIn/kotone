<script lang="ts">
  // 左侧栏的「游戏库」（ADR 069 第 4 期；2026-12-05 从「游戏列表」改名）：游戏库插件的页面（它的 MCP App：本机的游戏、启动、切到前台、更新、每个游戏一页、
  // 导出导入），和在「插件」里点开它一样。哪个插件是游戏库看插件清单（`bridge.library`：声明了游戏信号的那个），不写死 id。
  // 游戏库关着（或清单里没有它）时不放页面，只一句话和一个去「插件」的按钮（不在这里替玩家打开，待玩家定）。
  // 页面放在和别的设置页一样宽的内容列里（以前的「游戏列表」也是）；在「插件」里点开它是整块宽的（和别的插件一样）。
  import { onMount } from "svelte";
  import { Button } from "$lib/components/ui/button";
  import BridgePluginPage from "$lib/components/plugins/BridgePluginPage.svelte";
  import { listPlugins, pluginEnabled, pluginsStore } from "$lib/plugins";
  import { bridgeOf } from "$lib/pluginUi";
  import { errText, settingsStore, toast } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  let { onOpenPlugins }: { onOpenPlugins: () => void } = $props();
  const library = $derived($pluginsStore.find((p) => bridgeOf(p)?.library && (bridgeOf(p)?.pages.length ?? 0) > 0));
  const on = $derived(!!library && pluginEnabled($settingsStore, library.manifest));
  let loaded = $state(false);

  onMount(() => {
    if ($pluginsStore.length) loaded = true;
    else void listPlugins().catch((error) => toast(false, errText(error))).finally(() => (loaded = true));
  });
</script>

<!-- 和别的设置页一样宽的内容列（ADR 023：所有设置页内容宽度一致），页面的标题在游戏库自己的页面里 -->
<div class="ui-scope mx-auto w-full max-w-3xl px-6 pt-4 pb-10 text-foreground">
  {#if library && on}
    <div data-testid="game-library-page">
      <BridgePluginPage plugin={library} />
    </div>
  {:else if loaded}
    <div class="pt-3" data-testid="game-library-off">
      <h1 class="m-0 text-xl font-semibold tracking-tight">{m.shell_sidebar_game_list()}</h1>
      <p class="mt-2 mb-0 text-sm leading-relaxed text-muted-foreground">{m.game_library_off_note()}</p>
      <Button size="sm" variant="outline" class="mt-4" data-testid="game-library-open-plugins" onclick={onOpenPlugins}>{m.game_library_open_plugins()}</Button>
    </div>
  {/if}
</div>
