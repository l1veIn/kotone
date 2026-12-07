<script lang="ts">
  import * as Dialog from "$lib/components/ui/dialog";
  import { Button } from "$lib/components/ui/button";
  import { Switch } from "$lib/components/ui/switch";
  import { pluginAutomationCopies } from "$lib/automation";
  import { uninstallMarketPlugin } from "$lib/pluginMarket";
  import { errText, toast } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  let {
    pluginId,
    pluginName,
    open = $bindable(false),
    onUninstalled,
  }: {
    pluginId: string;
    pluginName: string;
    open?: boolean;
    onUninstalled?: () => void;
  } = $props();

  let busy = $state(false);
  let copies = $state<{ id: string; name: string }[]>([]);
  let keepCopies = $state(true);

  $effect(() => {
    if (!open || !pluginId) return;
    keepCopies = true;
    const owner = pluginId;
    void pluginAutomationCopies(owner)
      .then((found) => {
        if (owner === pluginId) copies = found;
      })
      .catch(() => {
        copies = [];
      });
  });

  async function confirm() {
    busy = true;
    try {
      await uninstallMarketPlugin(pluginId, keepCopies);
      toast(true, m.system_plugins_uninstalled({ name: pluginName || pluginId }));
      open = false;
      onUninstalled?.();
    } catch (error) {
      toast(false, errText(error));
    } finally {
      busy = false;
    }
  }
</script>

<Dialog.Root open={open} onOpenChange={(next) => { if (!busy) open = next; }}>
  <Dialog.Content class="ui-scope sm:max-w-md" data-testid="plugin-uninstall-dialog" data-plugin-id={pluginId}>
    <Dialog.Header>
      <Dialog.Title>{m.system_plugins_uninstall_title({ name: pluginName || pluginId })}</Dialog.Title>
      <Dialog.Description>{m.system_plugins_uninstall_desc({ name: pluginName || pluginId })}</Dialog.Description>
    </Dialog.Header>

    {#if copies.length}
      <label class="flex items-center gap-2 text-xs text-foreground" data-testid="plugin-uninstall-copies">
        <Switch size="sm" data-testid="plugin-uninstall-keep-copies" bind:checked={keepCopies} />
        {m.system_mcp_remove_keep_copies({ count: copies.length })}
      </label>
    {/if}

    <Dialog.Footer>
      <Button variant="ghost" disabled={busy} data-testid="plugin-uninstall-cancel" onclick={() => (open = false)}>
        {m.system_common_cancel()}
      </Button>
      <Button variant="destructive" disabled={busy} data-testid="plugin-uninstall-confirm" onclick={() => void confirm()}>
        {m.system_plugins_uninstall_confirm()}
      </Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>
