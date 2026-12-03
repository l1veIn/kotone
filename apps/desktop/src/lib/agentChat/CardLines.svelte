<script lang="ts">
  // 一行一行累积的卡片（Kotone 自己画的，不是插件的页面）：她的后台的事用地基的输出 `card {key, summary, append: {text, detail?}}`
  // 放的卡片（后端 companion/agent/cards.rs 的 ROWS_PAGE `ui://kotone/companion/lines`；第 4 步 6b 审查：例如当同传时一句一行的
  // “这局的同传”）。同一个 key 原地更新，每次多一行；数据 `{ total, lines: [{ text, detail?, atMs }] }`（只留最近几行，`total` 是一共
  // 几行，新的在后面）。每行：正文，`detail` 一行小字在下面，右边是时间；上面写一共几条（只显示了最近几条时写明）。
  // 聊天里的卡片和点开以后右侧栏里是同一个组件；悬浮窗的小窗里只放最近 FLOATING_ROWS 行（一行字已经在气泡里了）。
  // 行里的字是别人的话（例如队友说的原话）或她写的：只当文字显示（Svelte 会转义），不当 HTML、不解析 Markdown。
  import { getContext } from "svelte";
  import { m } from "$lib/paraglide/messages.js";
  import { FLOATING_PLUGIN_APP, type PluginViewProps } from "../pluginUi";

  interface Row { text: string; detail: string; atMs: number }

  let { data }: PluginViewProps = $props();
  const inFloating = getContext<boolean | undefined>(FLOATING_PLUGIN_APP);
  /** 悬浮窗的小窗里最多放几行（新的）。 */
  const FLOATING_ROWS = 3;

  /** 认得出来的数据（不是这个样子的当没有）。 */
  const card = $derived.by(() => {
    const raw = data && typeof data === "object" ? (data as { total?: unknown; lines?: unknown }) : null;
    if (!raw || !Array.isArray(raw.lines)) return null;
    const rows: Row[] = raw.lines
      .filter((line): line is Record<string, unknown> => !!line && typeof line === "object" && typeof (line as { text?: unknown }).text === "string")
      .map((line) => ({
        text: String(line.text),
        detail: typeof line.detail === "string" ? line.detail : "",
        atMs: typeof line.atMs === "number" ? line.atMs : 0,
      }));
    const total = typeof raw.total === "number" && Number.isFinite(raw.total) ? Math.max(raw.total, rows.length) : rows.length;
    return { total, rows };
  });
  const shown = $derived(card ? (inFloating ? card.rows.slice(-FLOATING_ROWS) : card.rows) : []);
  const clock = (atMs: number) => (atMs ? new Date(atMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }) : "");
</script>

<div class="min-w-0" data-testid="card-lines">
  {#if card && card.rows.length}
    <p class="m-0 truncate text-xs text-muted-foreground" data-testid="card-lines-count" data-total={card.total}>
      {card.total > shown.length
        ? m.chat_card_lines_count_more({ count: card.total, shown: shown.length })
        : m.chat_card_lines_count({ count: card.total })}
    </p>
    <ul class="m-0 mt-1 list-none space-y-1 p-0">
      {#each shown as row, i (i)}
        <li class="min-w-0" data-testid="card-line">
          <div class="flex items-baseline gap-2">
            <span class="min-w-0 flex-1 break-words text-[13px] text-foreground" data-testid="card-line-text">{row.text}</span>
            {#if row.atMs}
              <span class="shrink-0 text-[11px] tabular-nums text-muted-foreground" data-testid="card-line-time">{clock(row.atMs)}</span>
            {/if}
          </div>
          {#if row.detail}
            <p class="m-0 break-words text-[11px] text-muted-foreground" data-testid="card-line-detail">{row.detail}</p>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="m-0 text-xs text-muted-foreground" data-testid="card-lines-empty">{m.chat_card_lines_empty()}</p>
  {/if}
</div>
