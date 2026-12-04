<script lang="ts">
  // 英雄联盟插件的设置（宿主的页面；插件页顶栏的“设置”打开）：数据开关（风险提示收进顶栏“风险和许可”的弹窗，ADR 043 D8）、“操作客户端”的偏好
  // （自动接受、自动选 / 禁英雄，照 LeagueAkari）。App（这局、战绩、英雄、强度榜）里不放设置：在 Claude 这类宿主里
  // 没有 Kotone 的设置，App 只在页脚写风险提示。
  import SettingsPage from "$lib/components/settings/SettingsPage.svelte";
  import SettingsSection from "$lib/components/settings/SettingsSection.svelte";
  import PluginSwitches from "$lib/components/plugins/PluginSwitches.svelte";
  import { companionName } from "$lib/stores/companion";
  import { pluginName } from "$lib/plugins";
  import type { PluginPageProps } from "$lib/pluginUi";
  import { m } from "$lib/paraglide/messages.js";
  import ToggleField from "$lib/components/settings/ToggleField.svelte";
  import { errText, settingsStore, toast } from "$lib/stores/ui";
  import ControlSettings from "./ControlSettings.svelte";
  import { saveControl, watchAugments } from "./control";

  let { plugin }: PluginPageProps = $props();
  const watching = $derived(watchAugments($settingsStore));
  async function saveWatch(on: boolean) {
    try { await saveControl({ watchAugments: on }); } catch (error) { toast(false, m.system_plugins_save_failed({ error: errText(error) })); }
  }
</script>

<SettingsPage title={pluginName(plugin.manifest)} description={m.plugin_lol_settings_intro({ companion: $companionName })} testid="plugin-lol-settings-page">
  <SettingsSection title={m.plugin_lol_tab_settings()} testid="plugin-lol-settings">
    <PluginSwitches {plugin} />
  </SettingsSection>
  <!-- 操作客户端的偏好（第 3.5 步，照 LeagueAkari）：数据开关 control 开着才能改 -->
  <section class="min-w-0 space-y-2.5" data-testid="plugin-lol-control-section">
    <div class="px-1">
      <h2 class="m-0 text-sm font-semibold text-foreground">{m.plugin_lol_control_title()}</h2>
      <p class="mt-1 mb-0 text-xs leading-relaxed text-muted-foreground">{m.plugin_lol_control_intro()}</p>
    </div>
    <ControlSettings {plugin} />
  </section>
  <!-- 海斗三选一看不看画面（ADR 068 第 8b-2 期：以前跟着“海克斯三选一”推送的开关，推送删了换成这个设置；卡片、说的话在自带的自动化里） -->
  <section class="min-w-0 space-y-2.5" data-testid="plugin-lol-augments-section">
    <h2 class="m-0 px-1 text-sm font-semibold text-foreground">{m.plugin_lol_augments_title()}</h2>
    <div class="rounded-2xl border border-hairline bg-card/70 px-4 py-4">
      <ToggleField checked={watching} label={m.plugin_lol_watch_augments()} desc={m.plugin_lol_watch_augments_desc()}
        testid="lol-watch-augments" onchange={(v) => void saveWatch(v)} />
    </div>
  </section>
</SettingsPage>
