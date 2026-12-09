<!-- Svelte presentation adapted from Codeg chat tool-call components at 3ebdfed1d7c0b71d71880a3d2e0f8e09545feae1, -->
<!-- via RambleDesk apps/desktop/src/lib/agents/chat/ToolCallCard.svelte. -->
<!-- Copyright Codeg authors and contributors. SPDX-License-Identifier: Apache-2.0 -->
<!-- Kotone: one-line flow row with an expandable body and an approval card, laid out after -->
<!-- DeepSeek Harness (GenericCommandCard / ApprovalPanel, MIT); Chinese tool labels; the permission -->
<!-- buttons (允许 / 本段对话都允许 / 拒绝) for kotone://agent-ask are Kotone's own. -->
<script lang="ts">
  import { Check, ChevronRight, Circle, CircleAlert, LoaderCircle, ShieldAlert, Wrench, Zap } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { m } from "$lib/paraglide/messages.js";
  import { agentSetPermissions, toolCallLabel, type AgentAsk, type Answer } from "../agent";
  import { errText, settingsStore, toast } from "../stores/ui";
  import type { ToolView } from "./timeline";
  import { formatToolJson, toolPresentation } from "./toolPresentation";
  import { changedLocations, openLocation } from "../stores/navigation";
  import { openExternal } from "$lib/ipc";
  import PluginCard from "./PluginCard.svelte";
  import { pluginToolLabel, pluginTypesIntoGames } from "../pluginUi";
  import { pluginsStore } from "../plugins";
  import ThirdPartyAskActions from "./ThirdPartyAskActions.svelte";

  let { tool, runActive = false, ask, onAnswer, onOpenCard }: {
    tool: ToolView;
    runActive?: boolean;
    ask?: AgentAsk;
    onAnswer?: (askId: string, answer: Answer) => Promise<void>;
    /** 结果卡片上面那一行：给了就交给它（悬浮窗的聊天小窗：打开 Kotone），不在右侧栏打开。 */
    onOpenCard?: (uri: string) => void;
  } = $props();

  let open = $state(false);
  let answering = $state<Answer | "allow-all" | null>(null);
  let answerError = $state("");
  const isAllowAll = $derived(($settingsStore?.agent?.permissions?.mode ?? "default") === "allow-all");
  const presentation = $derived(toolPresentation(tool.status, runActive));
  const title = $derived(pluginToolLabel(tool.call.name) ?? toolCallLabel(tool.call.name, tool.call.arguments));
  const saved = $derived(tool.call.name.startsWith("saved."));
  /** 发到游戏聊天（game_chat.send，插件替玩家发的工具也走这个入口）：折叠时那一行就写发的字
   * （2026-11-27 玩家：“要，直接显示发的字”）。game_chat.send 取参数的 text；插件替玩家发的工具（`bridge.typesIntoGames`，
   * 例如一键喊话）的字是插件现生成的，取结果 `lines` 的第一行（只看不发的 preview 不算；结果里没有 `lines` 的不写）。多行取第一行，
   * 太长截断。第 4 步 9e-1 以前这里认英雄联盟一键喊话的工具名。 */
  const sentText = $derived.by(() => {
    const firstLine = (text: unknown) => (typeof text === "string" ? text.split(/\r?\n/).map((line) => line.trim()).find(Boolean) ?? "" : "");
    let text = "";
    try {
      if (tool.call.name === "game_chat.send") text = firstLine((JSON.parse(tool.call.arguments || "{}") as { text?: unknown }).text);
      else if (tool.status === "completed" && pluginTypesIntoGames(tool.call.name, $pluginsStore)) {
        const result = JSON.parse(tool.content ?? "") as { preview?: boolean; lines?: unknown[] };
        if (!result.preview && Array.isArray(result.lines)) text = firstLine(result.lines[0]);
      }
    } catch { /* 参数、结果可能是截断的 JSON：照旧只写工具名 */ }
    const chars = [...text];
    return chars.length > 40 ? `${chars.slice(0, 40).join("")}…` : text;
  });
  /** 结果卡片的一句摘要（悬浮窗里走插件桥的插件的卡片只显示它，ADR 066）：给她的那句文字的第一行；是 JSON 的不算。 */
  const resultLine = $derived.by(() => {
    const text = (tool.content ?? "").trim();
    if (!text || text.startsWith("{") || text.startsWith("[")) return "";
    const first = text.split(/\r?\n/).map((line) => line.trim()).find(Boolean) ?? "";
    const chars = [...first];
    return chars.length > 40 ? `${chars.slice(0, 40).join("")}…` : first;
  });
  const input = $derived(open ? formatToolJson(tool.call.arguments) : "");
  const output = $derived(open ? formatToolJson(tool.content) : "");
  /** 改了设置的工具：“改了 xxx → 去看看”，点了跳到设置里的位置。 */
  const changed = $derived(tool.status === "completed" ? changedLocations(tool.call.name, tool.content, tool.call.arguments) : []);
  /** 联网搜索、读网页（ADR 026）：在卡片下面列出来源，点开用浏览器看。 */
  const sources = $derived.by(() => {
    if (tool.status !== "completed" || (tool.call.name !== "web.search" && tool.call.name !== "web.fetch")) return [];
    try {
      const value = JSON.parse(tool.content ?? "") as { results?: { title?: string; url?: string; site?: string; date?: string }[]; url?: string; title?: string };
      const list = value.results ?? (value.url ? [{ title: value.title, url: value.url }] : []);
      return list.filter((r) => typeof r.url === "string" && /^https?:\/\//.test(r.url)).slice(0, 6)
        .map((r) => ({ url: r.url!, label: r.title?.trim() || r.url!, meta: [r.site, r.date?.slice(5)].filter(Boolean).join(" · ") }));
    } catch { return []; }
  });

  async function answer(value: Answer) {
    if (!ask || !onAnswer || answering) return;
    answering = value;
    answerError = "";
    try { await onAnswer(ask.askId, value); }
    catch (error) { answerError = error instanceof Error ? error.message : String(error); }
    finally { answering = null; }
  }

  async function switchAllowAllAndContinue() {
    if (!ask || !onAnswer || answering) return;
    answering = "allow-all";
    answerError = "";
    try {
      const current = $settingsStore?.agent?.permissions ?? { mode: "default" as const, rules: {} };
      const saved = await agentSetPermissions({ ...current, mode: "allow-all" });
      settingsStore.update((s) => s && { ...s, agent: { hiddenAutomations: [], ...s.agent, permissions: saved } });
      toast(true, m.chat_permission_mode({ mode: m.chat_permission_allow_all_name() }));
      await onAnswer(ask.askId, "allow-once");
    } catch (error) {
      answerError = errText(error);
    } finally {
      answering = null;
    }
  }
</script>

<div class="min-w-0" data-testid="agent-tool-card" data-tool-id={tool.call.id} data-tool-name={tool.call.name}
  data-tool-status={presentation.incomplete ? "incomplete" : tool.status}>
  <details bind:open class="group/tool min-w-0">
    <summary class="flex h-7 w-fit max-w-full cursor-pointer list-none items-center gap-2 rounded-md pr-1.5 text-[13px] text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
      {#if saved}<Zap class="size-3.5 shrink-0" />{:else}<Wrench class="size-3.5 shrink-0" />{/if}
      <span class="min-w-0 truncate text-foreground/85" title={tool.call.name} data-testid="agent-tool-title">{sentText ? m.chat_tool_sent_text({ tool: title, text: sentText }) : title}</span>
      <span class="size-0.5 shrink-0 rounded-full bg-muted-foreground/60" aria-hidden="true"></span>
      <span class="flex shrink-0 items-center gap-1 text-xs whitespace-nowrap {presentation.failed ? 'text-destructive' : tool.status === 'completed' ? 'text-success' : presentation.spinning ? 'text-primary' : ''}" data-testid="agent-tool-status">
        {#if presentation.spinning}<LoaderCircle class="size-3 animate-spin" />
        {:else if tool.status === "completed"}<Check class="size-3" />
        {:else if presentation.failed || presentation.incomplete}<CircleAlert class="size-3" />
        {:else}<Circle class="size-3" />{/if}
        {presentation.label}
      </span>
      <ChevronRight aria-hidden="true" class="size-3.5 shrink-0 opacity-0 transition-[opacity,transform] group-hover/tool:opacity-100 group-open/tool:rotate-90 group-open/tool:opacity-100" />
    </summary>
    {#if open}
      <div class="mt-1 mb-2 ml-1 max-h-72 min-w-0 space-y-3 overflow-auto rounded-xl border border-hairline bg-muted/40 px-4 py-3 text-xs">
        <p class="m-0 font-mono text-[11px] break-all text-muted-foreground">{tool.call.name}</p>
        {#if presentation.incomplete}<p class="m-0 text-muted-foreground">{m.chat_tool_card_incomplete()}</p>{/if}
        {#if input && input !== "{}"}
          <section aria-label={m.chat_tool_card_arguments()}><h4 class="mt-0 mb-1 text-[11px] font-medium text-muted-foreground">{m.chat_tool_card_arguments()}</h4><pre class="m-0 font-mono text-xs leading-5 break-words whitespace-pre-wrap text-foreground/90">{input}</pre></section>
        {/if}
        {#if output}
          <section aria-label={m.chat_tool_card_result()}>
            <h4 class="mt-0 mb-1 text-[11px] font-medium text-muted-foreground">{m.chat_tool_card_result()}{#if tool.untrusted}<span class="ml-1 font-normal">{m.chat_tool_card_untrusted({ source: tool.call.name.startsWith("web.") ? m.chat_tool_card_source_web() : m.chat_tool_card_source_screen() })}</span>{/if}</h4>
            <pre class="m-0 font-mono text-xs leading-5 break-words whitespace-pre-wrap {presentation.failed ? 'text-destructive' : 'text-foreground/90'}">{output}</pre>
          </section>
        {/if}
      </div>
    {/if}
  </details>
  {#if tool.display?.ui?.uri && tool.status === "completed"}
    <!-- 插件工具的页面（ADR 038）：她那一刻看到的样子，点开在右侧栏 -->
    <PluginCard display={tool.display} onOpen={onOpenCard} summary={resultLine} plugin={tool.call.name.split(".")[0] || null} />
  {/if}
  {#if sources.length}
    <ol class="m-0 mb-1 ml-5 flex list-none flex-col gap-0.5 p-0 text-xs" data-testid="agent-tool-sources" aria-label={m.chat_tool_card_sources()}>
      {#each sources as s, i (s.url + i)}
        <li class="flex min-w-0 items-baseline gap-1.5">
          <span class="shrink-0 text-muted-foreground/70 tabular-nums">{i + 1}.</span>
          <button type="button" class="min-w-0 truncate text-left text-primary/90 hover:underline" title={s.url}
            data-testid="agent-tool-source" onclick={() => void openExternal(s.url).catch(() => {})}>{s.label}</button>
          {#if s.meta}<span class="shrink-0 text-muted-foreground">{s.meta}</span>{/if}
        </li>
      {/each}
    </ol>
  {/if}
  {#if changed.length}
    <div class="mb-1 ml-5 flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground" data-testid="agent-tool-changed">
      <span>{m.chat_tool_card_changed()}</span>
      {#each changed as item (item.label + item.page)}
        <button type="button" class="rounded-md bg-primary/10 px-1.5 py-0.5 text-primary hover:bg-primary/20" title={m.chat_tool_card_changed_link_title({ page: item.page })}
          data-testid="agent-tool-changed-link" data-page={item.page} onclick={() => openLocation(item.page)}>{item.label} →</button>
      {/each}
    </div>
  {/if}

  {#if ask}
    <div class="my-2 overflow-hidden rounded-2xl border border-warning/45 bg-composer shadow-lg" data-testid="agent-ask" data-ask-id={ask.askId}>
      <div class="flex items-center gap-2 bg-warning/10 px-4 py-2 text-xs font-medium text-warning">
        <ShieldAlert class="size-3.5" />{m.chat_tool_card_ask_title()}
      </div>
      <div class="px-4 pt-3 pb-3.5">
        <p class="m-0 text-[15px] leading-6 font-medium text-foreground">{m.chat_ask_confirm({ question: ask.request.title || title })}</p>
        {#if ask.request.reason}<p class="m-0 mt-0.5 text-[13px] leading-5 text-muted-foreground">{ask.request.reason}</p>{/if}
        <div class="mt-3 flex flex-wrap gap-2">
          <Button size="sm" data-testid="agent-ask-allow-once" disabled={!!answering} onclick={() => void answer("allow-once")}>{m.chat_ask_allow_once()}</Button>
          <Button size="sm" variant="outline" data-testid="agent-ask-allow-conversation" disabled={!!answering} onclick={() => void answer("allow-for-conversation")}>{m.chat_ask_allow_conversation()}</Button>
          {#if !isAllowAll}
            <Button size="sm" variant="outline" data-testid="agent-ask-switch-allow-all" disabled={!!answering} onclick={() => void switchAllowAllAndContinue()}>{m.chat_ask_switch_allow_all()}</Button>
          {/if}
          <!-- 第三方插件的工具（MCP 方案第 2 期）：多一个“总是允许这个工具”或“信任这个插件” -->
          <ThirdPartyAskActions tool={tool.call.name} disabled={!!answering} onAnswer={answer} />
          <Button size="sm" variant="ghost" class="text-destructive hover:bg-destructive/10 hover:text-destructive" data-testid="agent-ask-deny" disabled={!!answering} onclick={() => void answer("deny")}>{m.chat_ask_deny()}</Button>
        </div>
        {#if answerError}<p role="alert" class="mt-2 mb-0 text-xs text-destructive">{answerError}</p>{/if}
      </div>
    </div>
  {/if}
</div>
