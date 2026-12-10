<script lang="ts">
  /*
   * 引导（ADR 028）：欢迎（W1）→ 填 DeepSeek Key（W2）→ 已连接、设呼叫键（W3）→ 聊天页，
   * 输入框里放好“你能做什么？”。“稍后配置”进聊天页的 Key 卡片（D14）。
   * 大家看到的都是这一份：“只想用语音输入？”的 V 路径随语音输入删掉了，0.1.x 升级用户的升级欢迎（W4，
   * “继续使用语音输入法”）随“只用语音输入”的老用户模式删掉了（ADR 056）。
   * 参照 DeepSeek Harness 的首启欢迎窗：两个入口、一个密码框、保存并继续 / 稍后配置 / 返回。
   */
  import { companionName } from "$lib/stores/companion";
  import { onDestroy, onMount, untrack } from "svelte";
  import {
    checkHotkey,
    setHotkey,
    updateSettings,
  } from "../../lib/ipc";
  import { captureHotkey } from "../../lib/hotkeyCapture";
  import { hotkeyLabel } from "../../lib/hotkeyCombo";
  import { firstConflictName } from "../../lib/hotkeyNames";
  import { errText, settingsStore, toast } from "../../lib/stores/ui";
  import type { DeepSeekSetupResult } from "../../lib/deepseekSetup";
  import DeepSeekKeyForm from "../../lib/components/DeepSeekKeyForm.svelte";
  import heroOnboarding from "../../assets/brand/hero-onboarding.webp";
  import stickerHello from "../../assets/brand/stickers/hello.webp";
  import stickerCheering from "../../assets/brand/stickers/cheering.webp";
  import { m } from "$lib/paraglide/messages.js";

  import type { PendingPrompt } from "../../lib/agentChat/pendingPrompt";

  let {
    initialStep,
    initialResult = null,
    fromUpgrade = false,
    customConfigured = false,
    onCustomSetup,
    onDone,
  }: {
    /** 从聊天页的 Key 卡片过来时直接停在“已连接”；聊天里“去填 Key”（`setup-key`）或升级页直接到“填 Key”。 */
    initialStep?: "key" | "connected";
    /** 聊天页的 Key 卡片已经连好时，带上换了哪几项。 */
    initialResult?: DeepSeekSetupResult | null;
    /** 从 0.1.x 升级欢迎页或升级后聊天页进来：填完 Key 后走“老朋友升级模式”引导。 */
    fromUpgrade?: boolean;
    /** 从「高级自定义配置」配完大模型回来：标题与说明切换为自定义配置已就绪。 */
    customConfigured?: boolean;
    /** 切换到高级自定义配置（在「设置 → API 连接 / 模型」里自行分别配置大模型、语音合成、语音识别）。 */
    onCustomSetup?: () => void;
    onDone: (prompt?: PendingPrompt) => void;
  } = $props();

  type Step = "welcome" | "key" | "connected";
  let step = $state<Step>(untrack(() => initialStep ?? "welcome"));
  let result = $state<DeepSeekSetupResult | null>(untrack(() => initialResult));
  let saving = $state(false);
  const name = $derived($companionName);
  const dots: Step[] = ["welcome", "key", "connected"];
  /** 默认呼叫键（新用户本来就是 Ctrl + ~；单独的 ~ 是英雄联盟的“只攻击英雄”键）。 */
  const RECOMMENDED_CALL_KEY = "Ctrl+Backquote";

  async function finishWithoutKey() {
    if (saving) return;
    saving = true;
    try {
      // “稍后配置”记为引导完成（D14）。（“只想用语音输入？”随语音输入删掉了，ADR 056）
      settingsStore.set(await updateSettings({ ui: { firstRunCompleted: true } }));
      onDone();
    } catch (error) {
      toast(false, errText(error));
    } finally {
      saving = false;
    }
  }

  // ---------- 已连接：设呼叫键 ----------
  let callKey = $state("");
  let callKeyTouched = false;
  let capturing = $state(false);
  let captureCleanup: (() => void) | null = null;
  let staticWarnings = $state<string[]>([]);
  /** 和谁冲突（后端查，ADR 040 D6：别的热键、Esc、游戏配置的聊天键）；null = 不冲突。 */
  let conflict = $state<string | null>(null);
  let checkVersion = 0;

  function onConnected(next: DeepSeekSetupResult) {
    result = next;
    const current = next.settings.assistant.hotkey?.trim() ?? "";
    // 新用户本来就有 Ctrl + ~；0.1.x 升级上来的呼叫键读取时清空了（旧提醒助手的键），推荐 Ctrl + ~（玩家点一下才用）。
    callKey = current;
    callKeyTouched = false;
    step = "connected";
    if (callKey) void refreshWarnings(callKey);
  }

  // 从聊天页的 Key 卡片直接进“已连接”：呼叫键取当前值。
  onMount(() => {
    if (initialStep !== "connected") return;
    callKey = $settingsStore?.assistant.hotkey?.trim() ?? "";
    if (callKey) void refreshWarnings(callKey);
  });

  async function refreshWarnings(key: string) {
    const version = ++checkVersion;
    try {
      const check = await checkHotkey(key, "kotone.call");
      if (version !== checkVersion) return;
      staticWarnings = check.warnings;
      conflict = firstConflictName(check);
    } catch {
      if (version === checkVersion) { staticWarnings = []; conflict = null; }
    }
  }

  function useKey(key: string) {
    callKey = key;
    callKeyTouched = true;
    staticWarnings = [];
    conflict = null;
    checkVersion++;
    if (key) void refreshWarnings(key);
  }

  async function recordCallKey() {
    if (capturing) return;
    capturing = true;
    captureCleanup = await captureHotkey((capture) => {
      capturing = false;
      captureCleanup = null;
      if (capture.kind === "combo") useKey(capture.combo);
      else if (capture.kind === "error") toast(false, capture.message);
    });
  }

  async function enterChat() {
    if (saving) return;
    if (conflict) { toast(false, m.shell_onboarding_call_key_conflict_toast({ conflict })); return; }
    saving = true;
    try {
      // 还没查完就点了：保存前再问一次后端
      const late = callKey ? firstConflictName(await checkHotkey(callKey, "kotone.call")) : null;
      if (late) { conflict = late; toast(false, m.shell_onboarding_call_key_conflict_toast({ conflict: late })); return; }
      // 第一次设呼叫键（ADR 040 D3 的例外）：写进「设置 → 热键」那张表，和在那一页改一样
      if (callKeyTouched || ($settingsStore?.assistant.hotkey ?? "") !== callKey) {
        settingsStore.set(await setHotkey("kotone.call", callKey));
      }
      // 这里点过“用推荐的”或录过键 = 玩家自己定的呼叫键
      if (callKeyTouched && callKey) settingsStore.set(await updateSettings({ ui: { callKeyChosen: true } }));
      // 首次填完 Key 进入聊天页：自动触发琴音主动把脉与配置引导（老用户升级进来则走“老朋友升级模式”）
      onDone({
        text: fromUpgrade ? m.shell_onboarding_upgrade_prompt() : m.shell_onboarding_first_prompt(),
        autoSend: true,
        source: "onboarding",
      });
    } catch (error) {
      toast(false, m.shell_onboarding_save_call_key_failed({ error: errText(error) }));
    } finally {
      saving = false;
    }
  }

  onDestroy(() => captureCleanup?.());
</script>

<div class="absolute inset-0 z-50 flex items-center justify-center bg-black/50 p-5 backdrop-blur-sm" data-testid="onboarding">
  <div class="relative max-h-full w-full max-w-xl overflow-y-auto rounded-3xl border border-hairline bg-popover text-popover-foreground shadow-2xl"
    role="dialog" aria-modal="true" aria-label={m.shell_onboarding_dialog_label()}>
    <div class="pointer-events-none absolute -top-24 left-1/2 h-48 w-96 -translate-x-1/2 rounded-full bg-kotone-violet/25 blur-3xl"></div>

    {#if step === "welcome"}
      <div class="relative overflow-hidden" data-testid="onboarding-welcome">
        <div class="relative">
          <img src={heroOnboarding} alt={m.shell_onboarding_hero_alt()} class="h-48 w-full object-cover object-top" />
          <div class="absolute inset-0 bg-gradient-to-t from-popover via-popover/30 to-transparent"></div>
        </div>
        <div class="relative -mt-8 px-8 pb-6">
          <img src={stickerHello} alt="" class="mb-3 h-12 w-12" />
          <h1 class="m-0 text-2xl font-bold">{m.shell_onboarding_welcome_title()} <span class="kotone-gradient-text">{m.shell_onboarding_welcome_brand()}</span></h1>
          <p class="mt-2 mb-0 text-sm leading-relaxed text-muted-foreground">{m.shell_onboarding_welcome_intro()}</p>
          <button class="mt-6 w-full rounded-xl bg-primary px-5 py-2.5 text-sm font-semibold text-primary-foreground transition hover:brightness-110 active:scale-[0.99]"
            data-testid="onboarding-add-key" onclick={() => (step = "key")}>{m.shell_onboarding_add_key()}</button>
          <p class="mt-2 mb-0 text-center text-[11px] text-muted-foreground">{m.shell_onboarding_key_covers_all()}</p>
          {#if onCustomSetup}
            <button
              type="button"
              class="mt-3 w-full rounded-xl border border-hairline bg-card/70 px-4 py-2 text-xs font-medium text-foreground/90 transition hover:border-primary/40 hover:bg-muted"
              data-testid="onboarding-custom-setup"
              disabled={saving}
              onclick={onCustomSetup}
            >
              {m.shell_onboarding_custom_setup()}
            </button>
          {/if}
          <div class="mt-4 flex items-center justify-between">
            <!-- “只想用语音输入？”（进语音输入的引导）随语音输入删掉了（ADR 056） -->
            <span></span>
            <button class="text-xs text-muted-foreground hover:text-foreground/90 disabled:opacity-50" data-testid="onboarding-later"
              disabled={saving} onclick={() => void finishWithoutKey()}>{m.shell_setup_later()}</button>
          </div>
        </div>
      </div>
    {:else if step === "key"}
      <div class="relative p-7" data-testid="onboarding-key-step">
        <DeepSeekKeyForm testid="onboarding-key" onConnected={onConnected}
          onBack={() => (step = "welcome")}
          onLater={() => void finishWithoutKey()}
          laterLabel={m.shell_setup_later()} />
        {#if onCustomSetup}
          <div class="mt-4 border-t border-hairline pt-3 text-center">
            <button
              type="button"
              data-testid="onboarding-key-custom"
              class="text-xs text-muted-foreground transition hover:text-primary hover:underline"
              onclick={onCustomSetup}
            >
              {m.shell_onboarding_custom_from_key()}
            </button>
          </div>
        {/if}
      </div>
    {:else if step === "connected"}
      <div class="relative p-7" data-testid="onboarding-connected">
        <div class="flex items-start gap-4">
          <img src={stickerCheering} alt="" class="h-11 w-11 shrink-0" />
          <div>
            <h2 class="m-0 text-lg font-bold">
              {customConfigured && !result ? m.shell_onboarding_custom_connected_title() : m.shell_onboarding_connected_title()}
            </h2>
            <p class="mt-1 mb-0 text-xs text-muted-foreground">
              {customConfigured && !result ? m.shell_onboarding_custom_connected_hint() : m.shell_onboarding_connected_hint()}
            </p>
          </div>
        </div>
        {#if result}
          <ul class="mt-4 mb-0 flex list-none flex-wrap gap-x-4 gap-y-1 rounded-2xl border border-hairline bg-card/70 px-4 py-3 text-xs" data-testid="onboarding-switched">
            {#each result.items as item (item.id)}
              <li class={item.ok ? "text-success" : "text-warning"} title={item.note}>
                {item.ok ? "✓" : "!"} {item.label}{#if item.note}<span class="text-muted-foreground"> · {item.note}</span>{/if}
              </li>
            {/each}
          </ul>
        {/if}
        <div class="mt-3 rounded-2xl border border-hairline bg-card/70 px-4 py-3" data-testid="onboarding-call-key">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <span class="text-sm font-semibold">{m.shell_onboarding_call_key()}</span>
            <div class="flex items-center gap-2">
              {#if callKey}
                <kbd class="rounded-md border border-hairline bg-background px-2 py-0.5 font-mono text-xs" data-testid="onboarding-call-key-value">{hotkeyLabel(callKey)}</kbd>
              {:else}
                <span class="text-xs text-muted-foreground" data-testid="onboarding-call-key-value">{m.shell_onboarding_call_key_unset()}</span>
                <button class="rounded-lg border border-primary/50 px-2.5 py-1 text-xs text-primary hover:bg-primary/10" data-testid="onboarding-call-key-recommended"
                  onclick={() => useKey(RECOMMENDED_CALL_KEY)}>{m.shell_onboarding_call_key_recommended()}</button>
              {/if}
              <button class="rounded-lg border border-hairline px-2.5 py-1 text-xs hover:bg-muted disabled:opacity-50" disabled={capturing}
                data-testid="onboarding-call-key-record" onclick={() => void recordCallKey()}>{capturing ? m.shell_onboarding_call_key_capturing() : m.shell_onboarding_call_key_change()}</button>
            </div>
          </div>
          <p class="mt-1.5 mb-0 text-xs text-muted-foreground">{m.shell_onboarding_call_key_hint({ name })}</p>
          {#if conflict}
            <p class="mt-1.5 mb-0 text-xs text-destructive" role="alert" data-testid="onboarding-call-key-conflict">{m.shell_onboarding_call_key_conflict({ conflict })}</p>
          {/if}
          {#each staticWarnings as warning}
            <p class="mt-1 mb-0 text-xs text-warning">⚠ {warning}</p>
          {/each}
        </div>
        <div class="mt-6 flex items-center justify-between">
          {#if callKey}
            <button class="text-xs text-muted-foreground hover:text-foreground/90" data-testid="onboarding-call-key-clear" onclick={() => useKey("")}>{m.shell_onboarding_call_key_clear()}</button>
          {:else}<span></span>{/if}
          <button class="rounded-lg bg-primary px-5 py-2 text-sm font-semibold text-primary-foreground transition hover:brightness-110 disabled:opacity-50"
            data-testid="onboarding-enter-chat" disabled={saving || capturing || !!conflict} onclick={() => void enterChat()}>{m.shell_onboarding_enter_chat()}</button>
        </div>
      </div>
    {/if}

    <div class="relative flex justify-center gap-1.5 pb-4">
      {#each dots as dot (dot)}
        <span class="h-1.5 rounded-full transition-all {dot === step ? 'w-5 bg-primary' : 'w-1.5 bg-muted'}"></span>
      {/each}
    </div>
  </div>
</div>
