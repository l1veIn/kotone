<script lang="ts">
  // 配置改动的回执（ADR 073 第 2 期）：她（或外部 Agent、自动化）经 config.set / config.revert 改了设置以后，后端在当前会话落的
  // 一条（插件 id `config`，和推送同一条路：同一个 key 原地更新）。上面一行写“设置改动 · 谁改的 · 时间”，下面是那句摘要
  // （“把低紧急度提醒合并等待 300 → 800 毫秒”）和「撤销」。点「撤销」= 玩家撤销那一次（后端 `config_undo`），后端把这一条
  // 原地更新成“已撤销”（`kotone://push` 的 updated）；撤不了（之后又改过……）把原因写在下面。悬浮窗、游戏里只显示那句摘要。
  import { SlidersHorizontal } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { m } from "$lib/paraglide/messages.js";
  import { companionName } from "$lib/stores/companion";
  import { configUndo, type ConfigCaller, type ConfigReceipt } from "../agent";
  import { receiptSummary } from "../configCatalog";
  import { errText } from "../stores/ui";

  // `summaryOnly`：悬浮窗的小窗里只显示摘要和撤销了没有（ADR 066：悬浮窗、游戏里只显示摘要），「撤销」在 Kotone 的聊天里点。
  let { receipt, atMs, summaryOnly = false }: { receipt: ConfigReceipt; atMs: number; summaryOnly?: boolean } = $props();

  let busy = $state(false);
  let error = $state("");

  const time = $derived(new Date(atMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }));
  const undone = $derived(receipt.state === "reverted");
  // 那句摘要照界面语言（ADR 073 第 3 期）：中文是后端写好的那句；别的语言照每一项现拼，插件的名字和值照插件自己的文字换
  const summary = $derived(receiptSummary(receipt.summary, receipt.items ?? []));

  // 每种调用方都写明（后端 `Caller`）：自动化、插件带上名字（后端放在 `byName`，找不到名字是 id）。
  function who(by: ConfigCaller, name: string | null | undefined): string {
    switch (by.kind) {
      case "player": return m.chat_config_receipt_by_you();
      case "kotone": return m.chat_config_receipt_by_kotone();
      case "companion": return m.chat_config_receipt_by_her({ name: $companionName });
      case "externalAgent": return m.chat_config_receipt_by_agent({ agent: by.name });
      case "automation": return m.chat_config_receipt_by_automation({ name: name || by.id });
      case "plugin": return m.chat_config_receipt_by_plugin({ name: name || by.id });
    }
  }

  async function undo() {
    if (busy || undone) return;
    busy = true;
    error = "";
    try { await configUndo(receipt.changeId); }
    catch (cause) { error = m.chat_config_receipt_undo_failed({ error: errText(cause) }); }
    finally { busy = false; }
  }
</script>

<div class="min-w-0 max-w-[34rem] rounded-xl border border-border/70 bg-composer px-3 py-2" data-testid="config-receipt"
  data-change-id={receipt.changeId} data-state={receipt.state} aria-label={m.chat_config_receipt_label({ summary })}>
  <p class="m-0 flex h-6 items-center gap-1.5 text-xs text-muted-foreground">
    <SlidersHorizontal class="size-3.5 shrink-0" aria-hidden="true" />
    <span class="shrink-0 font-medium text-foreground/85">{m.chat_config_receipt_from()}</span>
    <span class="size-0.5 shrink-0 rounded-full bg-muted-foreground/60" aria-hidden="true"></span>
    <span class="min-w-0 truncate" data-testid="config-receipt-by">{who(receipt.by, receipt.byName)}</span>
    <span class="size-0.5 shrink-0 rounded-full bg-muted-foreground/60" aria-hidden="true"></span>
    <span class="shrink-0 tabular-nums" aria-hidden="true">{time}</span>
  </p>
  <div class="mt-1 flex flex-wrap items-center gap-2">
    <p class="m-0 min-w-0 flex-1 text-[13px] text-foreground/90" class:line-through={undone} class:text-muted-foreground={undone}
      data-testid="config-receipt-summary">{summary}</p>
    {#if undone}
      <span class="shrink-0 rounded-md bg-muted/60 px-2 py-0.5 text-xs text-muted-foreground" data-testid="config-receipt-undone">{m.chat_config_receipt_undone()}</span>
    {:else if !summaryOnly}
      <Button size="sm" variant="outline" class="h-7 shrink-0" disabled={busy} onclick={() => void undo()} data-testid="config-receipt-undo">
        {busy ? m.chat_config_receipt_undoing() : m.chat_config_receipt_undo()}
      </Button>
    {/if}
  </div>
  {#if error}<p role="alert" class="mt-1 mb-0 text-xs text-destructive" data-testid="config-receipt-error">{error}</p>{/if}
</div>
