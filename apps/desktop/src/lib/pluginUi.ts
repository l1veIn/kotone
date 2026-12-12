// 插件页面（ADR 038 / 066）：以前每个内置插件在 plugins/<id>/ui/index.ts 里给出它的图标、页面和游戏配置页里的小节，这里有一张按插件 id
// 登记的表 `PLUGIN_UI`。第 4 步 8e 起内置插件全都走插件桥（最后一个英雄联盟的页面也交给宿主通用的插件页 BridgePluginPage），9e-1
// 收掉了那张表：宿主只认清单（ADR 066），插件页里放什么照插件列表定（$lib/mcpServers 的 `pluginUiOf`：第三方 REMOTE_UI、走插件桥的
// 内置插件 BRIDGE_UI），外壳里不写哪个插件的特例。
//
// 左侧栏底部的一小块、聊天输入框上面的一条（以前网易云的小播放条、登录横条）第 4 步 4b 删了：侧栏底部是清单 `[sidebar]`
// 的固定位置（$lib/sidebarApp），网易云“要登录”的横条没有了（登录过期走插件自带自动化的卡片）。
//
// 页面照 MCP Apps：每个 `ui://kotone/<插件>/<页面>` 一个视图，同一个页面两种尺寸——聊天里的卡片（小、只读快照，
// 她那一刻看到的样子）和完整页面（右侧栏、左侧栏的插件页里，能操作、会刷新）。宿主给页面一座桥（PluginBridge）：
// 调本插件的工具（MCP Apps 的 callTool）、跳到本插件的另一个页面。
// Kotone 自己画的卡片（不是插件的，例如她的后台的事放的一行一行的卡片 `ui://kotone/companion/lines`）登记在这里（KOTONE_VIEWS），
// 聊天卡片和右侧栏照同一条路显示。以前同传推送的“这局的同传”卡片（`ui://kotone/interpreter/lines`，第 4 步 6c 随推送删）在旧对话里
// 照同传插件的 `bridge.oldPages` 落到这一种（数据一样是一行一行的）。
import type { Component } from "svelte";
import type { RemoteInfo } from "./mcpServers";
import { get } from "svelte/store";
import { pluginsStore, type PluginInfo, type PluginToolResult } from "./plugins";
import { m } from "./paraglide/messages.js";
import CardLines from "./agentChat/CardLines.svelte";
import { movedMarketPage } from "./pluginMigrations";

export interface PluginPageProps {
  plugin: PluginInfo;
  /** 这次打开在 App 的哪里（「去看看」的位置、`openTarget({ page: "plugin", id, params })`）；`n` 每次打开都变。 */
  open?: { params: Record<string, unknown>; n: number } | null;
  /** 打开插件的设置（插件登记了 `settings` 才有；插件页顶栏的“设置”按钮也是它）。 */
  openSettings?: () => void;
}

/** 插件设置页的地址（`ui://kotone/<插件>/settings`）：App 里的“去设置”链接指向它，宿主打开插件页的设置。 */
export function settingsUri(plugin: string): string {
  return `ui://kotone/${plugin}/settings`;
}

/** 宿主给页面的桥（照 MCP Apps 的 App bridge）。 */
export interface PluginBridge {
  /** 调本插件的工具（只给页面用的也能调）。 */
  call(tool: string, args?: Record<string, unknown>): Promise<PluginToolResult>;
  /** 跳到本插件的另一个页面（在同一处打开，能返回）。`data` 有了就不用页面自己再读。 */
  openPage(uri: string, params?: Record<string, unknown>, data?: unknown): void;
  /** 记下这一页现在的样子（例如搜了别的英雄）：返回到这一页时照这样显示，不重新读。 */
  replace(params: Record<string, unknown>, data: unknown): void;
}

/** 页面参数里的这一项表示数据是页面自己查的（不是她那一刻查的快照）。调工具前要去掉。 */
export const FROM_PAGE = "_fromPage";

/** 悬浮小窗给下方插件卡片的宿主标记。 */
export const FLOATING_PLUGIN_APP = Symbol("kotone.floatingPluginApp");
/** 悬浮小窗当前是否处于展开/可见状态的响应式 getter（小窗隐藏或收起时卸载 iframe 省内存）。 */
export const FLOATING_PLUGIN_ACTIVE = Symbol("kotone.floatingPluginActive");

/** 一个页面拿到的东西：地址、参数、数据（structuredContent；null = 页面自己去读）、桥。 */
export interface PluginViewProps {
  uri: string;
  params: Record<string, unknown>;
  data: unknown;
  bridge: PluginBridge;
}

/** Kotone 自己画的视图（[`KOTONE_VIEWS`]）。插件的页面都是插件给的 MCP App（[`isBridgeAppUri`]，宿主在 McpAppFrame 里显示），
 * 不在这里（9e-1 审查删了以前给 MCP App 页面登记用的 `app`）。 */
export interface PluginView {
  /** 完整页面（Svelte，编进宿主）。 */
  page?: Component<PluginViewProps>;
  /** 聊天里的卡片（小、只读快照）；没有就不出卡片（App 的页面一直有卡片）。 */
  card?: Component<PluginViewProps>;
  /** 标题（右侧栏的标签、卡片头）。 */
  title: () => string;
  /** 卡片头、右侧栏的标题用卡片自己带的名字（推送的 `card.title`，例如她派后台的事时写的“这局的同传”）；没带才用 `title()`。 */
  cardTitle?: boolean;
}

/** 插件页里一个插件的样子（$lib/mcpServers 的 `pluginUiOf` 照插件列表给：第三方 REMOTE_UI、走插件桥的内置插件 BRIDGE_UI）。 */
export interface PluginUi {
  /** 左侧栏和插件列表里的图标。 */
  icon?: Component;
  /** 插件的 App：左侧栏「插件」里点卡片打开，占满内容区（宿主只给顶上“← 插件”一条）。 */
  page?: Component<PluginPageProps>;
  /**
   * 插件的设置（数据开关、风险提示、插件自己的偏好），宿主的 Svelte 页面。登记了，插件页顶栏“← 插件 · 名字”旁边就有
   * 一个“设置”按钮打开它（插件的 App 是 MCP App 时，App 里不放设置：别的宿主没有 Kotone 的设置）。
   */
  settings?: Component<PluginPageProps>;
}

/** `ui://kotone/<插件>/<页面>` 是哪个插件的；不是插件页面时 null。 */
export function pluginOfUri(uri: string): string | null {
  const match = /^ui:\/\/kotone\/([a-z0-9-]+)\/[a-z0-9-]+$/.exec(uri);
  return match && match[1] !== "settings" ? match[1] : null;
}

/** 一行一行累积的卡片（她的后台的事放的 `card {append}`，后端 companion/agent/cards.rs 的 ROWS_PAGE）。 */
export const COMPANION_LINES = "ui://kotone/companion/lines";

/**
 * Kotone 自己画的卡片（不是哪个插件的页面）：地址 → 谁放的（推送记录里的 `plugin`，例如 `companion` = 她）和视图。聊天里的卡片、点开后
 * 右侧栏里的页面和插件的静态视图走同一条路（[`viewOf`]），只是不算插件：不调工具、不记“玩家在插件页面上点了”、她的 `ui.open` 打不开
 * （没有数据就没有可看的）。第 4 步 6b 审查：一行一行累积的卡片（[`COMPANION_LINES`]）。
 */
const KOTONE_VIEWS: Record<string, { owner: string; view: PluginView }> = {
  [COMPANION_LINES]: { owner: "companion", view: { card: CardLines, page: CardLines, title: () => m.chat_card_lines_title(), cardTitle: true } },
};

/** 是不是 Kotone 自己画的卡片（[`KOTONE_VIEWS`]）。 */
export function isKotoneView(uri: string): boolean {
  return Object.prototype.hasOwnProperty.call(KOTONE_VIEWS, uri);
}

/** 某个页面地址的宿主自己画的视图：只有 Kotone 自己画的卡片（[`KOTONE_VIEWS`]）。插件的页面都是插件给的 MCP App（[`isBridgeAppUri`]，
 * 9e-1 收掉了按插件 id 登记 Svelte 视图的静态表）。 */
export function viewOf(uri: string): { plugin: string; view: PluginView } | null {
  return isKotoneView(uri) ? { plugin: KOTONE_VIEWS[uri].owner, view: KOTONE_VIEWS[uri].view } : null;
}

/**
 * 插件的 MCP App 页面（ADR 066：`ui://<插件 id>/…`，走插件桥的内置插件和第三方插件的）：一律交给 McpAppFrame（聊天里 inline，
 * 点开 fullscreen，悬浮窗和游戏里只显示卡片的摘要）。`ui://kotone/…` 是 Kotone 自己的（设置页、[`KOTONE_VIEWS`]），内置插件以前的
 * 旧地址照 `bridge.oldPages` 换成现在的（[`movedPage`]）。
 */
export function isBridgeAppUri(uri: string): boolean {
  return uri.startsWith("ui://") && !uri.startsWith("ui://kotone/") && uri.length > "ui://".length;
}

/** 走插件桥的插件的页面标题：插件列表里它给的页面（第三方插件是服务器 `resources/list` 里的，走插件桥的内置插件是 `bridge.pages`）；
 * 找不到时 null。 */
export function bridgeAppTitle(uri: string, plugins: PluginInfo[]): string | null {
  for (const plugin of plugins ?? []) {
    const own = plugin as { remote?: RemoteInfo; bridge?: BuiltinBridge };
    const ui = own.remote ?? own.bridge;
    const page = ui?.pages?.find((p) => p.uri === uri) ?? ui?.cards?.find((c) => c.uri === uri);
    if (page?.title) return page.title;
  }
  return null;
}

/** 走插件桥的内置插件（`plugins_list` 每项的 `bridge`，后端 `builtin::describe`）：翻译、清单里的页面、是不是游戏库。 */
export interface BuiltinBridge {
  i18n?: { default?: string | null; messages?: Record<string, Record<string, string>> } | null;
  /** 清单里的整页；`needs` 是要开着的数据开关（第 4 步 8e：关着时插件页说要打开哪个）。 */
  pages: { uri: string; title: string; needs?: string[] }[];
  /** 清单里的卡片（`[[cards]]`，第 4 步 7b）：她调工具的结果用插件的卡片显示时（CS2 的“这一局”），卡片头上一行写它的名字。
   * `page`：在悬浮窗里点开它（那里只有摘要）时进插件页的哪一页（第 4 步 8e，英雄联盟的开局战绩）。 */
  cards?: { uri: string; title: string; page?: string }[];
  /** 页面自己带导航（清单 `[ui] app_nav`，第 4 步 8e）：插件页不画一排页面的切换。 */
  appNav?: boolean;
  /** 页面占满可视区并在内部自己滚（清单 `[ui] fill`）：外层宿主不滚动、避免双滚动条。 */
  fill?: boolean;
  /** 声明的热键（清单 `[[resources]] kind = "hotkey"`，第 4 步 8e）：插件页「设置」里每个一行“去绑键”。 */
  hotkeys?: { id: string; label: string; description: string }[];
  /** 声明了游戏信号的那个（游戏库）：侧栏「游戏库」放它的页面。 */
  library: boolean;
  /** 页面还在外壳里时的旧地址 → 现在的（第 4 步 3c 游戏语音：`ui://kotone/game-voice/home` → `ui://game-voice/home`）。 */
  oldPages?: Record<string, string>;
  /** 工具的显示名（清单 `[[tools]] title`，读进来时照 `i18n` 换成界面语言的，`pluginI18n.localizePlugins`）。 */
  tools?: { name: string; title: string }[];
  /** 清单的 `[sidebar]`（ADR 066 侧栏的固定位置；第 4 步 4b 网易云的小播放条）：左侧栏底部放的小页面。 */
  sidebar?: { uri: string } | null;
  /** 聊天页「准备好了吗」里给这个插件一行（第 4 步 9e-1，后端内置插件表的 `ready_source`）：插件开着、`source` 这个数据开关开着才算好。 */
  ready?: { source: string } | null;
  /** 替玩家往游戏聊天里发的工具（副作用标了 `input`，第 4 步 9e-1）：聊天里那一行折叠时写发出去的字。 */
  typesIntoGames?: string[];
}

export function bridgeOf(plugin: PluginInfo | null | undefined): BuiltinBridge | null {
  return (plugin as { bridge?: BuiltinBridge } | null | undefined)?.bridge ?? null;
}

/** 内置插件的页面搬进插件以后（ADR 068），旧地址（她的 `ui.open`、以前对话里的卡片记着的 `ui://kotone/<插件>/<页面>`）现在是哪个插件的
 * 哪个地址（内置插件看 `bridge.oldPages`，已独立发布的看历史映射）；不是旧地址时 null。 */
export function movedPage(uri: string, plugins: PluginInfo[]): { uri: string; plugin: string } | null {
  for (const plugin of plugins ?? []) {
    const moved = bridgeOf(plugin)?.oldPages?.[uri];
    if (moved) return { uri: moved, plugin: plugin.manifest.id };
  }
  return movedMarketPage(uri);
}

/** 这个工具是不是走插件桥的插件替玩家往游戏聊天里发的（`bridge.typesIntoGames`）。 */
export function pluginTypesIntoGames(tool: string, plugins: PluginInfo[] = get(pluginsStore)): boolean {
  return (plugins ?? []).some((plugin) => bridgeOf(plugin)?.typesIntoGames?.includes(tool));
}

/** 插件工具在聊天里、后台的事、「设置 → 权限」里的名字；不是插件的工具（或没写）时 null：走插件桥的插件清单里工具的 `title`
 * （`bridge.tools`，已经照插件自己的 messages/ 换成界面语言的）。工具名的前缀不一定是插件 id。（9e-1 以前先看静态表里的
 * `toolLabels`，那张表 8e 起是空的。） */
export function pluginToolLabel(tool: string, plugins: PluginInfo[] = get(pluginsStore)): string | null {
  for (const plugin of plugins ?? []) {
    const title = bridgeOf(plugin)?.tools?.find((t) => t.name === tool)?.title;
    if (title) return title;
  }
  return null;
}
