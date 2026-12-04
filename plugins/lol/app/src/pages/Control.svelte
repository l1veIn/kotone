<script lang="ts">
  // 操作客户端（`ui://lol/control`，第 4 步 8d-3；以前是外壳在插件设置里手画的一节，ADR 038 第 3.5 步，照 LeagueAkari）：自动接受
  // 对局（等几秒）、自动选 / 禁英雄（排好的顺序：搜着加、上移、下移、移除；选了锁不锁定；等几秒）、一段说明。
  // 偏好经插件只给页面的 lol.control_get / lol.control_set 读写（插件数据目录的 control.json），改了马上生效（插件每 2 秒看一次
  // 客户端）。改选 / 禁英雄的一项时整份 pick / ban 一起发（lol.control_set 每项整个换），别的偏好不动。英雄的名字来自 lol.champions
  // （客户端开着时用客户端的资料，不然用腾讯的英雄表），拿不到时显示编号。
  // 显示照 8d-2b 的规矩：数据开关“操作客户端”关着（lol.control_get 里的 controlOn）只写关着、给“去设置”，不让改；读不到存着的偏好
  // （插件还没起来、出错了：lol.control_get 没回整份）只写一句为什么，不当成默认值（全关）显示、不让改（不然一改就把存着的盖掉）；
  // “读客户端数据”关着时上面提醒一句。插件关着时宿主不打开这一页（插件页、设置里那一行写着插件关着）。
  // 不要数据开关：“操作客户端”关着时也打得开（照 CS2 首页）。改了开关回来点“刷新”重新读。
  import { onMount } from "svelte";
  import Icon from "../components/Icon.svelte";
  import TopBar, { type PageId } from "../components/TopBar.svelte";
  import { PAGE_SETTINGS, TOOL_CHAMPIONS, TOOL_CONTROL_GET, TOOL_CONTROL_SET, type DisplayMode, type Session } from "../host";
  import { m } from "../i18n.svelte";

  interface SelectPrefs {
    enabled: boolean;
    /** 按顺序，第一个能用的。 */
    champions: number[];
    /** 选了就锁定（禁英雄总是直接禁）。 */
    lockIn: boolean;
    /** 轮到自己以后等几秒。 */
    delaySeconds: number;
  }
  interface ControlPrefs {
    autoAccept: boolean;
    acceptDelaySeconds: number;
    pick: SelectPrefs;
    ban: SelectPrefs;
  }
  interface Champion { id: number; short: string; label: string }

  let { session, display, onTab }: { session: Session; display: DisplayMode; onTab: (page: PageId) => void } = $props();

  /** 和插件夹的范围一致：确认对局一共约 10 秒，最多等 8 秒；选 / 禁最多等 20 秒。 */
  const ACCEPT_DELAY_MAX = 8;
  const SELECT_DELAY_MAX = 20;

  const num = (v: unknown, max: number) => {
    const n = typeof v === "number" && Number.isFinite(v) ? Math.round(v) : 0;
    return Math.min(Math.max(n, 0), max);
  };
  function select(v: unknown): SelectPrefs {
    const o = (v && typeof v === "object" ? v : {}) as Record<string, unknown>;
    return {
      enabled: o.enabled === true,
      champions: Array.isArray(o.champions) ? o.champions.filter((c): c is number => typeof c === "number" && c > 0) : [],
      lockIn: o.lockIn === true,
      delaySeconds: num(o.delaySeconds, SELECT_DELAY_MAX),
    };
  }
  /** 工具回的偏好（没写的按默认：全关、不等）。 */
  function prefsOf(raw: unknown): ControlPrefs {
    const o = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
    return { autoAccept: o.autoAccept === true, acceptDelaySeconds: num(o.acceptDelaySeconds, ACCEPT_DELAY_MAX), pick: select(o.pick), ban: select(o.ban) };
  }
  const isObject = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);

  let prefs = $state<ControlPrefs>(prefsOf(null));
  /** 读到了存着的偏好（没读到时不显示、不让改）。 */
  let loaded = $state(false);
  let loading = $state(true);
  let controlOn = $state(false);
  let clientOn = $state(true);
  let champions = $state<Champion[]>([]);
  let error = $state("");
  const full = $derived(display !== "inline");

  async function load() {
    loading = true;
    error = "";
    try {
      const result = await session.call(TOOL_CONTROL_GET);
      const data = result.structuredContent;
      loaded = !result.isError && isObject(data);
      if (loaded) {
        prefs = prefsOf(data);
        controlOn = (data as Record<string, unknown>).controlOn === true;
        clientOn = (data as Record<string, unknown>).clientOn !== false;
      }
    } catch {
      loaded = false;
    } finally {
      loading = false;
    }
    if (!champions.length) {
      try {
        const list = (await session.call(TOOL_CHAMPIONS)).structuredContent as { champions?: Champion[] } | undefined;
        champions = list?.champions ?? [];
      } catch {
        // 名字拿不到时显示编号
      }
    }
  }
  onMount(() => void load());

  /** 还没回的保存（一个一个排着发）。 */
  let pending = 0;
  let queue: Promise<void> = Promise.resolve();
  /** 排着的保存里有失败的：都回来以后重新读一遍存着的（页面上先改了的可能没存上）。 */
  let failed = false;

  /** 存一项改动：页面上马上改（下一次点按着改过的算，第 4 步 8d-3 审查：以前连点上移 / 下移 / 删除时每次都照还没回的旧样子算，
   * 后发的盖掉先发的），发给插件排着一个一个发（插件那边照先后存）；都回来以后照插件回的整份显示。 */
  function save(patch: Partial<ControlPrefs>): Promise<void> {
    if (!loaded) return queue;
    prefs = prefsOf({ ...$state.snapshot(prefs), ...patch });
    error = "";
    pending += 1;
    queue = queue.then(async () => {
      let saved: ControlPrefs | null = null;
      try {
        const result = await session.call(TOOL_CONTROL_SET, patch as Record<string, unknown>);
        if (result.isError || !isObject(result.structuredContent)) {
          const block = result.content?.find((c) => c.type === "text");
          throw new Error(block && "text" in block ? String(block.text) : "");
        }
        saved = prefsOf(result.structuredContent);
      } catch (e) {
        error = e instanceof Error ? e.message : String(e);
        failed = true;
      }
      pending -= 1;
      if (pending > 0) return;
      if (failed) {
        failed = false;
        await reread();
      } else if (saved) {
        prefs = saved;
      }
    });
    return queue;
  }
  /** 保存失败以后重新读存着的偏好（读不到就留着页面上的，错误照旧显示）。 */
  async function reread() {
    try {
      const result = await session.call(TOOL_CONTROL_GET);
      if (!result.isError && isObject(result.structuredContent) && pending === 0) prefs = prefsOf(result.structuredContent);
    } catch {
      // 错误已经写在页面上
    }
  }
  /** 改选 / 禁英雄的一项：整份一起发（经 postMessage 交给宿主：先取成普通对象，状态里的数组是代理，传不过去）。 */
  const choose = (key: "pick" | "ban", change: Partial<SelectPrefs>) =>
    save({ [key]: { ...$state.snapshot(prefs[key]), ...change } });
  const clamp = (raw: string, max: number) => Math.min(Math.max(Math.round(Number(raw) || 0), 0), max);

  /** 列表里上移 / 下移一项（到头了不动）。 */
  function move(list: number[], index: number, delta: -1 | 1): number[] {
    const to = index + delta;
    if (index < 0 || to < 0 || to >= list.length) return list;
    const next = [...list];
    [next[index], next[to]] = [next[to], next[index]];
    return next;
  }
  const nameOf = (id: number) => champions.find((c) => c.id === id)?.short ?? m.plugin_lol_control_champion_id({ id });
  let queries = $state<Record<"pick" | "ban", string>>({ pick: "", ban: "" });
  function matches(key: "pick" | "ban"): Champion[] {
    const q = queries[key].trim().toLowerCase();
    if (!q) return [];
    const ids = prefs[key].champions;
    return champions.filter((c) => !ids.includes(c.id) && (c.short.toLowerCase().includes(q) || c.label.toLowerCase().includes(q))).slice(0, 8);
  }
  function add(key: "pick" | "ban", id: number) {
    const ids = prefs[key].champions;
    if (!ids.includes(id)) void choose(key, { champions: [...ids, id] });
    queries[key] = "";
  }
</script>

{#snippet toggle(checked: boolean, label: string, desc: string, testid: string, disabled: boolean, onchange: (v: boolean) => void)}
  <div class="toggle-row" class:off={disabled}>
    <div class="text">
      <span class="label">{label}</span>
      <span class="desc">{desc}</span>
    </div>
    <button type="button" class="switch" role="switch" aria-checked={checked} aria-label={label} {disabled} data-testid={testid}
      onclick={() => onchange(!checked)}><span class="knob"></span></button>
  </div>
{/snippet}

{#snippet delay(value: number, max: number, testid: string, disabled: boolean, onchange: (v: number) => void)}
  <label class="delay" class:off={disabled}>
    <span>{m.plugin_lol_control_delay()}</span>
    <input type="number" min="0" {max} value={String(value)} {disabled} data-testid={testid}
      onchange={(e) => onchange(clamp((e.currentTarget as HTMLInputElement).value, max))} />
    <span>{m.plugin_lol_control_seconds({ max })}</span>
  </label>
{/snippet}

{#snippet order(key: "pick" | "ban", disabled: boolean)}
  {@const testid = `lol-control-${key}-champions`}
  {@const ids = prefs[key].champions}
  <div class="order" data-testid={testid}>
    {#if ids.length}
      <ol data-testid={`${testid}-list`}>
        {#each ids as id, index (id)}
          <li data-testid={`${testid}-item`} data-champion={id}>
            <span class="n num">{index + 1}</span>
            <span class="name">{nameOf(id)}</span>
            <button type="button" class="mini" disabled={disabled || index === 0} aria-label={m.plugin_lol_control_up()} title={m.plugin_lol_control_up()}
              data-testid={`${testid}-up`} onclick={() => void choose(key, { champions: move(ids, index, -1) })}>↑</button>
            <button type="button" class="mini" disabled={disabled || index === ids.length - 1} aria-label={m.plugin_lol_control_down()} title={m.plugin_lol_control_down()}
              data-testid={`${testid}-down`} onclick={() => void choose(key, { champions: move(ids, index, 1) })}>↓</button>
            <button type="button" class="mini" {disabled} aria-label={m.plugin_lol_control_remove()} title={m.plugin_lol_control_remove()}
              data-testid={`${testid}-remove`} onclick={() => void choose(key, { champions: ids.filter((x) => x !== id) })}>×</button>
          </li>
        {/each}
      </ol>
    {:else}
      <p class="empty" data-testid={`${testid}-empty`}>{m.plugin_lol_control_list_empty()}</p>
    {/if}
    <span class="field"><Icon name="search" /><input bind:value={queries[key]} placeholder={m.plugin_lol_control_add_placeholder()}
      aria-label={m.plugin_lol_control_add_placeholder()} {disabled} data-testid={`${testid}-search`} /></span>
    {#if matches(key).length}
      <div class="adds" data-testid={`${testid}-matches`}>
        {#each matches(key) as c (c.id)}
          <button type="button" class="btn" data-testid={`${testid}-add`} data-champion={c.id} onclick={() => add(key, c.id)}>+ {c.short}</button>
        {/each}
      </div>
    {/if}
  </div>
{/snippet}

<div class="app" data-testid="lol-app-control">
  {#if full}
    <TopBar current="control" {onTab} onRefresh={() => void load()} {loading} />
  {/if}
  <main class={full ? "page" : "card"}>
    <div class="head">
      <h1>{m.plugin_lol_control_title()}</h1>
      <p>{m.plugin_lol_control_intro()}</p>
    </div>
    {#if error}<p class="banner danger" role="alert"><Icon name="alert" />{m.plugin_lol_failed({ error })}</p>{/if}

    {#if loading && !loaded}
      <p class="banner" aria-busy="true">{m.plugin_lol_loading()}</p>
    {:else if !loaded}
      <p class="banner" data-testid="lol-control-unavailable">{m.plugin_lol_control_unavailable()}</p>
    {:else if !controlOn}
      <div class="banner" data-testid="lol-control-off">
        <span>{m.plugin_lol_control_off()}</span>
        <button type="button" class="btn primary" data-testid="lol-control-open-settings" onclick={() => session.openPage(PAGE_SETTINGS, {})}>{m.plugin_lol_source_off_open()}</button>
      </div>
    {:else}
      <div class="block" data-testid="lol-control">
        {#if !clientOn}
          <p class="warn" data-testid="lol-control-needs-client">{m.plugin_lol_control_needs_client()}</p>
        {/if}
        <section>
          {@render toggle(prefs.autoAccept, m.plugin_lol_control_accept(), m.plugin_lol_control_accept_desc(), "lol-control-auto-accept", false,
            (v) => void save({ autoAccept: v }))}
          {@render delay(prefs.acceptDelaySeconds, ACCEPT_DELAY_MAX, "lol-control-accept-delay", !prefs.autoAccept,
            (v) => void save({ acceptDelaySeconds: v }))}
        </section>
        <section data-testid="lol-control-pick">
          {@render toggle(prefs.pick.enabled, m.plugin_lol_control_pick(), m.plugin_lol_control_pick_desc(), "lol-control-pick-enabled", false,
            (v) => void choose("pick", { enabled: v }))}
          {@render order("pick", !prefs.pick.enabled)}
          {@render toggle(prefs.pick.lockIn, m.plugin_lol_control_lock(), m.plugin_lol_control_lock_desc(), "lol-control-pick-lock", !prefs.pick.enabled,
            (v) => void choose("pick", { lockIn: v }))}
          {@render delay(prefs.pick.delaySeconds, SELECT_DELAY_MAX, "lol-control-pick-delay", !prefs.pick.enabled,
            (v) => void choose("pick", { delaySeconds: v }))}
        </section>
        <section data-testid="lol-control-ban">
          {@render toggle(prefs.ban.enabled, m.plugin_lol_control_ban(), m.plugin_lol_control_ban_desc(), "lol-control-ban-enabled", false,
            (v) => void choose("ban", { enabled: v }))}
          {@render order("ban", !prefs.ban.enabled)}
          {@render delay(prefs.ban.delaySeconds, SELECT_DELAY_MAX, "lol-control-ban-delay", !prefs.ban.enabled,
            (v) => void choose("ban", { delaySeconds: v }))}
        </section>
        <p class="note-text" data-testid="lol-control-note">{m.plugin_lol_control_note()}</p>
      </div>
    {/if}
  </main>
</div>

<style>
  .head {
    margin: 0 0 var(--lol-sp-5);
  }
  .head h1 {
    margin: 0;
    font-size: var(--lol-fs-md);
    font-weight: var(--lol-fw-strong);
  }
  .head p {
    margin: 4px 0 0;
    font-size: var(--lol-fs-xs);
    line-height: var(--lol-lh-xs);
    color: var(--lol-text-2);
  }
  .block {
    max-width: 640px;
    border: 1px solid var(--lol-line);
    border-radius: var(--lol-r-lg);
    background: var(--lol-bg-2);
  }
  .block section {
    display: grid;
    gap: var(--lol-sp-4);
    padding: var(--lol-sp-5);
    border-top: 1px solid var(--lol-line);
  }
  .block section:first-of-type {
    border-top: 0;
  }
  .warn {
    margin: 0;
    padding: var(--lol-sp-4) var(--lol-sp-5) 0;
    font-size: var(--lol-fs-xs);
    color: var(--lol-warn);
  }
  .toggle-row {
    display: flex;
    align-items: flex-start;
    gap: var(--lol-sp-4);
  }
  .toggle-row .text {
    display: grid;
    flex: 1;
    gap: 2px;
  }
  .toggle-row .label {
    color: var(--lol-text);
    font-weight: var(--lol-fw-medium);
  }
  .toggle-row .desc {
    font-size: var(--lol-fs-xs);
    line-height: var(--lol-lh-xs);
    color: var(--lol-text-2);
  }
  .off {
    opacity: 0.55;
  }
  .switch {
    position: relative;
    flex: none;
    width: 34px;
    height: 20px;
    padding: 0;
    border: 1px solid var(--lol-line-2);
    border-radius: var(--lol-r-full);
    background: var(--lol-bg);
    cursor: pointer;
  }
  .switch .knob {
    position: absolute;
    top: 2px;
    left: 2px;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: var(--lol-text-3);
    transition: left 0.12s ease;
  }
  .switch[aria-checked="true"] {
    border-color: var(--lol-ink-fill);
    background: var(--lol-ink-fill);
  }
  .switch[aria-checked="true"] .knob {
    left: 16px;
    background: var(--lol-ink-on);
  }
  .switch:disabled {
    cursor: default;
  }
  .delay {
    display: flex;
    align-items: center;
    gap: var(--lol-sp-3);
    font-size: var(--lol-fs-xs);
    color: var(--lol-text-2);
  }
  .delay input {
    width: 56px;
    height: 28px;
    padding: 0 6px;
    border: 1px solid var(--lol-line-2);
    border-radius: var(--lol-r-md);
    background: var(--lol-bg);
    font: inherit;
    color: var(--lol-text);
  }
  .order {
    display: grid;
    gap: var(--lol-sp-3);
  }
  .order ol {
    display: grid;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .order li {
    display: flex;
    align-items: center;
    gap: var(--lol-sp-3);
    padding: 4px 8px;
    border-radius: var(--lol-r-md);
    background: var(--lol-bg);
  }
  .order .n {
    width: 20px;
    text-align: right;
    font-size: var(--lol-fs-xs);
    color: var(--lol-text-3);
  }
  .order .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mini {
    width: 24px;
    height: 24px;
    padding: 0;
    border: 0;
    border-radius: var(--lol-r-md);
    background: transparent;
    color: var(--lol-text-2);
    cursor: pointer;
  }
  .mini:hover:not(:disabled) {
    background: var(--lol-hover);
    color: var(--lol-text);
  }
  .mini:disabled {
    opacity: 0.35;
    cursor: default;
  }
  .empty {
    margin: 0;
    font-size: var(--lol-fs-xs);
    color: var(--lol-text-3);
  }
  .field {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    height: 32px;
    padding: 0 10px;
    border: 1px solid var(--lol-line-2);
    border-radius: var(--lol-r-md);
    background: var(--lol-bg);
    color: var(--lol-text-3);
  }
  .field input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: transparent;
    font: inherit;
    color: var(--lol-text);
  }
  .adds {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .note-text {
    margin: 0;
    padding: var(--lol-sp-4) var(--lol-sp-5) var(--lol-sp-5);
    border-top: 1px solid var(--lol-line);
    font-size: var(--lol-fs-xs);
    line-height: var(--lol-lh-xs);
    color: var(--lol-text-2);
  }
</style>
