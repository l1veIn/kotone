<script lang="ts">
  // “操作客户端”的偏好（ADR 038 第 3.5 步，照 LeagueAkari）：自动接受对局、自动选 / 禁英雄（按排好的顺序）。
  // 数据开关 `control` 关着（默认）时只写一句“先打开上面的开关”；开关和说明在 PluginSwitches 里，风险提示在插件的
  // “风险和许可”弹窗里（ADR 043 D8：第一次打开它时弹一次）。
  // 偏好经插件的 lol.control_get / lol.control_set 读写（第 4 步 8d-2b 起存插件数据目录，以前在设置 plugins.lol.settings），
  // 改了马上生效（插件每 2 秒看一次客户端）。改选 / 禁英雄的一项时整份 pick / ban 一起发（lol.control_set 每项整个换）。
  // 读不到存着的偏好（插件关着、还没起来、出错了：lol.control_get 没回整份）时只写一句为什么，不当成默认值（全关）显示、不让改
  // （8d-2b 审查）；插件打开以后再读。
  import { untrack } from "svelte";
  import ToggleField from "$lib/components/settings/ToggleField.svelte";
  import { Input } from "$lib/components/ui/input";
  import { pluginCall, pluginEnabled, sourceEnabled, type PluginInfo } from "$lib/plugins";
  import { errText, settingsStore, toast } from "$lib/stores/ui";
  import { m } from "$lib/paraglide/messages.js";
  import ChampionOrder from "./ChampionOrder.svelte";
  import { ACCEPT_DELAY_MAX, SELECT_DELAY_MAX, controlPrefs, loadControl, saveControl, type ControlPrefs, type SelectPrefs } from "./control";
  import type { StatChampion } from "./types";

  let { plugin }: { plugin: PluginInfo } = $props();
  const pluginOn = $derived(pluginEnabled($settingsStore, plugin.manifest));
  const on = $derived(sourceEnabled($settingsStore, plugin.manifest, "control"));
  const clientOn = $derived(sourceEnabled($settingsStore, plugin.manifest, "client"));
  let prefs = $state<ControlPrefs>(controlPrefs(null));
  /** 读到了存着的偏好（没读到时不显示、不让改）。 */
  let loaded = $state(false);

  let champions = $state<StatChampion[]>([]);
  async function load(id: string) {
    try {
      const now = await loadControl(id);
      if (now) prefs = now;
      loaded = now !== null;
    } catch (error) {
      loaded = false;
      toast(false, errText(error));
    }
    try {
      const result = await pluginCall(id, "lol.champions");
      const data = result.structuredContent as { champions?: StatChampion[] } | undefined;
      champions = data?.champions ?? [];
    } catch { /* 名字拿不到时显示编号 */ }
  }
  // 插件开着才读（关着时插件不在，读了也只是报错）；关掉以后不再显示上次读到的
  $effect(() => {
    if (pluginOn) void untrack(() => load(plugin.manifest.id));
    else loaded = false;
  });

  async function save(patch: Partial<ControlPrefs>) {
    if (!loaded) return;
    try { prefs = await saveControl(plugin.manifest.id, patch); } catch (error) { toast(false, m.system_plugins_save_failed({ error: errText(error) })); }
  }
  /** 改选 / 禁英雄的一项：整份一起发。 */
  const select = (key: "pick" | "ban", change: Partial<SelectPrefs>) => save({ [key]: { ...prefs[key], ...change } });
  const clamp = (raw: string, max: number) => Math.min(Math.max(Math.round(Number(raw) || 0), 0), max);
</script>

{#snippet delay(value: number, max: number, testid: string, disabled: boolean, onchange: (v: number) => void)}
  <label class="flex items-center gap-2 text-xs text-muted-foreground">
    <span>{m.plugin_lol_control_delay()}</span>
    <Input type="number" min="0" max={max} value={String(value)} class="h-7 w-16 text-xs" {disabled} data-testid={testid}
      onchange={(e) => onchange(clamp((e.currentTarget as HTMLInputElement).value, max))} />
    <span>{m.plugin_lol_control_seconds({ max })}</span>
  </label>
{/snippet}

{#if !pluginOn}
  <p class="m-0 rounded-xl border border-hairline bg-card/40 px-4 py-3 text-xs text-muted-foreground" data-testid="lol-control-plugin-off">
    {m.plugin_lol_control_plugin_off()}
  </p>
{:else if !on}
  <p class="m-0 rounded-xl border border-hairline bg-card/40 px-4 py-3 text-xs text-muted-foreground" data-testid="lol-control-off">
    {m.plugin_lol_control_off()}
  </p>
{:else if !loaded}
  <p class="m-0 rounded-xl border border-hairline bg-card/40 px-4 py-3 text-xs text-muted-foreground" data-testid="lol-control-unavailable">
    {m.plugin_lol_control_unavailable()}
  </p>
{:else}
  <div class="space-y-4 rounded-2xl border border-hairline bg-card/70 px-4 py-4" data-testid="lol-control">
    {#if !clientOn}
      <p class="m-0 text-xs text-amber-700 dark:text-amber-200/90" data-testid="lol-control-needs-client">{m.plugin_lol_control_needs_client()}</p>
    {/if}
    <div class="space-y-2">
      <ToggleField checked={prefs.autoAccept} label={m.plugin_lol_control_accept()} desc={m.plugin_lol_control_accept_desc()}
        testid="lol-control-auto-accept" onchange={(v) => void save({ autoAccept: v })} />
      {@render delay(prefs.acceptDelaySeconds, ACCEPT_DELAY_MAX, "lol-control-accept-delay", !prefs.autoAccept,
        (v) => void save({ acceptDelaySeconds: v }))}
    </div>

    <div class="space-y-2 border-t border-hairline pt-4" data-testid="lol-control-pick">
      <ToggleField checked={prefs.pick.enabled} label={m.plugin_lol_control_pick()} desc={m.plugin_lol_control_pick_desc()}
        testid="lol-control-pick-enabled" onchange={(v) => void select("pick", { enabled: v })} />
      <ChampionOrder ids={prefs.pick.champions} {champions} disabled={!prefs.pick.enabled} testid="lol-control-pick-champions"
        onchange={(ids) => void select("pick", { champions: ids })} />
      <ToggleField checked={prefs.pick.lockIn} label={m.plugin_lol_control_lock()} desc={m.plugin_lol_control_lock_desc()}
        disabled={!prefs.pick.enabled} testid="lol-control-pick-lock" onchange={(v) => void select("pick", { lockIn: v })} />
      {@render delay(prefs.pick.delaySeconds, SELECT_DELAY_MAX, "lol-control-pick-delay", !prefs.pick.enabled,
        (v) => void select("pick", { delaySeconds: v }))}
    </div>

    <div class="space-y-2 border-t border-hairline pt-4" data-testid="lol-control-ban">
      <ToggleField checked={prefs.ban.enabled} label={m.plugin_lol_control_ban()} desc={m.plugin_lol_control_ban_desc()}
        testid="lol-control-ban-enabled" onchange={(v) => void select("ban", { enabled: v })} />
      <ChampionOrder ids={prefs.ban.champions} {champions} disabled={!prefs.ban.enabled} testid="lol-control-ban-champions"
        onchange={(ids) => void select("ban", { champions: ids })} />
      {@render delay(prefs.ban.delaySeconds, SELECT_DELAY_MAX, "lol-control-ban-delay", !prefs.ban.enabled,
        (v) => void select("ban", { delaySeconds: v }))}
    </div>

    <p class="m-0 border-t border-hairline pt-3 text-xs leading-relaxed text-muted-foreground" data-testid="lol-control-note">
      {m.plugin_lol_control_note()}
    </p>
  </div>
{/if}
