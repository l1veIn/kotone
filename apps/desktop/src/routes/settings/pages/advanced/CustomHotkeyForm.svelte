<script lang="ts">
  /*
   * 「设置 → 热键」“自己加的”那一组的“加一个热键” / 改一条（ADR 063：只剩两种）：做什么（二选一：叫{名字}、运行一条自动化）→
   * 填内容（叫她可以带一句话，就是快捷指令；运行自动化选哪一条、入参，按一下还是按住）→ 名字（可以不填）→ 录键 → 保存。
   * 叫她不带话的就是又一个呼叫键（加在呼叫键那里，`add_hotkey`）。就地展开，不是新页面（原则 2）。存在后端
   * （`save_custom_hotkey`）：冲突、校验都在那里，错误说人话。0.2.0 以前加的“调一个工具”只能删，不在这里改。
   */
  import { onDestroy, untrack } from "svelte";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import ArgsForm from "../automation/ArgsForm.svelte";
  import { addHotkey, checkHotkey, saveCustomHotkey, type HotkeyBinding, type Settings } from "../../../../lib/ipc";
  import { canBindManually, type Automation } from "../../../../lib/automation";
  import { captureHotkey } from "../../../../lib/hotkeyCapture";
  import { firstConflictName } from "../../../../lib/hotkeyNames";
  import { companionName } from "../../../../lib/stores/companion";
  import { errText, toast } from "../../../../lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  type CustomKind = "say" | "automation";
  type Press = "tap" | "hold";

  let { entry = null, kind: firstKind = "say", automations, onDone, onCancel }: {
    /** 改的那一条（热键表里的原样）；加一个时为 null。 */
    entry?: HotkeyBinding | null;
    kind?: CustomKind;
    automations: Automation[];
    onDone: (settings: Settings, name: string) => void;
    onCancel: () => void;
  } = $props();

  // 改的时候照原来的填；加的时候照传进来的种类（只看打开表单那一刻的）
  const start = untrack(() => entry);
  const startKind: CustomKind = start ? (typeof start.automation === "string" ? "automation" : "say") : untrack(() => firstKind);
  let kind = $state<CustomKind>(startKind);
  let text = $state(start && typeof start.say === "string" ? start.say : "");
  let automationId = $state(start && typeof start.automation === "string" ? start.automation : "");
  let automationArgs = $state<Record<string, unknown>>(start && typeof start.automation === "string" ? ((start.args as Record<string, unknown>) ?? {}) : {});
  let press = $state<Press>(start?.press === "hold" ? "hold" : "tap");
  let label = $state(String(start?.label ?? ""));
  let key = $state(String(start?.key ?? ""));
  let conflict = $state<string | null>(null);
  let capturing = $state(false);
  let saving = $state(false);
  let disposed = false;
  let captureAbort: AbortController | null = null;
  let checkVersion = 0;

  const rowId = start?.id ? `custom.${start.id}` : undefined;
  const bindable = $derived(automations.filter(canBindManually));
  const automation = $derived(bindable.find((a) => a.id === automationId) ?? null);
  /** 叫她不带话：加的时候是又一个呼叫键；改一条快捷指令时话不能清空。 */
  const plainCall = $derived(kind === "say" && !text.trim() && !start);
  const ready = $derived(
    !!key.trim() && !conflict
      && (kind === "say" ? !!text.trim() || plainCall : !!automation),
  );

  // 键变了：后端查一次冲突（D6），撞了就不让存、说和谁撞了
  $effect(() => {
    const trimmed = key.trim();
    const version = ++checkVersion;
    if (!trimmed) { conflict = null; return; }
    checkHotkey(trimmed, rowId)
      .then((result) => { if (!disposed && version === checkVersion) conflict = firstConflictName(result); })
      .catch(() => { if (!disposed && version === checkVersion) conflict = null; });
  });

  async function capture() {
    if (capturing || saving) return;
    capturing = true;
    const controller = new AbortController();
    captureAbort = controller;
    await captureHotkey((result) => {
      if (disposed || controller.signal.aborted) return;
      capturing = false;
      captureAbort = null;
      if (result.kind === "combo") key = result.combo;
      else if (result.kind === "error") toast(false, result.message);
      else if (result.kind === "timeout") toast(false, m.voice_hotkey_capture_timeout());
    }, { signal: controller.signal });
  }

  function build(): HotkeyBinding {
    const out: HotkeyBinding = { key: key.trim() };
    if (start?.id) out.id = start.id;
    if (label.trim()) out.label = label.trim();
    if (kind === "say") out.say = text.trim();
    else {
      out.automation = automationId;
      if (Object.keys(automationArgs).length) out.args = automationArgs;
      out.press = press;
    }
    return out;
  }

  /** 这一条叫什么（存好以后的提示里用）。 */
  function nameOf(): string {
    if (label.trim()) return label.trim();
    if (kind === "say") return text.trim() || m.hotkeys_custom_kind_say({ name: $companionName });
    return automation?.name ?? automationId;
  }

  async function save() {
    if (!ready || saving) return;
    saving = true;
    try {
      const settings = plainCall ? await addHotkey("kotone.call", key.trim()) : await saveCustomHotkey(build());
      if (!disposed) onDone(settings, nameOf());
    } catch (error) {
      toast(false, errText(error));
    } finally { saving = false; }
  }

  onDestroy(() => { disposed = true; captureAbort?.abort(); });
</script>

<div class="space-y-3 rounded-xl border border-hairline bg-muted/30 p-3" data-testid="custom-hotkey-form">
  <div class="flex flex-wrap items-center gap-2" role="radiogroup" aria-label={m.hotkeys_custom_kind_label()}>
    {#each ([["say", m.hotkeys_custom_kind_say({ name: $companionName })], ["automation", m.hotkeys_custom_kind_automation()]] as const) as [value, name] (value)}
      <button type="button" role="radio" aria-checked={kind === value} data-testid={`custom-kind-${value}`} disabled={saving}
        class="h-8 rounded-lg border px-3 text-xs font-medium transition-colors {kind === value ? 'border-primary/60 bg-primary/15 text-primary' : 'border-hairline bg-background/60 text-foreground hover:bg-muted'}"
        onclick={() => (kind = value)}>{name}</button>
    {/each}
  </div>

  {#if kind === "say"}
    <label class="flex flex-wrap items-center gap-3">
      <span class="w-28 shrink-0 text-[13px] text-foreground">{m.hotkeys_custom_say_label()}</span>
      <Input class="h-8 min-w-0 flex-1 text-[13px]" maxlength={200} bind:value={text} data-testid="custom-say"
        placeholder={m.hotkeys_custom_say_placeholder()} aria-label={m.hotkeys_custom_say_label()} />
    </label>
    <p class="m-0 text-xs text-muted-foreground" data-testid="custom-say-hint">
      {start ? m.hotkeys_custom_say_hint_edit({ name: $companionName }) : m.hotkeys_custom_say_hint({ name: $companionName })}
    </p>
  {:else}
    {#if !automation && automations.some((a) => a.id === automationId && !canBindManually(a))}
      <p class="m-0 text-xs text-destructive" role="alert">{m.hotkeys_event_only()}</p>
    {/if}
    {#if bindable.length}
      <div class="flex flex-wrap items-center gap-3">
        <span class="w-28 shrink-0 text-[13px] text-foreground">{m.hotkeys_custom_automation_label()}</span>
        <div class="min-w-0 flex-1">
          <SelectField ariaLabel={m.hotkeys_custom_automation_label()} testid="custom-automation" value={automationId}
            options={bindable.map((a) => ({ value: a.id, label: a.name }))}
            onchange={(id) => {
              automationId = id;
              automationArgs = {};
              // 插件带的自动化在说明里写了热键怎么按（ADR 067 第 2 期 `hotkey = { press = … }`）：选它时照它填，玩家还能改
              const declared = bindable.find((a) => a.id === id)?.instance?.hotkey?.press;
              if (declared) press = declared;
            }} />
        </div>
      </div>
      {#if automation?.params.length}
        <div class="rounded-xl border border-hairline bg-background/60 p-3">
          <ArgsForm params={automation.params} values={automationArgs} disabled={saving} onchange={(args) => (automationArgs = args)} />
        </div>
      {/if}
      <div class="flex flex-wrap items-center gap-3">
        <span class="w-28 shrink-0 text-[13px] text-foreground">{m.hotkeys_custom_press_label()}</span>
        <div class="flex flex-wrap items-center gap-2" role="radiogroup" aria-label={m.hotkeys_custom_press_label()}>
          {#each ([["tap", m.hotkeys_custom_press_tap()], ["hold", m.hotkeys_custom_press_hold()]] as const) as [value, name] (value)}
            <button type="button" role="radio" aria-checked={press === value} data-testid={`custom-press-${value}`} disabled={saving}
              class="h-8 rounded-lg border px-3 text-xs font-medium transition-colors {press === value ? 'border-primary/60 bg-primary/15 text-primary' : 'border-hairline bg-background/60 text-foreground hover:bg-muted'}"
              onclick={() => (press = value)}>{name}</button>
          {/each}
        </div>
      </div>
      <p class="m-0 text-xs text-muted-foreground" data-testid="custom-press-hint">
        {press === "hold" ? m.hotkeys_custom_press_hold_hint() : m.hotkeys_custom_press_tap_hint()}
      </p>
    {:else}
      <p class="m-0 text-xs text-muted-foreground" data-testid="custom-automation-none">{m.hotkeys_custom_automation_none()}</p>
    {/if}
  {/if}

  {#if !plainCall}
    <label class="flex flex-wrap items-center gap-3">
      <span class="w-28 shrink-0 text-[13px] text-foreground">{m.hotkeys_custom_name_label()}</span>
      <Input class="h-8 w-56 text-[13px]" maxlength={40} bind:value={label} data-testid="custom-label" aria-label={m.hotkeys_custom_name_label()} />
    </label>
  {/if}

  <div class="flex flex-wrap items-center gap-3">
    <span class="w-28 shrink-0 text-[13px] text-foreground">{m.hotkeys_custom_key_label()}</span>
    <input bind:value={key} disabled={saving || capturing} data-testid="custom-key" aria-label={m.hotkeys_custom_key_label()}
      placeholder={m.voice_hotkey_placeholder({ example: "F8" })} spellcheck="false" autocomplete="off"
      class="h-8 w-44 rounded-lg border border-input bg-background/60 px-2.5 text-[13px] text-foreground outline-none transition-colors placeholder:text-muted-foreground focus:border-ring focus:ring-3 focus:ring-ring/30" />
    <button type="button" data-testid="custom-key-capture" disabled={saving || capturing} onclick={capture}
      class="h-8 rounded-lg border px-3 text-xs font-medium transition-colors {capturing ? 'animate-pulse border-primary/60 bg-primary/15 text-primary' : 'border-hairline bg-muted/60 text-foreground hover:bg-muted'}">
      {capturing ? m.voice_hotkey_capturing() : m.voice_hotkey_capture()}
    </button>
  </div>
  {#if conflict}
    <p class="m-0 text-xs text-destructive" data-testid="custom-key-conflict">{m.hotkeys_custom_key_conflict({ key: key.trim(), conflict })}</p>
  {/if}

  <div class="flex flex-wrap items-center gap-2">
    <Button size="sm" disabled={!ready || saving} data-testid="custom-save" onclick={save}>{m.hotkeys_custom_save()}</Button>
    <Button size="sm" variant="ghost" disabled={saving} data-testid="custom-cancel" onclick={onCancel}>{m.hotkeys_custom_cancel()}</Button>
    {#if !key.trim()}<span class="text-xs text-muted-foreground">{m.hotkeys_custom_key_needed()}</span>{/if}
  </div>
</div>
