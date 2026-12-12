<script lang="ts">
  // 左侧栏的「插件」（ADR 038，2026-11-24 玩家定的）：像应用启动器，每个插件一张卡片，对应 MCP Apps 里的一个 App。
  // 卡片上有插件自己的 logo（ADR 039 D8，没有 logo 的用首字块）、名字、一句话、开关（关着的卡片变淡）；
  // 点卡片（不是开关）进这个插件的 App，App 占满内容区、用它自己的界面。插件自己的数据开关和风险提示在它自己的 App 里。
  // 第三方插件（MCP 方案第 2 期：玩家自己加的别人的 MCP 服务器）在下面另一组：logo 用服务器声明的图标（没有就是首字块），
  // 卡片上标“第三方”和状态（没连上、还没填 Key、还没信任）；右上角“加 MCP 服务器”（粘贴配置、从 Claude / VS Code 导入，
  // 加之前有信任提示）。点开和内置的进同一个位置（PluginPage.svelte：它的 MCP App，或一页工具列表）。
  // mcp.json 读不出来、里面有没加进来的项（名字和 Kotone 自带的撞了、不能当 id）时，第三方一组里说一句原因，
  // 能重新读、能把没加进来的那一项从 mcp.json 删掉（同名的内置插件不受影响）。
  // 卡片右上角开关旁边一个“⋯”菜单（ADR 049 D7）：现在只有“插件信息”（只读的弹窗，PluginInfoDialog）；点卡片照旧进插件。
  // 插件桥的新宿主管的插件（ADR 065 第 4 期）：写它的状态（六种之一）、出错原因，出错时有“重启”。和老列表里同一个 id 的
  // 并进那张老卡片（状态那一行换成新宿主的）；只在新宿主里的另画一张卡片：内置的放上面一组，第三方的放第三方一组。正式版里
  // 新宿主现在一个插件都没有（调试版按开发配置装了才有），没有时界面不变。
  import { onMount } from "svelte";
  import { Download, Ellipsis, Info, PackagePlus, Plus, RefreshCw, RotateCw, Trash2 } from "@lucide/svelte";
  import * as Menu from "$lib/components/ui/dropdown-menu";
  import { Button } from "$lib/components/ui/button";
  import { Switch } from "$lib/components/ui/switch";
  import { companionName } from "$lib/stores/companion";
  import { errText, settingsStore, toast } from "$lib/stores/ui";
  import { openTarget } from "$lib/stores/navigation";
  import { listPlugins, listPluginHost, onPluginHostStatus, pluginDescription, pluginEnabled, pluginName, pluginsStore, restartPluginHost, setPluginEnabled,
    type PluginHostState, type PluginHostStatus, type PluginInfo } from "$lib/plugins";
  import { isRemote, loadMcpStatus, pluginUiOf, mcpFileStatus, reloadServers, remoteIcon, remoteOf, remoteTitle, removeServer } from "$lib/mcpServers";
  import { installPluginFromMarket, listPluginMarket, marketListStore, type MarketPluginItem } from "$lib/pluginMarket";
  import { MARKET_MIGRATIONS } from "$lib/pluginMigrations";
  import PluginLogo from "$lib/components/plugins/PluginLogo.svelte";
  import AddMcpServerDialog from "$lib/components/plugins/AddMcpServerDialog.svelte";
  import InstallPluginDialog from "$lib/components/plugins/InstallPluginDialog.svelte";
  import PluginInfoDialog from "$lib/components/plugins/PluginInfoDialog.svelte";
  import PluginMarketView from "$lib/components/plugins/PluginMarketView.svelte";
  import UninstallPluginDialog from "$lib/components/plugins/UninstallPluginDialog.svelte";
  import { m } from "$lib/paraglide/messages.js";

  let activeTab = $state<"installed" | "market">("installed");
  let adding = $state(false);
  let installingDialog = $state(false);
  let installTab = $state<"npm" | "git" | "local">("npm");
  let uninstallTarget = $state<{ id: string; name: string } | null>(null);
  let uninstallOpen = $state(false);
  let installingId = $state<string | null>(null);
  let pluginsLoaded = $state(false);
  let marketLoading = $state(true);
  let marketError = $state("");
  const marketById = $derived(
    new Map<string, MarketPluginItem>(($marketListStore?.plugins ?? []).map((p) => [p.id, p])),
  );
  const updatesCount = $derived(
    ($marketListStore?.plugins ?? []).filter((p) => p.installed && p.updateAvailable).length,
  );
  /** 「插件信息」开着的是哪个插件（按 id 找，清单重新读了也跟着变）。 */
  let infoId = $state<string | null>(null);
  let infoOpen = $state(false);
  const infoPlugin = $derived(infoId ? $pluginsStore.find((p) => p.manifest.id === infoId) : undefined);
  function showInfo(id: string) {
    infoId = id;
    infoOpen = true;
  }
  const builtins = $derived($pluginsStore.filter((p) => !isRemote(p)));
  const remotes = $derived($pluginsStore.filter((p) => isRemote(p)));
  const fileError = $derived($mcpFileStatus?.fileError ?? null);
  const problems = $derived($mcpFileStatus?.problems ?? []);
  let reloading = $state(false);

  async function reloadFile() {
    reloading = true;
    try { await reloadServers(); } catch (error) { toast(false, errText(error)); } finally { reloading = false; }
  }

  async function removeProblem(id: string) {
    try {
      await removeServer(id);
      toast(true, m.system_mcp_problem_removed({ id }));
    } catch (error) {
      toast(false, errText(error));
    }
  }

  /** 新宿主管的插件。老的插件列表里有同一个 id 的并进那张卡片，其余的另画（内置的一组、第三方的一组）。 */
  let hostPlugins = $state<PluginHostStatus[]>([]);
  const hostOf = (id: string) => hostPlugins.find((h) => h.id === id);
  const hostOnly = $derived(hostPlugins.filter((h) => !$pluginsStore.some((p) => p.manifest.id === h.id)));
  // 旧版只有明确开启过的玩家才需要提示。安装、手动添加同名插件后立即收起。
  const missing = $derived(pluginsLoaded ? MARKET_MIGRATIONS.filter(({ id }) =>
    $settingsStore?.plugins?.[id]?.enabled === true && !$pluginsStore.some((p) => p.manifest.id === id)
      && !hostOf(id) && !marketById.get(id)?.installed,
  ) : []);
  const hostBuiltins = $derived(hostOnly.filter((h) => h.transport === "in_process"));
  const hostThirdParty = $derived(hostOnly.filter((h) => h.transport !== "in_process"));
  let restarting = $state<string | null>(null);
  const HOST_STATE: Record<PluginHostState, () => string> = {
    not_started: m.system_plugin_host_status_not_started,
    starting: m.system_plugin_host_status_starting,
    running: m.system_plugin_host_status_running,
    retrying: m.system_plugin_host_status_retrying,
    error: m.system_plugin_host_status_error,
    stopped: m.system_plugin_host_status_stopped,
  };
  function hostChanged(next: PluginHostStatus) {
    const at = hostPlugins.findIndex((p) => p.id === next.id);
    hostPlugins = at < 0 ? [...hostPlugins, next] : hostPlugins.map((p, i) => (i === at ? next : p));
  }
  async function restartHost(id: string) {
    restarting = id;
    try {
      hostChanged(await restartPluginHost(id));
    } catch (error) {
      toast(false, m.system_plugin_host_restart_failed({ error: errText(error) }));
    } finally {
      restarting = null;
    }
  }

  /** 刚加了第三方插件：这之前一直隔一会儿重新读清单（它在后台连，卡片上的状态跟着变）。 */
  let pollUntil = 0;
  onMount(() => {
    void listPluginHost().then((list) => (hostPlugins = list)).catch(() => {});
    const unlistenHost = onPluginHostStatus(hostChanged);
    // 每次进来都读一次：第三方插件的连接状态会变（内置的清单不变，读一次也很便宜）
    void listPlugins().then(() => { pluginsLoaded = true; }).catch((error) => toast(false, errText(error)));
    void loadMcpStatus();
    void refreshMarket();
    const timer = setInterval(() => {
      const busy = remotes.some((p) => remoteOf(p)?.status === "connecting");
      if (busy || Date.now() < pollUntil) void listPlugins().catch(() => {});
    }, 2000);
    return () => {
      clearInterval(timer);
      void unlistenHost.then((off) => off());
    };
  });

  async function refreshMarket() {
    marketLoading = true;
    marketError = "";
    try {
      await listPluginMarket();
    } catch (error) {
      marketError = m.system_market_load_failed({ error: errText(error) });
    } finally {
      marketLoading = false;
    }
  }

  async function installOrUpdate(id: string, name: string, sourceKind: "market" | "update") {
    installingId = id;
    try {
      const res = await installPluginFromMarket({ sourceKind, target: id });
      pollUntil = Date.now() + 60_000;
      toast(true, res.install.upgraded
        ? m.system_market_updated_toast({ name, version: res.install.version })
        : m.system_market_installed_toast({ name, version: res.install.version }));
    } catch (error) {
      toast(false, m.system_market_install_failed({ error: errText(error) }));
    } finally {
      installingId = null;
    }
  }

  async function checkCardUpdate(id: string) {
    try {
      const res = await listPluginMarket();
      const found = res.plugins.find((p) => p.id === id);
      if (found?.updateAvailable) {
        toast(true, m.system_plugins_update_badge({ version: found.version }));
      } else {
        toast(true, m.system_plugins_up_to_date());
      }
    } catch (error) {
      toast(false, errText(error));
    }
  }

  async function toggle(id: string, value: boolean) {
    try { await setPluginEnabled(id, value); } catch (error) { toast(false, m.system_plugins_save_failed({ error: errText(error) })); }
  }

  /** 第三方插件卡片上的一句状态（没有要说的 = null）。ADR 065 第 5 期起第三方插件也在新宿主里，卡片照旧用这一句（要填 Key、
   * 没信任、要升级、连上了……），不换成新宿主的六种状态；重新连接在它的设置里。 */
  function remoteStatus(plugin: PluginInfo, on: boolean): { text: string; warn: boolean } | null {
    const remote = remoteOf(plugin);
    if (!remote || !on) return null;
    if (remote.keys.some((k) => !k.filled)) return { text: m.system_mcp_needs_key(), warn: true };
    if (remote.status === "failed") return { text: m.system_mcp_status_failed(), warn: true };
    // 0.1 清单的插件（ADR 065 第 5 期）：工具照常能用，事件和观察项不加载
    if (remote.needsUpgrade) return { text: m.system_mcp_needs_upgrade(), warn: true };
    if (!remote.trusted) return { text: m.system_mcp_untrusted(), warn: true };
    // 有观察项连续失败停下了（ADR 047 D5）：卡片上也说
    if (remote.watchStopped) return { text: m.system_mcp_status_watch_stopped({ event: remote.watchStopped.label }), warn: true };
    if (remote.status === "connected") return { text: m.system_mcp_status_connected(), warn: false };
    if (remote.status === "connecting") return { text: m.system_mcp_status_connecting(), warn: false };
    return { text: m.system_mcp_status_not_connected(), warn: false };
  }
</script>

{#snippet card(plugin: PluginInfo)}
  {@const manifest = plugin.manifest}
  {@const ui = pluginUiOf(plugin)}
  {@const on = pluginEnabled($settingsStore, manifest)}
  {@const name = pluginName(manifest)}
  {@const remote = isRemote(plugin)}
  {@const status = remoteStatus(plugin, on)}
  {@const subtitle = remote ? remoteTitle(plugin) : null}
  {@const host = remote ? undefined : hostOf(manifest.id)}
  {@const marketEntry = remote ? marketById.get(manifest.id) : undefined}
  <div class="group relative flex min-h-36 flex-col rounded-2xl border border-hairline bg-card p-4 transition-[border-color,box-shadow,opacity]
      hover:border-primary/45 hover:shadow-sm {on ? '' : 'opacity-60 hover:opacity-90'}"
    data-testid={`plugins-card-${manifest.id}`} data-enabled={on} data-remote={remote}>
    <!-- 整张卡片可点（开关除外）：打开这个插件的 App -->
    <button type="button" class="absolute inset-0 rounded-2xl focus-visible:outline-2 focus-visible:outline-primary disabled:cursor-default"
      aria-label={m.shell_plugins_open_aria({ name })} data-testid={`plugins-card-${manifest.id}-open`} disabled={!ui && !remote}
      onclick={() => openTarget({ page: "plugin", id: manifest.id })}></button>
    <div class="pointer-events-none relative flex items-start justify-between gap-3">
      <!-- 插件自己的 logo（ADR 039 D8）：自带底色的方块，亮暗主题一样；关着的变灰。第三方的用服务器声明的图标 -->
      <PluginLogo id={manifest.id} {name} src={remote ? remoteIcon(plugin) : null} size={40} off={!on} testid={`plugins-card-${manifest.id}-logo`} />
      <div class="pointer-events-auto relative z-10 flex items-center gap-1">
        <!-- “⋯”：插件信息（以后装的插件还有更新、卸载） -->
        <Menu.DropdownMenu>
          <Menu.DropdownMenuTrigger data-testid={`plugins-card-${manifest.id}-menu`} aria-label={m.system_plugins_more({ name })} title={m.system_plugins_more({ name })}
            class="flex size-7 items-center justify-center rounded-md text-muted-foreground opacity-70 transition-[opacity,background-color,color]
              hover:bg-muted hover:text-foreground group-hover:opacity-100 focus-visible:opacity-100 data-[state=open]:opacity-100">
            <Ellipsis class="size-4" />
          </Menu.DropdownMenuTrigger>
          <Menu.DropdownMenuContent align="end" class="w-44">
            <Menu.DropdownMenuItem data-testid={`plugins-card-${manifest.id}-info`} onSelect={() => showInfo(manifest.id)} class="gap-2 text-[13px]">
              <Info class="size-3.5" />{m.system_plugins_info()}
            </Menu.DropdownMenuItem>
            {#if remote}
              {#if marketEntry?.updateAvailable}
                <Menu.DropdownMenuItem
                  data-testid={`plugins-card-${manifest.id}-update`}
                  disabled={!!installingId}
                  onSelect={() => void installOrUpdate(manifest.id, name, "update")}
                  class="gap-2 text-[13px] text-primary"
                >
                  <Download class="size-3.5" />{m.system_plugins_update_action({ version: marketEntry.version })}
                </Menu.DropdownMenuItem>
              {:else}
                <Menu.DropdownMenuItem
                  data-testid={`plugins-card-${manifest.id}-check-update`}
                  onSelect={() => void checkCardUpdate(manifest.id)}
                  class="gap-2 text-[13px]"
                >
                  <RefreshCw class="size-3.5" />{m.system_plugins_check_update()}
                </Menu.DropdownMenuItem>
              {/if}
              <Menu.DropdownMenuItem
                data-testid={`plugins-card-${manifest.id}-uninstall`}
                onSelect={() => {
                  uninstallTarget = { id: manifest.id, name };
                  uninstallOpen = true;
                }}
                class="gap-2 text-[13px] text-destructive"
              >
                <Trash2 class="size-3.5" />{m.system_plugins_uninstall()}
              </Menu.DropdownMenuItem>
            {/if}
          </Menu.DropdownMenuContent>
        </Menu.DropdownMenu>
        <!-- 受控：显示的总是设置里的值，没存上时不会停在错误的位置 -->
        <Switch bind:checked={() => on, (next) => void toggle(manifest.id, next)}
          aria-label={m.system_plugins_enable({ name })} data-testid={`plugins-card-${manifest.id}-enabled`} />
      </div>
    </div>
    <p class="pointer-events-none relative mt-3 mb-0 flex flex-wrap items-center gap-2 text-sm font-semibold text-foreground">
      {name}
      {#if remote}<span class="rounded bg-muted px-1.5 text-[10px] font-normal text-muted-foreground" data-testid={`plugins-card-${manifest.id}-third-party`}>{m.system_mcp_badge()}</span>{/if}
      {#if marketEntry?.updateAvailable}<span class="rounded bg-warning/15 px-1.5 text-[10px] font-normal text-warning" data-testid={`plugins-card-${manifest.id}-update-badge`}>{m.system_plugins_update_badge({ version: marketEntry.version })}</span>{/if}
      {#if !on}<span class="rounded bg-muted px-1.5 text-[10px] font-normal text-muted-foreground" data-testid={`plugins-card-${manifest.id}-off`}>{m.system_plugins_off_badge()}</span>{/if}
    </p>
    {#if subtitle}<p class="pointer-events-none relative mt-0.5 mb-0 truncate text-[11px] text-muted-foreground">{subtitle}</p>{/if}
    <p class="pointer-events-none relative mt-1 mb-0 line-clamp-3 text-xs leading-relaxed text-muted-foreground {remote ? 'font-mono text-[11px] break-all' : ''}">
      {remote ? (remoteOf(plugin)?.server?.description || pluginDescription(manifest)) : pluginDescription(manifest)}
    </p>
    {#if host}
      <!-- 新宿主也管着它：状态那一行用新宿主的（六种之一、原因、出错时“重启”） -->
      <div class="pointer-events-none relative mt-auto pt-2">{@render hostStatus(host)}</div>
    {:else if status}
      <p class="pointer-events-none relative mt-auto mb-0 pt-2 text-[11px] {status.warn ? 'text-warning' : 'text-muted-foreground'}"
        data-testid={`plugins-card-${manifest.id}-status`}>{status.text}</p>
    {/if}
  </div>
{/snippet}

{#snippet hostStatus(plugin: PluginHostStatus)}
  {@const warn = plugin.status === "error" || plugin.status === "retrying"}
  <p class="pointer-events-none m-0 text-xs {warn ? 'text-warning' : 'text-muted-foreground'}" data-testid={`plugins-host-${plugin.id}-status`}
    data-status={plugin.status}>{HOST_STATE[plugin.status]()}</p>
  {#if plugin.reason}
    <p class="pointer-events-none mt-1 mb-0 line-clamp-3 text-[11px] leading-relaxed break-all text-muted-foreground" title={plugin.reason}
      data-testid={`plugins-host-${plugin.id}-reason`}>{plugin.reason}</p>
  {/if}
  {#if plugin.status === "error"}
    <Button size="sm" variant="outline" class="pointer-events-auto relative z-10 mt-2 h-7 gap-1.5 text-xs" disabled={restarting === plugin.id}
      data-testid={`plugins-host-${plugin.id}-restart`} onclick={() => void restartHost(plugin.id)}>
      <RotateCw class="size-3.5" />{m.system_plugin_host_restart()}
    </Button>
  {/if}
{/snippet}

{#snippet hostCard(plugin: PluginHostStatus)}
  <div class="relative flex min-h-36 flex-col rounded-2xl border border-hairline bg-card p-4"
    data-testid={`plugins-host-card-${plugin.id}`} data-status={plugin.status} data-transport={plugin.transport}>
    <PluginLogo id={plugin.id} name={plugin.name} size={40} testid={`plugins-host-card-${plugin.id}-logo`} />
    <p class="mt-3 mb-0 flex flex-wrap items-center gap-2 text-sm font-semibold text-foreground">
      {plugin.name}
      {#if plugin.transport !== "in_process"}<span class="rounded bg-muted px-1.5 text-[10px] font-normal text-muted-foreground">{m.system_mcp_badge()}</span>{/if}
    </p>
    <div class="mt-1">{@render hostStatus(plugin)}</div>
  </div>
{/snippet}

<div class="mx-auto w-full max-w-5xl px-8 pt-7 pb-4" data-testid="plugins-page">
  <div class="flex flex-wrap items-start justify-between gap-4">
    <div class="flex flex-wrap items-center gap-4">
      <h1 class="m-0 text-xl font-semibold tracking-tight text-foreground">{m.shell_sidebar_plugins()}</h1>
      <div class="flex gap-1 rounded-lg bg-muted p-1 text-xs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "installed"}
          data-testid="plugins-tab-installed"
          class="rounded-md px-3 py-1 transition-colors {activeTab === 'installed' ? 'bg-background font-medium text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'}"
          onclick={() => (activeTab = "installed")}
        >{m.system_plugins_tab_installed()}</button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "market"}
          data-testid="plugins-tab-market"
          class="inline-flex items-center gap-1.5 rounded-md px-3 py-1 transition-colors {activeTab === 'market' ? 'bg-background font-medium text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'}"
          onclick={() => (activeTab = "market")}
        >
          {m.system_plugins_tab_market()}
          {#if updatesCount > 0}
            <span class="rounded-full bg-warning/20 px-1.5 text-[10px] font-semibold text-warning" data-testid="plugins-market-update-badge">
              {updatesCount}
            </span>
          {/if}
        </button>
      </div>
    </div>
    <div class="flex items-center gap-2">
      <Button size="sm" variant="outline" class="gap-1.5" data-testid="plugins-install-button" onclick={() => (installingDialog = true)}>
        <PackagePlus class="size-3.5" />{m.system_plugins_install_button()}
      </Button>
      <Button size="sm" variant="outline" class="gap-1.5" data-testid="plugins-add-mcp" onclick={() => (adding = true)}><Plus class="size-3.5" />{m.system_mcp_add()}</Button>
    </div>
  </div>
  <p class="mt-1.5 mb-0 max-w-3xl text-xs leading-relaxed text-muted-foreground">{m.system_plugins_description({ companion: $companionName })}</p>

  {#if activeTab === "installed"}
    {#each missing as migration (migration.id)}
      {@const name = migration.name()}
      <div class="mt-4 flex flex-wrap items-center gap-3 rounded-xl border border-hairline bg-card px-4 py-3 text-xs"
        data-testid={`plugins-migration-${migration.id}`}>
        <div class="min-w-0 flex-1 basis-56 space-y-1">
          <p class="m-0 leading-relaxed text-foreground">{m.system_plugins_migration_notice({ name })}</p>
          {#if marketLoading || marketError || !marketById.has(migration.id)}
            <p class="m-0 break-words text-muted-foreground">
              {marketLoading ? m.system_market_loading() : marketError || m.system_plugins_migration_unlisted()}
            </p>
          {/if}
        </div>
        {#if !marketLoading && !marketError && marketById.has(migration.id)}
          <Button size="sm" class="gap-1.5" disabled={!!installingId} data-testid={`plugins-migration-install-${migration.id}`}
            onclick={() => void installOrUpdate(migration.id, name, "market")}>
            <Download class="size-3.5" />
            {installingId === migration.id ? m.system_market_installing() : m.system_plugins_migration_install({ name })}
          </Button>
        {:else if !marketLoading}
          <Button size="sm" class="gap-1.5" disabled={!!installingId}
            onclick={() => { installTab = "local"; installingDialog = true; }}>
            <PackagePlus class="size-3.5" />{m.system_install_tab_local()}
          </Button>
          <Button size="sm" variant="outline" class="gap-1.5" onclick={() => void refreshMarket()}>
            <RefreshCw class="size-3.5" />{m.system_market_refresh()}
          </Button>
        {/if}
      </div>
    {/each}
    <div class="mt-6 grid gap-3 [grid-template-columns:repeat(auto-fill,minmax(15rem,1fr))]" data-testid="plugins-grid">
      {#each builtins as plugin (plugin.manifest.id)}
        {@render card(plugin)}
      {/each}
      {#each hostBuiltins as plugin (plugin.id)}
        {@render hostCard(plugin)}
      {/each}
    </div>

    {#if remotes.length || hostThirdParty.length || fileError || problems.length}
      <h2 class="mt-8 mb-0 text-sm font-semibold text-foreground">{m.system_mcp_section()}</h2>
      <p class="mt-1 mb-0 max-w-3xl text-xs leading-relaxed text-muted-foreground">{m.system_mcp_section_hint()}</p>
      {#if fileError || problems.length}
        <!-- mcp.json 的问题：读不出来（第三方插件都没加载）、没加进来的项 -->
        <div class="mt-3 max-w-3xl rounded-xl border border-warning/40 bg-warning/5 px-4 py-3 text-xs" data-testid="plugins-mcp-status">
          {#if fileError}
            <p class="m-0 break-all text-warning" data-testid="plugins-mcp-file-error">{m.system_mcp_file_error({ error: fileError })}</p>
          {/if}
          {#if problems.length}
            <p class="m-0 font-medium text-foreground {fileError ? 'mt-2' : ''}">{m.system_mcp_problems_title()}</p>
            <ul class="m-0 mt-1 list-none p-0">
              {#each problems as problem (problem.id)}
                <li class="flex flex-wrap items-center gap-2 py-1" data-testid="plugins-mcp-problem" data-id={problem.id} data-kind={problem.kind}>
                  <code class="font-mono text-foreground">{problem.id}</code>
                  <span class="min-w-0 flex-1 text-warning" title={problem.error}>{problem.kind === "taken" ? m.system_mcp_problem_taken() : m.system_mcp_problem_invalid()}</span>
                  <Button size="sm" variant="ghost" class="h-7 text-xs" data-testid="plugins-mcp-problem-remove" onclick={() => void removeProblem(problem.id)}>{m.system_mcp_problem_remove()}</Button>
                </li>
              {/each}
            </ul>
            <p class="m-0 mt-1 break-all text-[11px] leading-relaxed text-muted-foreground">{m.system_mcp_problems_hint({ path: $mcpFileStatus?.path ?? "mcp.json" })}</p>
          {/if}
          <Button size="sm" variant="outline" class="mt-2 h-7 text-xs" disabled={reloading} data-testid="plugins-mcp-reload" onclick={() => void reloadFile()}>{m.system_mcp_reload()}</Button>
        </div>
      {/if}
      {#if remotes.length || hostThirdParty.length}
        <div class="mt-3 grid gap-3 [grid-template-columns:repeat(auto-fill,minmax(15rem,1fr))]" data-testid="plugins-grid-third-party">
          {#each remotes as plugin (plugin.manifest.id)}
            {@render card(plugin)}
          {/each}
          {#each hostThirdParty as plugin (plugin.id)}
            {@render hostCard(plugin)}
          {/each}
        </div>
      {/if}
    {/if}
  {:else}
    <PluginMarketView />
  {/if}
</div>

<AddMcpServerDialog bind:open={adding} onAdded={() => (pollUntil = Date.now() + 60_000)} />
<InstallPluginDialog bind:open={installingDialog} bind:tab={installTab} onInstalled={() => (pollUntil = Date.now() + 60_000)} />
{#if infoPlugin}<PluginInfoDialog plugin={infoPlugin} bind:open={infoOpen} />{/if}
{#if uninstallTarget}
  <UninstallPluginDialog pluginId={uninstallTarget.id} pluginName={uninstallTarget.name} bind:open={uninstallOpen} />
{/if}
