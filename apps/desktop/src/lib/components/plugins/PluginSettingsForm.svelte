<script lang="ts">
  // 插件的设置表单（ADR 066 第 2 期，“设置由清单声明”）：Kotone 照插件清单 `[[settings.fields]]` 画，所有插件同一种表单
  // （走插件桥的内置插件、hello、第三方 0.2 插件）。放在插件页「设置」的最上面；下面依次是“这个插件带的自动化”（ADR 067，
  // 这一期只占位）、插件原来的设置（第三方的连接 / Key / 信任、数据开关……）、推送；“风险和许可”在顶栏。
  //
  // - 类型：文字 / 数 / 开关 / 选一项 / 遮住的（secret：只显示存了没有，填了才存，存进 Windows 的安全存储）/ 文件夹 / 文件；
  // - 必填（显示着的才算）、默认值、范围、说明、按条件显示（show_if）、分组；`common = false` 的收进“更多”；
  // - 点“保存”只送改了的：后端逐个查、必填、保存前测试（`[settings.test]`）——不行就把原因写在表单下面，什么都不存；
  // - 插件报了某个 secret 失效：表单上面一条“重新登录”，点了清空那一项让你重新填；
  // - 插件自己有登录流程（`[settings.login]`，扫码这一套，第 4 步 4b 网易云）：表单上面一条“登录”，点了替页面调插件的
  //   登录工具（记为玩家在这个插件的页面上点的），清单写了登录页的再打开它（`onLoginPage`）。清单写了 `state`（状态表里“登录了”
  //   那一项）的：登着时不显示这一条（`signedIn`，换账号在插件自己的页面上先退出），没登录时写明“还没登录”，不知道时照样给“登录”。
  //   失效那一条的“重新登录”也走登录工具，不清输入框。
  // 第三方插件的字是它自己写的：表单上标出来源（ADR 066“国际化”）。
  // 插件带的自动化的参数（ADR 067 第 2 期）用的也是这个表单（同一个字段定义）：传 `save` 换掉存的那一步、`title` / `testid`
  // 换掉标题和测试名（PluginAutomationItem）。
  import { tick } from "svelte";
  import { FolderOpen, KeyRound, RotateCcw } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import { Switch } from "$lib/components/ui/switch";
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import SettingsRow from "$lib/components/settings/SettingsRow.svelte";
  import HelpTip from "$lib/components/settings/HelpTip.svelte";
  import { isTauri } from "$lib/ipc";
  import { notePluginClick, pluginCall } from "$lib/plugins";
  import { toast } from "$lib/stores/ui";
  import {
    fieldVisible, saveErrorText, saveSettingsForm, shortName,
    type FieldSpec, type SaveError, type SettingsChange, type SettingsForm,
  } from "$lib/pluginSettings";
  import { m } from "$lib/paraglide/messages.js";

  let { form, name, thirdParty = false, onsaved, save: store = null, title = "", testid = "plugin-settings-form", onLoginPage }: {
    form: SettingsForm;
    /** 插件的名字（第三方插件标来源用）。 */
    name: string;
    thirdParty?: boolean;
    onsaved: (form: SettingsForm) => void;
    /** 换掉“存”的那一步（插件带的自动化的参数）：回存好以后的表单；不传 = 存插件的设置。 */
    save?: ((change: SettingsChange) => Promise<SettingsForm>) | null;
    /** 标题（不传 = “插件设置”）。 */
    title?: string;
    testid?: string;
    /** 插件自己的登录流程调完登录工具以后，打开清单写的登录页（`[settings.login] page`）。 */
    onLoginPage?: (uri: string) => void;
  } = $props();

  /** 正在改的值（非 secret，短名 → 值）。 */
  let draft = $state<Record<string, unknown>>({});
  /** 这次填了的 secret（短名 → 新值）；`null` = 要清掉。 */
  let secretDraft = $state<Record<string, string | null>>({});
  let saving = $state(false);
  let failure = $state<SaveError | null>(null);
  let showMore = $state(false);
  /** 刚存下、但插件没在运行，没法先试（ADR 066 第 2 期审查：起不来的插件不为了测试去起它）。 */
  let untested = $state(false);

  // 表单换了（存好了、插件报了失效、重新读了）：重新从它开始改
  $effect(() => {
    draft = $state.snapshot(form.values) as Record<string, unknown>;
    secretDraft = {};
    failure = null;
  });

  const id = $derived(form.plugin);
  const fields = $derived(form.fields);
  const visible = (field: FieldSpec) => fieldVisible(fields, field, draft);
  const ungrouped = $derived(fields.filter((f) => !f.group || !form.groups.some((g) => g.id === f.group)));
  const hasMore = $derived(fields.some((f) => !f.common));
  const invalid = $derived(fields.filter((f) => f.kind === "secret" && form.secrets[shortName(f.key)]?.invalid !== undefined));

  /** 这次要存的（只写改了的）。 */
  const change = $derived.by((): SettingsChange => {
    const values: Record<string, unknown> = {};
    for (const field of fields) {
      if (field.kind === "secret") continue;
      const short = shortName(field.key);
      if (JSON.stringify(draft[short]) !== JSON.stringify(form.values[short])) values[short] = draft[short] ?? null;
    }
    const secrets: Record<string, string | null> = {};
    for (const [short, value] of Object.entries(secretDraft)) {
      if (value === null || value.trim()) secrets[short] = value;
    }
    return { values, secrets };
  });
  const dirty = $derived(Object.keys(change.values).length > 0 || Object.keys(change.secrets).length > 0);

  function setValue(field: FieldSpec, value: unknown) {
    draft = { ...draft, [shortName(field.key)]: value };
    failure = null;
    untested = false;
  }

  function numberValue(field: FieldSpec, text: string) {
    const trimmed = text.trim();
    setValue(field, trimmed === "" ? null : Number(trimmed));
  }

  function reset() {
    draft = $state.snapshot(form.values) as Record<string, unknown>;
    secretDraft = {};
    failure = null;
  }

  async function save() {
    saving = true;
    failure = null;
    untested = false;
    try {
      const saved = store ? await store(change) : await saveSettingsForm(id, change);
      untested = !!saved.untested;
      if (!untested) toast(true, m.system_plugin_settings_saved());
      onsaved(saved);
    } catch (error) {
      failure = error && typeof error === "object" && "kind" in error
        ? (error as SaveError)
        : { kind: "store", message: saveErrorText(error) };
    } finally {
      saving = false;
    }
  }

  let loggingIn = $state(false);
  /** 插件自己的登录流程（`[settings.login]`）：替页面调它的登录工具，有登录页的再打开它。 */
  async function login() {
    const declared = form.login;
    if (!declared || loggingIn) return;
    loggingIn = true;
    notePluginClick(id);
    try {
      await pluginCall(id, declared.tool, {});
      if (declared.page) onLoginPage?.(declared.page);
    } catch (error) {
      toast(false, m.system_plugin_settings_login_failed({ error: saveErrorText(error) }));
    } finally {
      loggingIn = false;
    }
  }

  /** 重新登录：插件有自己的登录流程时走它；不然清空那一项的输入框、让你重新填（存的时候换掉旧的）。 */
  async function relogin(field: FieldSpec) {
    if (form.login) return login();
    const short = shortName(field.key);
    secretDraft = { ...secretDraft, [short]: "" };
    showMore = showMore || !field.common;
    await tick();
    document.getElementById(`plugin-setting-${id}-${short}`)?.focus();
  }

  async function pick(field: FieldSpec) {
    if (!isTauri) return;
    const { open } = await import("@tauri-apps/plugin-dialog");
    const picked = await open({ directory: field.kind === "directory", title: field.label }).catch(() => null);
    if (typeof picked === "string" && picked) setValue(field, picked);
  }
</script>

{#snippet fieldControl(field: FieldSpec)}
  {@const short = shortName(field.key)}
  {@const inputId = `plugin-setting-${id}-${short}`}
  {@const testid = `plugin-setting-${short}`}
  {#if field.kind === "boolean"}
    <Switch id={inputId} data-testid={testid} aria-label={field.label}
      bind:checked={() => draft[short] === true, (next) => setValue(field, next)} />
  {:else if field.kind === "enum"}
    <SelectField value={typeof draft[short] === "string" ? (draft[short] as string) : ""} testid={testid} ariaLabel={field.label} class="w-56"
      options={(field.options ?? []).map((o) => ({ value: o, label: field.optionLabels?.[o] ?? o }))} onchange={(next) => setValue(field, next)} />
  {:else if field.kind === "number"}
    <Input id={inputId} type="number" class="h-8 w-32 text-xs" data-testid={testid} min={field.min} max={field.max}
      value={typeof draft[short] === "number" ? String(draft[short]) : ""} oninput={(e) => numberValue(field, e.currentTarget.value)} />
  {:else if field.kind === "secret"}
    {@const state = form.secrets[short]}
    {@const typed = secretDraft[short]}
    <div class="flex flex-wrap items-center gap-2" data-testid={`${testid}-secret`} data-set={state?.set ?? false}
      data-clearing={typed === null}>
      <span class="text-xs {state?.set ? 'text-muted-foreground' : 'text-warning'}" data-testid={`${testid}-state`}>
        {typed === null ? m.system_plugin_settings_secret_clearing() : state?.set ? m.system_plugin_settings_secret_set() : m.system_plugin_settings_secret_missing()}
      </span>
      <!-- 遮住：不显示存着的值（表单根本拿不到它），填了新的才换 -->
      <Input id={inputId} type="password" autocomplete="off" class="h-8 w-56 text-xs" data-testid={testid}
        placeholder={state?.set ? m.system_plugin_settings_secret_replace() : m.system_plugin_settings_secret_placeholder()}
        value={typeof typed === "string" ? typed : ""}
        oninput={(e) => { secretDraft = { ...secretDraft, [short]: e.currentTarget.value }; failure = null; }} />
      {#if state?.set && typed !== null}
        <Button size="sm" variant="ghost" class="h-8 text-xs" data-testid={`${testid}-clear`}
          onclick={() => { secretDraft = { ...secretDraft, [short]: null }; failure = null; }}>{m.system_plugin_settings_secret_clear()}</Button>
      {/if}
    </div>
  {:else}
    <div class="flex items-center gap-2">
      <Input id={inputId} class="h-8 text-xs {field.kind === 'string' ? 'w-56' : 'w-72'}" data-testid={testid}
        value={typeof draft[short] === "string" ? (draft[short] as string) : ""} oninput={(e) => setValue(field, e.currentTarget.value)} />
      {#if (field.kind === "directory" || field.kind === "file") && isTauri}
        <Button size="sm" variant="outline" class="h-8 gap-1 text-xs" data-testid={`${testid}-pick`} onclick={() => void pick(field)}>
          <FolderOpen class="size-3.5" />{m.system_plugin_settings_pick()}</Button>
      {/if}
    </div>
  {/if}
{/snippet}

{#snippet row(field: FieldSpec)}
  {@const short = shortName(field.key)}
  {@const rangeHint = field.kind === "number" && (field.min !== undefined || field.max !== undefined)
    ? m.system_plugin_settings_range({ min: field.min ?? "-∞", max: field.max ?? "+∞" })
    : ""}
  {#snippet requiredBadge()}
    <span class="text-[11px] font-normal text-muted-foreground" data-testid={`plugin-setting-${short}-required`}>{m.system_plugin_settings_required()}</span>
  {/snippet}
  {#snippet errorLine()}
    <p class="m-0 text-xs text-destructive" data-testid={`plugin-setting-${short}-error`}>{failure?.message}</p>
  {/snippet}
  {#if visible(field) && (field.common || showMore)}
    <SettingsRow
      class="py-3"
      label={field.label}
      for={`plugin-setting-${id}-${short}`}
      description={field.description ?? ""}
      hint={rangeHint}
      labelSuffix={field.required ? requiredBadge : undefined}
      children={failure?.field === short ? errorLine : undefined}
      testid="plugin-setting-row"
      helpTestid={`plugin-setting-${short}-help`}
      data-field={short}
      data-kind={field.kind}
      data-required={field.required}
    >
      {#snippet control()}
        {@render fieldControl(field)}
      {/snippet}
    </SettingsRow>
  {/if}
{/snippet}

<section class="space-y-2" data-testid={testid} data-plugin-id={id}>
  <h2 class="m-0 text-sm font-semibold text-foreground">{title || m.system_plugin_settings_title()}</h2>
  {#if thirdParty}
    <p class="m-0 text-[11px] text-muted-foreground" data-testid="plugin-settings-form-source">{m.system_plugin_settings_from({ name })}</p>
  {/if}

  {#if form.login && form.signedIn !== true}
    <!-- 插件自己的登录流程（扫码这一套）：登着时不显示；没登录时写明 -->
    <div class="flex flex-wrap items-center gap-2 rounded-xl border border-hairline px-3 py-2 text-xs" data-testid="plugin-settings-login"
      data-signed-in={form.signedIn === undefined ? "unknown" : String(form.signedIn)}>
      <KeyRound class="size-3.5 text-muted-foreground" />
      <span class="min-w-0 flex-1 text-muted-foreground" data-testid="plugin-settings-login-note">
        {form.signedIn === false ? m.system_plugin_settings_login_needed_note() : m.system_plugin_settings_login_note()}</span>
      <Button size="sm" variant="outline" class="h-7 text-xs" disabled={loggingIn} data-testid="plugin-settings-login-button"
        onclick={() => void login()}>{m.system_plugin_settings_login()}</Button>
    </div>
  {/if}

  {#each invalid as field (field.key)}
    <!-- 插件说这一项失效了：重新登录 -->
    <div class="flex flex-wrap items-center gap-2 rounded-xl border border-warning/40 bg-warning/5 px-3 py-2 text-xs"
      data-testid="plugin-settings-relogin" data-field={shortName(field.key)}>
      <KeyRound class="size-3.5 text-warning" />
      <span class="min-w-0 flex-1 text-foreground">
        {form.secrets[shortName(field.key)]?.invalid
          ? m.system_plugin_settings_invalid_reason({ label: field.label, reason: form.secrets[shortName(field.key)]?.invalid ?? "" })
          : m.system_plugin_settings_invalid({ label: field.label })}
      </span>
      <Button size="sm" variant="outline" class="h-7 text-xs" data-testid="plugin-settings-relogin-button"
        onclick={() => void relogin(field)}>{m.system_plugin_settings_relogin()}</Button>
    </div>
  {/each}

  <div class="divide-y divide-hairline">
    {#each ungrouped as field (field.key)}{@render row(field)}{/each}
  </div>
  {#each form.groups as group (group.id)}
    {@const inGroup = fields.filter((f) => f.group === group.id)}
    {#if inGroup.some((f) => visible(f) && (f.common || showMore))}
      <div class="pt-2" data-testid="plugin-settings-group" data-group={group.id}>
        <div class="flex items-center gap-1.5">
          <h3 class="m-0 text-[13px] font-semibold text-foreground">{group.label}</h3>
          {#if group.description}
            <HelpTip
              content={group.description}
              testid={`plugin-settings-group-${group.id}-help`}
            />
          {/if}
        </div>
        <div class="divide-y divide-hairline">
          {#each inGroup as field (field.key)}{@render row(field)}{/each}
        </div>
      </div>
    {/if}
  {/each}
  {#if hasMore}
    <Button size="sm" variant="ghost" class="h-7 px-2 text-xs text-muted-foreground" data-testid="plugin-settings-more"
      aria-expanded={showMore} onclick={() => (showMore = !showMore)}>
      {showMore ? m.system_plugin_settings_less() : m.system_plugin_settings_more()}</Button>
  {/if}

  {#if untested}
    <p class="m-0 rounded-lg bg-muted/60 px-3 py-2 text-xs text-muted-foreground" data-testid="plugin-settings-form-untested">
      {m.system_plugin_settings_untested()}</p>
  {/if}
  {#if failure && !failure.field}
    <p class="m-0 rounded-lg bg-destructive/5 px-3 py-2 text-xs text-destructive" data-testid="plugin-settings-form-error" data-kind={failure.kind}>
      {failure.kind === "test" ? m.system_plugin_settings_test_failed({ reason: failure.message }) : m.system_plugin_settings_save_failed({ error: failure.message })}
    </p>
  {/if}
  <div class="flex items-center gap-2 pt-1">
    <Button size="sm" class="h-8 text-xs" disabled={!dirty || saving} data-testid="plugin-settings-save" onclick={() => void save()}>
      {saving && form.test ? m.system_plugin_settings_testing() : m.system_plugin_settings_save()}</Button>
    {#if dirty}
      <Button size="sm" variant="ghost" class="h-8 gap-1 text-xs" disabled={saving} data-testid="plugin-settings-reset" onclick={reset}>
        <RotateCcw class="size-3.5" />{m.system_plugin_settings_reset()}</Button>
    {/if}
  </div>
</section>
