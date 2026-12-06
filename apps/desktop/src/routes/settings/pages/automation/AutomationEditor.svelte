<script lang="ts">
  // 新建 / 编辑一个已保存的自动化（ADR 045 D9）。动作只有程序：新建时先选样子（说一句 / 放一行字 / 让她做 / 空白程序 / 提醒 / 按键连点类），
  // 预填参数和程序；程序默认折叠，玩家多半只填参数（参数的缺省值就是平时运行用的值）；空白程序和没有参数的直接展开源码。
  // 按键连点类也是选样子（ADR 067 第 5 期，以前是复制内置的按键程序）。程序在后端检查语法，参数声明在后端校验；这里只做基本输入。
  // 程序里调的工具（ADR 046 D9）：改程序时防抖查一次，程序下面一行“会调用：…”；有要你允许的，存的按钮变成“允许并保存”
  // （改了程序的要再允许一次）；调不了的写原因，照样能存。
  // 带触发的模板（“一条龙跑完放一行字”，ADR 047 第 2 期）：要的第三方插件按 Kotone 预设认（`pluginForPreset`），没加这个插件不列；
  // 选了就照它填好“当……的时候”（事件名的插件 id 换成玩家起的那个）。
  import { untrack, onMount } from "svelte";
  import { AlarmClock, BellRing, Code, Hand, Keyboard, ListOrdered, MessageSquareText, MousePointerClick, Pipette, ScanText, Sparkles, Volume2 } from "@lucide/svelte";
  import SelectField from "$lib/components/settings/SelectField.svelte";
  import HelpTip from "$lib/components/settings/HelpTip.svelte";
  import { Button } from "$lib/components/ui/button";
  import {
    ASKS_PER_MATCH, isStateTrigger, PARAM_TYPES, programTools, saveAutomation, type Automation, type AutomationTemplate, type EventTrigger, type ParamSpec, type ParamType,
    type StateTrigger, type ToolsPreview, type Trigger,
  } from "../../../../lib/automation";
  import { describeStateTrigger, eventCatalog, eventLabel, eventsFor } from "../../../../lib/automationTriggers";
  import { pluginsStore } from "../../../../lib/plugins";
  import { pluginForPreset } from "../../../../lib/mcpServers";
  import { knownGames, type KnownGame } from "../../../../lib/ipc";
  import { companionName } from "$lib/stores/companion";
  import { errText, settingsStore, toast } from "../../../../lib/stores/ui";
  import ParamInput from "./ParamInput.svelte";
  import ArgsForm from "./ArgsForm.svelte";
  import ProgramTools from "./ProgramTools.svelte";
  import { cronToPreset, presetToCron, type SchedulePreset } from "../../../../lib/automation";
  import { m } from "$lib/paraglide/messages.js";

  let { automation = null, copyOf = null, templates = [], presetTrigger = null, onOpenHotkeyBindings = null, onSaved, onCancel }: {
    /** 编辑这一个。 */
    automation?: Automation | null;
    /** 照这一个新建一份（列表里点“复制”，改一份自己的）。 */
    copyOf?: Automation | null;
    templates?: AutomationTemplate[];
    /** 从概览能力引导卡片带入的触发方式。 */
    presetTrigger?: "event" | "state" | "hotkey" | "schedule" | null;
    onOpenHotkeyBindings?: (() => void) | null;
    onSaved: (saved: Automation) => void; onCancel: () => void;
  } = $props();

  const NAME_MAX = 40;
  // 编辑的是一份副本；保存成功才交回。复制的照它填好，存成新的。
  const initial = untrack(() => automation);
  const base = untrack(() => automation ?? copyOf);
  // 新建（不是复制）先选模板；后端没给模板（旧版本）就直接写程序
  let picking = $state(untrack(() => !automation && !copyOf && templates.length > 0));
  let picked = $state<AutomationTemplate | null>(null);
  let name = $state(initial?.name ?? (base ? [...m.auto_editor_copy_name({ name: base.name })].slice(0, NAME_MAX).join("") : ""));
  let description = $state(base?.description ?? "");
  // 插件带的自动化的程序前面补了和说明一样多的空行（报错行号对得上插件文件），编辑时去掉
  let source = $state(initial?.instance ? (base?.action.source ?? "").trimStart() : (base?.action.source ?? ""));
  // 传进来的定义可能是上层 $state 的代理，structuredClone 会抛错：用 $state.snapshot 取普通对象。
  let params = $state<ParamSpec[]>($state.snapshot(base?.params ?? []) as ParamSpec[]);
  // 程序默认折叠（玩家多半只填参数）；没有参数的没什么可填，直接展开
  let showSource = $state(untrack(() => !base?.params.length));
  let saving = $state(false);
  let error = $state("");
  // 定时（类似 crontab）：常用写法用选择，其余写 cron
  const initialPreset = cronToPreset(base?.schedule?.cron ?? "0 8 * * *");
  let scheduled = $state(untrack(() => base?.schedule?.enabled ?? presetTrigger === "schedule"));
  let presetKind = $state<SchedulePreset["kind"]>(initialPreset.kind);
  let presetTime = $state("time" in initialPreset ? initialPreset.time : "08:00");
  let presetEvery = $state("every" in initialPreset ? initialPreset.every : 10);
  let customCron = $state(initialPreset.kind === "cron" ? initialPreset.cron : (base?.schedule?.cron ?? "0 8 * * *"));
  let scheduleArgs = $state<Record<string, unknown>>($state.snapshot(base?.schedule?.args ?? {}) as Record<string, unknown>);
  // 游戏事件触发（ADR 036）：界面编辑第一种事件；她用工具写的多种事件不动它就原样保存
  // 状态条件触发（ADR 075 第 3 期）：条件是她或插件写的程序，界面只显示、能开关，原样保存（待玩家定）
  const initialState: StateTrigger | null = isStateTrigger(base?.on) ? ($state.snapshot(base.on) as StateTrigger) : null;
  const initialOn: EventTrigger | null = base?.on && !initialState ? ($state.snapshot(base.on) as EventTrigger) : null;
  const initialMatch = (initialOn?.match ?? {}) as Record<string, unknown>;
  // 插件带的自动化：触发开不开照它自己的开关（插件关着、要等权限这些“挡住”的不算，和复制时后端的规矩一样）
  let triggered = $state(untrack(() => (initial?.instance ? initial.instance.enabled : ((initialState ?? initialOn)?.enabled ?? presetTrigger === "event"))));
  let onGame = $state(initialOn?.game ?? "");
  // 新建时选第一种现在会发生的事（以前缺省“阶段变化”：游戏中心删了，它不会再发生，ADR 069 第 4 期；见下面的 $effect）
  let onEvent = $state(initialOn?.event[0] ?? "");
  let onTeam = $state(typeof initialMatch.team === "string" ? initialMatch.team : "");
  let onOnce = $state(initialOn?.oncePerMatch ?? true);
  let onCooldown = $state(initialOn?.cooldownSeconds ?? 0);
  // 选的模板带的触发（事件名已换成玩家的插件 id）：和存着的触发一样，界面只编辑第一种事件，其余原样保存
  let pickedOn = $state<EventTrigger | null>(null);
  let profiles = $state<KnownGame[]>([]);
  const games = $derived(profiles.filter((p) => p.processNames.length > 0));
  // 事件目录：本体的 game.* + 插件登记的（插件关着的不在选择里；已经选了的照样显示，旁边说清楚不会发生）
  const catalog = $derived(eventCatalog($pluginsStore, $settingsStore));
  const eventOptions = $derived.by(() => {
    const options = eventsFor(catalog, onGame).map((e) => ({ value: e.type, label: eventLabel(e.type, catalog) }));
    const current = catalog.find((e) => e.type === onEvent);
    if (current?.off && !options.some((o) => o.value === onEvent)) {
      options.push({ value: onEvent, label: m.auto_editor_on_event_off_option({ event: eventLabel(onEvent, catalog), reason: current.off }) });
    }
    return options;
  });
  const eventOff = $derived(catalog.find((e) => e.type === onEvent)?.off ?? null);
  const teamEvent = $derived(catalog.find((e) => e.type === onEvent)?.team ?? false);
  /** 会叫她的（“让她做”模板，或已经存着的会叫她的）：写清楚每次花一次 AI 调用。 */
  const asks = $derived(picked?.id === "ask" || (!picked && !!base?.asks));
  /** 折叠时露出来的程序第一行（让人知道它做什么）。 */
  const sourcePreview = $derived(source.split(/\r?\n/).map((line) => line.trim()).find(Boolean) ?? "");
  /** 参数的缺省值（折叠时在上面直接填）。 */
  const defaults = $derived(Object.fromEntries(params.flatMap((p) => (p.default === undefined || p.default === null ? [] : [[p.name, p.default]]))));

  // 程序里调的工具：照编辑器里现在这份程序算（`for` 是算的时候的程序，和现在的不一样就是还没算好）
  let tools = $state<ToolsPreview & { for: string }>({ tools: [], needsConfirm: false, error: null, for: "" });
  let toolsVersion = 0;
  async function checkTools(text: string): Promise<ToolsPreview & { for: string }> {
    const version = ++toolsVersion;
    try {
      const result = { ...(await programTools(text, initial?.id ?? null)), for: text };
      if (version === toolsVersion) tools = result;
      return result;
    } catch {
      return tools;
    }
  }
  $effect(() => {
    const text = source;
    const timer = setTimeout(() => void checkTools(text), 300);
    return () => clearTimeout(timer);
  });

  /** 能选的模板：要第三方插件的，只在加了用着那份预设的插件时列出来。 */
  const shownTemplates = $derived(templates.filter((t) => !t.preset || !!pluginForPreset(t.preset, $pluginsStore)));

  const RECOMMENDED_BY_PRESET: Record<string, Set<string>> = {
    event: new Set(["say", "push", "ask", "onedragon-push"]),
    state: new Set(["color-then-key", "text-then-key", "blank"]),
    hotkey: new Set(["key-repeat", "hold-key", "key-sequence", "auto-click", "say"]),
    schedule: new Set(["remind-later", "say", "push"]),
  };

  function isRecommendedTemplate(id: string): boolean {
    return !!presetTrigger && !!RECOMMENDED_BY_PRESET[presetTrigger]?.has(id);
  }

  function presetHintText(): string {
    switch (presetTrigger) {
      case "event": return m.auto_editor_preset_event();
      case "schedule": return m.auto_editor_preset_schedule();
      case "state": return m.auto_editor_preset_state({ companion: $companionName });
      case "hotkey": return m.auto_editor_preset_hotkey();
      default: return "";
    }
  }

  /** 模板的名字和说明按 id 取文案；不认得的 id（以后加的）用后端给的。 */
  function templateText(t: AutomationTemplate): { name: string; description: string } {
    switch (t.id) {
      case "say": return { name: m.auto_template_say(), description: m.auto_template_say_desc() };
      case "push": return { name: m.auto_template_push(), description: m.auto_template_push_desc() };
      case "ask": return { name: m.auto_template_ask({ name: $companionName }), description: m.auto_template_ask_desc({ name: $companionName, max: ASKS_PER_MATCH }) };
      case "blank": return { name: m.auto_template_blank(), description: m.auto_template_blank_desc() };
      // 以前本体装的提醒和按键连点类（ADR 067 第 5 期起是样子）
      case "remind-later": return { name: m.auto_template_remind_later(), description: m.auto_template_remind_later_desc() };
      case "key-repeat": return { name: m.auto_template_key_repeat(), description: m.auto_template_key_repeat_desc() };
      case "auto-click": return { name: m.auto_template_auto_click(), description: m.auto_template_auto_click_desc() };
      case "hold-key": return { name: m.auto_template_hold_key(), description: m.auto_template_hold_key_desc() };
      case "key-sequence": return { name: m.auto_template_key_sequence(), description: m.auto_template_key_sequence_desc() };
      case "chat-repeat": return { name: m.auto_template_chat_repeat(), description: m.auto_template_chat_repeat_desc() };
      case "text-then-key": return { name: m.auto_template_text_then_key(), description: m.auto_template_text_then_key_desc() };
      case "color-then-key": return { name: m.auto_template_color_then_key(), description: m.auto_template_color_then_key_desc() };
      case "onedragon-push": return { name: m.auto_template_onedragon(), description: m.auto_template_onedragon_desc() };
      default: return { name: t.name, description: t.description };
    }
  }
  const ICONS: Record<string, typeof Code> = {
    say: Volume2, push: BellRing, ask: Sparkles, blank: Code, "onedragon-push": BellRing, "remind-later": AlarmClock,
    "key-repeat": Keyboard, "auto-click": MousePointerClick, "hold-key": Hand, "key-sequence": ListOrdered,
    "chat-repeat": MessageSquareText, "text-then-key": ScanText, "color-then-key": Pipette,
  };

  function pick(t: AutomationTemplate) {
    picked = t;
    // 模板来自上层的 $state（代理），structuredClone 会抛错
    params = $state.snapshot(t.params) as ParamSpec[];
    source = t.source;
    showSource = !t.params.length;
    if (t.on) {
      // 事件名里的插件 id 换成玩家加的那个（第三方插件的 id 是玩家起的）
      const preset = t.preset;
      const owner = preset ? pluginForPreset(preset, $pluginsStore)?.manifest.id : null;
      const on = $state.snapshot(t.on) as EventTrigger;
      if (owner && preset) on.event = on.event.map((e) => (e.startsWith(`${preset}.`) ? `${owner}${e.slice(preset.length)}` : e));
      pickedOn = on;
      triggered = on.enabled;
      onGame = on.game ?? "";
      onEvent = on.event[0];
      onOnce = on.oncePerMatch ?? false;
      onCooldown = on.cooldownSeconds ?? 0;
    } else if (presetTrigger === "event") {
      triggered = true;
    }
    if (presetTrigger === "schedule") {
      scheduled = true;
    }
    picking = false;
  }

  onMount(async () => {
    try { profiles = await knownGames(); } catch { profiles = []; }
  });

  // 还没选事（新建）：插件清单到了就选第一种能选的
  $effect(() => {
    if (!onEvent && eventOptions.length) onEvent = eventOptions[0].value;
  });

  function pickGame(game: string) {
    onGame = game;
    // 换了游戏，这个游戏给不了的事换成它能给的第一种
    if (!eventsFor(catalog, game).some((e) => e.type === onEvent)) onEvent = eventsFor(catalog, game)[0]?.type ?? "";
  }

  function trigger(): Trigger | null {
    if (initialState) return { ...initialState, enabled: triggered };
    if (!triggered && !initialOn && !pickedOn) return null;
    const match: Record<string, unknown> = {};
    // 存着的条件照留（老的 game.phase_changed 的 to 也是：阶段选择随游戏中心删了，ADR 069 第 4 期），哪一边照界面选的
    for (const [key, value] of Object.entries(initialMatch)) {
      if (key !== "team") match[key] = value;
    }
    if (teamEvent && onTeam) match.team = onTeam;
    const multi = initialOn ?? pickedOn;
    const keepEvents = multi && multi.event[0] === onEvent ? multi.event : [onEvent];
    return {
      event: keepEvents, game: onGame || null, match,
      // “进入某阶段满几秒”只对 game.phase_changed 有用（不会再发生）：界面删了，存着的照留、换了事就不要了
      for: initialOn && initialOn.event[0] === onEvent ? (initialOn.for ?? 0) : 0,
      mode: multi?.mode ?? "single", oncePerMatch: onOnce,
      cooldownSeconds: Math.max(0, Math.round(Number(onCooldown) || 0)), enabled: triggered,
    };
  }
  const cron = $derived(presetToCron(
    presetKind === "daily" || presetKind === "weekdays" ? { kind: presetKind, time: presetTime }
      : presetKind === "minutes" ? { kind: "minutes", every: Number(presetEvery) }
      : presetKind === "hourly" ? { kind: "hourly" } : { kind: "cron", cron: customCron }));

  function addParam() {
    if (params.length >= 16) return;
    let n = params.length + 1;
    while (params.some((p) => p.name === `p${n}`)) n++;
    params = [...params, { name: `p${n}`, label: "", description: "", type: "number", default: 1 }];
  }

  function patchParam(index: number, patch: Partial<ParamSpec>) {
    params = params.map((p, i) => (i === index ? { ...p, ...patch } : p));
  }

  function setDefaults(values: Record<string, unknown>) {
    params = params.map((p) => ({ ...p, default: values[p.name] }));
  }

  function changeType(index: number, type: ParamType) {
    // 换类型后旧的缺省值与类型专属字段不再适用
    const current = params[index];
    params = params.map((p, i) => (i === index
      // i18n-ignore-start：选择题参数的默认选项，存进自动化
      ? { name: current.name, label: current.label, description: current.description, type, ...(type === "choice" ? { options: ["是", "否"] } : {}) }
      // i18n-ignore-end
      : p));
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (saving) return;
    // 插件带的自动化：程序没改就不存（只想开关、调参数在列表里改；改了程序才复制成自己的）。先在这里拦，给你看的话不带工具名
    if (initial?.instance && source.trim() === (initial.action.source ?? "").trim()) {
      error = m.auto_editor_fork_unchanged();
      return;
    }
    saving = true;
    error = "";
    try {
      // 允许的得是你看到的那几个工具：程序刚改过、“会调用”还没跟上时先算好，要允许的变了就停下给你看，再点一次
      const shown = tools;
      const fresh = shown.for === source ? shown : await checkTools(source);
      const waiting = (t: ToolsPreview) => t.tools.filter((x) => x.state === "confirm").map((x) => x.name).join(",");
      if (fresh.needsConfirm && waiting(fresh) !== waiting(shown)) return;
      const saved = await saveAutomation({
        id: initial?.id ?? null, name, description,
        params: params.map((p) => ({ ...p, default: p.default ?? undefined })),
        action: { kind: "program", source },
        on: trigger(),
        // 关掉定时时保留写好的时间（暂停），下次打开还在
        schedule: scheduled || base?.schedule ? { cron, enabled: scheduled, args: $state.snapshot(scheduleArgs) as Record<string, unknown> } : null,
      }, fresh.needsConfirm);
      toast(true, initial ? m.auto_editor_saved() : m.auto_editor_created());
      onSaved(saved);
    } catch (err) {
      error = errText(err);
    } finally {
      saving = false;
    }
  }
</script>

{#snippet paramsEditor()}
      <div>
        <div class="flex items-center justify-between">
          <h3 class="m-0 text-[13px] font-medium">{m.auto_field_params()}</h3>
          <Button variant="outline" size="sm" disabled={params.length >= 16} onclick={addParam}>{m.auto_editor_add_param()}</Button>
        </div>
        <div class="mt-2 flex flex-col gap-2">
          {#each params as param, index (index)}
            <div class="rounded-xl border border-hairline bg-muted/40 p-3" data-testid="automation-param">
              <div class="flex flex-wrap items-center gap-2">
                <input class="field w-28" value={param.name} aria-label={m.auto_editor_param_name_aria({ position: index + 1 })} placeholder={m.auto_editor_param_name_placeholder()}
                  onchange={(event) => patchParam(index, { name: event.currentTarget.value.trim() })} />
                <input class="field w-32" value={param.label} aria-label={m.auto_editor_param_label_aria({ position: index + 1 })} placeholder={m.auto_editor_param_label_placeholder()}
                  onchange={(event) => patchParam(index, { label: event.currentTarget.value })} />
                <div class="w-28"><SelectField ariaLabel={m.auto_editor_param_type_aria({ position: index + 1 })} value={param.type}
                  options={PARAM_TYPES.map((t) => ({ value: t.id, label: t.label }))}
                  onchange={(type) => changeType(index, type as ParamType)} /></div>
                <Button variant="ghost" size="sm" class="ml-auto text-muted-foreground hover:text-destructive" onclick={() => { params = params.filter((_, i) => i !== index); }}>{m.auto_action_delete()}</Button>
              </div>
              <div class="mt-2 flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
                {#if param.type === "number"}
                  <label class="flex items-center gap-1">{m.auto_editor_param_min()} <input class="field w-20" type="number" value={param.min ?? ""} aria-label={m.auto_editor_param_min_aria({ position: index + 1 })}
                    onchange={(event) => patchParam(index, { min: event.currentTarget.value === "" ? null : Number(event.currentTarget.value) })} /></label>
                  <label class="flex items-center gap-1">{m.auto_editor_param_max()} <input class="field w-20" type="number" value={param.max ?? ""} aria-label={m.auto_editor_param_max_aria({ position: index + 1 })}
                    onchange={(event) => patchParam(index, { max: event.currentTarget.value === "" ? null : Number(event.currentTarget.value) })} /></label>
                  <label class="flex items-center gap-1.5"><input type="checkbox" class="size-4 accent-[var(--color-primary)]" checked={param.integer ?? false}
                    onchange={(event) => patchParam(index, { integer: event.currentTarget.checked })} />{m.auto_editor_param_integer()}</label>
                {:else if param.type === "text"}
                  <label class="flex items-center gap-1">{m.auto_editor_param_max_length()} <input class="field w-20" type="number" min="1" max="200" value={param.maxLength ?? 200} aria-label={m.auto_editor_param_max_length_aria({ position: index + 1 })}
                    onchange={(event) => patchParam(index, { maxLength: Number(event.currentTarget.value) })} /> {m.auto_editor_param_max_length_unit()}</label>
                {:else if param.type === "choice"}
                  <label class="flex items-center gap-1">{m.auto_editor_param_options()} <input class="field w-60" value={(param.options ?? []).join("，")} aria-label={m.auto_editor_param_options_aria({ position: index + 1 })} placeholder={m.auto_editor_param_options_placeholder()}
                    onchange={(event) => patchParam(index, { options: event.currentTarget.value.split(/[,，]/).map((o) => o.trim()).filter(Boolean) })} /></label>
                {/if}
              </div>
              <div class="mt-2 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                <span>{m.auto_editor_param_default()}</span>
                <ParamInput spec={param} value={param.default ?? undefined} label={m.auto_editor_param_default_aria({ position: index + 1 })}
                  onchange={(value) => patchParam(index, { default: value })} />
                {#if param.default === undefined || param.default === null}
                  <span class="text-muted-foreground/80">{m.auto_editor_param_required_hint()}</span>
                {:else if param.type !== "image"}
                  <button type="button" class="text-primary hover:underline" onclick={() => patchParam(index, { default: undefined })}>{m.auto_editor_param_clear()}</button>
                {/if}
              </div>
            </div>
          {/each}
        </div>
      </div>
{/snippet}

{#if picking}
  <!-- 新建第一步：选一个模板（之后都能改） -->
  <section class="rounded-2xl border border-hairline bg-card/70 p-5 text-foreground" data-testid="automation-templates" aria-label={m.auto_editor_title_new()}>
    <h2 class="m-0 text-[15px] font-semibold">{m.auto_editor_title_new()}</h2>
    <p class="mt-1 mb-0 text-xs text-muted-foreground">{m.auto_editor_template_hint()}</p>
    {#if presetTrigger}
      <div class="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-primary/25 bg-primary/6 px-3 py-2 text-xs text-foreground" data-testid="automation-preset-banner" data-preset={presetTrigger}>
        <span>{presetHintText()}</span>
        {#if presetTrigger === "hotkey" && onOpenHotkeyBindings}
          <Button variant="outline" size="sm" class="h-7 text-xs" onclick={onOpenHotkeyBindings} data-testid="automation-preset-hotkey-goto">
            {m.auto_editor_preset_hotkey_goto()}
          </Button>
        {/if}
      </div>
    {/if}
    <div class="mt-4 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
      {#each shownTemplates as t (t.id)}
        {@const text = templateText(t)}
        {@const Icon = ICONS[t.id] ?? Code}
        {@const recommended = isRecommendedTemplate(t.id)}
        <button type="button" class="template {recommended ? 'border-primary/40 bg-primary/5' : ''}" onclick={() => pick(t)} data-testid="automation-template" data-template={t.id}>
          <span class="flex size-8 shrink-0 items-center justify-center rounded-lg bg-primary/12 text-primary"><Icon class="size-4" /></span>
          <span class="min-w-0 flex-1">
            <span class="flex items-center gap-1.5 text-[13px] font-medium text-foreground">
              <span class="truncate">{text.name}</span>
              {#if recommended}<span class="shrink-0 rounded bg-primary/12 px-1.5 py-px text-[10px] font-medium text-primary">{m.auto_editor_template_recommended()}</span>{/if}
            </span>
            <span class="mt-0.5 block text-[11px] leading-relaxed text-muted-foreground">{text.description}</span>
          </span>
        </button>
      {/each}
    </div>
    <div class="mt-5 flex justify-end">
      <Button variant="outline" size="sm" onclick={onCancel}>{m.auto_action_cancel()}</Button>
    </div>
  </section>
{:else}
<form class="rounded-2xl border border-hairline bg-card/70 p-5 text-foreground" onsubmit={save} data-testid="automation-editor" aria-label={initial ? m.auto_editor_title_edit() : m.auto_editor_title_new()}>
  <h2 class="m-0 text-[15px] font-semibold">{initial ? m.auto_editor_title_edit() : m.auto_editor_title_new()}</h2>
  {#if automation?.instance}
    <!-- 插件带的自动化（ADR 067 第 2 期）：改了程序就复制成一条自己的，原来的关掉 -->
    <p class="mt-2 mb-0 rounded-lg bg-warning/8 px-3 py-2 text-xs text-warning" data-testid="automation-editor-fork-note">
      {m.auto_editor_fork_note({ plugin: automation.instance.pluginName })}</p>
  {/if}
  {#if picked}
    {@const text = templateText(picked)}
    <p class="mt-1 mb-0 text-xs text-muted-foreground" data-testid="automation-template-note">{text.name} · {text.description}</p>
  {/if}
  <div class="mt-4 flex flex-col gap-3.5">
    <label class="row"><span>{m.auto_editor_name()}</span>
      <input class="field w-64 max-w-full" bind:value={name} maxlength={NAME_MAX} aria-label={m.auto_editor_name_aria()} placeholder={m.auto_editor_name_placeholder()} /></label>
    <label class="row"><span>{m.auto_editor_description()}</span>
      <input class="field min-w-0 flex-1" bind:value={description} maxlength="200" aria-label={m.auto_editor_description_aria()} placeholder={m.auto_editor_description_placeholder()} /></label>

    {#if !showSource && params.length}
      <!-- 折叠时直接填参数：填的是缺省值，运行、定时、游戏事件没给值时都用它 -->
      <div class="row !items-start" data-testid="automation-fill">
        <span class="pt-1.5">{m.auto_field_params()}</span>
        <div class="min-w-0 flex-1">
          <ArgsForm {params} values={defaults} onchange={setDefaults} />
          <p class="mt-1.5 mb-0 text-[11px] text-muted-foreground">{m.auto_editor_fill_hint()}</p>
        </div>
      </div>
    {/if}

    {#if showSource}
      <div data-testid="automation-program">
        <div class="mb-1.5 flex items-center justify-between gap-2">
          <div class="flex items-center gap-1.5">
            <label class="block text-xs font-medium text-muted-foreground" for="automation-source">{m.auto_editor_source_label()}</label>
            <HelpTip
              testid="automation-source-help"
              popoverClass="max-w-96"
            >
              {#snippet content()}
                {m.auto_editor_source_help()} <code>{m.auto_editor_source_help_args()}</code>{m.auto_editor_source_help_tail()}
              {/snippet}
            </HelpTip>
          </div>
          {#if params.length}
            <button type="button" class="text-xs text-primary hover:underline" onclick={() => { showSource = false; }} data-testid="automation-source-toggle">{m.auto_editor_source_hide()}</button>
          {/if}
        </div>
        <textarea id="automation-source" bind:value={source} rows="8" maxlength="8000" spellcheck="false" data-testid="automation-source"
          placeholder={'every(args.interval, function() key(args.key) end, { times = args.times })'}
          class="w-full resize-y rounded-xl border border-input bg-background/60 px-3 py-2.5 font-mono text-xs leading-5 text-foreground outline-none transition-colors focus:border-ring focus:ring-3 focus:ring-ring/30"></textarea>
      </div>

      <ProgramTools editor tools={tools.tools} error={tools.error} />

      {@render paramsEditor()}
    {:else}
      <div class="row" data-testid="automation-program">
        <span>{m.auto_editor_source_folded()}</span>
        <code class="min-w-0 truncate rounded-md bg-muted/60 px-2 py-1 font-mono text-[11px] text-foreground/85" data-testid="automation-source-preview">{sourcePreview}</code>
        <button type="button" class="shrink-0 text-xs text-primary hover:underline" onclick={() => { showSource = true; }} data-testid="automation-source-toggle">{m.auto_editor_source_show()}</button>
      </div>
      <ProgramTools editor tools={tools.tools} error={tools.error} />
    {/if}

    {#if asks}
      <p class="m-0 text-[11px] leading-relaxed text-muted-foreground" data-testid="automation-ask-cost">{m.auto_editor_ask_cost({ max: ASKS_PER_MATCH, name: $companionName })}</p>
    {/if}

    <div class="rounded-xl border border-hairline bg-muted/30 p-3" data-testid="automation-schedule">
      <div class="flex items-center gap-1.5">
        <label class="flex items-center gap-2 text-[13px] font-medium">
          <input type="checkbox" class="size-4 accent-[var(--color-primary)]" bind:checked={scheduled} data-testid="automation-schedule-enabled" />{m.auto_editor_schedule_enabled()}
        </label>
        <HelpTip
          content={m.auto_editor_schedule_hint()}
          testid="automation-schedule-help"
        />
      </div>
      {#if scheduled}
        <div class="mt-2.5 flex flex-wrap items-center gap-2 text-[13px]">
          <div class="w-40"><SelectField ariaLabel={m.auto_editor_schedule_kind_aria()} value={presetKind}
            options={[{ value: "daily", label: m.auto_editor_schedule_daily() }, { value: "weekdays", label: m.auto_editor_schedule_weekdays() }, { value: "hourly", label: m.auto_schedule_hourly() }, { value: "minutes", label: m.auto_editor_schedule_minutes() }, { value: "cron", label: m.auto_editor_schedule_cron() }]}
            onchange={(value) => { presetKind = value as SchedulePreset["kind"]; }} /></div>
          {#if presetKind === "daily" || presetKind === "weekdays"}
            <input class="field w-28" type="time" bind:value={presetTime} aria-label={m.auto_editor_schedule_time_aria()} data-testid="automation-schedule-time" />
          {:else if presetKind === "minutes"}
            {m.auto_editor_schedule_every()} <input class="field w-16" type="number" min="1" max="59" bind:value={presetEvery} aria-label={m.auto_editor_schedule_minutes()} /> {m.auto_editor_schedule_minutes_unit()}
          {:else if presetKind === "cron"}
            <input class="field w-44 font-mono" bind:value={customCron} aria-label="cron" placeholder={m.auto_editor_schedule_cron_placeholder()} data-testid="automation-schedule-cron" />
          {/if}
          <span class="text-xs text-muted-foreground">= <code>{cron}</code></span>
        </div>
        {#if params.length}
          <div class="mt-3">
            <p class="m-0 mb-1.5 text-xs text-muted-foreground">{m.auto_editor_schedule_args()}</p>
            <ArgsForm params={params} values={scheduleArgs} prefix={`${m.auto_editor_schedule_args_prefix()} `} onchange={(values) => { scheduleArgs = values; }} />
          </div>
        {/if}
      {/if}
    </div>

    {#if initialState}
    <div class="rounded-xl border border-hairline bg-muted/30 p-3" data-testid="automation-state-trigger">
      <div class="flex items-center gap-1.5">
        <label class="flex items-center gap-2 text-[13px] font-medium">
          <input type="checkbox" class="size-4 accent-[var(--color-primary)]" bind:checked={triggered} data-testid="automation-state-trigger-enabled" />{m.auto_editor_on_state_enabled()}
        </label>
        <HelpTip
          content={m.auto_editor_on_state_hint()}
          testid="automation-state-trigger-help"
        />
      </div>
      <p class="m-0 mt-2 break-all font-mono text-xs text-muted-foreground" data-testid="automation-state-trigger-rule">{describeStateTrigger(initialState)}</p>
    </div>
    {:else}
    <div class="rounded-xl border border-hairline bg-muted/30 p-3" data-testid="automation-trigger">
      <div class="flex items-center gap-1.5">
        <label class="flex items-center gap-2 text-[13px] font-medium">
          <input type="checkbox" class="size-4 accent-[var(--color-primary)]" bind:checked={triggered} data-testid="automation-trigger-enabled" />{m.auto_editor_on_enabled()}
        </label>
        <HelpTip
          content={m.auto_editor_on_hint()}
          testid="automation-trigger-help"
        />
      </div>
      {#if triggered}
        <div class="mt-2.5 flex flex-col gap-2 text-[13px]">
          <div class="row"><span>{m.auto_editor_on_game()}</span>
            <div class="w-52"><SelectField ariaLabel={m.auto_editor_on_game()} value={onGame} testid="automation-trigger-game"
              options={[{ value: "", label: m.game_event_any_game() }, ...games.map((g) => ({ value: g.id, label: g.name }))]}
              onchange={(value) => pickGame(String(value))} /></div>
          </div>
          <div class="row"><span>{m.auto_editor_on_event()}</span>
            <div class="w-52"><SelectField ariaLabel={m.auto_editor_on_event()} value={onEvent} testid="automation-trigger-event"
              options={eventOptions}
              onchange={(value) => { onEvent = String(value); }} /></div>
          </div>
          {#if eventOff}
            <p class="m-0 text-xs text-warning" data-testid="automation-trigger-off">{m.auto_editor_on_event_off({ reason: eventOff })}</p>
          {/if}
          {#if teamEvent}
            <div class="row"><span>{m.auto_editor_on_team()}</span>
              <div class="w-40"><SelectField ariaLabel={m.auto_editor_on_team()} value={onTeam} testid="automation-trigger-team"
                options={[{ value: "", label: m.auto_editor_on_team_any() }, { value: "ally", label: m.game_event_team_ally() }, { value: "enemy", label: m.game_event_team_enemy() }]}
                onchange={(value) => { onTeam = String(value); }} /></div>
            </div>
          {/if}
          <div class="flex flex-wrap items-center gap-4 text-xs text-muted-foreground">
            <label class="flex items-center gap-1.5"><input type="checkbox" class="size-4 accent-[var(--color-primary)]" bind:checked={onOnce} data-testid="automation-trigger-once" />{m.auto_editor_on_once()}</label>
            <label class="flex items-center gap-1.5">{m.auto_editor_on_cooldown()}
              <input class="field w-20" type="number" min="0" max="86400" bind:value={onCooldown} aria-label={m.auto_editor_on_cooldown()} />{m.auto_editor_on_cooldown_unit()}</label>
          </div>
        </div>
      {/if}
    </div>
    {/if}
  </div>
  {#if error}<p class="mt-3 mb-0 text-xs text-destructive" role="alert">{error}</p>{/if}
  <div class="mt-5 flex justify-end gap-2">
    <Button variant="outline" size="sm" onclick={onCancel}>{m.auto_action_cancel()}</Button>
    <Button type="submit" size="sm" disabled={saving || !name.trim()} data-testid="automation-save">
      {saving ? m.auto_action_saving() : tools.needsConfirm ? m.auto_editor_allow_save() : m.auto_action_save()}
    </Button>
  </div>
</form>
{/if}

<style>
  .row { display: flex; align-items: center; gap: .75rem; }
  .row > span { width: 4.5rem; flex-shrink: 0; font-size: 13px; color: var(--color-muted-foreground); }
  .field { height: 2rem; border-radius: .5rem; border: 1px solid var(--color-input); background: color-mix(in oklab, var(--color-background) 60%, transparent); color: var(--color-foreground); padding: 0 .6rem; font-size: 13px; outline: none; transition: border-color 120ms, box-shadow 120ms; }
  .field::placeholder { color: var(--color-muted-foreground); }
  .field:focus { border-color: var(--color-ring); box-shadow: 0 0 0 3px color-mix(in oklab, var(--color-ring) 30%, transparent); }
  .template { display: flex; align-items: flex-start; gap: .75rem; text-align: left; border-radius: .75rem; border: 1px solid var(--color-hairline); padding: .75rem; background: color-mix(in oklab, var(--color-background) 40%, transparent); transition: background 120ms, border-color 120ms; }
  .template:hover { background: color-mix(in oklab, var(--color-muted) 60%, transparent); border-color: color-mix(in oklab, var(--color-primary) 40%, transparent); }
  .template:focus-visible { outline: none; border-color: var(--color-ring); box-shadow: 0 0 0 3px color-mix(in oklab, var(--color-ring) 30%, transparent); }
</style>
