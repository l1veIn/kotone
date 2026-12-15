<script lang="ts">
  // 插件带的一条自动化（ADR 067 第 2 期，实例）：「自动化」页按插件分组那一块和插件页「设置」里“这个插件带的自动化”都用它。
  // 能开关、能调参数（和插件设置同一个表单、同一个字段定义）；不能删（删就是关）；源码在插件里，点“看源码”读整个 .luau 文件；
  // 「自动化」页上还有“改源码”（`onEdit`）：改了会复制成一条你自己的自动化，不再跟着插件更新，这一条关掉。
  // 现在不跑的（插件关着、第三方插件要等权限里允许）写一行为什么；插件升级后重置了参数的写一行字。
  import { ChevronDown, Code, Gamepad2, Pencil, SlidersHorizontal } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { Switch } from "$lib/components/ui/switch";
  import HelpTip from "$lib/components/settings/HelpTip.svelte";
  import PluginSettingsForm from "$lib/components/plugins/PluginSettingsForm.svelte";
  import { getAutomation, setPluginAutomation, type Automation, type AutomationDependency, type AutomationInstance } from "$lib/automation";
  import { describeTrigger, eventCatalog } from "$lib/automationTriggers";
  import { pluginEnabled, pluginsStore, setPluginEnabled } from "$lib/plugins";
  import { localizeSettingsForm, pluginMessagesOf, thirdPartyText } from "$lib/pluginI18n";
  import type { SettingsChange, SettingsForm } from "$lib/pluginSettings";
  import { companionName } from "$lib/stores/companion";
  import { errText, settingsStore, toast } from "$lib/stores/ui";
  import { listSeparator } from "$lib/locale";
  import { m } from "$lib/paraglide/messages.js";

  let { item, onEdit = null, onChanged = () => {} }: {
    item: Automation;
    /** 「自动化」页：打开编辑器改源码（插件页上没有）。 */
    onEdit?: ((item: Automation) => void) | null;
    onChanged?: () => void;
  } = $props();

  const view = $derived(item.instance as AutomationInstance);
  // 给玩家看的字（名字、说明、参数）照插件自己的文字换成界面语言的（第三方的 remote.i18n、走插件桥的内置插件的 bridge.i18n）
  const i18n = $derived(pluginMessagesOf($pluginsStore.find((p) => p.manifest.id === view.plugin)));
  const tr = (text: string) => thirdPartyText(i18n, text);
  const name = $derived(tr(item.name));
  const catalog = $derived(eventCatalog($pluginsStore, $settingsStore));
  let busy = $state(false);
  let enablingDep = $state<string | null>(null);
  let paramsOpen = $state(false);
  let sourceOpen = $state(false);
  let file = $state<string | null>(null);

  /** 结合实时 settingsStore 算每项跨插件依赖的当前开启状态，点一键开启后立刻消掉告警。 */
  const deps = $derived((view.dependencies ?? []).map((dep: AutomationDependency) => {
    const entry = $pluginsStore.find((p) => p.manifest.id === dep.plugin);
    const installed = entry ? true : dep.installed;
    const enabled = entry && $settingsStore ? pluginEnabled($settingsStore, entry.manifest) : dep.enabled;
    return { ...dep, name: entry ? tr(entry.manifest.name) : dep.name, installed, enabled };
  }));
  const missingDeps = $derived(deps.filter((d) => !d.installed || !d.enabled));

  async function enableDependency(dep: AutomationDependency) {
    if (enablingDep) return;
    enablingDep = dep.plugin;
    try {
      await setPluginEnabled(dep.plugin, true);
      toast(true, m.auto_plugin_dep_enabled_toast({ plugin: dep.name }));
      onChanged();
    } catch (error) {
      toast(false, m.auto_plugin_change_failed({ error: errText(error) }));
    } finally {
      enablingDep = null;
    }
  }

  /** 参数照插件设置的表单画（同一个字段定义），字换成界面语言的。 */
  function formOf(automation: Automation): SettingsForm {
    const instance = automation.instance as AutomationInstance;
    const form = { plugin: automation.id, version: 0, fields: instance.fields.map((f) => ({ ...f })), groups: [], values: instance.values, secrets: {} };
    const localized = localizeSettingsForm(form, i18n);
    // 参数的字里写“{名字}”的换成她现在的名字（语音输入的“让{名字}知道我发了什么”，ADR 070）
    const her = (text: string) => text.replaceAll("{名字}", $companionName); // i18n-ignore：插件写的占位符，不是界面文字
    for (const field of localized.fields) {
      field.label = her(field.label);
      if (field.description) field.description = her(field.description);
    }
    return localized;
  }
  const form = $derived(formOf(item));

  function blockedText(instance: AutomationInstance): string {
    switch (instance.blocked) {
      case "pluginOff": return m.auto_plugin_blocked_plugin_off({ plugin: tr(instance.pluginName) });
      case "needsPermission": return m.auto_plugin_blocked_needs_permission();
      default: return m.auto_plugin_blocked_other({ reason: String(instance.blocked) });
    }
  }

  async function toggle(enabled: boolean) {
    if (busy) return;
    busy = true;
    try {
      await setPluginAutomation(item.id, { enabled });
      toast(true, enabled ? m.auto_plugin_turned_on({ name }) : m.auto_plugin_turned_off({ name }));
      onChanged();
    } catch (error) {
      toast(false, m.auto_plugin_change_failed({ error: errText(error) }));
    } finally {
      busy = false;
    }
  }

  async function saveParams(change: SettingsChange): Promise<SettingsForm> {
    const updated = await setPluginAutomation(item.id, { params: change.values });
    onChanged();
    return formOf(updated);
  }

  async function showSource() {
    sourceOpen = !sourceOpen;
    if (!sourceOpen || file !== null) return;
    try {
      file = (await getAutomation(item.id)).instance?.file ?? "";
    } catch (error) {
      sourceOpen = false;
      toast(false, m.auto_list_read_failed({ error: errText(error) }));
    }
  }
</script>

<li data-testid="plugin-automation" data-automation-id={item.id} data-plugin={view.plugin} data-enabled={view.enabled}
  data-blocked={view.blocked ?? ""} class:opacity-60={!!view.blocked}
  tabindex="-1" class="focus:bg-primary/5 focus:outline-2 focus:-outline-offset-2 focus:outline-ring">
  <div class="flex items-start gap-3 px-4 py-3">
    <Switch class="mt-0.5" data-testid="plugin-automation-toggle" checked={view.enabled} disabled={busy}
      aria-label={m.auto_plugin_toggle_aria({ name })} onCheckedChange={(checked) => void toggle(checked)} />
    <div class="min-w-0 flex-1">
      <div class="flex items-center gap-1.5">
        <p class="m-0 truncate text-[13px] font-medium text-foreground" data-testid="plugin-automation-name">{name}</p>
        {#if item.description}
          <HelpTip content={tr(item.description)} testid="plugin-automation-description-help" />
        {/if}
      </div>
      <p class="m-0 mt-0.5 flex flex-wrap items-center gap-x-2 text-[11px] text-muted-foreground">
        {#if item.on}<span class="flex items-center gap-1" data-testid="plugin-automation-trigger"><Gamepad2 class="size-3" />{describeTrigger(item.on, catalog)}</span>{/if}
        {#if deps.length && !missingDeps.length}
          <span data-testid="plugin-automation-deps-ok">{m.auto_plugin_dep_label({ plugins: deps.map((d) => d.name).join(listSeparator()) })}</span>
        {/if}
        {#if view.fields.length}<span data-testid="plugin-automation-values">{form.fields.map((f) => {
          const short = f.key.split(".").pop() ?? f.key;
          const value = view.values[short];
          const shown = typeof value === "boolean" ? (value ? m.system_config_search_on() : m.system_config_search_off())
            : typeof value === "string" ? (f.optionLabels?.[value] ?? value) : String(value ?? "");
          return m.auto_plugin_value({ label: f.label, value: shown });
        }).join(listSeparator())}</span>{/if}
      </p>
      {#if view.update?.note.trim()}
        <p class="m-0 mt-1 text-xs wrap-anywhere text-foreground/85" data-testid="plugin-automation-update">
          <span class="mr-1 font-medium text-primary">{m.auto_plugin_update_label()}</span>{tr(view.update.note)}
        </p>
      {/if}
      {#if view.blocked}
        <p class="m-0 mt-1 text-xs text-warning" data-testid="plugin-automation-blocked">{blockedText(view)}</p>
      {/if}
      {#if missingDeps.length && !view.blocked}
        <div class="mt-1.5 flex flex-wrap items-center gap-2 rounded-lg border border-warning/35 bg-warning/8 px-2.5 py-1.5 text-xs text-warning"
          data-testid="plugin-automation-deps">
          {#each missingDeps as dep (dep.plugin)}
            <span class="flex flex-wrap items-center gap-2" data-testid="plugin-automation-dep-item" data-dep={dep.plugin}>
              <span>{dep.installed ? m.auto_plugin_dep_off({ plugin: dep.name }) : m.auto_plugin_dep_missing({ plugin: dep.name })}</span>
              {#if dep.installed && !dep.enabled}
                <Button size="sm" variant="outline" class="h-6 border-warning/40 px-2 text-[11px] text-warning hover:bg-warning/15"
                  disabled={enablingDep === dep.plugin} data-testid="plugin-automation-enable-dep"
                  onclick={() => void enableDependency(dep)}>{m.auto_plugin_dep_enable({ plugin: dep.name })}</Button>
              {/if}
            </span>
          {/each}
        </div>
      {/if}
      {#if item.needsConfirm}
        <!-- 程序里调了要你允许的工具（ADR 046）：真正的“允许”在 ADR 067 第 3 期 -->
        <p class="m-0 mt-1 text-xs text-warning" data-testid="plugin-automation-needs-confirm">{m.auto_plugin_needs_confirm()}</p>
      {/if}
      {#if view.notice}
        <p class="m-0 mt-1 text-xs text-warning" data-testid="plugin-automation-notice">{m.auto_plugin_notice({
          version: view.notice.version,
          params: view.notice.params.map((label) => m.auto_plugin_notice_param({ label: tr(label) })).join(listSeparator()),
        })}</p>
      {/if}
    </div>
    <div class="flex shrink-0 flex-wrap items-center justify-end gap-1">
      {#if view.fields.length}
        <Button size="sm" variant="ghost" class="h-7 gap-1 px-2 text-xs" aria-expanded={paramsOpen} data-testid="plugin-automation-params-toggle"
          onclick={() => (paramsOpen = !paramsOpen)}><SlidersHorizontal class="size-3.5" />{m.auto_plugin_params()}</Button>
      {/if}
      <Button size="sm" variant="ghost" class="h-7 gap-1 px-2 text-xs" aria-expanded={sourceOpen} data-testid="plugin-automation-source-toggle"
        onclick={() => void showSource()}><Code class="size-3.5" />{sourceOpen ? m.auto_plugin_source_hide() : m.auto_plugin_source_show()}
        <ChevronDown class="size-3 transition-transform {sourceOpen ? 'rotate-180' : ''}" /></Button>
      {#if onEdit}
        <Button size="sm" variant="ghost" class="h-7 gap-1 px-2 text-xs" data-testid="plugin-automation-edit"
          onclick={() => onEdit?.(item)}><Pencil class="size-3.5" />{m.auto_plugin_source_edit()}</Button>
      {/if}
    </div>
  </div>
  {#if paramsOpen}
    <div class="mx-4 mb-3 rounded-xl border border-hairline bg-background/40 px-3 pb-3">
      <PluginSettingsForm {form} name={tr(view.pluginName)} title={m.auto_plugin_params_title()} testid="plugin-automation-params"
        save={saveParams} onsaved={() => {}} />
    </div>
  {/if}
  {#if sourceOpen}
    <div class="mx-4 mb-3 space-y-1.5" data-testid="plugin-automation-source-block">
      <p class="m-0 text-[11px] text-muted-foreground">{m.auto_plugin_source_note({ companion: $companionName })}</p>
      {#if file !== null}
        <pre class="m-0 max-h-80 overflow-auto rounded-lg border border-hairline bg-muted/40 p-3 font-mono text-[11px] leading-relaxed whitespace-pre-wrap text-foreground"
          data-testid="plugin-automation-source">{file}</pre>
      {/if}
    </div>
  {/if}
</li>
