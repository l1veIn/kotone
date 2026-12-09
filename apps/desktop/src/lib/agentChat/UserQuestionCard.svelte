<script lang="ts">
  // 琴音发起的结构化选择题卡片（ask_user）：支持单选、多选与可选的“其他”手写补充，
  // 玩家点选提交后将结构化结果直接返回给当前对话轮继续执行。
  import { Check, MessageSquareMore } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { companionName } from "$lib/stores/companion";
  import {
    agentAnswerQuestion,
    type UserQuestionAnswer,
    type UserQuestionItem,
    type UserQuestionRequest,
  } from "../agent";
  import { errText } from "../stores/ui";
  import * as m from "../paraglide/messages";

  let { request }: { request: UserQuestionRequest } = $props();

  let selectedMap = $state<Record<string, string[]>>({});
  let otherEnabled = $state<Record<string, boolean>>({});
  let otherText = $state<Record<string, string>>({});
  let busy = $state(false);
  let error = $state("");

  function isSelected(qId: string, label: string): boolean {
    return (selectedMap[qId] ?? []).includes(label);
  }

  function toggleOption(q: UserQuestionItem, label: string) {
    const cur = selectedMap[q.id] ?? [];
    if (q.multiSelect) {
      selectedMap = {
        ...selectedMap,
        [q.id]: cur.includes(label) ? cur.filter((x) => x !== label) : [...cur, label],
      };
    } else {
      selectedMap = { ...selectedMap, [q.id]: [label] };
      if (otherEnabled[q.id]) {
        otherEnabled = { ...otherEnabled, [q.id]: false };
      }
    }
  }

  function toggleOther(q: UserQuestionItem) {
    const next = !otherEnabled[q.id];
    otherEnabled = { ...otherEnabled, [q.id]: next };
    if (next && !q.multiSelect) {
      selectedMap = { ...selectedMap, [q.id]: [] };
    }
  }

  const allAnswered = $derived.by(() =>
    request.questions.every((q) => {
      const picks = selectedMap[q.id] ?? [];
      const custom = otherEnabled[q.id] ? (otherText[q.id] ?? "").trim() : "";
      return picks.length > 0 || custom.length > 0;
    }),
  );

  async function submit() {
    if (busy || !allAnswered) return;
    busy = true;
    error = "";
    const answers: UserQuestionAnswer[] = request.questions.map((q) => {
      const picks = selectedMap[q.id] ?? [];
      const custom = otherEnabled[q.id] ? (otherText[q.id] ?? "").trim() : "";
      return {
        id: q.id,
        question: q.question,
        selected: picks,
        ...(custom ? { otherText: custom } : {}),
      };
    });
    try {
      await agentAnswerQuestion(request.requestId, answers);
    } catch (cause) {
      error = errText(cause);
    } finally {
      busy = false;
    }
  }

  async function skip() {
    if (busy) return;
    busy = true;
    error = "";
    try {
      await agentAnswerQuestion(request.requestId, null);
    } catch (cause) {
      error = errText(cause);
    } finally {
      busy = false;
    }
  }
</script>

<div
  class="rounded-2xl border border-primary/40 bg-composer px-4 py-3.5 text-[13px] shadow-sm"
  data-testid="agent-user-question"
  data-request-id={request.requestId}
>
  <div class="flex items-center gap-2 font-medium text-foreground">
    <MessageSquareMore class="size-4 shrink-0 text-primary" />
    <span>{request.title || m.chat_user_question_default_title({ name: $companionName })}</span>
  </div>

  <div class="mt-3 space-y-4">
    {#each request.questions as q, index (q.id)}
      <div class="space-y-2" data-testid={`user-question-item-${q.id}`}>
        <div class="flex flex-wrap items-center gap-1.5">
          {#if q.header}
            <span class="rounded-md bg-primary/12 px-1.5 py-0.5 text-[11px] font-medium text-primary">{q.header}</span>
          {/if}
          <p class="m-0 text-[13px] font-medium text-foreground">
            {#if request.questions.length > 1}{index + 1}. {/if}{q.question}
          </p>
          {#if q.multiSelect}
            <span class="text-[11px] text-muted-foreground">{m.chat_user_question_multi_hint()}</span>
          {/if}
        </div>

        <div class="grid gap-1.5 sm:grid-cols-2">
          {#each q.options as opt (opt.label)}
            {@const active = isSelected(q.id, opt.label)}
            <button
              type="button"
              disabled={busy}
              onclick={() => toggleOption(q, opt.label)}
              data-testid="user-question-option"
              data-selected={active ? "yes" : "no"}
              class="flex items-start gap-2 rounded-xl border px-3 py-2 text-left transition-colors disabled:opacity-50 {active
                ? 'border-primary bg-primary/12 text-foreground'
                : 'border-hairline bg-background/50 text-foreground/85 hover:border-primary/45 hover:bg-background/80'}"
            >
              <span
                class="mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-full border text-[10px] {active
                  ? 'border-primary bg-primary text-primary-foreground'
                  : 'border-muted-foreground/40'}"
              >
                {#if active}<Check class="size-2.5" />{/if}
              </span>
              <span class="min-w-0 flex-1">
                <span class="block font-medium leading-snug">{opt.label}</span>
                {#if opt.description}
                  <span class="mt-0.5 block text-[11px] leading-snug text-muted-foreground">{opt.description}</span>
                {/if}
              </span>
            </button>
          {/each}

          {#if q.allowOther}
            {@const otherActive = !!otherEnabled[q.id]}
            <button
              type="button"
              disabled={busy}
              onclick={() => toggleOther(q)}
              data-testid="user-question-other-toggle"
              class="flex items-center gap-2 rounded-xl border px-3 py-2 text-left transition-colors disabled:opacity-50 {otherActive
                ? 'border-primary bg-primary/12 text-foreground'
                : 'border-hairline border-dashed bg-background/30 text-muted-foreground hover:border-primary/45 hover:text-foreground'}"
            >
              <span
                class="flex size-4 shrink-0 items-center justify-center rounded-full border text-[10px] {otherActive
                  ? 'border-primary bg-primary text-primary-foreground'
                  : 'border-muted-foreground/40'}"
              >
                {#if otherActive}<Check class="size-2.5" />{/if}
              </span>
              <span class="font-medium">{m.chat_user_question_other_label()}</span>
            </button>
          {/if}
        </div>

        {#if q.allowOther && otherEnabled[q.id]}
          <input
            type="text"
            maxlength="200"
            placeholder={m.chat_user_question_other_placeholder()}
            value={otherText[q.id] ?? ""}
            oninput={(e) => {
              otherText = { ...otherText, [q.id]: (e.currentTarget as HTMLInputElement).value };
            }}
            class="h-8 w-full rounded-lg border border-input bg-background/70 px-2.5 text-xs outline-none focus-visible:border-ring"
            data-testid="user-question-other-input"
          />
        {/if}
      </div>
    {/each}
  </div>

  <div class="mt-3.5 flex flex-wrap items-center justify-end gap-2 border-t border-hairline/70 pt-2.5">
    <Button size="sm" variant="ghost" type="button" disabled={busy} onclick={() => void skip()} data-testid="user-question-skip">
      {m.chat_user_question_skip()}
    </Button>
    <Button size="sm" type="button" disabled={busy || !allAnswered} onclick={() => void submit()} data-testid="user-question-submit">
      {busy ? m.chat_user_question_submitting() : m.chat_user_question_submit()}
    </Button>
  </div>

  {#if error}<p role="alert" class="mt-1.5 mb-0 text-xs text-destructive">{error}</p>{/if}
</div>
