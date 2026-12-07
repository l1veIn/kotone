<script lang="ts">
  import { onDestroy } from "svelte";
  import * as Dialog from "$lib/components/ui/dialog";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import {
    DEFAULT_NPM_REGISTRY,
    OFFICIAL_NPM_REGISTRY,
    installPluginFromMarket,
    onPluginMarketProgress,
    type MarketProgress,
  } from "$lib/pluginMarket";
  import { errText, toast } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  let {
    open = $bindable(false),
    onInstalled,
  }: {
    open?: boolean;
    onInstalled?: () => void;
  } = $props();

  type SourceTab = "npm" | "git" | "local";
  let tab = $state<SourceTab>("npm");
  let npmPackage = $state("");
  let npmRegistry = $state(DEFAULT_NPM_REGISTRY);
  let gitRepo = $state("");
  let gitMirror = $state("");
  let localPath = $state("");
  let localSha256 = $state("");
  let command = $state("");
  let installing = $state(false);
  let progress = $state<MarketProgress | null>(null);
  let errorText = $state("");
  let unlisten: (() => void) | null = null;

  $effect(() => {
    if (!open) {
      errorText = "";
      if (!installing) progress = null;
    }
  });

  onDestroy(() => {
    unlisten?.();
  });

  const canSubmit = $derived.by(() => {
    if (installing) return false;
    if (tab === "npm") return npmPackage.trim().length > 0;
    if (tab === "git") return gitRepo.trim().length > 0;
    return localPath.trim().length > 0;
  });

  async function submit() {
    if (!canSubmit) return;
    installing = true;
    errorText = "";
    progress = null;
    unlisten?.();
    unlisten = await onPluginMarketProgress((p) => {
      progress = p;
    });
    try {
      const res = await installPluginFromMarket({
        sourceKind: tab,
        target: tab === "npm" ? npmPackage.trim() : tab === "git" ? gitRepo.trim() : localPath.trim(),
        registry: tab === "npm" ? npmRegistry : undefined,
        mirror: tab === "git" ? gitMirror.trim() || undefined : undefined,
        sha256: tab === "local" ? localSha256.trim() || undefined : undefined,
        command: command.trim() || undefined,
      });
      toast(
        true,
        res.install.upgraded
          ? m.system_market_updated_toast({ name: res.install.name, version: res.install.version })
          : m.system_market_installed_toast({ name: res.install.name, version: res.install.version }),
      );
      npmPackage = "";
      gitRepo = "";
      localPath = "";
      localSha256 = "";
      command = "";
      open = false;
      onInstalled?.();
    } catch (error) {
      errorText = m.system_market_install_failed({ error: errText(error) });
      toast(false, errorText);
    } finally {
      unlisten?.();
      unlisten = null;
      installing = false;
    }
  }
</script>

<Dialog.Root open={open} onOpenChange={(next) => { if (!installing) open = next; }}>
  <Dialog.Content class="ui-scope sm:max-w-lg" data-testid="plugin-install-dialog">
    <Dialog.Header>
      <Dialog.Title>{m.system_install_dialog_title()}</Dialog.Title>
      <Dialog.Description>{m.system_install_dialog_desc()}</Dialog.Description>
    </Dialog.Header>

    <div class="flex flex-wrap gap-1 rounded-lg bg-muted p-1 text-xs" role="tablist">
      <button
        type="button"
        role="tab"
        aria-selected={tab === "npm"}
        data-testid="plugin-install-tab-npm"
        class="rounded-md px-2.5 py-1 transition-colors {tab === 'npm' ? 'bg-background font-medium text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'}"
        disabled={installing}
        onclick={() => (tab = "npm")}
      >{m.system_install_tab_npm()}</button>
      <button
        type="button"
        role="tab"
        aria-selected={tab === "git"}
        data-testid="plugin-install-tab-git"
        class="rounded-md px-2.5 py-1 transition-colors {tab === 'git' ? 'bg-background font-medium text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'}"
        disabled={installing}
        onclick={() => (tab = "git")}
      >{m.system_install_tab_git()}</button>
      <button
        type="button"
        role="tab"
        aria-selected={tab === "local"}
        data-testid="plugin-install-tab-local"
        class="rounded-md px-2.5 py-1 transition-colors {tab === 'local' ? 'bg-background font-medium text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground'}"
        disabled={installing}
        onclick={() => (tab = "local")}
      >{m.system_install_tab_local()}</button>
    </div>

    <div class="space-y-3">
      {#if tab === "npm"}
        <label class="block space-y-1">
          <span class="text-xs font-medium text-foreground">{m.system_install_npm_package_label()}</span>
          <Input
            bind:value={npmPackage}
            placeholder={m.system_install_npm_package_placeholder()}
            class="font-mono text-xs"
            disabled={installing}
            data-testid="plugin-install-npm-package"
          />
        </label>
        <label class="block space-y-1">
          <span class="text-xs font-medium text-foreground">{m.system_market_registry_label()}</span>
          <select
            bind:value={npmRegistry}
            disabled={installing}
            data-testid="plugin-install-npm-registry"
            class="h-9 w-full rounded-md border border-input bg-background px-3 text-xs text-foreground focus-visible:outline-2 focus-visible:outline-primary"
          >
            <option value={DEFAULT_NPM_REGISTRY}>{m.system_market_registry_npmmirror()}</option>
            <option value={OFFICIAL_NPM_REGISTRY}>{m.system_market_registry_npmjs()}</option>
          </select>
        </label>
      {:else if tab === "git"}
        <label class="block space-y-1">
          <span class="text-xs font-medium text-foreground">{m.system_install_git_repo_label()}</span>
          <Input
            bind:value={gitRepo}
            placeholder={m.system_install_git_repo_placeholder()}
            class="font-mono text-xs"
            disabled={installing}
            data-testid="plugin-install-git-repo"
          />
        </label>
        <label class="block space-y-1">
          <span class="text-xs font-medium text-foreground">{m.system_install_git_mirror_label()}</span>
          <Input
            bind:value={gitMirror}
            placeholder={m.system_install_git_mirror_placeholder()}
            class="font-mono text-xs"
            disabled={installing}
            data-testid="plugin-install-git-mirror"
          />
        </label>
      {:else}
        <label class="block space-y-1">
          <span class="text-xs font-medium text-foreground">{m.system_install_local_path_label()}</span>
          <Input
            bind:value={localPath}
            placeholder={m.system_install_local_path_placeholder()}
            class="font-mono text-xs"
            disabled={installing}
            data-testid="plugin-install-local-path"
          />
        </label>
        <label class="block space-y-1">
          <span class="text-xs font-medium text-foreground">{m.system_install_local_sha256_label()}</span>
          <Input
            bind:value={localSha256}
            placeholder={m.system_install_local_sha256_placeholder()}
            class="font-mono text-xs"
            disabled={installing}
            data-testid="plugin-install-local-sha256"
          />
        </label>
      {/if}

      <label class="block space-y-1">
        <span class="text-xs font-medium text-foreground">{m.system_install_command_label()}</span>
        <Input
          bind:value={command}
          placeholder={m.system_install_command_placeholder()}
          class="font-mono text-xs"
          disabled={installing}
          data-testid="plugin-install-command"
        />
      </label>

      {#if installing || progress}
        <div class="space-y-1.5 rounded-lg border border-hairline bg-muted/40 p-2.5 text-xs" data-testid="plugin-install-progress">
          <div class="flex items-center justify-between gap-2 text-foreground">
            <span class="truncate">{progress?.message ?? m.system_market_installing()}</span>
            {#if progress?.percent !== undefined && progress?.percent !== null}
              <span class="shrink-0 font-mono text-[11px] text-muted-foreground">{progress.percent}%</span>
            {/if}
          </div>
          <div class="h-1.5 w-full overflow-hidden rounded-full bg-muted">
            <div
              class="h-full bg-primary transition-[width] duration-200"
              style="width: {progress?.percent ?? 15}%"
            ></div>
          </div>
        </div>
      {/if}

      {#if errorText}
        <p role="alert" class="m-0 text-xs text-destructive" data-testid="plugin-install-error">{errorText}</p>
      {/if}
    </div>

    <Dialog.Footer>
      <Button variant="ghost" disabled={installing} data-testid="plugin-install-cancel" onclick={() => (open = false)}>
        {m.system_common_cancel()}
      </Button>
      <Button disabled={!canSubmit} data-testid="plugin-install-submit" onclick={() => void submit()}>
        {installing ? m.system_market_installing() : m.system_install_submit()}
      </Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>
