<script lang="ts">
  // 自动化调用 ask() 触及额度时在聊天流里弹出的交互卡片：用户可直接放行本次、解除今日限制或保持限制。
  import { Gauge } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { m } from "$lib/paraglide/messages.js";
  import { companionName } from "$lib/stores/companion";
  import { errText } from "$lib/stores/ui";
  import type { AskQuotaDecision, AskQuotaLimitKind, AskQuotaRequest } from "$lib/automation";

  let {
    request,
    compact = false,
    onDecide,
  }: {
    request: AskQuotaRequest;
    compact?: boolean;
    onDecide: (id: string, decision: AskQuotaDecision) => Promise<void>;
  } = $props();

  let busy = $state(false);
  let error = $state("");

  const source = $derived(
    request.pluginName
      ? `${request.pluginName} · ${request.automationName}`
      : request.automationName || request.automationId,
  );

  function kindLabel(kind: AskQuotaLimitKind): string {
    if (kind === "daily") return m.chat_ask_quota_kind_daily();
    if (kind === "per_match") return m.chat_ask_quota_kind_per_match();
    return m.chat_ask_quota_kind_per_hour();
  }

  function statusLabel(status: AskQuotaRequest["status"]): string {
    if (status === "allowed_once") return m.chat_ask_quota_status_allowed_once();
    if (status === "lifted_today") return m.chat_ask_quota_status_lifted_today();
    if (status === "kept") return m.chat_ask_quota_status_kept();
    return "";
  }

  async function decide(decision: AskQuotaDecision) {
    if (busy || request.status !== "pending") return;
    busy = true;
    error = "";
    try {
      await onDecide(request.id, decision);
    } catch (cause) {
      error = m.chat_ask_quota_failed({ error: errText(cause) });
    } finally {
      busy = false;
    }
  }
</script>

<div
  class={compact
    ? "rounded-xl border border-warning/45 bg-composer px-3 py-2 text-xs"
    : "rounded-2xl border border-warning/45 bg-composer px-4 py-3 text-[13px]"}
  data-testid="ask-quota-card"
  data-quota-id={request.id}
  data-status={request.status}
  data-limit-kind={request.limitKind}
>
  <div class="flex flex-wrap items-center justify-between gap-2">
    <p class="m-0 flex min-w-0 flex-1 items-center gap-2 font-medium text-foreground">
      <Gauge class="size-4 shrink-0 text-warning" aria-hidden="true" />
      <span class="truncate">{m.chat_ask_quota_title({ source, name: $companionName })}</span>
    </p>
    <span class="shrink-0 rounded-full bg-warning/15 px-2 py-0.5 text-[11px] font-medium text-warning">
      {kindLabel(request.limitKind)}
    </span>
  </div>

  {#if request.reason}
    <p class="mt-1 mb-0 text-xs text-muted-foreground" data-testid="ask-quota-reason">{request.reason}</p>
  {/if}

  {#if request.promptPreview}
    <p
      class="mt-1.5 mb-0 rounded-lg border border-hairline/70 bg-background/40 px-2.5 py-1.5 text-xs text-foreground/85 {compact ? 'line-clamp-2' : 'line-clamp-3'}"
      data-testid="ask-quota-preview"
    >
      <span class="text-muted-foreground">{m.chat_ask_quota_preview_label()}</span>{request.promptPreview}
    </p>
  {/if}

  {#if request.status === "pending"}
    <div class="mt-2.5 flex flex-wrap items-center gap-2">
      <Button
        size="sm"
        class={compact ? "h-7 px-2.5 text-xs" : ""}
        disabled={busy}
        data-testid="ask-quota-allow-once"
        onclick={() => void decide("allow_once")}
      >{m.chat_ask_quota_allow_once()}</Button>
      <Button
        size="sm"
        variant="outline"
        class={compact ? "h-7 px-2.5 text-xs" : ""}
        disabled={busy}
        data-testid="ask-quota-lift-today"
        onclick={() => void decide("lift_today")}
      >{m.chat_ask_quota_lift_today()}</Button>
      <Button
        size="sm"
        variant="ghost"
        class={compact ? "h-7 px-2 text-xs text-muted-foreground" : "text-muted-foreground"}
        disabled={busy}
        data-testid="ask-quota-keep"
        onclick={() => void decide("keep")}
      >{m.chat_ask_quota_keep()}</Button>
    </div>
  {:else}
    <div class="mt-2 flex items-center">
      <span
        class="rounded-full px-2 py-0.5 text-[11px] font-medium {request.status === 'kept' ? 'bg-muted/70 text-muted-foreground' : 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'}"
        data-testid="ask-quota-status"
      >{statusLabel(request.status)}</span>
    </div>
  {/if}

  {#if error}
    <p role="alert" class="mt-1.5 mb-0 text-xs text-destructive">{error}</p>
  {/if}
</div>
