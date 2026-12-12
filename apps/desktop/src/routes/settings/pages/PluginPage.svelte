<script lang="ts">
  // 一个插件的 App（ADR 038，照 MCP Apps）：从左侧栏「插件」的卡片点开，占满内容区。宿主只给顶上一条很薄的栏
  // （“← 插件”和插件名），下面整块是插件自己的界面、自己的设计（插件关着时它自己显示打开的开关）。
  // 插件登记了设置（`PluginUi.settings`）时，栏的右边有一个“设置”按钮：在同一处打开插件的设置（数据开关、风险提示、插件
  // 自己的偏好；以前下面还有宿主画的“推送”一节，ADR 068 收尾删了：插件的卡片由它自带的自动化放，在「自动化」页开关）；
  // 再点一次或点插件名回到 App；App 一直挂着（iframe 不重新加载、点到哪还在哪）。
  // 风险和许可（ADR 043 D8）：插件有风险提示或许可说明时，设置里栏上多一个小链接“风险和许可”，打开一个弹窗（PluginRiskDialog）；
  // 这一版还没看过、又看到它有风险的开关开着（默认就开着的，或者刚在这里打开的）时自己弹一次。只是提示，不动开关。
  // 第三方插件也有这个弹窗（“它是别人写的程序”和它清单里的 `risk`，ADR 047）；写了 `risk` 的第一次点开时弹一次。
  // 名字旁边一个“ⓘ”打开「插件信息」（ADR 049 D7：只读，作者、仓库、版本、它能做什么、它会运行什么），App 和设置里都在。
  // 设置由清单声明（ADR 066 第 2 期）：走插件桥、清单里有 `[[settings.fields]]` 的插件，「设置」最上面是 Kotone 照清单画的表单
  // （PluginSettingsForm，所有插件同一种）；下面是“这个插件带的自动化”（ADR 067 第 2 期，PluginAutomations：每条能开关、能调参数，
  // 不带自动化的插件不显示）；再下面是插件原来的设置（第三方的连接 / Key / 信任 / 数据开关……）和推送。还在老宿主里的内置插件没有
  // 表单，照旧。插件带了自动化时，它们能做什么（两档、叫她每天的上限、要确认的工具）在“这个插件带的自动化”那一块下面，第三方没点过
  // “好”时（信任连上就弹，不等打开插件页）、内置第一次打开时另外弹一次说明（全局的 PluginGrantDialog，ADR 067 第 3 期），
  // 说明弹完才弹“风险和许可”。
  // 走插件桥的内置插件清单里有 `[sidebar]` 的（第 4 步 4b：网易云的小播放条）：设置里多一节“左侧栏底部”，说现在放的是谁，能放就给
  // “放到左侧栏底部”（和第三方插件的 RemotePluginSettings 同一套，$lib/sidebarApp）。清单有 `[settings.login]` 的：表单上的“重新登录”
  // 调完登录工具回到 App、打开清单写的登录页。
  // 走插件桥的内置插件清单里有数据开关（`[[sources]]`，第 4 步 5b：原神的“驱动 BetterGI”）的：自带的自动化下面一节“数据开关”（PluginSwitches，
  // 和第三方插件同一套；插件本身的开关在「插件」的卡片上，这里不重复），以前由插件自己的 Svelte 设置画。
  // 清单 `[[settings.pages]]`（第 4 步 8e，以前是外壳里英雄联盟“操作客户端”那一行特例）：数据开关下面每个一行“打开”，回到 App、
  // 打开那一页（插件关着时写一句关着，存着的照旧在；0.2.0 只认内置插件，第三方写了 validate 提醒、这里不显示）。清单声明了热键
  // （`[[resources]] kind = "hotkey"`，例如英雄联盟的一键喊话）的：再下面一节“热键”，每个一行：现在绑的键和“去「设置 → 热键」改”，
  // 没绑的是一句怎么绑和“去绑键”（热键只在热键页改，glossary「热键」；8e 审查）。
  // App 的位置是通用的：放什么照插件列表定（$lib/mcpServers 的 `pluginUiOf`：走插件桥的内置插件放清单里的页面，第三方插件放它的
  // MCP App 或工具列表），用沙盒 iframe 显示插件的 `ui://` 资源，宿主不给它套样式。
  import { onMount, untrack } from "svelte";
  import { ArrowRight, ChevronLeft, Info, Settings2, ShieldAlert } from "@lucide/svelte";
  import { errText, settingsStore, toast } from "$lib/stores/ui";
  import { openTarget } from "$lib/stores/navigation";
  import { hasRiskNotes, listPlugins, pluginClicks, pluginEnabled, pluginName, pluginsStore, riskUnseen, riskyOn, thirdPartyRisk } from "$lib/plugins";
  import { bridgeOf } from "$lib/pluginUi";
  import { MARKET_MIGRATIONS } from "$lib/pluginMigrations";
  import { hotkeyLabel } from "$lib/hotkeyCombo";
  import { chooseSidebarApp, sidebarCandidates, sidebarHolder } from "$lib/sidebarApp";
  import { Button } from "$lib/components/ui/button";
  import { isRemote, pluginUiOf } from "$lib/mcpServers";
  import PluginRiskDialog from "$lib/components/plugins/PluginRiskDialog.svelte";
  import PluginInfoDialog from "$lib/components/plugins/PluginInfoDialog.svelte";
  import PluginSettingsForm from "$lib/components/plugins/PluginSettingsForm.svelte";
  import PluginAutomations from "$lib/components/plugins/PluginAutomations.svelte";
  import PluginSwitches from "$lib/components/plugins/PluginSwitches.svelte";
  import { grantsUnseen, pluginGrants } from "$lib/pluginGrants";
  import { grantsPending, grantsPrompt, grantsQueue, promptGrants } from "$lib/stores/pluginGrantsPrompt";
  import { loadSettingsForm, onSettingsFormChanged, type SettingsForm } from "$lib/pluginSettings";
  import { listSaved, pluginAutomations, subscribeAutomations } from "$lib/automation";
  import { m } from "$lib/paraglide/messages.js";

  let { id, open = null }: { id: string; open?: { params: Record<string, unknown>; n: number } | null } = $props();
  const plugin = $derived($pluginsStore.find((p) => p.manifest.id === id));
  const fill = $derived(!!bridgeOf(plugin)?.fill);
  const ui = $derived(pluginUiOf(plugin));
  const Page = $derived(ui?.page);
  const Settings = $derived(ui?.settings);
  const Icon = $derived(ui?.icon);
  /** 有内置推送：设置里有宿主画的“推送”一节。 */
  /** 清单声明的设置表单（没有是 null）。 */
  let form = $state<SettingsForm | null>(null);
  /** 这个插件带的自动化（ADR 067 第 2 期）：带了的也有「设置」。 */
  let bundled = $state(false);
  let bundledVersion = $state(0);
  $effect(() => {
    const plugin = id;
    void bundledVersion;
    void listSaved().then((saved) => { if (plugin === id) bundled = pluginAutomations(saved.automations, plugin).length > 0; }).catch(() => {});
  });
  /** 走插件桥的内置插件的数据开关（宿主画；第三方的在 RemotePluginSettings 里）。 */
  const bridgeSources = $derived(!!plugin && !!bridgeOf(plugin) && !isRemote(plugin) && plugin.manifest.sources.length > 0);
  /** 清单声明的热键（走插件桥的内置插件，`bridge.hotkeys`）：设置里“去绑键”。 */
  const hotkeys = $derived(plugin && !isRemote(plugin) ? (bridgeOf(plugin)?.hotkeys ?? []) : []);
  /** 热键资源现在绑的键（热键表里运行这个插件的自动化的行）：自动化 id 是 `<插件>.<资源 id>` 或 `<插件>.<资源 id>-…` 的算它的
   * （语音输入的 talk、英雄联盟的 shout-*；docs/plugin-standard.md §3.9 热键）。 */
  function boundKeys(resource: string): { key: string; row?: string }[] {
    const mine = `${id}.${resource}`;
    return ($settingsStore?.hotkeys?.bindings ?? [])
      .filter((b) => typeof b.automation === "string" && b.key?.trim() && (b.automation === mine || b.automation.startsWith(`${mine}-`)))
      .map((b) => ({ key: b.key.trim(), row: b.id ? `custom.${b.id}` : undefined }));
  }
  /** 清单 `[[settings.pages]]` 的入口：0.2.0 只认内置插件（同 `app_nav`；第三方写了 validate 提醒）。 */
  const settingsPages = $derived(plugin && !isRemote(plugin) ? (form?.pages ?? []) : []);
  const hasSettings = $derived(!!Settings || !!form || bundled || bridgeSources || hotkeys.length > 0);
  async function reloadForm(plugin: string) {
    try {
      const next = await loadSettingsForm(plugin);
      if (plugin === id) form = next;
    } catch {
      if (plugin === id) form = null;
    }
  }
  $effect(() => {
    void reloadForm(id);
  });
  let loaded = $state(false);
  /** 正在看插件的设置（不是 App）。 */
  let showSettings = $state(false);
  // 每次打开设置重新读一次表单：“登录”那一条看的是插件现在登没登录（状态表），在 App 里登好、退出以后要跟着变
  $effect(() => {
    if (showSettings) void reloadForm(untrack(() => id));
  });

  onMount(() => {
    // 插件报了凭据失效、迁了格式：表单重新读
    const unlisten = onSettingsFormChanged((plugin) => { if (plugin === id) void reloadForm(plugin); });
    // 插件带的自动化变了（装上、升级、卸掉，`kotone://automations-updated`）：重新看它带不带
    let disposed = false;
    let offAutomations: (() => void) | null = null;
    void subscribeAutomations(() => { bundledVersion++; }).then((off) => { if (disposed) off(); else offAutomations = off; });
    if ($pluginsStore.length) loaded = true;
    else void listPlugins().catch((error) => toast(false, errText(error))).finally(() => (loaded = true));
    return () => { disposed = true; offAutomations?.(); void unlisten.then((off) => off()); };
  });

  // 「去看看」的位置、App 里的“去设置”（`openTarget({ page: "plugin", id, params: { view: "settings" } })`）
  $effect(() => {
    if (open) showSettings = open.params.view === "settings" && hasSettings;
  });
  const openSettings = () => (showSettings = true);
  /** 设置里点了“登录”、插件有登录页：回到 App、打开那一页（盖过外面给的 `open`，直到外面又给了新的）。 */
  let loginOpen = $state<{ params: Record<string, unknown>; n: number } | null>(null);
  // 换了插件、外面又打开了别的位置（「去看看」、她的 ui.open）：登录页那一次不再盖着
  $effect(() => {
    void id;
    void open;
    loginOpen = null;
  });
  /** 回到 App、打开插件的某一页（设置里的“登录”、清单 `[[settings.pages]]` 的“打开”）。 */
  function openLoginPage(uri: string) {
    showSettings = false;
    loginOpen = { params: { page: uri }, n: Date.now() };
  }

  /** 走插件桥的内置插件的侧栏小页面（`[sidebar]`）：现在放的是谁、能不能放。 */
  const builtinSidebar = $derived(!!plugin && !isRemote(plugin) && !!bridgeOf(plugin)?.sidebar);
  const sidebarNow = $derived(builtinSidebar ? sidebarHolder($pluginsStore, $settingsStore) : null);
  const sidebarOk = $derived(builtinSidebar && sidebarCandidates($pluginsStore, $settingsStore).some((c) => c.plugin.manifest.id === id));
  let sidebarBusy = $state(false);
  async function chooseSidebar() {
    sidebarBusy = true;
    try {
      await chooseSidebarApp(id);
      toast(true, m.system_plugin_sidebar_chosen());
    } catch (error) {
      toast(false, errText(error));
    } finally {
      sidebarBusy = false;
    }
  }

  /** 第三方插件：弹窗里总有“它是别人写的程序”，可能还有它清单里自己写的风险说明（ADR 047）。 */
  const thirdParty = $derived(thirdPartyRisk(plugin).thirdParty);
  /** 有“风险和许可”要看（数据开关的风险提示、许可和出处；第三方插件总有）。 */
  const hasRisk = $derived(!!plugin && (hasRiskNotes(plugin.manifest) || thirdParty));
  let riskOpen = $state(false);
  let infoOpen = $state(false);
  /** 这次打开插件页已经自己弹过一次（记“看过”没存上时也不再弹第二次）。 */
  let riskShown = false;
  // 插件带的自动化的说明（ADR 067 第 3 期，全局的 PluginGrantDialog 弹）：内置插件第一次打开插件页时排上；第三方的信任连上时
  // 就排上了。看完说明（或者确定不用弹）以后才轮到“风险和许可”，两个不叠在一起
  let grantsChecked = $state(false);
  $effect(() => {
    const plugin = id;
    grantsChecked = false;
    void pluginGrants(plugin)
      .then((g) => { if (g && grantsUnseen(g)) promptGrants(plugin); })
      .catch(() => {})
      .finally(() => { if (plugin === id) grantsChecked = true; });
  });
  // 第一次看到有风险的开关开着（默认开着的、刚打开的；设置读到了才算）：弹一次，弹窗自己记下看过
  $effect(() => {
    if (riskShown || !plugin || !$settingsStore) return;
    if (!grantsChecked || grantsPending($grantsPrompt, $grantsQueue)) return;
    // 第三方插件自己写了风险说明：第一次点开它时弹一次（只有“别人写的程序”那一段的不弹：加的时候信任提示里说过）
    const declared = !!thirdPartyRisk(plugin).risk;
    if (riskUnseen($settingsStore, plugin.manifest, declared) && (riskyOn($settingsStore, plugin.manifest) || declared)) {
      riskShown = true;
      riskOpen = true;
    }
  });
</script>

<div class="flex {fill ? 'h-full overflow-hidden' : 'min-h-full'} flex-col" data-testid="plugin-page" data-plugin-id={id} data-view={showSettings ? "settings" : "app"}>
  <!-- 宿主的栏：返回、名字；插件有设置时右边一个“设置” -->
  <div class="flex h-9 shrink-0 items-center gap-2 border-b border-hairline px-3" data-testid="plugin-app-bar">
    <button type="button" data-testid="plugin-page-back" title={m.shell_plugin_back()} aria-label={m.shell_plugin_back()}
      class="inline-flex items-center gap-0.5 rounded-md px-1.5 py-1 text-xs text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground"
      onclick={() => openTarget({ page: "plugins" })}><ChevronLeft class="size-3.5" />{m.shell_sidebar_plugins()}</button>
    <span class="text-hairline">/</span>
    {#if Icon}<Icon class="size-3.5 text-muted-foreground" />{/if}
    {#if showSettings}
      <button type="button" class="truncate rounded-md px-1 py-0.5 text-xs text-muted-foreground transition-colors hover:text-foreground"
        data-testid="plugin-app-name" onclick={() => (showSettings = false)}>{plugin ? pluginName(plugin.manifest) : id}</button>
      <span class="text-hairline">/</span>
      <span class="truncate text-xs font-medium text-foreground">{m.shell_plugin_settings()}</span>
    {:else}
      <span class="truncate text-xs font-medium text-foreground" data-testid="plugin-app-name">{plugin ? pluginName(plugin.manifest) : id}</span>
    {/if}
    {#if plugin}
      <button type="button" data-testid="plugin-info-button" title={m.system_plugins_info()} aria-label={m.system_plugins_info_aria({ name: pluginName(plugin.manifest) })}
        class="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground"
        onclick={() => (infoOpen = true)}><Info class="size-3.5" /></button>
    {/if}
    <div class="ml-auto flex items-center gap-1">
      <!-- 风险和许可：在设置里（插件没有设置时一直在栏上） -->
      {#if plugin && hasRisk && (showSettings || !hasSettings)}
        <button type="button" data-testid="plugin-risk-link"
          class="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground"
          onclick={() => (riskOpen = true)}><ShieldAlert class="size-3.5" />{m.system_plugins_risk_link()}</button>
      {/if}
      {#if plugin && hasSettings}
        <button type="button" data-testid="plugin-settings-button" aria-pressed={showSettings}
          title={showSettings ? m.shell_plugin_settings_close() : m.shell_plugin_settings()}
          class="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs transition-colors hover:bg-muted/60
            {showSettings ? 'bg-muted text-foreground' : 'text-muted-foreground hover:text-foreground'}"
          onclick={() => (showSettings = !showSettings)}><Settings2 class="size-3.5" />{m.shell_plugin_settings()}</button>
      {/if}
    </div>
  </div>
  <!-- App 的位置：插件自己的界面，宿主不加边距、标题、样式 -->
  <div class="relative min-h-0 flex-1 {fill ? 'flex flex-col overflow-hidden' : ''}" data-testid="plugin-app">
    {#if plugin && Page}
      <!-- 玩家在 App 里点了：宿主记下（ADR 061 第 3 期，只有这之后的那一次页面调用能替玩家对她说话） -->
      <div class:hidden={showSettings} class="{fill ? 'flex min-h-0 flex-1 flex-col overflow-hidden' : 'min-h-full'}" use:pluginClicks={id}>
        <Page {plugin} open={loginOpen ?? open} openSettings={hasSettings ? openSettings : undefined} />
      </div>
      {#if showSettings && hasSettings}
        <div data-testid="plugin-settings" class="{fill ? 'min-h-0 flex-1 overflow-y-auto [scrollbar-gutter:stable]' : ''}">
          {#if form}
            <!-- 清单声明的设置（最上面），下面是“这个插件带的自动化”（ADR 067） -->
            <div class="ui-scope mx-auto w-full max-w-3xl px-6 pt-6 text-foreground">
              <PluginSettingsForm {form} name={pluginName(plugin.manifest)} thirdParty={isRemote(plugin)} onsaved={(next) => (form = next)}
                onLoginPage={openLoginPage} />
            </div>
          {/if}
          {#if builtinSidebar}
            {@const here = sidebarNow?.plugin.manifest.id === id}
            <!-- 左侧栏底部（ADR 066 侧栏的固定位置；同一时间一个插件） -->
            <section class="ui-scope mx-auto w-full max-w-3xl space-y-2 px-6 pt-6 text-foreground" data-testid="plugin-sidebar" data-here={here}>
              <h2 class="m-0 px-1 text-sm font-semibold text-foreground">{m.system_plugin_sidebar_title()}</h2>
              <div class="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-hairline bg-card/70 px-4 py-3">
                <p class="m-0 min-w-0 flex-1 text-xs leading-relaxed text-muted-foreground" data-testid="plugin-sidebar-note">
                  {here ? m.system_plugin_sidebar_here()
                    : !sidebarOk ? m.system_plugin_sidebar_off()
                    : sidebarNow?.builtin ? m.system_plugin_sidebar_other_builtin({ name: pluginName(sidebarNow.plugin.manifest) })
                    : sidebarNow ? m.system_plugin_sidebar_other({ name: pluginName(sidebarNow.plugin.manifest) })
                    : m.system_plugin_sidebar_free()}
                </p>
                {#if sidebarOk && !here}
                  <Button size="sm" variant="outline" class="h-7 shrink-0 text-xs" disabled={sidebarBusy} data-testid="plugin-sidebar-choose"
                    onclick={() => void chooseSidebar()}>{m.system_plugin_sidebar_choose()}</Button>
                {/if}
              </div>
            </section>
          {/if}
          <PluginAutomations plugin={id} />
          <!-- 数据开关（ADR 066：表单下面是自带的自动化，再下面是数据开关和风险和许可） -->
          {#if bridgeSources && plugin}
            <section class="ui-scope mx-auto w-full max-w-3xl space-y-2 px-6 pt-6 text-foreground" data-testid="plugin-sources">
              <h2 class="m-0 px-1 text-sm font-semibold text-foreground">{m.system_mcp_settings_sources()}</h2>
              <PluginSwitches {plugin} showPluginSwitch={false} card />
            </section>
          {/if}
          {#each settingsPages as entry (entry.uri)}
            <!-- 去插件某一页的入口（清单 [[settings.pages]]） -->
            <section class="ui-scope mx-auto w-full max-w-3xl min-w-0 space-y-2 px-6 pt-6 text-foreground" data-testid="plugin-settings-page" data-uri={entry.uri}>
              <h2 class="m-0 px-1 text-sm font-semibold text-foreground">{entry.label}</h2>
              {#if !pluginEnabled($settingsStore, plugin.manifest)}
                <p class="m-0 rounded-2xl border border-hairline bg-card/40 px-4 py-3 text-xs text-muted-foreground" data-testid="plugin-settings-page-off">
                  {m.system_plugin_settings_page_off({ plugin: pluginName(plugin.manifest) })}
                </p>
              {:else}
                <div class="flex flex-wrap items-center gap-3 rounded-2xl border border-hairline bg-card/70 px-4 py-3 text-xs">
                  <span class="min-w-0 flex-1 text-muted-foreground">{entry.description ?? ""}</span>
                  <Button size="sm" variant="outline" class="h-7 shrink-0 text-xs" data-testid="plugin-settings-page-open"
                    onclick={() => openLoginPage(entry.uri)}>{m.system_plugin_settings_page_open()}</Button>
                </div>
              {/if}
            </section>
          {/each}
          {#if hotkeys.length}
            <!-- 清单声明的热键：现在绑的键和“去改”，没绑的说怎么绑（热键只在「设置 → 热键」改） -->
            <section class="ui-scope mx-auto w-full max-w-3xl min-w-0 space-y-2 px-6 pt-6 text-foreground" data-testid="plugin-hotkeys">
              <h2 class="m-0 px-1 text-sm font-semibold text-foreground">{m.system_plugin_hotkeys_title()}</h2>
              <div class="divide-y divide-hairline overflow-hidden rounded-2xl border border-hairline bg-card/70">
                {#each hotkeys as hotkey (hotkey.id)}
                  {@const bound = boundKeys(hotkey.id)}
                  <div class="flex flex-wrap items-center gap-2 px-4 py-3 text-xs" data-testid="plugin-hotkey"
                    data-hotkey-id={hotkey.id} data-bound={bound.length > 0}>
                    <div class="min-w-0 flex-1">
                      <p class="m-0 text-[13px] font-medium text-foreground">{hotkey.label}</p>
                      <p class="mt-0.5 mb-0 text-muted-foreground">{hotkey.description}</p>
                      {#if !bound.length}<p class="mt-0.5 mb-0 text-muted-foreground" data-testid="plugin-hotkey-hint">{m.system_plugin_hotkeys_hint()}</p>{/if}
                    </div>
                    {#each bound as entry, i (i)}
                      <kbd class="rounded-md border border-hairline bg-background/60 px-2 py-0.5 font-sans text-xs text-foreground" data-testid="plugin-hotkey-key">{hotkeyLabel(entry.key)}</kbd>
                    {/each}
                    <Button size="sm" variant="ghost" class="h-7 gap-1 px-2 text-xs" data-testid="plugin-hotkey-bind"
                      onclick={() => openTarget({ page: "advanced", tab: "hotkeys", ...(bound.length === 1 && bound[0].row ? { anchor: `hotkey-${bound[0].row}` } : {}) })}>
                      {bound.length ? m.hotkeys_change_in_table() : m.system_plugin_hotkey_bind()}<ArrowRight class="size-3.5" /></Button>
                  </div>
                {/each}
              </div>
            </section>
          {/if}
          {#if settingsPages.length || hotkeys.length}<div class="pb-10"></div>{/if}
          {#if Settings}<Settings {plugin} {open} />{/if}
        </div>
      {/if}
    {:else if loaded}
      {@const migration = MARKET_MIGRATIONS.find((p) => p.id === id)}
      <p class="m-0 px-8 py-10 text-sm text-muted-foreground" data-testid="plugin-page-missing">
        {migration ? m.system_plugins_migration_missing({ name: migration.name() }) : m.shell_plugin_missing()}
      </p>
    {/if}
  </div>
</div>

{#if plugin && hasRisk}<PluginRiskDialog {plugin} bind:open={riskOpen} />{/if}
{#if plugin}<PluginInfoDialog {plugin} bind:open={infoOpen} />{/if}

