<script lang="ts">
  // 原神插件的设置里插件自己的那一块：开关（插件、“驱动 BetterGI”，风险说明在“风险和许可”弹窗里）。BetterGI 在哪（`path`，
  // 空着就自己找）第 4 步 5a 起是清单声明的设置，在这一页最上面宿主照清单画的表单里（PluginSettingsForm）。第 4 步 5b 首页搬进
  // 插件时这一块整个删掉（开关由宿主画）。
  import type { PluginPageProps } from "$lib/pluginUi";
  import { m } from "$lib/paraglide/messages.js";
  import PluginSwitches from "$lib/components/plugins/PluginSwitches.svelte";
  import SettingsPage from "$lib/components/settings/SettingsPage.svelte";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";

  let { plugin }: PluginPageProps = $props();
</script>

<SettingsPage title={m.plugin_genshin_options()} testid="genshin-settings">
  <SettingsSection><PluginSwitches {plugin} /></SettingsSection>
</SettingsPage>
