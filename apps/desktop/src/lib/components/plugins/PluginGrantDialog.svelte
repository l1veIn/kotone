<script lang="ts">
  // 插件带的自动化能做什么——自己弹一次的说明（ADR 067 第 3 期“授权弹窗”；界面上不说“授权”，照术语表说“权限”“允许”）。
  // 全 Kotone 只有这一个（挂在 Settings.svelte），弹哪个插件的看 `stores/pluginGrantsPrompt`：
  //   - 第三方插件：信任连上、它带的自动化出现了、还没点过“好”，就排上（启动时、`kotone://automations-updated` 时看一遍），
  //     不等玩家点开插件页；
  //   - 内置插件：第一次打开它的插件页时排上（PluginPage）。
  // 内容就是 PluginGrantPanel（和插件页「设置」、「设置 → 权限」那一行同一份）。点“好”记下（第三方的自动化这之后才运行）；
  // “以后再说”只关掉（这次运行里不再弹）。关掉以后才轮到插件页的“风险和许可”（不叠在一起）。
  import { onMount } from "svelte";
  import * as Dialog from "$lib/components/ui/dialog";
  import { Button } from "$lib/components/ui/button";
  import { m } from "$lib/paraglide/messages.js";
  import { errText, toast } from "$lib/stores/ui";
  import { subscribeAutomations } from "$lib/automation";
  import { allPluginGrants, grantsUnseen, pluginGrants, setPluginGrant, type PluginGrants } from "$lib/pluginGrants";
  import { grantsPrompt, grantsPromptClosed, promptGrants } from "$lib/stores/pluginGrantsPrompt";
  import PluginGrantPanel from "./PluginGrantPanel.svelte";

  let grants = $state<PluginGrants | null>(null);
  let open = $state(false);
  let scanning = false;

  /** 第三方插件里还没点过“好”、带了自动化的：排上（防并发重入，弹窗打开时不重复扫描干扰点击）。 */
  async function scan() {
    if (scanning || open) return;
    scanning = true;
    try {
      for (const g of await allPluginGrants()) {
        if (!g.builtin && grantsUnseen(g)) promptGrants(g.plugin);
      }
    } catch {
      // 读不到就下次再看
    } finally {
      scanning = false;
    }
  }

  $effect(() => {
    const plugin = $grantsPrompt;
    if (!plugin) return;
    let live = true;
    void pluginGrants(plugin).then((next) => {
      if (!live) return;
      if (next && grantsUnseen(next)) {
        grants = next;
        open = true;
      } else {
        grantsPromptClosed();
      }
    }).catch(() => { if (live) grantsPromptClosed(); });
    return () => { live = false; };
  });

  // 关掉（“好”“以后再说”、点外面、Esc）：轮到下一个
  let wasOpen = false;
  $effect(() => {
    if (open) wasOpen = true;
    else if (wasOpen) {
      wasOpen = false;
      grants = null;
      grantsPromptClosed();
    }
  });

  onMount(() => {
    void scan();
    let off: (() => void) | null = null;
    let disposed = false;
    void subscribeAutomations(() => void scan()).then((fn) => { if (disposed) fn(); else off = fn; });
    return () => { disposed = true; off?.(); };
  });

  async function accept() {
    if (!grants) return;
    try {
      await setPluginGrant(grants.plugin, { accept: true });
      open = false;
    } catch (error) {
      toast(false, m.system_grants_failed({ error: errText(error) }));
    }
  }
</script>

{#if grants}
  <Dialog.Root bind:open>
    <Dialog.Content class="ui-scope max-h-[85vh] overflow-y-auto sm:max-w-lg" data-testid="plugin-grants-dialog" data-plugin-id={grants.plugin}>
      <Dialog.Header>
        <Dialog.Title>{m.system_grants_dialog_title({ plugin: grants.name })}</Dialog.Title>
        <Dialog.Description>{grants.builtin ? m.system_grants_dialog_desc_builtin() : m.system_grants_dialog_desc_third()}</Dialog.Description>
      </Dialog.Header>
      <PluginGrantPanel {grants} onchange={(next) => (grants = next)} />
      <Dialog.Footer class="items-center gap-2 sm:justify-end">
        <Button variant="ghost" data-testid="plugin-grants-later" onclick={() => (open = false)}>{m.system_grants_later()}</Button>
        <Button data-testid="plugin-grants-ok" onclick={() => void accept()}>{m.system_grants_ok()}</Button>
      </Dialog.Footer>
    </Dialog.Content>
  </Dialog.Root>
{/if}
