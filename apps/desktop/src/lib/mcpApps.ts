// 插件的 MCP App（ADR 039 D5；MCP 方案 4.5、第 3 期）：宿主这一侧的数据和规则。显示在 McpAppFrame 里。
//
// - 打开：后端起这个插件的回环代理（每个插件一个源），给沙盒代理页的地址和资源的 `_meta.ui`（`plugin_app`）；
// - 工具名：App 的代码只有一份，在 Claude 这类宿主里调的是 `kotone.exe mcp` 对外的名字（`kotone_lol_tier`），
//   在 Kotone 里也一样；这里按和 `crates/kotone-cli/src/mcp.rs` 一样的规则还原成 Kotone 的工具名（点换成下划线、
//   前面加 `kotone_`；两个名字撞成一个时不猜），只在**宿主绑定的那个插件**的工具里找（页面说自己是谁不算数）；
// - 结果：插件工具的结果（`content` / `structuredContent` / `ui`）照 MCP 的 CallToolResult 交给 App，
//   和 `kotone.exe mcp` 给外部宿主的一样。
// 浏览器预览（dev:web）用 pluginsMock：沙盒代理页和 App 由 Vite 开发服务器在另一个源上给（vite.config.ts）。
import { invoke } from "@tauri-apps/api/core";
import { get } from "svelte/store";
import { isTauri } from "./ipc";
import * as pluginsMock from "./ipc/pluginsMock";
import { listPlugins, pluginCall, pluginsStore, type PluginInfo, type PluginToolResult } from "./plugins";

/** 资源的 `_meta.ui`（MCP Apps `McpUiResourceMeta`）。 */
export interface AppResourceUi {
  csp?: { connectDomains?: string[]; resourceDomains?: string[]; frameDomains?: string[]; baseUriDomains?: string[] };
  prefersBorder?: boolean;
}

/** 打开一个 App 要的东西（后端 `plugin_app`）。 */
export interface AppHandle {
  plugin: string;
  uri: string;
  /** 回环代理上的沙盒代理页（`http://127.0.0.1:<端口>/<密钥>/sandbox/<插件>/<页面>`）。 */
  sandboxUrl: string;
  ui: AppResourceUi;
}

/**
 * 打开一个插件页面的 App；插件或数据开关关着、页面不是 App 时报错。`plugin`：知道是哪个插件的页面时写上——第三方插件的
 * `ui://` 地址不限于 `ui://kotone/`，两个开着的服务器给了同一个地址时，后端不写明就不猜（`plugins/host/apps.rs` 的 `remote_owner`）。
 */
export async function openApp(uri: string, plugin?: string | null): Promise<AppHandle> {
  if (!isTauri) return pluginsMock.pluginApp(uri, plugin);
  return invoke<AppHandle>("plugin_app", plugin ? { uri, plugin } : { uri });
}

/** App 读自己插件的资源（`resources/read` 的 `contents` 一项）。 */
export async function readAppResource(plugin: string, uri: string): Promise<Record<string, unknown>> {
  if (!isTauri) return pluginsMock.pluginResource(plugin, uri);
  return invoke<Record<string, unknown>>("plugin_resource", { plugin, uri });
}

/** Kotone 工具名 → 对外（MCP）的名字（和 mcp.rs 的 `mcp_name` 一样，外部 Agent 已经在用，不能改）。 */
export function mcpToolName(tool: string): string {
  return `kotone_${tool.replaceAll(".", "_")}`;
}

/**
 * App 说的工具名 → 这个插件的 Kotone 工具名。认 MCP 名（`kotone_lol_tier`）和 Kotone 名（`lol.tier`）；
 * 不是这个插件的、只给她不给页面的、两个名字撞成一个的：null（不猜，照 mcp.rs）。
 */
export function resolveAppTool(name: string, plugin: PluginInfo): string | null {
  const tools = plugin.tools.filter((t) => t.visibility.includes("app")).map((t) => t.name);
  if (tools.includes(name)) return name;
  // 第三方插件（MCP 方案第 2 期）的 App 是它的服务器自己的页面，调的是服务器上原来的名字：在 Kotone 里是 `<插件 id>.<原名>`
  const prefixed = `${plugin.manifest.id}.${name}`;
  if ("remote" in plugin && tools.includes(prefixed)) return prefixed;
  const matches = tools.filter((t) => mcpToolName(t) === name);
  return matches.length === 1 ? matches[0] : null;
}

/** 插件信息（清单还没读过就读一次）。 */
export async function pluginInfo(id: string): Promise<PluginInfo | null> {
  let list = get(pluginsStore);
  if (!list.length) list = await listPlugins();
  return list.find((p) => p.manifest.id === id) ?? null;
}

/** MCP 的 CallToolResult。 */
export interface CallToolResult {
  content: { type: "text"; text: string }[];
  structuredContent?: Record<string, unknown>;
  isError?: boolean;
  _meta?: Record<string, unknown>;
  [key: string]: unknown;
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** 插件工具的结果 → CallToolResult（`content` 只有给模型的那份，`structuredContent` 是页面的数据）。 */
export function toCallToolResult(result: PluginToolResult): CallToolResult {
  const text = typeof result.content === "string" ? result.content : JSON.stringify(result.content ?? null);
  const out: CallToolResult = { content: [{ type: "text", text }] };
  if (isObject(result.structuredContent)) out.structuredContent = result.structuredContent;
  if (result.ui?.uri) out._meta = { ui: { resourceUri: result.ui.uri } };
  return out;
}

/** 页面跑本插件自带的自动化时调的名字（和后端 `automation::grants::PAGE_RUN` 一样；`kotone.` 开头插件起不了）。 */
export const PAGE_RUN_AUTOMATION = "kotone.automation.run";

/**
 * App 调工具：只调宿主绑定的插件（`plugin`，按 iframe 记的）的、给页面的工具。后端还会再查一遍
 * （调用方是这个插件 `Caller::Plugin`：别的插件的、不给页面的都拒）。不认识的名字抛错（App 收到 JSON-RPC 错误）。
 */
export async function callAppTool(plugin: string, name: string, args: Record<string, unknown>): Promise<CallToolResult> {
  // 跑本插件自带的一条自动化（ADR 066 / 067：`{automation: "<id>"}`，后端核对是不是这个插件带的；记为玩家在页面上点的，两档和
  // 每天的上限照插件那一行）
  if (name === PAGE_RUN_AUTOMATION) return toCallToolResult(await withMessage(pluginCall(plugin, name, args)));
  const info = await pluginInfo(plugin);
  const tool = info ? resolveAppTool(name, info) : null;
  if (!tool) throw new Error(`the ${plugin} app cannot call ${name}`);
  return toCallToolResult(await withMessage(pluginCall(plugin, tool, args)));
}

/**
 * 后端的命令出错时回的是一句话（字符串，不是 Error）：照原样包成 Error 再交给 AppBridge——它只认 `error.message`，字符串会变成
 * “Internal error”，App 就看不到原因了（例如同传首页要分出“今天叫她的次数用完了”`LIMIT_REACHED：…`、“听哪个程序要写进程名”）。
 */
async function withMessage<T>(call: Promise<T>): Promise<T> {
  try {
    return await call;
  } catch (error) {
    throw error instanceof Error ? error : new Error(typeof error === "string" ? error : JSON.stringify(error));
  }
}

/**
 * App 能打开的 Kotone 自己的设置页（`ui://kotone/settings/<分页>`，第 4 步 5b）：一小张白名单，分两层（第 4 步 6b 审查）。
 * - [`APP_SETTINGS_LINKS`]：所有插件（第三方也一样）都能开的——「设置 → 权限」（原神页面上“去「设置 → 权限」”打开允许自动化输入）；
 * - [`OWN_APP_SETTINGS_LINKS`]：只有 Kotone 自己带的插件（内置，[`isKotoneOwnPlugin`]）能开的——「设置 → API 连接」（同传首页上她的
 *   模型还没填 Key 时“去「设置 → API 连接」”）、「设置 → 模型」（同传首页上“换识别”——用哪个语音识别只在这一个地方换）。第三方
 *   插件的 App 开它们回错误（这两页管 Key 和模型，不让别人写的页面把玩家往那里带）。
 * 别的 Kotone 页面不让 App 打开。
 */
export const APP_SETTINGS_LINKS = ["permissions"] as const;
export const OWN_APP_SETTINGS_LINKS = ["connections", "models", "call"] as const;
export type AppSettingsLink = (typeof APP_SETTINGS_LINKS)[number] | (typeof OWN_APP_SETTINGS_LINKS)[number];

/** 是不是 Kotone 自己带的插件（编进 Kotone 的内置插件：`plugins_list` 里没有 `remote`，后端 `plugins::list` 给内置插件写 `about`、
 * 给第三方插件写 `remote`）。不知道是谁（清单里找不到）时不算。 */
export function isKotoneOwnPlugin(plugin: PluginInfo | null | undefined): boolean {
  return !!plugin && !(plugin as { remote?: unknown }).remote;
}

/** App 让宿主打开一个链接：外链交给系统浏览器；本插件的 `ui://kotone/<插件>/<页面>?参数` 或 `ui://<插件>/<页面>?参数` 在 Kotone 里打开；白名单里的 Kotone
 * 设置页在 Kotone 里切过去（[`APP_SETTINGS_LINKS`] 谁都行，[`OWN_APP_SETTINGS_LINKS`] 只有 `own`——Kotone 自己带的插件）。 */
export function parseAppLink(url: string, plugin: string, own: boolean): { kind: "external"; url: string } | { kind: "page"; uri: string; params: Record<string, string> }
  | { kind: "settings"; tab: AppSettingsLink } | null {
  const settings = /^ui:\/\/kotone\/settings\/([a-z-]+)$/.exec(url)?.[1];
  if (settings !== undefined) {
    const allowed: readonly string[] = own ? [...APP_SETTINGS_LINKS, ...OWN_APP_SETTINGS_LINKS] : APP_SETTINGS_LINKS;
    return allowed.includes(settings) ? { kind: "settings", tab: settings as AppSettingsLink } : null;
  }
  const escaped = plugin.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const page = new RegExp(`^(ui://(?:kotone/)?${escaped}/[a-z0-9-]+)(?:\\?(.*))?$`).exec(url);
  if (page) return { kind: "page", uri: page[1], params: Object.fromEntries(new URLSearchParams(page[2] ?? "")) };
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "https:" || parsed.protocol === "http:") return { kind: "external", url: parsed.href };
  } catch {
    // 不是网址
  }
  return null;
}

/** App 要下载的一项（MCP Apps `ui/download-file` 的 `contents` 一项：内嵌的资源，文字或 base64）。 */
export interface AppDownload {
  type: string;
  resource?: { uri?: string; mimeType?: string; text?: string; blob?: string };
}

/** 浏览器预览里 App 下载过的文件（测试看导出了什么）：`window.__kotoneAppDownloads`。 */
const downloads: { plugin: string; name: string; text: string | null; base64: string | null }[] = typeof window !== "undefined"
  ? ((window as unknown as { __kotoneAppDownloads?: typeof downloads }).__kotoneAppDownloads ??= [])
  : [];

/**
 * App 要把文件存下来（`ui/download-file`）：桌面端弹保存对话框（文件名是 App 给的），玩家选了地方才写（`plugin_save_download`，
 * App 自己碰不到路径）；浏览器预览里照浏览器的下载。只认内嵌的资源（`resource`），链接（`resource_link`）不替 App 去取。
 * 玩家取消了、有认不得的项时回 false（App 收到 `isError`）。
 */
export async function saveAppDownload(plugin: string, contents: AppDownload[]): Promise<boolean> {
  if (!contents.length) return false;
  for (const item of contents) {
    const res = item.type === "resource" ? item.resource : undefined;
    if (!res || (typeof res.text !== "string" && typeof res.blob !== "string")) return false;
  }
  for (const item of contents) {
    const res = item.resource!;
    const raw = (res.uri ?? "").split("/").pop() ?? "";
    let name = raw;
    try { name = decodeURIComponent(raw); } catch { /* 照原样 */ }
    name = name.replace(/[\\/:*?"<>|]/g, "_").trim() || "download";
    const text = typeof res.text === "string" ? res.text : null;
    const base64 = text === null ? (res.blob ?? "") : null;
    if (!isTauri) {
      // 测试可以放 `window.__kotoneAppDownloadHold`（一个 Promise）：当作保存对话框还开着，等它好了才存（测“同一时间只认一个”）
      const hold = (window as unknown as { __kotoneAppDownloadHold?: Promise<unknown> }).__kotoneAppDownloadHold;
      if (hold) await hold;
      downloads.push({ plugin, name, text, base64 });
      const blob = text !== null
        ? new Blob([text], { type: res.mimeType ?? "text/plain" })
        : new Blob([Uint8Array.from(atob(base64 ?? ""), (c) => c.charCodeAt(0))], { type: res.mimeType ?? "application/octet-stream" });
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = name;
      link.click();
      setTimeout(() => URL.revokeObjectURL(url), 1_000);
      continue;
    }
    const { save } = await import("@tauri-apps/plugin-dialog");
    const extension = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1) : "";
    const path = await save({ defaultPath: name, filters: extension ? [{ name: extension.toUpperCase(), extensions: [extension] }] : undefined });
    if (!path) return false;
    await invoke<number>("plugin_save_download", text !== null ? { path, text } : { path, base64 });
  }
  return true;
}
