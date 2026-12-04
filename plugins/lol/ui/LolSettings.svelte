<script lang="ts">
  // 英雄联盟插件的设置里外壳手画的一节（插件页顶栏的“设置”打开）：“操作客户端”的偏好（自动接受、自动选 / 禁英雄，照 LeagueAkari）。
  // 第 4 步 8d-2b 起英雄联盟走插件桥：上面是宿主照清单画的表单（“三选一时看画面”，以前这里的开关）、插件带的自动化、数据开关
  // （宿主统一画，以前这里的 PluginSwitches），这一节接在下面；偏好经插件的 `lol.control_get` / `lol.control_set` 读写（存插件
  // 数据目录的 control.json，以前在设置 plugins.lol.settings）。8d-3 做成插件自己的页面以后删。
  import { m } from "$lib/paraglide/messages.js";
  import type { PluginPageProps } from "$lib/pluginUi";
  import ControlSettings from "./ControlSettings.svelte";

  let { plugin }: PluginPageProps = $props();
</script>

<!-- 操作客户端的偏好（第 3.5 步，照 LeagueAkari）：数据开关 control 开着才能改 -->
<section class="ui-scope mx-auto w-full max-w-3xl min-w-0 space-y-2.5 px-6 pt-6 pb-10 text-foreground" data-testid="plugin-lol-control-section">
  <div class="px-1">
    <h2 class="m-0 text-sm font-semibold text-foreground">{m.plugin_lol_control_title()}</h2>
    <p class="mt-1 mb-0 text-xs leading-relaxed text-muted-foreground">{m.plugin_lol_control_intro()}</p>
  </div>
  <ControlSettings {plugin} />
</section>
