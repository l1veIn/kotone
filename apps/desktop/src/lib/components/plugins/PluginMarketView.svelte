<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { Download, ExternalLink, RefreshCw, Search, Trash2 } from "@lucide/svelte";
  import * as Dialog from "$lib/components/ui/dialog";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import { openExternal } from "$lib/ipc";
  import {
    DEFAULT_NPM_REGISTRY,
    OFFICIAL_NPM_REGISTRY,
    installPluginFromMarket,
    listPluginMarket,
    marketListStore,
    onPluginMarketProgress,
    type MarketPluginItem,
    type MarketProgress,
  } from "$lib/pluginMarket";
  import PluginLogo from "./PluginLogo.svelte";
  import UninstallPluginDialog from "./UninstallPluginDialog.svelte";
  import { errText, toast } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  let registry = $state(DEFAULT_NPM_REGISTRY);
  let query = $state("");
  let loading = $state(false);
  let loadError = $state("");
  let busyId = $state<string | null>(null);
  let progress = $state<MarketProgress | null>(null);
  let detailId = $state<string | null>(null);
  let detailOpen = $state(false);
  let uninstallTarget = $state<{ id: string; name: string } | null>(null);
  let uninstallOpen = $state(false);

  let unlisten: (() => void) | null = null;

  const detailItem = $derived(
    detailId ? ($marketListStore?.plugins ?? []).find((p) => p.id === detailId) ?? null : null,
  );

  const filtered = $derived.by((): MarketPluginItem[] => {
    const items = $marketListStore?.plugins ?? [];
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      (p) =>
        p.name.toLowerCase().includes(q) ||
        p.id.toLowerCase().includes(q) ||
        p.description.toLowerCase().includes(q) ||
        p.author.toLowerCase().includes(q) ||
        p.tags.some((t) => t.toLowerCase().includes(q)),
    );
  });

  async function refresh() {
    loading = true;
    loadError = "";
    try {
      await listPluginMarket(registry);
    } catch (error) {
      loadError = m.system_market_load_failed({ error: errText(error) });
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    if (!$marketListStore) {
      void refresh();
    }
    void onPluginMarketProgress((p) => {
      progress = p;
    }).then((off) => {
      unlisten = off;
    });
  });

  onDestroy(() => {
    unlisten?.();
  });

  async function installOrUpdate(item: MarketPluginItem) {
    busyId = item.id;
    progress = null;
    try {
      const res = await installPluginFromMarket({
        sourceKind: item.updateAvailable ? "update" : "market",
        target: item.id,
        registry,
      });
      toast(
        true,
        res.install.upgraded
          ? m.system_market_updated_toast({ name: item.name, version: res.install.version })
          : m.system_market_installed_toast({ name: item.name, version: res.install.version }),
      );
    } catch (error) {
      toast(false, m.system_market_install_failed({ error: errText(error) }));
    } finally {
      busyId = null;
      progress = null;
    }
  }

  function openDetail(item: MarketPluginItem) {
    detailId = item.id;
    detailOpen = true;
  }

  function askUninstall(item: MarketPluginItem) {
    uninstallTarget = { id: item.id, name: item.name };
    uninstallOpen = true;
  }

  function safeHttps(url: string | null | undefined): string | null {
    return typeof url === "string" && /^https:\/\/\S+$/.test(url.trim()) ? url.trim() : null;
  }
</script>

<div class="mt-5 space-y-4" data-testid="plugin-market-view">
  <div class="flex flex-wrap items-center gap-2.5">
    <div class="relative min-w-56 flex-1">
      <Search class="pointer-events-none absolute top-2.5 left-3 size-3.5 text-muted-foreground" />
      <Input
        bind:value={query}
        placeholder={m.system_market_search_placeholder()}
        class="h-8 pl-8 text-xs"
        data-testid="plugin-market-search"
      />
    </div>
    <label class="flex items-center gap-1.5 text-xs text-muted-foreground">
      <span>{m.system_market_registry_label()}</span>
      <select
        bind:value={registry}
        onchange={() => void refresh()}
        data-testid="plugin-market-registry"
        class="h-8 rounded-md border border-input bg-background px-2.5 text-xs text-foreground focus-visible:outline-2 focus-visible:outline-primary"
      >
        <option value={DEFAULT_NPM_REGISTRY}>{m.system_market_registry_npmmirror()}</option>
        <option value={OFFICIAL_NPM_REGISTRY}>{m.system_market_registry_npmjs()}</option>
      </select>
    </label>
    <Button
      size="sm"
      variant="outline"
      class="h-8 gap-1.5 text-xs"
      disabled={loading}
      data-testid="plugin-market-refresh"
      onclick={() => void refresh()}
    >
      <RefreshCw class="size-3.5 {loading ? 'animate-spin' : ''}" />
      {m.system_market_refresh()}
    </Button>
  </div>

  {#if loading && !$marketListStore}
    <p class="m-0 py-8 text-center text-xs text-muted-foreground" data-testid="plugin-market-loading">
      {m.system_market_loading()}
    </p>
  {:else if loadError}
    <div class="rounded-xl border border-destructive/40 bg-destructive/5 px-4 py-3 text-xs text-destructive" data-testid="plugin-market-error">
      {loadError}
    </div>
  {:else if !filtered.length}
    <p class="m-0 py-8 text-center text-xs text-muted-foreground" data-testid="plugin-market-empty">
      {m.system_market_empty()}
    </p>
  {:else}
    <div class="grid gap-3 [grid-template-columns:repeat(auto-fill,minmax(16.5rem,1fr))]" data-testid="plugin-market-grid">
      {#each filtered as item (item.id)}
        {@const isBusy = busyId === item.id}
        <div
          class="flex min-h-40 flex-col rounded-2xl border border-hairline bg-card p-4 transition-colors hover:border-primary/40"
          data-testid={`plugin-market-card-${item.id}`}
          data-installed={item.installed}
          data-updatable={item.updateAvailable}
        >
          <div class="flex items-start gap-3">
            <PluginLogo id={item.id} name={item.name} src={item.icon ?? null} size={40} testid={`plugin-market-card-${item.id}-logo`} />
            <div class="min-w-0 flex-1">
              <div class="flex flex-wrap items-center gap-1.5">
                <span class="truncate text-sm font-semibold text-foreground">{item.name}</span>
                <span class="rounded bg-muted px-1.5 font-mono text-[10px] text-muted-foreground">v{item.version}</span>
              </div>
              <p class="m-0 mt-0.5 truncate font-mono text-[11px] text-muted-foreground">{item.id}</p>
            </div>
          </div>

          <p class="mt-2.5 mb-0 line-clamp-2 text-xs leading-relaxed text-muted-foreground">{item.description}</p>

          <div class="mt-2 flex flex-wrap items-center gap-1.5 text-[10px]">
            <span class="text-muted-foreground">{m.system_market_author({ author: item.author })}</span>
            {#if item.updateAvailable}
              <span
                class="rounded bg-warning/15 px-1.5 py-0.5 font-medium text-warning"
                data-testid={`plugin-market-card-${item.id}-updatable`}
              >
                {m.system_market_updatable_badge({ current: item.installedVersion ?? "?", latest: item.version })}
              </span>
            {:else if item.installed}
              <span
                class="rounded bg-success/15 px-1.5 py-0.5 font-medium text-success"
                data-testid={`plugin-market-card-${item.id}-installed`}
              >
                {m.system_market_installed_badge()}
              </span>
            {/if}
            {#each item.tags.slice(0, 3) as tag (tag)}
              <span class="rounded bg-muted px-1.5 py-0.5 text-muted-foreground">{tag}</span>
            {/each}
          </div>

          {#if isBusy}
            <div class="mt-2.5 space-y-1" data-testid={`plugin-market-card-${item.id}-progress`}>
              <p class="m-0 truncate text-[11px] text-primary">
                {progress?.message ?? m.system_market_installing()}
                {#if progress?.percent !== undefined && progress?.percent !== null}({progress.percent}%){/if}
              </p>
              <div class="h-1 w-full overflow-hidden rounded-full bg-muted">
                <div class="h-full bg-primary transition-[width] duration-150" style="width: {progress?.percent ?? 20}%"></div>
              </div>
            </div>
          {/if}

          <div class="mt-auto flex items-center gap-2 pt-3">
            <Button
              size="sm"
              variant="ghost"
              class="h-7 px-2.5 text-xs"
              data-testid={`plugin-market-card-${item.id}-detail`}
              onclick={() => openDetail(item)}
            >
              {m.system_market_detail_button()}
            </Button>

            <div class="ml-auto flex items-center gap-1.5">
              {#if item.installed}
                <Button
                  size="sm"
                  variant="ghost"
                  class="h-7 px-2 text-xs text-destructive hover:bg-destructive/10 hover:text-destructive"
                  disabled={busyId !== null}
                  data-testid={`plugin-market-card-${item.id}-uninstall`}
                  onclick={() => askUninstall(item)}
                >
                  <Trash2 class="size-3.5" />
                  {m.system_plugins_uninstall()}
                </Button>
              {/if}
              {#if item.updateAvailable}
                <Button
                  size="sm"
                  class="h-7 gap-1 px-2.5 text-xs"
                  disabled={busyId !== null}
                  data-testid={`plugin-market-card-${item.id}-update`}
                  onclick={() => void installOrUpdate(item)}
                >
                  <Download class="size-3.5" />
                  {isBusy ? m.system_market_installing() : m.system_market_update_button()}
                </Button>
              {:else if !item.installed}
                <Button
                  size="sm"
                  class="h-7 gap-1 px-2.5 text-xs"
                  disabled={busyId !== null}
                  data-testid={`plugin-market-card-${item.id}-install`}
                  onclick={() => void installOrUpdate(item)}
                >
                  <Download class="size-3.5" />
                  {isBusy ? m.system_market_installing() : m.system_market_install_button()}
                </Button>
              {/if}
            </div>
          </div>
        </div>
      {/each}
    </div>
  {/if}
</div>

<Dialog.Root bind:open={detailOpen}>
  <Dialog.Content class="ui-scope sm:max-w-lg" data-testid="plugin-market-detail-dialog">
    {#if detailItem}
      {@const homeUrl = safeHttps(detailItem.homepage)}
      {@const repoUrl = safeHttps(detailItem.repo)}
      <Dialog.Header>
        <div class="flex items-start gap-3">
          <PluginLogo id={detailItem.id} name={detailItem.name} src={detailItem.icon ?? null} size={44} testid="plugin-market-detail-logo" />
          <div class="min-w-0 flex-1">
            <Dialog.Title class="flex flex-wrap items-center gap-2">
              <span data-testid="plugin-market-detail-name">{detailItem.name}</span>
              <span class="rounded bg-muted px-1.5 font-mono text-[11px] font-normal text-muted-foreground">v{detailItem.version}</span>
            </Dialog.Title>
            <Dialog.Description class="mt-1 text-xs leading-relaxed">
              {detailItem.description}
            </Dialog.Description>
          </div>
        </div>
      </Dialog.Header>

      <dl class="m-0 grid grid-cols-[6.5rem_1fr] gap-x-3 gap-y-1.5 text-xs">
        <dt class="text-muted-foreground">{m.system_market_detail_version()}</dt>
        <dd class="m-0 font-mono text-foreground">v{detailItem.version}</dd>

        {#if detailItem.installedVersion}
          <dt class="text-muted-foreground">{m.system_market_detail_installed_version()}</dt>
          <dd class="m-0 font-mono text-foreground">v{detailItem.installedVersion}</dd>
        {/if}

        <dt class="text-muted-foreground">{m.system_plugins_info_author()}</dt>
        <dd class="m-0 text-foreground">{detailItem.author}</dd>

        {#if detailItem.kotone}
          <dt class="text-muted-foreground">{m.system_market_detail_kotone()}</dt>
          <dd class="m-0 font-mono text-foreground">{detailItem.kotone}</dd>
        {/if}

        {#if detailItem.npm}
          <dt class="text-muted-foreground">{m.system_market_detail_npm()}</dt>
          <dd class="m-0 font-mono break-all text-foreground">{detailItem.npm}</dd>
        {/if}

        {#if repoUrl}
          <dt class="text-muted-foreground">{m.system_market_detail_repo()}</dt>
          <dd class="m-0 min-w-0">
            <button
              type="button"
              class="inline-flex items-center gap-1 break-all text-left text-primary underline-offset-2 hover:underline"
              onclick={() => void openExternal(repoUrl).catch(() => {})}
            >
              {repoUrl}
              <ExternalLink class="size-3 shrink-0" />
            </button>
          </dd>
        {/if}

        {#if homeUrl}
          <dt class="text-muted-foreground">{m.system_market_detail_homepage()}</dt>
          <dd class="m-0 min-w-0">
            <button
              type="button"
              class="inline-flex items-center gap-1 break-all text-left text-primary underline-offset-2 hover:underline"
              onclick={() => void openExternal(homeUrl).catch(() => {})}
            >
              {homeUrl}
              <ExternalLink class="size-3 shrink-0" />
            </button>
          </dd>
        {/if}

        {#if detailItem.tags.length}
          <dt class="text-muted-foreground">{m.system_market_detail_tags()}</dt>
          <dd class="m-0 flex flex-wrap gap-1">
            {#each detailItem.tags as tag (tag)}
              <span class="rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">{tag}</span>
            {/each}
          </dd>
        {/if}
      </dl>

      <Dialog.Footer>
        <Button variant="ghost" data-testid="plugin-market-detail-close" onclick={() => (detailOpen = false)}>
          {m.system_common_close()}
        </Button>
        {#if detailItem.installed}
          <Button
            variant="destructive"
            disabled={busyId !== null}
            data-testid="plugin-market-detail-uninstall"
            onclick={() => {
              detailOpen = false;
              askUninstall(detailItem);
            }}
          >
            {m.system_plugins_uninstall()}
          </Button>
        {/if}
        {#if detailItem.updateAvailable}
          <Button
            disabled={busyId !== null}
            data-testid="plugin-market-detail-update"
            onclick={() => {
              detailOpen = false;
              void installOrUpdate(detailItem);
            }}
          >
            {m.system_market_update_button()}
          </Button>
        {:else if !detailItem.installed}
          <Button
            disabled={busyId !== null}
            data-testid="plugin-market-detail-install"
            onclick={() => {
              detailOpen = false;
              void installOrUpdate(detailItem);
            }}
          >
            {m.system_market_install_button()}
          </Button>
        {/if}
      </Dialog.Footer>
    {/if}
  </Dialog.Content>
</Dialog.Root>

{#if uninstallTarget}
  <UninstallPluginDialog
    pluginId={uninstallTarget.id}
    pluginName={uninstallTarget.name}
    bind:open={uninstallOpen}
  />
{/if}
