<script lang="ts">
  /*
   * 高级自定义配置引导条：用户从首次引导或 0.1.x 升级页选择「高级自定义配置」后常驻在「设置」顶部，
   * 方便在「API 连接」「语音合成」「语音识别」「文字识别」「联网搜索」之间一键切换；
   * 只要配好一个可用的对话大模型连接，就能直接点「配好了，去设呼叫键」顺滑衔接后续引导。
   */
  import { onMount, untrack } from "svelte";
  import { ArrowRight, CheckCircle2, Circle, SlidersHorizontal, X } from "@lucide/svelte";
  import { listConnections, type ConnectionInfo } from "../ipc";
  import { settingsStore } from "../stores/ui";
  import { m } from "$lib/paraglide/messages.js";

  export type CustomSetupTarget = "llm" | "tts" | "asr" | "ocr" | "search";

  let {
    activeTarget = "llm",
    onJump,
    onContinue,
    onSwitchDeepSeek,
    onExit,
  }: {
    activeTarget?: CustomSetupTarget;
    onJump: (target: CustomSetupTarget) => void;
    onContinue: () => void;
    onSwitchDeepSeek: () => void;
    onExit: () => void;
  } = $props();

  let connections = $state<ConnectionInfo[]>([]);

  function refreshConnections() {
    void listConnections()
      .then((list) => {
        connections = list;
      })
      .catch(() => {});
  }

  onMount(refreshConnections);

  $effect(() => {
    $settingsStore?.connections;
    $settingsStore?.assistant?.connectionId;
    untrack(refreshConnections);
  });

  const activeLlm = $derived.by(() => {
    const id = $settingsStore?.assistant?.connectionId?.trim() ?? "";
    if (!id) return null;
    const conn = connections.find((c) => c.id === id);
    if (!conn) return null;
    if (conn.kind !== "remote" || conn.hasApiKey) return conn;
    return null;
  });

  const llmReady = $derived(activeLlm !== null);

  const steps = $derived<{ id: CustomSetupTarget; label: string; badge?: string; done?: boolean }[]>([
    {
      id: "llm",
      label: m.shell_custom_setup_step_llm(),
      badge: llmReady ? m.shell_custom_setup_done_tag() : m.shell_custom_setup_required(),
      done: llmReady,
    },
    { id: "tts", label: m.shell_custom_setup_step_tts() },
    { id: "asr", label: m.shell_custom_setup_step_asr() },
    { id: "ocr", label: m.shell_custom_setup_step_ocr() },
    { id: "search", label: m.shell_custom_setup_step_search() },
  ]);
</script>

<div
  class="sticky top-0 z-30 border-b border-primary/25 bg-popover/95 px-6 py-3 backdrop-blur-md"
  data-testid="custom-setup-banner"
>
  <div class="mx-auto flex max-w-4xl flex-col gap-2.5">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex min-w-0 items-center gap-2">
        <span class="inline-flex size-6 shrink-0 items-center justify-center rounded-lg bg-primary/15 text-primary">
          <SlidersHorizontal class="size-3.5" />
        </span>
        <div class="min-w-0">
          <p class="m-0 text-xs font-semibold text-foreground">{m.shell_custom_setup_title()}</p>
          <p class="m-0 text-[11px] text-muted-foreground">
            {llmReady ? m.shell_custom_setup_hint_ready() : m.shell_custom_setup_hint_need_llm()}
          </p>
        </div>
      </div>

      <div class="flex flex-wrap items-center gap-2">
        <button
          type="button"
          data-testid="custom-setup-switch-deepseek"
          class="rounded-lg px-2.5 py-1.5 text-xs text-muted-foreground transition hover:bg-muted hover:text-foreground"
          onclick={onSwitchDeepSeek}
        >
          {m.shell_custom_setup_switch_deepseek()}
        </button>
        <button
          type="button"
          data-testid="custom-setup-continue"
          disabled={!llmReady}
          class="inline-flex items-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 text-xs font-semibold text-primary-foreground transition hover:brightness-110 disabled:cursor-not-allowed disabled:opacity-45"
          onclick={onContinue}
        >
          {m.shell_custom_setup_continue()}
          <ArrowRight class="size-3.5" />
        </button>
        <button
          type="button"
          data-testid="custom-setup-exit"
          aria-label={m.shell_custom_setup_exit()}
          title={m.shell_custom_setup_exit()}
          class="inline-flex size-7 items-center justify-center rounded-lg text-muted-foreground transition hover:bg-muted hover:text-foreground"
          onclick={onExit}
        >
          <X class="size-3.5" />
        </button>
      </div>
    </div>

    <div class="flex flex-wrap items-center gap-1.5" role="navigation" aria-label={m.shell_custom_setup_title()}>
      {#each steps as item (item.id)}
        {@const current = activeTarget === item.id}
        <button
          type="button"
          data-testid={`custom-setup-tab-${item.id}`}
          aria-current={current ? "step" : undefined}
          class="inline-flex h-7 items-center gap-1.5 rounded-lg border px-2.5 text-xs transition-colors
            {current
              ? 'border-primary/60 bg-primary/15 font-medium text-primary'
              : 'border-hairline bg-background/60 text-foreground/85 hover:bg-muted'}"
          onclick={() => onJump(item.id)}
        >
          {#if item.done}
            <CheckCircle2 class="size-3.5 text-success" />
          {:else if item.id === "llm"}
            <Circle class="size-3.5 text-warning" />
          {/if}
          <span>{item.label}</span>
          {#if item.badge}
            <span class="rounded px-1 py-0.5 text-[10px] {item.done ? 'bg-success/15 text-success' : 'bg-warning/15 text-warning'}">
              {item.badge}
            </span>
          {/if}
        </button>
      {/each}
    </div>
  </div>
</div>
