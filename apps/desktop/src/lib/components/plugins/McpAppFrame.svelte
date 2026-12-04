<script lang="ts" module>
  import type { McpUiStyles } from "@modelcontextprotocol/ext-apps/app-bridge";

  /** 有 App 框正在问玩家开不开外部链接（全部 App 框共用：同一时间只问一个）。 */
  let linkAsking = false;

  /** 有 App 正在存文件（`ui/download-file`，全部 App 框共用：同一时间只认一个，保存对话框开着时再来的回 isError）。 */
  let downloading = false;

  /** 关掉前等 App 回 `ui/resource-teardown` 最多多久（App 不回就照样关）。 */
  const TEARDOWN_MS = 1_500;

  /** 正在关的 App 暂放的地方（页面外、看不见、不挡鼠标）：iframe 挪过来（`moveBefore` 挪了不重新加载）等它回 teardown。 */
  function teardownDock(): HTMLElement {
    let dock = document.querySelector<HTMLElement>("[data-mcp-app-teardown-dock]");
    if (!dock) {
      dock = document.createElement("div");
      dock.setAttribute("data-mcp-app-teardown-dock", "");
      dock.setAttribute("aria-hidden", "true");
      dock.style.cssText = "position:fixed;left:-10000px;top:0;width:1px;height:1px;overflow:hidden;pointer-events:none;visibility:hidden";
      document.body.appendChild(dock);
    }
    return dock;
  }

  /**
   * 宿主信息里的 `styles.variables`（MCP Apps 的标准 CSS 变量名，ADR 066：Kotone 承诺长期不改名）：从 Kotone 现在的配色
   * 现算（换主题、换配色都跟着变）。只给这些名字，值是具体的颜色、字体（App 那边没有 Kotone 的变量）。
   */
  export function hostStyles(root: HTMLElement = document.documentElement): McpUiStyles {
    const css = getComputedStyle(root);
    const token = (name: string) => css.getPropertyValue(name).trim();
    const tint = (name: string, percent: number) => (token(name) ? `color-mix(in srgb, ${token(name)} ${percent}%, transparent)` : "");
    const out: Record<string, string> = {
      "--color-background-primary": token("--background"),
      "--color-background-secondary": token("--card"),
      "--color-background-tertiary": token("--muted"),
      "--color-background-inverse": token("--foreground"),
      "--color-background-ghost": "transparent",
      "--color-background-info": tint("--info", 12),
      "--color-background-danger": tint("--destructive", 12),
      "--color-background-success": tint("--success", 12),
      "--color-background-warning": tint("--warning", 14),
      "--color-background-disabled": token("--muted"),
      "--color-text-primary": token("--foreground"),
      "--color-text-secondary": token("--muted-foreground"),
      "--color-text-tertiary": token("--muted-foreground"),
      "--color-text-inverse": token("--background"),
      "--color-text-ghost": token("--muted-foreground"),
      "--color-text-info": token("--info"),
      "--color-text-danger": token("--destructive"),
      "--color-text-success": token("--success"),
      "--color-text-warning": token("--warning"),
      "--color-text-disabled": token("--muted-foreground"),
      "--color-border-primary": token("--border"),
      "--color-border-secondary": token("--hairline") || token("--border"),
      "--color-border-tertiary": token("--hairline") || token("--border"),
      "--color-border-inverse": token("--foreground"),
      "--color-border-ghost": "transparent",
      "--color-border-info": token("--info"),
      "--color-border-danger": token("--destructive"),
      "--color-border-success": token("--success"),
      "--color-border-warning": token("--warning"),
      "--color-border-disabled": token("--border"),
      "--color-ring-primary": token("--ring"),
      "--color-ring-secondary": token("--border"),
      "--color-ring-inverse": token("--foreground"),
      "--color-ring-info": token("--info"),
      "--color-ring-danger": token("--destructive"),
      "--color-ring-success": token("--success"),
      "--color-ring-warning": token("--warning"),
      "--font-sans": getComputedStyle(document.body).fontFamily,
      "--font-mono": "ui-monospace, SFMono-Regular, Consolas, monospace",
      "--font-weight-normal": "400",
      "--font-weight-medium": "500",
      "--font-weight-semibold": "600",
      "--font-weight-bold": "700",
      "--font-text-xs-size": "12px",
      "--font-text-sm-size": "14px",
      "--font-text-md-size": "16px",
      "--font-text-lg-size": "18px",
      "--border-radius-xs": "4px",
      "--border-radius-sm": "6px",
      "--border-radius-md": "8px",
      "--border-radius-lg": "12px",
      "--border-radius-xl": "16px",
      "--border-radius-full": "9999px",
      "--border-width-regular": "1px",
    };
    return Object.fromEntries(Object.entries(out).filter(([, value]) => value)) as McpUiStyles;
  }
</script>

<script lang="ts">
  // 显示一个插件的 MCP App（ADR 039 D5；MCP Apps 规范 2026-01-26）：iframe 指向回环代理上的沙盒代理页（每个插件一个源，
  // 和 Kotone 的页面、IPC 隔开），用 ext-apps 的 AppBridge（锁 2.1.0）和 App 说话。
  //
  // 握手严格照规范（吸取 ext-apps #671）：沙盒代理页说 ready → 宿主发 sandbox-resource-ready → App 发 ui/initialize →
  // 宿主回宿主上下文 → App 发 initialized；**之后**宿主才推工具的输入和结果、主题和尺寸的变化。
  // - 宿主上下文：主题（亮 / 暗）、语言、显示方式（插件页 = fullscreen，聊天卡片 = inline）、容器尺寸、MCP Apps 的标准 CSS
  //   变量（`styles.variables`，ADR 066，见上面的 hostStyles）；推了结果时带 toolInfo。换主题、换配色时发 host-context-changed
  //   （换语言整个窗口重新加载，App 重新握手时拿到新的语言）；
  // - 关掉前一定先发 ui/resource-teardown（ADR 066）：Svelte 先拿掉 DOM 再跑清理，那时 iframe 已经没了、消息送不到。所以在
  //   拿掉之前（out 过渡，global：上面哪一层被拿掉都算）把 iframe 用 `moveBefore` 挪到页面外的暂放处（挪了不重新加载），
  //   发 teardown、等 App 回（最多 TEARDOWN_MS），再关桥、拿掉 iframe。浏览器没有 `moveBefore` 时照旧尽力发一次。
  //   整个窗口重新加载（换语言）前也尽力发一次（握手完就登记在 $lib/mcpAppTeardown）；窗口直接关掉时不保证送到；
  // - App 调工具：宿主按这个 iframe 是哪个插件的来绑定（后端 `plugin_app` 给的 plugin），只认这个插件给页面的工具，
  //   名字认 `kotone.exe mcp` 对外的那套（$lib/mcpApps）；读资源也只读这个插件的；
  // - 打开链接：外链先在 Kotone 窗口里问玩家（框里写明是哪个插件、哪个网址），点了「打开」才交给系统浏览器，取消回 isError
  //   （规范的“Link opening denied by user”；照 ext-apps AppBridge `onopenlink` 文档的例子，和 Claude 的“Open external link”
  //   确认框：自定义连接器一律先问，正在问时再来的不弹框、直接回 isError，claude.com/docs/connectors/building/mcp-apps/external-links）。
  //   App 不一定是玩家点了才请求（聊天卡片在后台加载着，第三方 App 想调就调），直接打开会把浏览器弹到游戏上面（共享资源评估
  //   第二节第 5 条）。`ui://kotone/<本插件>/<页面>?参数` 是 Kotone 里面的页面，直接打开；白名单里的 Kotone 设置页在 Kotone 里
  //   切过去（不开浏览器、不把窗口拉到前面）：`ui://kotone/settings/permissions` 谁都行（$lib/mcpApps 的 APP_SETTINGS_LINKS，第 4 步
  //   5b：原神“去「设置 → 权限」”），API 连接、模型两页只给 Kotone 自己带的插件（OWN_APP_SETTINGS_LINKS，第 4 步 6b 审查：同传首页），
  //   不在白名单里的回 isError；
  // - 存文件（`ui/download-file`，游戏库的导出）：宿主弹保存对话框（文件名是 App 给的），玩家选了地方才写，取消回 isError；
  //   只认内嵌的内容，不替 App 去取链接（$lib/mcpApps 的 saveAppDownload）。保守起见（第 1e 期审查）**先只开给走插件桥的内置
  //   插件的完整页面**（fullscreen；第三方 App、聊天卡片和小页面（inline）一律回 isError），同一时间只认一个请求，其余回 isError；
  // - 走插件桥的内置插件（游戏库）的宿主信息里多一项 `kotoneCompanion`：伙伴现在的名字（页面上的字写名字，不写死“她”；改名时
  //   发 host-context-changed）。第三方 App 不给；
  // - 请求换显示方式：聊天卡片请求 fullscreen 时在右侧栏打开完整页面，自己还是 inline；pip 先不支持（方案第 4 期映射到覆盖层）；
  // - `ui/message`（替玩家往聊天里发话）：先不给，回 isError（往聊天和她的上下文里放东西是大权力，ADR 039 D3）；
  // - `ui/update-model-context`：第一版不支持（ADR 066），回 JSON-RPC 错误、不存、不进她的上下文（宿主能力里也不声明它）；
  // - inline：进入可视区才加载（长对话里不一下子起一堆 iframe），高度跟 App 报的走；左侧栏底部的小页面（ADR 066 第 3 期，
  //   `SidebarPluginApp`）也是 inline，只是很矮（`maxHeight`，宿主信息的 `containerDimensions.maxHeight` 写明），超出的截掉；
  // - **不在 iframe 里滚**（2026-11-27 rc.14 试玩：“卡片有最大高度，然后就出现了卡片内部一个滚动，小窗一个滚动，这种滚动
  //   嵌套非常不好，很卡而且吃性能”）：iframe 一直是 App 报的整个高度（`scrolling="no"`，里面没有可滚的），滚轮落在卡片上时
  //   滚的是外面（聊天页、小窗的列表；Chromium 把不能滚的 iframe 的滚轮交给外面）。外面这一块再按地方截：聊天页多高显示多高，
  //   只留一个防呆上限 INLINE_CAP，超出底部渐隐 +“展开”；悬浮窗的小窗里最高到列表能放下的（FLOATING_CARD_MAX），超出底部
  //   渐隐 +“在 Kotone 里看完整的”（交给 `onRequestFullscreen`：小窗里是打开 Kotone、定位到这一条）；
  // - 数据变了（推送同一个 key 再推一次，ADR 043 D5）：握手以后把新的结果再推给 App（MCP Apps 的 tool-result 通知可以来
  //   多次，App 照“宿主又推来一个结果”重画），iframe 不重新加载、App 里点到哪还在哪；
  // - 玩家在 App 里点了（第 4 步 4b）：宿主收不到 iframe 里的点击，沙盒代理页替它说一声 `ui/notifications/sandbox-player-click`，
  //   宿主照“玩家在插件页面上点了”记下（notePluginClick，和外壳页面的 `use:pluginClicks` 一样）——网易云的“放”靠它标成玩家开的。
  //   App 和代理页同源、伪造得了，所以只认走插件桥的内置插件（Kotone 自己带的）的，第三方 App 的不认。
  import { getContext, onMount } from "svelte";
  import { get } from "svelte/store";
  import type { AppBridge, McpUiHostContext } from "@modelcontextprotocol/ext-apps/app-bridge";
  import { openExternal } from "$lib/ipc";
  import { openTarget } from "$lib/stores/navigation";
  import { resolvedTheme } from "$lib/appearance/appearanceRuntime";
  import { appearancePreferences } from "$lib/appearance/appearancePreferences";
  import { currentLocale } from "$lib/locale";
  import { registerOpenApp } from "$lib/mcpAppTeardown";
  import { callAppTool, isKotoneOwnPlugin, mcpToolName, openApp, parseAppLink, pluginInfo, readAppResource, saveAppDownload, toCallToolResult, type AppDownload, type CallToolResult } from "$lib/mcpApps";
  import { notePluginClick, pluginCall } from "$lib/plugins";
  import { companionName } from "$lib/stores/companion";
  import { FLOATING_CARD_MAX, type FloatingCardMax } from "$lib/floating";
  import { bridgeOf, FLOATING_PLUGIN_APP, FROM_PAGE, PLUGIN_UI } from "$lib/pluginUi";
  import { isMatchPage } from "$plugins/lol/ui/types";
  import { m } from "$lib/paraglide/messages.js";
  import * as Dialog from "$lib/components/ui/dialog";
  import { Button } from "$lib/components/ui/button";

  let { uri, pluginId = null, displayMode, data = null, params = {}, onOpenPage, onRequestFullscreen, minHeight, maxHeight, onPhase, onSize, eager = false }: {
    /** `ui://kotone/<插件>/<页面>`；第三方插件的是它的服务器给的 `ui://` 地址。 */
    uri: string;
    /** 知道是哪个插件的页面时写上（第三方插件的插件页）：两个服务器给了同一个地址时后端不猜。 */
    pluginId?: string | null;
    /** fullscreen：插件页、右侧栏（宽度占满，高度跟 App 报的走、至少 22rem，外面的页面滚）；inline：聊天卡片（高度跟 App 报的走，不在里面滚；聊天页防呆上限 2000、小窗里到列表放得下的）。 */
    displayMode: "inline" | "fullscreen";
    /**
     * 工具结果给页面的数据（structuredContent）：有就在握手后推给 App。null 而 `params` 有东西（她 `ui.open` 带参数打开、
     * 别处跳过来）时宿主先替 App 调这一页的工具再推（App 照样只认推来的结果）；都没有 = App 自己去取。
     */
    data?: unknown;
    /** 工具的参数（推结果前先推 tool-input）。 */
    params?: Record<string, unknown>;
    /** App 要打开本插件的另一个页面。 */
    onOpenPage?: (uri: string, params: Record<string, unknown>) => void;
    /** 聊天卡片里的 App 请求全屏：宿主在右侧栏打开完整页面。 */
    onRequestFullscreen?: () => void;
    /** inline 的最矮（px，默认 INLINE_MIN）：侧栏底部的小页面更矮。 */
    minHeight?: number;
    /** inline 的最高（px）：侧栏底部的小页面（ADR 066 第 3 期）。写了就告诉 App（`containerDimensions.maxHeight`），超出的截掉、不给“展开”。 */
    maxHeight?: number;
    /** 加载到哪一步了（侧栏底部打不开时整块不显示）。 */
    onPhase?: (phase: "waiting" | "loading" | "ready" | "failed") => void;
    /** App 报了高度（`ui/notifications/size-changed`）：侧栏底部的内置插件小页面报 0 时整块收起来。 */
    onSize?: (height: number) => void;
    /** inline 也一放上就加载（不等进入可视区）：侧栏底部的小页面（收起来时看不见，也要先跑起来才知道有没有东西要显示）。 */
    eager?: boolean;
  } = $props();

  const inFloating = getContext<boolean | undefined>(FLOATING_PLUGIN_APP);
  /** 悬浮窗的小窗里卡片最高多高（MiniChat 给）。 */
  const floatingCap = getContext<FloatingCardMax | undefined>(FLOATING_CARD_MAX);

  /** 高度（px）：卡片至少 120，聊天页里超过 INLINE_CAP（防呆）才截；完整页面至少 352（22rem），不设上限。 */
  const INLINE_MIN = 120;
  const INLINE_CAP = 2_000;
  const FULL_MIN = 352;
  /** App 多久没完成握手算打不开。 */
  const HANDSHAKE_MS = 20_000;

  let container: HTMLDivElement;
  let frameElement = $state<HTMLIFrameElement | null>(null);
  let phase = $state<"waiting" | "loading" | "ready" | "failed">("waiting");
  let error = $state("");
  /** App 报的高度（0 = 还没报）。 */
  let height = $state(0);
  /** 聊天页里点了“展开”（不再截）。 */
  let expanded = $state(false);
  const inline = $derived(displayMode === "inline");
  /** iframe 的高：App 要多高给多高（里面就没有可滚的）。 */
  const natural = $derived(inline ? Math.max(minHeight ?? INLINE_MIN, height) : Math.max(FULL_MIN, height));
  /** 外面这一块最高多高：小窗里到列表能放下的，聊天页里防呆上限（展开了不截），完整页面不截。 */
  const cap = $derived(!inline ? Infinity : maxHeight ? maxHeight : inFloating && floatingCap ? floatingCap.max : expanded ? Infinity : INLINE_CAP);
  const shownHeight = $derived(Math.min(natural, cap));
  /** App 比能放下的高：底部渐隐，给“展开 / 在 Kotone 里看完整的”。 */
  const clipped = $derived(phase === "ready" && natural > cap + 1);
  let plugin = $state("");

  $effect(() => {
    if (frameElement) frameElement.style.height = `${natural}px`;
  });
  // 小窗里：截出来的高度变了，告诉小窗马上重新量列表（不等下一帧的 ResizeObserver，列表和卡片同一轮变）
  $effect(() => {
    void shownHeight;
    if (inFloating) floatingCap?.resized?.();
  });

  /** 截了一截的卡片：小窗里交给外面（打开 Kotone、定位到这一条），聊天页里原地展开。 */
  function more() {
    if (inFloating && onRequestFullscreen) onRequestFullscreen();
    else expanded = true;
  }

  const plain = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null));
  /** 握手完的桥（之后数据变了用它再推结果）和最后推给 App 的数据。 */
  let live: AppBridge | null = null;
  let sentJson = "";

  /** App 请求打开的外部网址，等玩家回答（`ui/open-link`）。 */
  let linkAsk = $state<{ url: string; plugin: string; answer: (open: boolean) => void } | null>(null);
  /** 框里显示的（关框的动画里还留着，不闪成空的）。 */
  let linkShown = $state({ url: "", plugin: "" });

  /** 问玩家开不开这个网址；别的 App 框正在问时不叠第二个，直接当没同意。 */
  function askOpenLink(url: string, plugin: string): Promise<boolean> {
    if (linkAsking) return Promise.resolve(false);
    linkAsking = true;
    linkShown = { url, plugin };
    return new Promise((resolve) => {
      linkAsk = {
        url,
        plugin,
        answer: (open) => {
          linkAsk = null;
          linkAsking = false;
          resolve(open);
        },
      };
    });
  }

  /** 容器尺寸：宽度固定，高度不限（App 要多高宿主给多高，宿主自己在外面截，App 不用在里面滚）；侧栏底部写明最高多高。 */
  const dimensions = (): McpUiHostContext["containerDimensions"] => {
    const width = Math.round(container?.clientWidth ?? 0);
    const limit = inline && maxHeight ? { maxHeight } : {};
    return (width ? { width, ...limit } : limit) as McpUiHostContext["containerDimensions"];
  };
  $effect(() => onPhase?.(phase));

  /** 已经交给暂放处去关了（handOff）。 */
  let handedOff = false;
  /** 撤掉“开着的页面”登记（换语言重新加载前，$lib/mcpAppTeardown 照登记发 teardown）。 */
  let unregisterOpen: (() => void) | null = null;

  /**
   * 拿掉这个框之前（out 过渡，在 DOM 被拿掉之前跑）：握手完的 App 挪到页面外的暂放处，发 ui/resource-teardown、等它回
   * （最多 TEARDOWN_MS），再关桥、拿掉 iframe。不占过渡时间（duration 0），玩家看不出延迟。
   */
  function handOff(_node: Element) {
    const b = live;
    const f = frameElement;
    unregisterOpen?.();
    unregisterOpen = null;
    if (b && f && typeof document !== "undefined") {
      const dock = teardownDock() as HTMLElement & { moveBefore?: (node: Node, child: Node | null) => void };
      if (typeof dock.moveBefore === "function") {
        try {
          f.style.width = `${Math.max(1, Math.round(f.getBoundingClientRect().width))}px`;
          dock.moveBefore(f, null);
          handedOff = true;
        } catch (e) {
          console.debug("[mcp app] hand off", e);
        }
      }
      if (handedOff) {
        const timeout = new Promise((resolve) => setTimeout(resolve, TEARDOWN_MS));
        void Promise.race([b.teardownResource({}).catch(() => {}), timeout]).finally(() => {
          void b.close().catch(() => {});
          f.remove();
        });
      }
    }
    return { duration: 0 };
  }

  async function start(): Promise<() => void> {
    phase = "loading";
    let disposed = false;
    let bridge: AppBridge | null = null;
    let frame: HTMLIFrameElement | null = null;
    let initialized = false;
    const cleanups: (() => void)[] = [];
    const dispose = () => {
      disposed = true;
      live = null;
      frameElement = null;
      linkAsk?.answer(false);
      for (const cleanup of cleanups) cleanup();
      // 已经交给暂放处的（handOff）：那边发 teardown、等回、再关
      if (handedOff) return;
      if (bridge && initialized) void bridge.teardownResource({}).catch(() => {});
      void bridge?.close().catch(() => {});
      frame?.remove();
    };
    try {
      const app = await openApp(uri, pluginId);
      const { AppBridge, PostMessageTransport } = await import("@modelcontextprotocol/ext-apps/app-bridge");
      if (disposed) return dispose;
      plugin = app.plugin;
      // 推了结果就告诉 App 是哪个工具开的它（App 等结果，不自己再取一遍）
      const args = Object.fromEntries(Object.entries(plain(params) as Record<string, unknown>).filter(([key]) => key !== FROM_PAGE));
      const withArgs = data == null && Object.keys(args).length > 0;
      const owner = await pluginInfo(app.plugin);
      // 走插件桥的内置插件（游戏库）：编进 Kotone 的、Kotone 自己的；第三方插件（remote）不算
      const builtinBridge = !!bridgeOf(owner) && !(owner as { remote?: unknown } | null)?.remote;
      const info = data != null || withArgs ? owner : null;
      // 这一页的工具（她调的、或只给页面用的，例如单局详情的 lol.game）
      // 走插件桥的插件，工具的 `page` 是它的结果卡片；整页由谁开的照插件界面登记的 `pageTools`（第 4 步 8d-2b 英雄联盟的过渡）
      const pageTool = info?.tools.find((t) => (t.page === uri || PLUGIN_UI[app.plugin]?.pageTools?.[uri] === t.name)
        && (data != null || t.visibility.includes("app")))?.name;
      let pushed: CallToolResult | null = data != null ? { content: [], structuredContent: plain(data) as Record<string, unknown> } : null;
      if (withArgs && pageTool) {
        try {
          pushed = toCallToolResult(await pluginCall(app.plugin, pageTool, args));
        } catch (e) {
          console.debug("[mcp app] page tool", pageTool, e);
        }
      }
      if (disposed) return dispose;
      const tool = pushed ? pageTool : undefined;

      frame = document.createElement("iframe");
      frame.setAttribute("sandbox", "allow-scripts allow-same-origin allow-forms");
      frame.setAttribute("referrerpolicy", "no-referrer");
      frame.setAttribute("data-testid", "mcp-app-iframe");
      // 卡片：iframe 一直是 App 的整个高度，自己不出滚动条，滚轮交给外面（完整页面不报高度的第三方 App 还能在里面滚）
      if (displayMode === "inline") frame.setAttribute("scrolling", "no");
      frame.title = uri;
      frame.style.cssText = `display:block;width:100%;height:${natural}px;border:0;background:transparent;color-scheme:normal`;
      container.appendChild(frame);
      frameElement = frame;

      let context: McpUiHostContext = {
        theme: get(resolvedTheme),
        locale: currentLocale(),
        displayMode,
        availableDisplayModes: ["inline", "fullscreen"],
        platform: "desktop",
        userAgent: `Kotone/${__APP_VERSION__}`,
        containerDimensions: dimensions(),
        styles: { variables: hostStyles() },
        ...(inFloating && displayMode === "inline" && app.plugin === "lol" && isMatchPage(uri) ? { kotoneSurface: "floating" } : {}),
        ...(tool ? { toolInfo: { tool: { name: mcpToolName(tool), inputSchema: { type: "object" } } } } : {}),
        ...(builtinBridge ? { kotoneCompanion: get(companionName) } : {}),
      };
      const b = new AppBridge(
        null,
        { name: "Kotone", version: __APP_VERSION__ },
        { openLinks: {}, serverTools: {}, serverResources: {}, logging: {}, downloadFile: {} },
        { hostContext: context },
      );
      bridge = b;
      // 处理函数都在 connect 之前挂好：App 握手完马上就可能来请求
      b.oncalltool = async (request) => callAppTool(app.plugin, request.name, (request.arguments ?? {}) as Record<string, unknown>) as never;
      b.onreadresource = async (request) => ({ contents: [await readAppResource(app.plugin, request.uri)] }) as never;
      b.onopenlink = async ({ url }) => {
        const link = parseAppLink(url, app.plugin, isKotoneOwnPlugin(owner));
        if (!link) return { isError: true };
        if (link.kind === "page") {
          onOpenPage?.(link.uri, link.params);
          return {};
        }
        if (link.kind === "settings") {
          openTarget({ page: "advanced", tab: link.tab });
          return {};
        }
        const name = (await pluginInfo(app.plugin))?.manifest.name ?? app.plugin;
        if (disposed || !(await askOpenLink(link.url, name))) return { isError: true };
        try {
          await openExternal(link.url);
        } catch (e) {
          console.debug("[mcp app] open link", e);
          return { isError: true };
        }
        return {};
      };
      // App 要存文件（导出）：宿主弹保存对话框，玩家选了地方才写；取消了 App 收到 isError。只给走插件桥的内置插件的完整页面，
      // 同一时间只认一个
      b.ondownloadfile = async ({ contents }) => {
        if (!builtinBridge || displayMode !== "fullscreen" || downloading) return { isError: true };
        downloading = true;
        try {
          return (await saveAppDownload(app.plugin, contents as unknown as AppDownload[])) ? {} : { isError: true };
        } catch (e) {
          console.debug("[mcp app] download", e);
          return { isError: true };
        } finally {
          downloading = false;
        }
      };
      b.onmessage = async () => ({ isError: true });
      b.onupdatemodelcontext = async () => {
        throw new Error("ui/update-model-context is not supported by Kotone");
      };
      b.onrequestdisplaymode = async ({ mode }) => {
        if (mode === "fullscreen" && displayMode === "inline") onRequestFullscreen?.();
        return { mode: displayMode };
      };
      b.addEventListener("sizechange", ({ height: h }) => {
        if (typeof h === "number") {
          height = Math.ceil(h);
          onSize?.(height);
        }
      });
      // 玩家在 App 里点了：沙盒代理页说一声（只认 Kotone 自己带的插件的，见上面）
      if (builtinBridge) {
        // 只认这个框里的沙盒代理页（来源窗口是它、源是这个插件的代理地址）发来的
        let proxyOrigin = "";
        try {
          proxyOrigin = new URL(app.sandboxUrl, window.location.href).origin;
        } catch {
          proxyOrigin = "";
        }
        const clicked = (event: MessageEvent) => {
          const message = event.data as { method?: unknown } | null;
          if (frame && event.source === frame.contentWindow && proxyOrigin && event.origin === proxyOrigin && message && typeof message === "object"
            && message.method === "ui/notifications/sandbox-player-click") notePluginClick(app.plugin);
        };
        window.addEventListener("message", clicked);
        cleanups.push(() => window.removeEventListener("message", clicked));
      }
      b.addEventListener("loggingmessage", (log) => console.debug("[mcp app]", app.plugin, log.level, log.data));
      b.addEventListener("sandboxready", () => {
        // 沙盒代理页从代理自己的 /app/ 地址加载 App（和 resources/read 同一份，CSP 在响应头里），html 不用带
        void b.sendSandboxResourceReady({ html: "", csp: app.ui.csp });
      });
      b.addEventListener("initialized", () => {
        if (disposed) return;
        initialized = true;
        phase = "ready";
        live = b;
        unregisterOpen = registerOpenApp(() => b.teardownResource({}));
        cleanups.push(() => {
          unregisterOpen?.();
          unregisterOpen = null;
        });
        // 握手期间数据可能又变了（推送原地更新）：推最新的
        const latest: CallToolResult | null = data != null ? { content: [], structuredContent: plain(data) as Record<string, unknown> } : pushed;
        sentJson = JSON.stringify(data ?? null);
        if (latest) {
          // 对话记录里的数据是 Svelte 的响应式代理，postMessage 克隆不了：先变成普通对象
          void b.sendToolInput({ arguments: args });
          void b.sendToolResult(latest as never);
        }
      });

      // 握手以后的变化：主题、容器尺寸
      const update = (patch: McpUiHostContext) => {
        context = { ...context, ...patch };
        if (initialized) b.setHostContext(context);
      };
      cleanups.push(resolvedTheme.subscribe((theme) => update({ theme, styles: { variables: hostStyles() } })));
      if (builtinBridge) {
        cleanups.push(companionName.subscribe((name) => {
          if (name !== context.kotoneCompanion) update({ kotoneCompanion: name });
        }));
      }
      // 只换配色（明暗没变）：等这一轮把新配色写到 <html> 上以后再量
      cleanups.push(appearancePreferences.subscribe(() => queueMicrotask(() => {
        if (!disposed) update({ styles: { variables: hostStyles() } });
      })));
      const observer = new ResizeObserver(() => update({ containerDimensions: dimensions() }));
      observer.observe(container);
      cleanups.push(() => observer.disconnect());
      const timer = setTimeout(() => {
        if (!initialized && !disposed) {
          phase = "failed";
          error = "timeout";
          frame?.remove();
          frameElement = null;
        }
      }, HANDSHAKE_MS);
      cleanups.push(() => clearTimeout(timer));

      await b.connect(new PostMessageTransport(frame.contentWindow!, frame.contentWindow!));
      frame.src = app.sandboxUrl;
    } catch (e) {
      if (!disposed) {
        phase = "failed";
        error = e instanceof Error ? e.message : String(e);
      }
    }
    return dispose;
  }

  // 推送同一个 key 再推一次（ADR 043 D5）：卡片原地重画——握手以后数据变了就把新的结果再推给 App，不重新加载
  $effect(() => {
    const json = JSON.stringify(data ?? null);
    if (!live || data == null || json === sentJson) return;
    sentJson = json;
    void live.sendToolResult({ content: [], structuredContent: plain(data) } as never);
  });

  onMount(() => {
    let dispose: (() => void) | null = null;
    let gone = false;
    const begin = () => {
      void start().then((d) => {
        if (gone) d();
        else dispose = d;
      });
    };
    if (displayMode === "fullscreen" || eager) {
      begin();
    } else {
      // 聊天卡片：进入可视区才加载
      const seen = new IntersectionObserver((entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          seen.disconnect();
          begin();
        }
      }, { rootMargin: "200px" });
      seen.observe(container);
      dispose = () => seen.disconnect();
    }
    return () => {
      gone = true;
      dispose?.();
    };
  });
</script>

<div class="relative w-full" data-testid="mcp-app-frame" data-uri={uri} data-plugin={plugin} data-display={displayMode}
  data-phase={phase} data-clipped={clipped} out:handOff|global>
  <div bind:this={container} class="relative w-full overflow-hidden" class:clipped style:height={`${shownHeight}px`}>
    {#if phase === "waiting" || phase === "loading"}
      <div class="pointer-events-none absolute inset-0 animate-pulse rounded-lg bg-muted/40"></div>
    {:else if phase === "failed"}
      <p class="m-0 px-1 py-6 text-center text-xs text-muted-foreground" data-testid="mcp-app-failed" title={error}>{m.chat_plugin_page_missing()}</p>
    {/if}
  </div>
  {#if clipped && !maxHeight}
    <!-- 截了一截：底部渐隐（上面 mask），中间一个按钮 -->
    <Button size="sm" variant="secondary" class="absolute bottom-2 left-1/2 h-7 -translate-x-1/2 rounded-full px-3 text-xs shadow-sm"
      data-testid="mcp-app-more" onclick={more}>{inFloating && onRequestFullscreen ? m.chat_plugin_card_full() : m.chat_plugin_card_expand()}</Button>
  {/if}
</div>

<Dialog.Root open={linkAsk !== null} onOpenChange={(open) => { if (!open) linkAsk?.answer(false); }}>
  <Dialog.Content class="ui-scope" data-testid="mcp-app-link-dialog" showCloseButton={false}>
    <Dialog.Header>
      <Dialog.Title>{m.chat_app_link_title()}</Dialog.Title>
      <Dialog.Description>{m.chat_app_link_body({ plugin: linkShown.plugin })}</Dialog.Description>
    </Dialog.Header>
    <p class="m-0 break-all rounded-md bg-muted px-3 py-2 font-mono text-xs" data-testid="mcp-app-link-url">{linkShown.url}</p>
    <Dialog.Footer>
      <Button variant="ghost" data-testid="mcp-app-link-cancel" onclick={() => linkAsk?.answer(false)}>{m.chat_app_link_cancel()}</Button>
      <Button data-testid="mcp-app-link-open" onclick={() => linkAsk?.answer(true)}>{m.chat_app_link_open()}</Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>

<style>
  /* 截了一截的卡片：底部渐隐（mask 不看底色，聊天页和小窗里都一样） */
  .clipped {
    -webkit-mask-image: linear-gradient(to bottom, #000 calc(100% - 72px), transparent);
    mask-image: linear-gradient(to bottom, #000 calc(100% - 72px), transparent);
  }
</style>
