<!-- Reverse-scroll and follow-latest behaviour adapted from Codeg virtualized-message-thread at -->
<!-- 3ebdfed1d7c0b71d71880a3d2e0f8e09545feae1, via RambleDesk apps/desktop/src/lib/agents/chat/SessionTranscript.svelte. -->
<!-- Copyright Codeg authors and contributors. SPDX-License-Identifier: Apache-2.0 -->
<!-- Kotone: runes; the whole conversation is local, so the window only reveals more turns (20 at a time). -->
<script lang="ts">
  import { tick, type Snippet } from "svelte";
  import { ChevronDown, ChevronRight } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { m } from "$lib/paraglide/messages.js";
  import type { AgentAsk, Answer } from "../agent";
  import type { ChatStreamFold } from "../ipc";
  import { patchSettings, settingsStore } from "../stores/ui";
  import { tryAgentChat } from "./context";
  import ChatTurn from "./ChatTurn.svelte";
  import { captureScrollAnchor, crossedHistoryThreshold, restoreScrollAnchor } from "./scrollAnchor";
  import { countLightStreamTurns, foldTurns, formatFoldBreakdown, type FoldCategoryCount } from "./streamFold";
  import type { Turn } from "./timeline";

  const PAGE = 20;
  let { conversationKey, turns, askFor, onAnswer, empty }: {
    /** 换了对话就复位窗口与滚动。 */
    conversationKey: string;
    turns: Turn[];
    askFor: (callId: string) => AgentAsk | undefined;
    onAnswer: (askId: string, answer: Answer) => Promise<void>;
    empty?: Snippet;
  } = $props();

  let viewport = $state<HTMLDivElement>();
  let limit = $state(PAGE);
  let stickToBottom = true;
  let previousTop: number | null = null;
  let activeKey = "";
  let expandedGroups = $state<Record<string, boolean>>({});
  const chat = tryAgentChat();

  const foldMode = $derived<ChatStreamFold>($settingsStore?.output?.chatStreamFold ?? "live");
  const items = $derived(foldTurns(turns, foldMode));
  const hiddenLightCount = $derived(foldMode === "hide" ? countLightStreamTurns(turns) : 0);
  const hidden = $derived(Math.max(0, items.length - limit));
  const visible = $derived(items.slice(hidden));

  $effect.pre(() => {
    if (conversationKey !== activeKey) {
      activeKey = conversationKey;
      limit = PAGE;
      stickToBottom = true;
      previousTop = null;
      expandedGroups = {};
    }
  });

  // 悬浮窗点某条一行字定位过来时：如果该条落在折叠组里，自动展开它让 PushItem 能滚入并高亮。
  let seenFocus = 0;
  $effect(() => {
    const focus = chat?.focusCard;
    if (!focus || focus.n === seenFocus) return;
    seenFocus = focus.n;
    for (const item of items) {
      if (item.kind === "folded" && item.turns.some((t) => t.push?.key === focus.id)) {
        if (!expandedGroups[item.id]) expandedGroups = { ...expandedGroups, [item.id]: true };
        break;
      }
    }
  });

  function toggleGroup(id: string) {
    expandedGroups = { ...expandedGroups, [id]: !expandedGroups[id] };
  }

  function foldedLabel(count: number, counts: readonly FoldCategoryCount[]): string {
    const breakdown = formatFoldBreakdown(
      counts,
      (label, c) => m.chat_stream_folded_category({ label, count: c }),
      (c) => m.chat_stream_folded_other({ count: c }),
    );
    return breakdown
      ? m.chat_stream_folded_summary({ count, breakdown })
      : m.chat_stream_folded_summary_plain({ count });
  }

  // 新内容到来时：如果用户停在底部附近，就跟到最新。
  $effect(() => {
    void turns;
    void foldMode;
    void followLatest();
  });

  async function followLatest() {
    await tick();
    if (stickToBottom && viewport) {
      viewport.scrollTop = viewport.scrollHeight;
      previousTop = viewport.scrollTop;
    }
  }

  function onScroll() {
    if (!viewport) return;
    const top = viewport.scrollTop;
    const load = crossedHistoryThreshold(previousTop, top);
    previousTop = top;
    stickToBottom = viewport.scrollHeight - top - viewport.clientHeight < 80;
    if (load && hidden) void revealOlder();
  }

  async function revealOlder() {
    if (!viewport || !hidden) return;
    const element = viewport;
    const anchor = captureScrollAnchor(element);
    stickToBottom = false;
    limit += PAGE;
    await tick();
    if (anchor) restoreScrollAnchor(element, anchor);
    previousTop = element.scrollTop;
  }

  function observeSize(element: HTMLElement) {
    const observer = new ResizeObserver(() => void followLatest());
    observer.observe(element);
    return { destroy() { observer.disconnect(); } };
  }
</script>

<div bind:this={viewport} onscroll={onScroll} class="min-h-0 flex-1 overflow-y-auto overscroll-contain py-6 [scrollbar-gutter:stable]" data-testid="agent-transcript" aria-label={m.chat_transcript_label()}>
  {#if turns.length === 0}
    {@render empty?.()}
  {:else}
    <div class="mx-auto w-full max-w-[808px] space-y-8 px-6" use:observeSize>
      {#if hidden}
        <div class="flex justify-center">
          <Button variant="ghost" size="sm" data-testid="agent-load-earlier" onclick={() => void revealOlder()}>{m.chat_transcript_load_earlier({ count: hidden })}</Button>
        </div>
      {/if}
      {#if visible.length === 0 && hiddenLightCount > 0}
        <div class="flex flex-wrap items-center justify-center gap-2 py-8 text-xs text-muted-foreground" data-testid="chat-stream-hidden-notice">
          <span>{m.chat_stream_folded_hidden_notice({ count: hiddenLightCount })}</span>
          <Button variant="outline" size="sm" class="h-7 text-xs" data-testid="chat-stream-show-again"
            onclick={() => void patchSettings({ output: { chatStreamFold: "live" } }, m.system_chat_stream_fold_saved())}>{m.chat_stream_folded_show_again()}</Button>
        </div>
      {:else}
        {#each visible as item (item.kind === "turn" ? item.turn.id : item.id)}
          {#if item.kind === "turn"}
            <ChatTurn turn={item.turn} {askFor} {onAnswer} />
          {:else}
            {@const expanded = !!expandedGroups[item.id]}
            <div class="min-w-0" data-testid="folded-stream-group" data-fold-id={item.id} data-expanded={expanded} data-count={item.turns.length}>
              <button
                type="button"
                data-testid="folded-stream-toggle"
                aria-expanded={expanded}
                class="flex max-w-full items-center gap-1.5 rounded-full border border-hairline bg-muted/50 px-3 py-1 text-xs text-muted-foreground transition-colors hover:border-primary/40 hover:bg-muted/80 hover:text-foreground"
                onclick={() => toggleGroup(item.id)}
              >
                {#if expanded}
                  <ChevronDown class="size-3.5 shrink-0" aria-hidden="true" />
                  <span class="truncate">{m.chat_stream_folded_collapse({ count: item.turns.length })}</span>
                {:else}
                  <ChevronRight class="size-3.5 shrink-0" aria-hidden="true" />
                  <span class="truncate">{foldedLabel(item.turns.length, item.counts)}</span>
                {/if}
              </button>
              {#if expanded}
                <div class="mt-3 space-y-4 border-l-2 border-hairline pl-4" data-testid="folded-stream-items">
                  {#each item.turns as child (child.id)}
                    <ChatTurn turn={child} {askFor} {onAnswer} />
                  {/each}
                </div>
              {/if}
            </div>
          {/if}
        {/each}
      {/if}
    </div>
  {/if}
</div>
