<script lang="ts">
  // 英雄联盟插件的页面（ADR 039 D5）：整页就是插件的 MCP App（plugins/lol/app，fullscreen），导航在 App 里
  // （主页 · 这局 · 战绩 · 英雄 · 强度榜），在 Kotone 和 Claude 这类宿主里是同一个 App。宿主只给顶上一条栏和“设置”按钮。
  // 手动打开插件从召唤师主页开始。数据开关影响各页的数据，插件总开关关闭时显示插件的开关和数据开关。
  // 第 4 步 8d-2b 起英雄联盟走插件桥：页面是 0.2 清单里的（`ui://lol/home`、`ui://lol/match`，宿主按 iframe 绑定这个插件）。还不交给
  // 宿主通用的插件页（BridgePluginPage：清单里六个页面会多出一排切换，和 App 自己的顶栏重复），8d-3 收；悬浮窗里点开局战绩打开
  // 「这局」时新旧地址都认。8d-3：设置里那一行、她 `ui.open` 打开操作客户端（`ui://lol/control`，插件自己的 App 页）时从那一页开始。
  import McpAppFrame from "$lib/components/plugins/McpAppFrame.svelte";
  import SettingsPage from "$lib/components/settings/SettingsPage.svelte";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import PluginSwitches from "$lib/components/plugins/PluginSwitches.svelte";
  import { companionName } from "$lib/stores/companion";
  import { pluginEnabled, pluginName, sourceEnabled } from "$lib/plugins";
  import { settingsUri, type PluginPageProps } from "$lib/pluginUi";
  import { settingsStore } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";
  import { BRIDGE_CONTROL, BRIDGE_HOME, BRIDGE_MATCH, isMatchPage } from "./types";

  let { plugin, open, openSettings }: PluginPageProps = $props();
  const start = $derived.by(() => {
    if (!pluginEnabled($settingsStore, plugin.manifest)) return null;
    if (typeof open?.params.uri === "string" && isMatchPage(open.params.uri)) {
      return sourceEnabled($settingsStore, plugin.manifest, "client") ? BRIDGE_MATCH : null;
    }
    // 不要数据开关：“操作客户端”关着时那一页自己写关着、给“去设置”
    if (open?.params.uri === BRIDGE_CONTROL) return BRIDGE_CONTROL;
    return BRIDGE_HOME;
  });

  function openPage(uri: string) {
    if (uri === settingsUri(plugin.manifest.id)) openSettings?.();
  }
</script>

<div class="min-h-full" data-testid="plugin-page-lol" data-start={start ?? ""}>
  {#if start}
    {#key open?.n}
      <McpAppFrame uri={start} pluginId={plugin.manifest.id} displayMode="fullscreen" onOpenPage={openPage} />
    {/key}
  {:else}
    <!-- 插件或“读客户端数据”关着：插件的开关和数据开关（风险提示在顶栏“风险和许可”的弹窗里，ADR 043 D8） -->
    <SettingsPage title={pluginName(plugin.manifest)} description={m.plugin_lol_settings_intro({ companion: $companionName })} testid="plugin-lol-settings-page">
      <SettingsSection title={m.plugin_lol_tab_settings()} testid="plugin-lol-settings">
        <PluginSwitches {plugin} />
      </SettingsSection>
    </SettingsPage>
  {/if}
</div>
