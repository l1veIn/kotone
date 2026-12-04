<script lang="ts">
  // CS2 插件的设置里插件自己的那一块：插件开关（宿主的 PluginSwitches）。第 4 步 7a 起走插件桥：“写入游戏的配置文件”是清单声明的
  // 设置（这一页最上面宿主照清单画的表单，插件页上的开关是同一个），以前的推送成了自带的自动化（宿主画的“这个插件带的自动化”），
  // 数据开关“收 CS2 的数据”宿主另画一节（这里不再画一遍）。第 4 步 7b 首页搬进插件时这一块整个删掉（插件开关在「插件」卡片上）。
  import type { PluginPageProps } from "$lib/pluginUi";
  import { m } from "$lib/paraglide/messages.js";
  import PluginSwitches from "$lib/components/plugins/PluginSwitches.svelte";
  import SettingsPage from "$lib/components/settings/SettingsPage.svelte";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";

  let { plugin }: PluginPageProps = $props();
</script>

<SettingsPage title={m.plugin_cs2_options()} testid="cs2-settings">
  <SettingsSection><PluginSwitches {plugin} showSources={false} /></SettingsSection>
</SettingsPage>
