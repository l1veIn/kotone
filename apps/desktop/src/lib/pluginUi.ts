// 插件页面的登记（ADR 038）：每个内置插件在 plugins/<id>/ui/index.ts 里给出它的图标、页面和游戏配置页里的小节，
// 这里按插件 id 列出来（一期都是内置插件，编译在一起；和桌面端 `plugins.rs` 的 registry 一一对应）。
//
// 左侧栏底部的一小块、聊天输入框上面的一条（以前网易云的小播放条、登录横条）第 4 步 4b 删了：侧栏底部是清单 `[sidebar]`
// 的固定位置（$lib/sidebarApp），网易云“要登录”的横条没有了（登录过期走插件自带自动化的卡片）。
//
// 页面照 MCP Apps：每个 `ui://kotone/<插件>/<页面>` 一个视图，同一个页面两种尺寸——聊天里的卡片（小、只读快照，
// 她那一刻看到的样子）和完整页面（右侧栏、左侧栏的插件页里，能操作、会刷新）。宿主给页面一座桥（PluginBridge）：
// 调本插件的工具（MCP Apps 的 callTool）、跳到本插件的另一个页面。
// Kotone 自己画的卡片（不是插件的，例如她的后台的事放的一行一行的卡片 `ui://kotone/companion/lines`）也登记在这里（KOTONE_VIEWS），
// 聊天卡片和右侧栏照同一条路显示。以前同传推送的“这局的同传”卡片（`ui://kotone/interpreter/lines`，第 4 步 6c 随推送删）在旧对话里
// 照同传插件的 `bridge.oldPages` 落到这一种（数据一样是一行一行的）。
import type { Component } from "svelte";
import type { Settings } from "./ipc/contracts";
import { get } from "svelte/store";
import { pluginsStore, type PluginInfo, type PluginToolResult } from "./plugins";
import lol from "$plugins/lol/ui/index";
import { m } from "./paraglide/messages.js";
import CardLines from "./agentChat/CardLines.svelte";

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
export interface PluginGameSectionProps {
  plugin: PluginInfo;
  /** 正在编辑的游戏配置 id。 */
  gameId: string;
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

/** 一个页面拿到的东西：地址、参数、数据（structuredContent；null = 页面自己去读）、桥。 */
export interface PluginViewProps {
  uri: string;
  params: Record<string, unknown>;
  data: unknown;
  bridge: PluginBridge;
}

export interface PluginView {
  /**
   * 这个页面是插件给的 MCP App（独立的 HTML，ADR 039 D5）：宿主在 McpAppFrame 里显示它（完整页面 = fullscreen，
   * 聊天卡片 = inline），`page` / `card` 不用写。
   */
  app?: boolean;
  /** 完整页面（Svelte，编进宿主）。 */
  page?: Component<PluginViewProps>;
  /** 聊天里的卡片（小、只读快照）；没有就不出卡片（App 的页面一直有卡片）。 */
  card?: Component<PluginViewProps>;
  /** 标题（右侧栏的标签、卡片头）。 */
  title: () => string;
  /** 卡片头、右侧栏的标题用卡片自己带的名字（推送的 `card.title`，例如她派后台的事时写的“这局的同传”）；没带才用 `title()`。 */
  cardTitle?: boolean;
}

export interface PluginUi {
  /** 左侧栏和插件列表里的图标。走插件桥的内置插件不登记在这里：宿主用走桥插件统一的。 */
  icon?: Component;
  /** 插件的 App：左侧栏「插件」里点卡片打开，占满内容区，用插件自己的界面（宿主只给顶上“← 插件”一条）。走插件桥的内置插件不写：
   * 宿主放它清单里的页面（$lib/mcpServers 的 BRIDGE_UI）。 */
  page?: Component<PluginPageProps>;
  /**
   * 插件的设置（数据开关、风险提示、插件自己的偏好），宿主的 Svelte 页面。登记了，插件页顶栏“← 插件 · 名字”旁边就有
   * 一个“设置”按钮打开它（插件的 App 是 MCP App 时，App 里不放设置：别的宿主没有 Kotone 的设置）。
   */
  settings?: Component<PluginPageProps>;
  /** 游戏配置页里，挂在这个游戏上的插件给的小节（照 VS Code 的“按语言的设置”）。 */
  gameSection?: Component<PluginGameSectionProps>;
  /** 带游戏中心适配器的插件：现在报不报这个游戏的阶段和局内的事（游戏配置页的“游戏事件”用）。 */
  adapterOn?: (settings: Settings | null | undefined, plugin: PluginInfo) => boolean;
  /** 适配器关着时游戏配置页上的一句说明。 */
  eventsOffNote?: () => string;
  /** 按 `ui://` 地址的页面（照 MCP Apps 的 `_meta.ui.resourceUri`）。 */
  views?: Record<string, PluginView>;
  /** 聊天里工具那一行的名字（`lol.scout` → “查这局的战绩”）。 */
  toolLabels?: Record<string, () => string>;
  /**
   * 还没走插件桥的插件，它自带的自动化放的卡片写的新地址（ADR 068 `ui://<插件 id>/cards/…`）→ 静态表里接住它的旧页面（`views` 的
   * 地址，数据一样）。上了插件桥（换成插件的 MCP App）那一期删（第 4 步 8b-1 起英雄联盟“我阵亡时看对面装备”的卡片，8d 删）。
   */
  newPages?: Record<string, string>;
  /**
   * 走插件桥的插件的整页（清单 `[[pages]]`）→ 开这一页的工具。工具的 `page` 是它的结果卡片（清单 `result_card`），她 `ui.open` 一个
   * 整页、带了参数没带数据时，宿主照这张表替页面调工具再推过去（以前旧地址的页面就是工具的 `page`）。第 4 步 8d-2b 英雄联盟的过渡：
   * 清单里还没有“页面由哪个工具开”这一格，8d-3 / ADR 068 收尾时定。
   */
  pageTools?: Record<string, string>;
}

export const PLUGIN_UI: Record<string, PluginUi> = { lol };

/** 有页面的插件 id（「插件」里卡片的顺序）。 */
export const PLUGIN_IDS: string[] = Object.keys(PLUGIN_UI);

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

/** 某个页面地址的视图（插件和页面都登记过才有；Kotone 自己画的卡片在 [`KOTONE_VIEWS`]）。 */
export function viewOf(uri: string): { plugin: string; view: PluginView } | null {
  if (isKotoneView(uri)) return { plugin: KOTONE_VIEWS[uri].owner, view: KOTONE_VIEWS[uri].view };
  const plugin = pluginOfUri(uri);
  const view = plugin ? PLUGIN_UI[plugin]?.views?.[uri] : undefined;
  return plugin && view ? { plugin, view } : null;
}

/**
 * 走插件桥的插件的 MCP App 页面（ADR 066：`ui://<插件 id>/…`，第三方插件的、以后迁过来的内置插件的）：宿主不靠上面那张静态表，
 * 一律交给 McpAppFrame（聊天里 inline，点开 fullscreen，悬浮窗和游戏里只显示卡片的摘要）。还在静态表里的老页面
 * （`ui://kotone/<插件>/<页面>`）照旧（ADR 068 一个个迁）。
 */
export function isBridgeAppUri(uri: string): boolean {
  return uri.startsWith("ui://") && !uri.startsWith("ui://kotone/") && uri.length > "ui://".length;
}

/** 走插件桥的插件的页面标题：插件列表里它给的页面（第三方插件是服务器 `resources/list` 里的，走插件桥的内置插件是 `bridge.pages`）；
 * 找不到时 null。 */
export function bridgeAppTitle(uri: string, plugins: PluginInfo[]): string | null {
  for (const plugin of plugins ?? []) {
    const own = plugin as { remote?: { pages?: { uri: string; title: string }[] }; bridge?: BuiltinBridge };
    const page = (own.remote?.pages ?? own.bridge?.pages)?.find((p) => p.uri === uri) ?? own.bridge?.cards?.find((c) => c.uri === uri);
    if (page?.title) return page.title;
  }
  return null;
}

/** 走插件桥的内置插件（`plugins_list` 每项的 `bridge`，后端 `builtin::describe`）：翻译、清单里的页面、是不是游戏库。 */
export interface BuiltinBridge {
  i18n?: { default?: string | null; messages?: Record<string, Record<string, string>> } | null;
  pages: { uri: string; title: string }[];
  /** 清单里的卡片（`[[cards]]`，第 4 步 7b）：她调工具的结果用插件的卡片显示时（CS2 的“这一局”），卡片头上一行写它的名字。 */
  cards?: { uri: string; title: string }[];
  /** 声明了游戏信号的那个（游戏库）：侧栏「游戏列表」放它的页面。 */
  library: boolean;
  /** 页面还在外壳里时的旧地址 → 现在的（第 4 步 3c 游戏语音：`ui://kotone/game-voice/home` → `ui://game-voice/home`）。 */
  oldPages?: Record<string, string>;
  /** 工具的显示名（清单 `[[tools]] title`，读进来时照 `i18n` 换成界面语言的，`pluginI18n.localizePlugins`）。 */
  tools?: { name: string; title: string }[];
  /** 清单的 `[sidebar]`（ADR 066 侧栏的固定位置；第 4 步 4b 网易云的小播放条）：左侧栏底部放的小页面。 */
  sidebar?: { uri: string } | null;
}

export function bridgeOf(plugin: PluginInfo | null | undefined): BuiltinBridge | null {
  return (plugin as { bridge?: BuiltinBridge } | null | undefined)?.bridge ?? null;
}

/** 内置插件的页面搬进插件以后（ADR 068），旧地址（她的 `ui.open`、以前对话里的卡片记着的 `ui://kotone/<插件>/<页面>`）现在是哪个插件的
 * 哪个地址（走插件桥的内置插件的 `bridge.oldPages`，后端 `builtin::describe`）；不是旧地址时 null。后端的 `ui.open` 也照这张表改。
 * 还没走插件桥的插件反过来：新地址先由静态表里的旧页面接住（插件的 `newPages`）。 */
export function movedPage(uri: string, plugins: PluginInfo[]): { uri: string; plugin: string } | null {
  for (const [id, ui] of Object.entries(PLUGIN_UI)) {
    const old = ui.newPages?.[uri];
    if (old) return { uri: old, plugin: id };
  }
  for (const plugin of plugins ?? []) {
    const moved = bridgeOf(plugin)?.oldPages?.[uri];
    if (moved) return { uri: moved, plugin: plugin.manifest.id };
  }
  return null;
}

/** 插件工具在聊天里、后台的事、「设置 → 权限」里的名字；不是插件的工具（或没写）时 null。先看还在静态表里的内置插件（`toolLabels`），
 * 再看走插件桥的插件清单里工具的 `title`（`bridge.tools`，已经照插件自己的 messages/ 换成界面语言的）。工具名的前缀不一定是插件 id。
 * 改过名的旧工具（游戏语音以前的 `voice_chat.*`，旧对话里还有）照 `agent.ts` 里 `game.*` 的先例在 `toolLabels` 里留中文名。 */
export function pluginToolLabel(tool: string, plugins: PluginInfo[] = get(pluginsStore)): string | null {
  for (const ui of Object.values(PLUGIN_UI)) {
    const label = ui.toolLabels?.[tool];
    if (label) return label();
  }
  for (const plugin of plugins ?? []) {
    const title = bridgeOf(plugin)?.tools?.find((t) => t.name === tool)?.title;
    if (title) return title;
  }
  return null;
}
