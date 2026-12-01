<script lang="ts">
  // 第三方插件设置里的“事件”一块（ADR 065 第 5 期：观察项挪进插件桥）：
  // - 0.1 清单的插件（插件标准 0.1）：事件和观察项不加载，写“这个插件要升级到新标准”，列出升级以后才收得到的事件；工具照常能用。
  // - 0.2 清单的插件（和 Kotone 带的适配清单，例如绝区零一条龙）：它登记的事件一行一个——事件说明、自动化里的名字、怎么发
  //   （Kotone 照它清单里的观察项定时调只读工具：调哪个、多久、怎么算发生了；没有观察项的是插件自己发）、现在在不在查。
  //   观察项由插件作者写在清单里，Kotone 替插件跑，不用在这里一个个打开。
  // - 这些事只交给「自动化」的“当……的时候”：她看不到，也不推送（风险说明照旧在“风险和许可”弹窗里，这里不摆）。
  // 观察项的样子会变（插件起来 / 停了）：这一块开着时隔几秒重新读一次插件清单。
  import { onMount } from "svelte";
  import { RotateCcw } from "@lucide/svelte";
  import { Button } from "$lib/components/ui/button";
  import { refreshRemote, retryWatch, type RemoteInfo, type RemoteWatch } from "$lib/mcpServers";
  import { errText, toast } from "$lib/stores/ui";
  import type { PluginInfo } from "$lib/plugins";
  import { companionName } from "$lib/stores/companion";
  import { m } from "$lib/paraglide/messages.js";

  let { plugin, remote }: { plugin: PluginInfo; remote: RemoteInfo } = $props();
  const id = $derived(plugin.manifest.id);
  const kotone = $derived(remote.kotoneManifest ?? null);
  const upgrade = $derived(!!kotone?.needsUpgrade);
  const events = $derived(kotone?.manifest.events ?? []);
  const watches = $derived(remote.watches ?? []);
  const legacy = $derived(kotone?.legacyEvents ?? []);

  onMount(() => {
    const timer = setInterval(() => void refreshRemote().catch(() => {}), 4000);
    return () => clearInterval(timer);
  });

  const listText = (list: string | null | undefined) => (list ? m.system_mcp_events_list_at({ list }) : m.system_mcp_events_list_self());
  function rule(w: RemoteWatch): string {
    if (w.compare === "new") return m.system_mcp_events_rule_new({ seconds: w.intervalSeconds, tool: w.tool, list: listText(w.list) });
    if (w.to?.length) return m.system_mcp_events_rule_changed_to({ seconds: w.intervalSeconds, tool: w.tool, field: w.field ?? "", values: w.to.join(m.system_mcp_manifest_separator()) });
    return m.system_mcp_events_rule_changed({ seconds: w.intervalSeconds, tool: w.tool, field: w.field ?? "" });
  }
  const fromText = (from: string) =>
    ({ server: m.system_mcp_events_from_server(), preset: m.system_mcp_events_from_preset(), local: m.system_mcp_events_from_local() })[from] ?? "";
  const watchOf = (name: string) => watches.find((w) => w.event === name) ?? null;
  let busy = $state(false);
  function statusText(w: RemoteWatch): { text: string; tone: "muted" | "ok" | "warn" } {
    const s = w.status;
    switch (s.state) {
      case "polling": return { text: m.system_mcp_events_status_polling(), tone: "ok" };
      case "blocked": return { text: m.system_mcp_events_status_blocked({ reason: s.reason }), tone: "warn" };
      case "stopped": return { text: m.system_mcp_events_status_stopped({ reason: s.reason }), tone: "warn" };
      default: return { text: m.system_mcp_events_status_waiting(), tone: "muted" };
    }
  }
  async function retry(w: RemoteWatch) {
    busy = true;
    try { await retryWatch(id, w.event); } catch (error) { toast(false, errText(error)); } finally { busy = false; }
  }
</script>

<section class="space-y-2" data-testid="remote-plugin-events" data-upgrade={upgrade}>
  <h2 class="m-0 text-sm font-semibold text-foreground">{m.system_mcp_events_title()}</h2>
  {#if kotone?.staleLocal}
    <p class="m-0 text-xs leading-relaxed text-warning" data-testid="remote-plugin-stale-local">{m.system_mcp_events_stale_local()}</p>
  {/if}
  {#if upgrade}
    <div class="space-y-1 rounded-xl border border-warning/40 bg-warning/5 px-4 py-2.5" data-testid="remote-plugin-upgrade">
      <p class="m-0 text-sm text-foreground">{m.system_mcp_needs_upgrade()}</p>
      <p class="m-0 text-xs leading-relaxed text-muted-foreground">{m.system_mcp_upgrade_hint({ standard: kotone?.manifest.standard ?? "0.1" })}</p>
      {#if legacy.length}
        <p class="m-0 text-xs leading-relaxed text-muted-foreground" data-testid="remote-plugin-upgrade-events">
          {m.system_mcp_upgrade_events({ events: legacy.map((e) => e.label || e.name).join(m.system_mcp_manifest_separator()) })}</p>
      {/if}
    </div>
  {:else}
    <p class="m-0 text-xs leading-relaxed text-muted-foreground">{m.system_mcp_events_hint({ companion: $companionName })}</p>
    {#if !events.length}
      <p class="m-0 text-xs text-muted-foreground" data-testid="remote-plugin-events-empty">{m.system_mcp_events_empty()}</p>
    {:else}
      <ul class="m-0 list-none divide-y divide-hairline rounded-xl border border-hairline p-0">
        {#each events as e (e.name)}
          {@const w = watchOf(e.name)}
          <li class="px-4 py-2.5" data-testid="remote-plugin-event" data-event={e.name} data-state={w?.status.state ?? "plugin"}>
            <p class="m-0 flex flex-wrap items-center gap-2 text-sm text-foreground">
              {e.label}
              <code class="font-mono text-[11px] text-muted-foreground">{id}.{e.name}</code>
              {#if kotone}<span class="rounded bg-muted px-1.5 text-[10px] text-muted-foreground" data-testid="remote-plugin-event-from">{fromText(kotone.source)}</span>{/if}
            </p>
            {#if w}
              {@const status = statusText(w)}
              <p class="m-0 mt-0.5 text-xs leading-relaxed text-muted-foreground">{rule(w)}</p>
              <div class="mt-0.5 flex items-center gap-2">
                <p class="m-0 text-[11px] {status.tone === 'warn' ? 'text-warning' : status.tone === 'ok' ? 'text-primary' : 'text-muted-foreground'}"
                  data-testid="remote-plugin-event-status">{status.text}</p>
                {#if w.status.state === "stopped"}
                  <Button size="sm" variant="ghost" class="h-6 gap-1 px-2 text-xs" disabled={busy} data-testid="remote-plugin-event-retry"
                    onclick={() => void retry(w)}><RotateCcw class="size-3.5" />{m.system_mcp_events_retry()}</Button>
                {/if}
              </div>
            {:else}
              <p class="m-0 mt-0.5 text-xs leading-relaxed text-muted-foreground">{m.system_mcp_events_by_plugin()}</p>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</section>
