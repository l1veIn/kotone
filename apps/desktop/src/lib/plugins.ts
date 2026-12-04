// 插件（ADR 038）：插件清单、开关、插件页面调本插件的工具。字段与后端（`plugins_cmd.rs`、
// `kotone-plugin-api` 的 serde，camelCase）一致；浏览器预览（dev:web）用 ipc/pluginsMock。
//
// - 清单从后端读一次（`plugins_list`），开关的状态按设置 `plugins.<id>` 现算（设置一变界面就跟着变）；
// - 开关就是设置：`plugins.<id>.enabled`、`plugins.<id>.sources.<开关>`（没写按清单的默认）；
// - 界面上插件的文字用插件自己的文案（`plugins/<id>/messages/<语言>.json`，键 `plugin_<id>_…`），
//   找不到时用清单里的中文。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { writable, type Readable } from "svelte/store";
import { isTauri, updateSettings } from "./ipc";
import type { Settings } from "./ipc/contracts";
import * as pageClicksMock from "./ipc/pageClicksMock";
import * as pluginsMock from "./ipc/pluginsMock";
import { localizePlugins, pluginMessagesOf, thirdPartyText } from "./pluginI18n";
import * as messages from "./paraglide/messages.js";
import { m } from "./paraglide/messages.js";
import { settingsStore } from "./stores/ui";

export type PluginVisibility = "model" | "app";

export interface PluginSourceSpec {
  id: string;
  name: string;
  description: string;
  enabledByDefault: boolean;
  /** 风险提示；空 = 没有。 */
  risk: string;
}
export interface PluginPageSpec {
  /** `ui://kotone/<插件>/<页面>` */
  uri: string;
  title: string;
  needs: string[];
}
/** 插件登记的游戏事件（`plugin.toml` 的 `[[events]]`，ADR 036 D4）：类型、中文说明、`data` 字段和说明、要的数据开关。 */
export interface PluginEventSpec {
  /** `<适配器>.<名字>` */
  type: string;
  /** 中文说明（界面上用插件的文案 `plugin_<id>_event_<名字>`，没有时用它）。 */
  label: string;
  data: Record<string, string>;
  needs: string[];
}
/** 推送的样子（ADR 043 D3）：卡片 / 一行 / 语音。 */
export type PushForm = "card" | "line" | "voice";
/**
 * 插件清单里的一条内置推送（`plugin.toml` 的 `[[pushes]]`，ADR 043 D4）：插件页「设置 → 推送」照它画一行（名字、时机、做什么、
 * 样子、开关）；开关在 `plugins.<id>.pushes.<推送 id>`，由宿主执行。
 */
export interface PluginPushSpec {
  id: string;
  title: string;
  when: string;
  what: string;
  forms: PushForm[];
  priority: "high" | "normal" | "low";
  enabledByDefault: boolean;
  needs: string[];
}
export interface PluginManifest {
  id: string;
  name: string;
  description: string;
  /** 挂在哪些游戏配置上（游戏配置 id）。 */
  games: string[];
  adapter: string | null;
  enabledByDefault: boolean;
  sources: PluginSourceSpec[];
  pages: PluginPageSpec[];
  agent: { overview: string; rule: string };
  /** 带适配器的插件登记的游戏事件（没有 = 不登记）。 */
  events?: PluginEventSpec[];
  /** 内置推送（没有 = 不推送）。 */
  pushes?: PluginPushSpec[];
  /** 许可和出处（`plugin.toml` 的 `[[notices]]`，ADR 043 D8；没有 = 没有）：和数据开关的风险一起放进“风险和许可”弹窗。 */
  notices?: PluginNoticeSpec[];
  /** 参考（`plugin.toml` 的 `[[references]]`，ADR 049 D7；没写 = 没有）：照着写的开源项目，「插件信息」里列出来。 */
  references?: PluginReferenceSpec[];
}
/** 一条参考：项目的名字和地址（`https://…`）。 */
export interface PluginReferenceSpec {
  name: string;
  url: string;
}
/** 一条许可或出处：标题、一段话、链接（`https://…`）。 */
export interface PluginNoticeSpec {
  id: string;
  title: string;
  body: string;
  links: string[];
}
export interface PluginToolInfo {
  name: string;
  visibility: PluginVisibility[];
  page: string | null;
  /** 插件和它要的数据开关都开着。 */
  available: boolean;
}
/**
 * 内置插件的「插件信息」里宿主统一填的（后端 `plugins::builtin_about`，ADR 049 D7）：作者、代码仓库、许可证、
 * 版本（= Kotone 的版本）、“参考”旁边链接的 THIRD_PARTY_NOTICES.md。第三方插件没有（它的在 `remote.server`）。
 */
export interface PluginAbout {
  author: string;
  repository: string;
  license: string;
  version: string;
  notices: string;
}
export interface PluginInfo {
  manifest: PluginManifest;
  /** 内置插件才有。 */
  about?: PluginAbout;
  /** 后端列出来那一刻的开关（界面用 [`pluginEnabled`] / [`sourceEnabled`] 按设置现算）。 */
  enabled: boolean;
  sources: Record<string, boolean>;
  tools: PluginToolInfo[];
}
/** 工具结果（照 MCP）：content 给她，structuredContent 给页面，ui 用哪个页面显示。 */
export interface PluginToolResult {
  content: unknown;
  structuredContent?: unknown;
  ui?: { uri: string; params?: unknown };
}

/** 插件的设置（config.json `plugins.<id>`）。 */
export interface PluginConfig {
  enabled?: boolean;
  sources?: Record<string, boolean>;
  settings?: Record<string, unknown>;
  /** 内置推送的开关（玩家动过的才有；ADR 043 D4）。 */
  pushes?: Record<string, boolean>;
  /** “风险和许可”弹窗看过第几版（ADR 043 D8；没有 = 没看过）。 */
  riskSeen?: number;
}

const store = writable<PluginInfo[]>([]);
/** 全部插件（后端的静态表，按侧栏顺序）。 */
export const pluginsStore: Readable<PluginInfo[]> = { subscribe: store.subscribe };

/** 读一次插件清单（启动设置窗口时；之后开关按设置现算，不用再读）。 */
export async function listPlugins(): Promise<PluginInfo[]> {
  const raw = isTauri ? await invoke<PluginInfo[] | null>("plugins_list") : await pluginsMock.listPlugins();
  // 只模拟了部分命令的测试会回 null：当成没有插件，别让用到插件清单的地方出错
  // 第三方插件给玩家看的字换成界面语言的（ADR 066“国际化”：它自己的 messages/<语言>.json）
  const list = Array.isArray(raw) ? localizePlugins(raw) : [];
  store.set(list);
  return list;
}

/** 插件页面调本插件的工具（只给页面用的也能调）。等刚才那次点击记下了再发（[`notePluginClick`]）。 */
export async function pluginCall(plugin: string, tool: string, args: Record<string, unknown> = {}): Promise<PluginToolResult> {
  if (!isTauri) return pluginsMock.pluginCall(plugin, tool, args);
  await clickNoted;
  return invoke<PluginToolResult>("plugin_call", { plugin, tool, arguments: args });
}

/** 最近一次“玩家在插件页面上点了”有没有记下（记下以后再发页面调用，免得调用先到）。 */
let clickNoted: Promise<unknown> = Promise.resolve();

/** 玩家在这个插件的页面上点了一下（ADR 061 第 3 期）：告诉宿主记下，3 秒内这个插件的页面调用算玩家开的（网易云的“放”，第 4 步 4b）。
 * 插件自己的后台拿不到。 */
export function notePluginClick(plugin: string | undefined): void {
  if (!plugin) return;
  // 浏览器预览：照样记一笔（ipc/pageClicksMock.ts），和桌面端一样
  if (!isTauri) return pageClicksMock.noteClick(plugin);
  clickNoted = Promise.resolve()
    .then(() => invoke("plugin_page_clicked", { plugin }))
    .catch(() => {});
}

/** 挂在插件页面的外框上（`use:pluginClicks={id}`）：页面里的点击（鼠标、回车 / 空格按按钮）在捕获阶段先记下。
 * 只认玩家真的点的（`isTrusted`），脚本 `element.click()` 出来的不算。 */
export function pluginClicks(node: HTMLElement, plugin: string | undefined) {
  let current = plugin;
  const note = (event: Event) => {
    if (event.isTrusted) notePluginClick(current);
  };
  node.addEventListener("click", note, true);
  return {
    update(next: string | undefined) { current = next; },
    destroy() { node.removeEventListener("click", note, true); },
  };
}

/** 取消订阅（插件的页面在 apps/desktop 外面，用这个名字，不直接引 Tauri 的包）。 */
export type Unlisten = UnlistenFn;

/** 插件发给界面的事件（后端 `Host::emit`：`{plugin, event, payload}`，和 `plugins.rs` 的 `EVENT` 一致）。 */
export const PLUGIN_EVENT = "kotone://plugin";

/** 听某个插件的某个事件（例如放歌插件的 `state`）。返回取消订阅。 */
export async function listenPluginEvent<T>(plugin: string, event: string, callback: (payload: T) => void): Promise<Unlisten> {
  if (!isTauri) return pluginsMock.subscribe(plugin, event, (payload) => callback(payload as T));
  return listen<{ plugin: string; event: string; payload: T }>(PLUGIN_EVENT, (e) => {
    if (e.payload?.plugin === plugin && e.payload.event === event) callback(e.payload.payload);
  });
}

function configOf(settings: Settings | null | undefined, id: string): PluginConfig {
  return settings?.plugins?.[id] ?? {};
}

/** 插件开着没有（设置里写了按设置，没写按清单的默认）。 */
export function pluginEnabled(settings: Settings | null | undefined, manifest: PluginManifest): boolean {
  return configOf(settings, manifest.id).enabled ?? manifest.enabledByDefault;
}

/** 插件里的某个数据开关开着没有（插件关着也算关）。 */
export function sourceEnabled(settings: Settings | null | undefined, manifest: PluginManifest, source: string): boolean {
  const spec = manifest.sources.find((s) => s.id === source);
  if (!spec || !pluginEnabled(settings, manifest)) return false;
  return configOf(settings, manifest.id).sources?.[source] ?? spec.enabledByDefault;
}

/** 数据开关自己的位置（不看插件开没开）：插件关着时开关显示成灰的、但保留原来的位置。 */
export function sourceSwitch(settings: Settings | null | undefined, manifest: PluginManifest, source: string): boolean {
  const spec = manifest.sources.find((s) => s.id === source);
  return configOf(settings, manifest.id).sources?.[source] ?? spec?.enabledByDefault ?? false;
}

export async function setPluginEnabled(id: string, enabled: boolean): Promise<void> {
  settingsStore.set(await updateSettings({ plugins: { [id]: { enabled } } }));
}

export async function setPluginSource(id: string, source: string, enabled: boolean): Promise<void> {
  settingsStore.set(await updateSettings({ plugins: { [id]: { sources: { [source]: enabled } } } }));
}

/**
 * 一条推送的开关在哪个位置（只看这一条；插件关着时开关灰着、位置不变）。和后端 `Manifest::push_switch_in` 同一条规则：
 * 玩家动过按他的；没动过按清单的默认——但旧配置里“自动卡片”总开关（`agent.autoCards.enabled`）是关的，带卡片的算关（读旧写新）。
 */
export function pushSwitch(settings: Settings | null | undefined, manifest: PluginManifest, push: PluginPushSpec): boolean {
  const own = configOf(settings, manifest.id).pushes?.[push.id];
  if (own !== undefined) return own;
  // 旧的总开关只管只有卡片的推送（rc.9 的自动卡片）；还有一行、语音的（海斗三选一）不受它管
  if (settings?.agent?.autoCards?.enabled === false && push.forms.every((form) => form === "card")) return false;
  return push.enabledByDefault;
}

/** 这条推送现在会不会推：插件开着、要的数据开关开着、这一条开着（宿主照同一条规则执行）。 */
export function pushEnabled(settings: Settings | null | undefined, manifest: PluginManifest, push: PluginPushSpec): boolean {
  return pluginEnabled(settings, manifest)
    && push.needs.every((source) => sourceEnabled(settings, manifest, source))
    && pushSwitch(settings, manifest, push);
}

/** 玩家在插件页上动了某条推送的开关：写 `plugins.<id>.pushes.<推送>`（从此不再看旧的总开关）。 */
export async function setPluginPush(id: string, push: string, enabled: boolean): Promise<void> {
  settingsStore.set(await updateSettings({ plugins: { [id]: { pushes: { [push]: enabled } } } }));
}

/**
 * “风险和许可”弹窗的版本（ADR 043 D8）：设置里 `plugins.<id>.riskSeen` 比它小 = 这一版还没看过。以后风险变大了
 * （多了有风险的开关、说法有实质的变化）就加一，玩家会再看到一次。
 */
export const RISK_REVISION = 1;

/** 插件有没有要放进“风险和许可”弹窗的东西：数据开关的风险提示，或者许可和出处。 */
export function hasRiskNotes(manifest: PluginManifest): boolean {
  return manifest.sources.some((s) => s.risk) || (manifest.notices?.length ?? 0) > 0;
}

/**
 * 这一版的“风险和许可”还没看过（插件有这些东西才算）。`extra`：清单以外还有要放进弹窗的（第三方插件：它是别人写的
 * 程序，还有它自己写的风险说明）。
 */
export function riskUnseen(settings: Settings | null | undefined, manifest: PluginManifest, extra = false): boolean {
  return (hasRiskNotes(manifest) || extra) && (configOf(settings, manifest.id).riskSeen ?? 0) < RISK_REVISION;
}

/**
 * 第三方插件（`plugins_list` 里带 `remote` 的，见 mcpServers.ts）在“风险和许可”里要放的：它是第三方插件（总有），
 * 它自己在 Kotone 清单里写的风险说明（`risk`，ADR 047；没写是 null）。放在这里而不是 mcpServers.ts：弹窗
 * （PluginRiskDialog）也被内置插件的页面用，从这里拿不会绕成循环引用。
 */
export function thirdPartyRisk(plugin: PluginInfo | null | undefined): { thirdParty: boolean; risk: string | null } {
  const remote = (plugin as { remote?: { kotoneManifest?: { manifest?: { risk?: string | null } } } } | null | undefined)?.remote;
  return { thirdParty: !!remote, risk: remote?.kotoneManifest?.manifest?.risk?.trim() || null };
}

/** 有风险的数据开关里现在有开着的（插件也开着）：第一次打开插件页、第一次打开这样的开关时弹“风险和许可”。 */
export function riskyOn(settings: Settings | null | undefined, manifest: PluginManifest): boolean {
  return manifest.sources.some((s) => s.risk && sourceEnabled(settings, manifest, s.id));
}

/** 记下看过这一版的“风险和许可”（弹出来就记；只是提示，不动任何开关）。 */
export async function markRiskSeen(id: string): Promise<void> {
  settingsStore.set(await updateSettings({ plugins: { [id]: { riskSeen: RISK_REVISION } } }));
}

/** 文案键里的插件 id、开关 id：连字符换成下划线（`voice-input` → `voice_input`）。 */
function keyPart(id: string): string {
  return id.replace(/[^A-Za-z0-9_]/g, "_");
}

/** 最近读到的插件列表（`pluginText` 给不在宿主 Paraglide 里的插件换字用）。 */
let latestPlugins: PluginInfo[] = [];
store.subscribe((list) => { latestPlugins = list; });

/**
 * 插件的文字：`plugin_<id>_<key>`（例如 `name`、`description`、`source_client_risk`），
 * 当前语言没有这条时用 fallback（清单里的中文）。
 * 不在宿主 Paraglide 里的插件（走插件桥的内置插件、第三方；第 4 步 8e 起英雄联盟也是）：名字用插件列表里的（已经换成界面语言，
 * `localizePlugins`），别的拿 fallback 去插件自己的文字里查（`bridge.i18n` / `remote.i18n`，中文作键）；列表还没读到时照 fallback。
 * `plugins` 给了就用它（模板里传 `$pluginsStore`，列表读到后跟着换）。
 */
export function pluginText(id: string, key: string, fallback: string, plugins: PluginInfo[] = latestPlugins): string {
  const fn = (messages as unknown as Record<string, ((inputs?: Record<string, unknown>) => string) | undefined>)[
    `plugin_${keyPart(id)}_${key}`
  ];
  if (typeof fn === "function") return fn({});
  const plugin = plugins.find((p) => p.manifest.id === id);
  if (!plugin) return fallback;
  return key === "name" ? plugin.manifest.name : thirdPartyText(pluginMessagesOf(plugin), fallback);
}

export const pluginName = (m: PluginManifest) => pluginText(m.id, "name", m.name);
export const pluginDescription = (m: PluginManifest) => pluginText(m.id, "description", m.description);
export const sourceName = (m: PluginManifest, s: PluginSourceSpec) => pluginText(m.id, `source_${keyPart(s.id)}_name`, s.name);
export const sourceDescription = (m: PluginManifest, s: PluginSourceSpec) => pluginText(m.id, `source_${keyPart(s.id)}_desc`, s.description);
export const sourceRisk = (m: PluginManifest, s: PluginSourceSpec) => (s.risk ? pluginText(m.id, `source_${keyPart(s.id)}_risk`, s.risk) : "");
/** 推送是谁发的：插件的名字（插件的文案）。自动化程序里的卡片（`card{}` / `line()`，以前的 push()，ADR 045 D2、ADR 061）
 * 也走推送，记成 plugin = "automation"，那是本体的“自动化”，不是插件，名字用本体的文案；外部 Agent 的卡片（ADR 061）记成
 * plugin = "external-agent"；她的后台的事用地基的输出 `card` 放的卡片（第 4 步 6b：同传的“这局的同传”）记成 plugin = "companion"
 * （后端记的名字是架构里的“伙伴”，界面上照界面用语写“她”）。聊天里卡片上面那一行另写名字（标题），这里只要“谁”。 */
export const pushFromName = (id: string, fallback: string, plugins?: PluginInfo[]) =>
  id === "automation" ? m.auto_push_from()
    : id === "external-agent" ? m.push_from_external_agent()
    : id === "companion" ? m.push_from_companion()
    // 配置改动的回执（ADR 073 第 2 期）：悬浮窗那一行的来源
    : id === "config" ? m.chat_config_receipt_from()
    : pluginText(id, "name", fallback, plugins);
/** 推送的来源写全（悬浮窗那一行只有这里写是谁发的，ADR 061：“自动化 · 连败安慰”“外部 Agent · Claude”“英雄联盟 · 成装提醒”）：
 * 后端记的 `pluginName` 带“ · ”的，后面那段（自动化名）照留；旧记录（只有“自动化”）只写“自动化”。 */
export function pushSourceName(id: string, fallback: string, plugins?: PluginInfo[]): string {
  const at = fallback.indexOf(" · ");
  const own = id === "automation" || id === "external-agent" || id === "companion";
  // 插件带的自动化的卡片（ADR 067 第 3 期）：后端记的是“插件名 · 自动化名”，插件名照插件的文案换语言，自动化名照留
  const who = pushFromName(id, own || at < 0 ? fallback : fallback.slice(0, at), plugins);
  return at < 0 ? who : `${who} · ${fallback.slice(at + 3)}`;
}
/** 推送的名字、时机、做什么：插件的文案 `plugin_<id>_push_<推送>_title / _when / _what`，没有时用清单里的中文。 */
export const pushTitle = (id: string, push: { id: string; title: string }) => pluginText(id, `push_${keyPart(push.id)}_title`, push.title);
export const pushWhen = (m: PluginManifest, p: PluginPushSpec) => pluginText(m.id, `push_${keyPart(p.id)}_when`, p.when);
export const pushWhat = (m: PluginManifest, p: PluginPushSpec) => pluginText(m.id, `push_${keyPart(p.id)}_what`, p.what);
/** 许可和出处的标题、正文：插件的文案 `plugin_<id>_notice_<条目>_title / _body`，没有时用清单里的中文。 */
export const noticeTitle = (m: PluginManifest, n: PluginNoticeSpec) => pluginText(m.id, `notice_${keyPart(n.id)}_title`, n.title);
export const noticeBody = (m: PluginManifest, n: PluginNoticeSpec) => pluginText(m.id, `notice_${keyPart(n.id)}_body`, n.body);

/** 左侧栏里插件页面的 id。 */
export function pluginPageId(id: string): `plugin:${string}` {
  return `plugin:${id}`;
}

/** 页面 id 是哪个插件的（不是插件页面时 null）。 */
export function pluginOfPage(page: string): string | null {
  return page.startsWith("plugin:") ? page.slice("plugin:".length) : null;
}

// ---------- 插件桥的新宿主（ADR 065 第 2 期，后端 `plugins/host/`）----------
// 新宿主管的插件的六种状态、出错原因、“重启”。正式版里新宿主一个插件都没有（内置插件第 4 步迁过来）；调试版按开发配置
// （`KOTONE_DEV_PLUGINS`，ADR 065 第 4 期）装了插件时，插件页给它们每个一张卡片（没有时界面不变）。
// 浏览器预览：测试在页面加载前放 `window.__kotonePluginHostSeed`（状态列表）当作新宿主里有这些插件；“重启”把它改成运行中。

/** 六种状态（后端 `kotone_plugin::host::Status`）。 */
export type PluginHostState = "not_started" | "starting" | "running" | "retrying" | "error" | "stopped";

/** 新宿主管的一个插件现在的样子（后端 `PluginStatus`，事件 `kotone://plugin-host` 的载荷也是它）。 */
export interface PluginHostStatus {
  id: string;
  name: string;
  status: PluginHostState;
  /** 出错、重试、停了的原因。 */
  reason?: string;
  transport: "in_process" | "stdio" | "http";
  activation: "always" | "on_game" | "on_demand";
  /** 最近 10 分钟崩了几次。 */
  crashes: number;
  sources: { source: string; available: boolean; reason?: string }[];
}

/** 状态一变后端发这个事件。 */
export const PLUGIN_HOST_EVENT = "kotone://plugin-host";

/** 浏览器预览里的新宿主（测试放的种子）。 */
function previewHost(): PluginHostStatus[] {
  const holder = globalThis as { __kotonePluginHostSeed?: PluginHostStatus[] };
  return Array.isArray(holder.__kotonePluginHostSeed) ? holder.__kotonePluginHostSeed : [];
}

/** 新宿主管的插件和它们的状态（浏览器预览里是测试放的种子，没有就是空的）。 */
export async function listPluginHost(): Promise<PluginHostStatus[]> {
  if (!isTauri) return structuredClone(previewHost());
  const raw = await invoke<PluginHostStatus[] | null>("plugin_host_list");
  return Array.isArray(raw) ? raw : [];
}

/** 玩家点了“重启”（出错了的插件不会自己重启）。 */
export async function restartPluginHost(id: string): Promise<PluginHostStatus> {
  if (!isTauri) {
    const plugin = previewHost().find((p) => p.id === id);
    // i18n-ignore-start：预览里模拟后端的错误（真实应用里来自后端）
    if (!plugin) throw new Error(`没有插件 ${id}`);
    // i18n-ignore-end
    Object.assign(plugin, { status: "running", reason: undefined, crashes: 0 });
    return structuredClone(plugin);
  }
  return invoke<PluginHostStatus>("plugin_host_restart", { id });
}

/** 订阅状态变化；返回取消订阅（浏览器预览里不会变）。 */
export function onPluginHostStatus(handler: (status: PluginHostStatus) => void): Promise<UnlistenFn> {
  if (!isTauri) return Promise.resolve(() => {});
  return listen<PluginHostStatus>(PLUGIN_HOST_EVENT, (event) => handler(event.payload));
}
