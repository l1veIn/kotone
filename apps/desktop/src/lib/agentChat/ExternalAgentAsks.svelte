<script lang="ts">
  // 外部 Agent 要做有影响的事时问玩家（ADR 059 第 2 期）：她那张确认卡片（kotone://agent-ask，带 external），写明哪个外部 Agent、
  // 要做什么、参数；“允许 / 这次连接都允许 / 拒绝”。不挂在哪段对话上，也不只在聊天页：放在窗口右下角，哪一页都看得到。
  // 中间那个按钮回的是“本段对话都允许”那个回答，后端照它认成这条连接（companion::agent::ask_for_external_agent）。
  // 问玩家（ADR 061 的输出 ask_player，自动化程序里的 ask_player()）也放在这里、同一个样子（kotone://ask-player）：写明谁问的、
  // 问什么，按钮是它给的选项（缺省“可以 / 不要”）；点了经 ask_player_answer 回去，问完（答了、超时、停下）后端发 resolved 收起。
  import { onDestroy, onMount } from "svelte";
  import { m } from "$lib/paraglide/messages.js";
  import { Button } from "$lib/components/ui/button";
  import {
    agentAnswer, answerPlayerQuestion, pendingPlayerQuestions, subscribeAsks, subscribePlayerQuestions, toolLabel,
    type AgentAsk, type Answer, type PlayerQuestion,
  } from "../agent";

  let asks = $state<AgentAsk[]>([]);
  let questions = $state<PlayerQuestion[]>([]);
  let unlisten: (() => void)[] = [];
  let disposed = false;

  onMount(async () => {
    const offs = [
      await subscribeAsks(
        (ask) => { if (ask.external && !asks.some((a) => a.askId === ask.askId)) asks = [...asks, ask]; },
        (askId) => { asks = asks.filter((a) => a.askId !== askId); },
      ),
      await subscribePlayerQuestions(
        (q) => { if (!questions.some((x) => x.askId === q.askId)) questions = [...questions, q]; },
        (askId) => { questions = questions.filter((q) => q.askId !== askId); },
      ),
    ];
    if (disposed) { offs.forEach((off) => off()); return; }
    unlisten = offs;
    // 窗口晚打开（问的时候主窗口还没开）也看得到还在等的
    const waiting = await pendingPlayerQuestions();
    if (!disposed) questions = [...questions, ...waiting.filter((q) => !questions.some((x) => x.askId === q.askId))];
  });
  onDestroy(() => { disposed = true; unlisten.forEach((off) => off()); });

  async function choose(question: PlayerQuestion, choice: string) {
    const delivered = await answerPlayerQuestion(question.askId, choice).catch(() => false);
    // 送达后后端会发 ask-player-resolved；没送达（已超时）就直接收起
    if (!delivered) questions = questions.filter((q) => q.askId !== question.askId);
  }

  /** 参数的一行摘要（太长的截掉，全文在下面展开看）。 */
  function shortArgs(args: unknown): string {
    let text = "";
    try { text = JSON.stringify(args ?? {}); } catch { text = String(args); }
    return text.length > 120 ? `${text.slice(0, 120)}…` : text;
  }
  /** 全部参数（缩进好的 JSON；程序源码单独显示，这里不重复）。 */
  function fullArgs(args: unknown): string {
    const rest = programSource(args) === null ? args : { ...(args as Record<string, unknown>), source: "…" };
    try { return JSON.stringify(rest ?? {}, null, 2); } catch { return String(rest); }
  }
  /** 参数里的程序源码（`automation.run` / `automation.save` 的 `source`）：按代码块显示。 */
  function programSource(args: unknown): string | null {
    const source = (args as { source?: unknown } | null)?.source;
    return typeof source === "string" ? source : null;
  }

  async function answer(ask: AgentAsk, choice: Answer) {
    const delivered = await agentAnswer(ask.askId, choice).catch(() => false);
    // 送达后后端会发 agent-ask-resolved；没送达（已超时）就直接收起
    if (!delivered) asks = asks.filter((a) => a.askId !== ask.askId);
  }
</script>

{#if asks.length || questions.length}
  <div class="pointer-events-none fixed right-4 bottom-4 z-50 flex w-[min(28rem,calc(100vw-2rem))] flex-col gap-2" data-testid="external-agent-asks">
    {#each questions as question (question.askId)}
      <div class="pointer-events-auto rounded-2xl border border-info/45 bg-composer px-4 py-3 text-[13px] shadow-lg" role="alertdialog"
        data-testid="ask-player" data-ask-id={question.askId}>
        <p class="m-0 text-[12px] text-muted-foreground" data-testid="ask-player-source">{m.chat_ask_player_from({ source: question.source })}</p>
        <p class="m-0 mt-1 font-medium" data-testid="ask-player-text">{question.text}</p>
        <div class="mt-2 flex flex-wrap gap-2">
          {#each question.choices as choice, i (choice)}
            <Button size="sm" variant={i === 0 ? "default" : "outline"} data-testid="ask-player-choice" onclick={() => void choose(question, choice)}>{choice}</Button>
          {/each}
        </div>
      </div>
    {/each}
    {#each asks as ask (ask.askId)}
      <div class="pointer-events-auto rounded-2xl border border-warning/45 bg-composer px-4 py-3 text-[13px] shadow-lg" role="alertdialog"
        data-testid="agent-ask" data-ask-id={ask.askId} data-external="true">
        <p class="m-0">{m.chat_ask_external_prefix({ agent: ask.external?.agent ?? "" })}<strong class="font-medium" data-testid="agent-ask-external-tool">{toolLabel(ask.request.tool)}</strong>{#if toolLabel(ask.request.tool) !== ask.request.tool}<span class="text-muted-foreground">（{ask.request.tool}）</span>{/if}{#if ask.request.reason}<span class="text-muted-foreground"> · {ask.request.reason}</span>{/if}</p>
        <p class="m-0 mt-1 break-all font-mono text-[12px] text-muted-foreground" data-testid="agent-ask-external-args">{m.chat_ask_external_args({ args: shortArgs(ask.request.arguments) })}</p>
        <details class="mt-1" data-testid="agent-ask-external-details">
          <summary class="cursor-pointer text-[12px] text-muted-foreground" data-testid="agent-ask-external-expand">{m.chat_ask_external_show_args()}</summary>
          {#if programSource(ask.request.arguments) !== null}
            <p class="m-0 mt-1 text-[11px] text-muted-foreground">{m.chat_ask_external_source()}</p>
            <pre class="m-0 max-h-48 overflow-auto rounded-md bg-muted/60 p-2 font-mono text-[12px] leading-5 whitespace-pre" data-testid="agent-ask-external-source"><code>{programSource(ask.request.arguments)}</code></pre>
          {/if}
          <pre class="m-0 mt-1 max-h-48 overflow-auto rounded-md bg-muted/60 p-2 font-mono text-[12px] leading-5 break-all whitespace-pre-wrap" data-testid="agent-ask-external-full">{fullArgs(ask.request.arguments)}</pre>
        </details>
        <div class="mt-2 flex flex-wrap gap-2">
          <Button size="sm" data-testid="agent-ask-allow-once" onclick={() => void answer(ask, "allow-once")}>{m.chat_ask_allow_once()}</Button>
          <Button size="sm" variant="outline" data-testid="agent-ask-allow-conversation" onclick={() => void answer(ask, "allow-for-conversation")}>{m.chat_ask_allow_connection()}</Button>
          <Button size="sm" variant="ghost" class="text-destructive hover:bg-destructive/10" data-testid="agent-ask-deny" onclick={() => void answer(ask, "deny")}>{m.chat_ask_deny()}</Button>
        </div>
      </div>
    {/each}
  </div>
{/if}
