<script lang="ts">
  /*
   * 查找设置（ADR 073“玩家能看到什么变化”第二条，第 3 期）：查配置目录里的三类——Kotone 自己的、插件的设置、插件带的自动化的参数，
   * 每项给名字、说明、现在的值、默认值、改没改过。只读：不在这里改值，“去改”跳到它原来的位置（插件的设置 → 那个插件的页面，
   * 自动化的参数 → 「自动化」页，Kotone 自己的 → 设置说明里写的位置）。`secret` 只有 `***`（后端给的就是）。
   * 入口是「设置」分页那一排右边一个小按钮（最不打扰的位置；待玩家定）。
   */
  import { Search } from "@lucide/svelte";
  import * as Dialog from "$lib/components/ui/dialog";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import { m } from "$lib/paraglide/messages.js";
  import { pluginsStore } from "$lib/plugins";
  import {
    canOpen, fieldValueText, isStructured, localizeField, namespaceOf, openField, searchConfig, type ConfigField, type ConfigSearchResult,
  } from "$lib/configCatalog";

  let { open = $bindable(false) }: { open?: boolean } = $props();

  let query = $state("");
  let onlyModified = $state(false);
  let result = $state<ConfigSearchResult | null>(null);
  let failed = $state("");
  let seq = 0;

  // 打开着时，关键词或“只看改过的”一变就重查（稍等一下，打字时不每个字都查）
  $effect(() => {
    if (!open) return;
    const q = query;
    const modified = onlyModified;
    const mine = ++seq;
    const timer = setTimeout(() => {
      searchConfig(q, modified)
        .then((found) => { if (mine === seq) { result = found; failed = ""; } })
        .catch((cause) => { if (mine === seq) failed = String(cause); });
    }, 120);
    return () => clearTimeout(timer);
  });

  const fields = $derived((result?.fields ?? []).map((f) => localizeField(f)));

  function source(field: ConfigField): string {
    const { namespace, plugin } = namespaceOf(field.key);
    if (namespace === "kotone") return m.system_config_search_source_kotone();
    const name = $pluginsStore.find((p) => p.manifest.id === plugin)?.manifest.name ?? plugin ?? "";
    return namespace === "plugin"
      ? m.system_config_search_source_plugin({ plugin: name })
      : m.system_config_search_source_automation({ plugin: name });
  }

  function go(field: ConfigField) {
    if (openField(field)) open = false;
  }
</script>

<Dialog.Root bind:open>
  <Dialog.Content class="sm:max-w-xl" data-testid="config-search-dialog">
    <Dialog.Header>
      <Dialog.Title>{m.system_config_search_title()}</Dialog.Title>
      <Dialog.Description>{m.system_config_search_description()}</Dialog.Description>
    </Dialog.Header>
    <div class="flex items-center gap-3">
      <div class="relative min-w-0 flex-1">
        <Search class="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" aria-hidden="true" />
        <Input class="h-8 pl-8 text-sm" bind:value={query} placeholder={m.system_config_search_placeholder()}
          aria-label={m.system_config_search_placeholder()} data-testid="config-search-input" />
      </div>
      <label class="flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
        <input type="checkbox" class="accent-[var(--color-primary)]" bind:checked={onlyModified} data-testid="config-search-modified" />
        {m.system_config_search_only_modified()}
      </label>
    </div>
    <div class="max-h-[55vh] space-y-2 overflow-y-auto py-1" data-testid="config-search-results">
      {#if failed}
        <p role="alert" class="m-0 text-xs text-destructive">{m.system_config_search_failed({ error: failed })}</p>
      {:else if result && !fields.length}
        <p class="m-0 py-6 text-center text-xs text-muted-foreground" data-testid="config-search-none">{m.system_config_search_none()}</p>
      {/if}
      {#each fields as field (field.key)}
        <article class="rounded-xl border border-hairline px-3 py-2" data-testid="config-search-item" data-key={field.key}
          data-modified={field.modified}>
          <div class="flex items-start gap-2">
            <div class="min-w-0 flex-1">
              <p class="m-0 flex flex-wrap items-center gap-1.5 text-[13px] font-medium text-foreground">
                <span data-testid="config-search-label">{field.label}</span>
                <span class="rounded bg-muted px-1.5 text-[10px] font-normal text-muted-foreground" data-testid="config-search-source">{source(field)}</span>
                {#if field.modified}
                  <span class="rounded bg-primary/10 px-1.5 text-[10px] font-normal text-primary" data-testid="config-search-changed">{m.system_config_search_changed()}</span>
                {/if}
              </p>
              <p class="m-0 mt-0.5 line-clamp-3 text-xs text-muted-foreground">{field.description}</p>
              <p class="m-0 mt-1 text-xs text-foreground/85" data-testid="config-search-values">
                {#if isStructured(field)}
                  {m.system_config_search_structured()}
                {:else}
                  {m.system_config_search_values({ value: fieldValueText(field, field.value), fallback: fieldValueText(field, field.default) })}
                {/if}
              </p>
            </div>
            {#if canOpen(field)}
              <Button size="sm" variant="outline" class="h-7 shrink-0" onclick={() => go(field)} data-testid="config-search-open">
                {m.system_config_search_open()}
              </Button>
            {:else}
              <span class="shrink-0 pt-1 text-[11px] text-muted-foreground" data-testid="config-search-nowhere">{m.system_config_search_nowhere()}</span>
            {/if}
          </div>
        </article>
      {/each}
      {#if result?.truncated}
        <p class="m-0 text-center text-[11px] text-muted-foreground">{m.system_config_search_truncated({ total: String(result.total) })}</p>
      {/if}
    </div>
  </Dialog.Content>
</Dialog.Root>
