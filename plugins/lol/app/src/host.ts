// 和宿主说话（MCP Apps 规范 2026-01-26）：用 ext-apps 官方的 App（握手顺序照规范：ui/initialize →
// initialized 之后宿主才推东西，ext-apps #671 的教训）。同一份代码在 Kotone 和 Claude 这类宿主里都能用：
// - 调工具用 `kotone.exe mcp` 对外的名字（`kotone_lol_tier`）；Kotone 显示时宿主的桥按同一张对照表还原成 `lol.tier`；
// - 主题、宿主的颜色和字体、语言、显示方式（inline 聊天卡片 / fullscreen 插件页）从宿主上下文（hostContext）来，
//   写到 <html> 上（docs/design/lol-app.md 第一节 2）：`data-theme`、`--color-*`、`data-display`。
import {
  App,
  applyDocumentTheme,
  applyHostFonts,
  applyHostStyleVariables,
  type McpUiDisplayMode,
  type McpUiHostContext,
} from "@modelcontextprotocol/ext-apps";
import { setLocale } from "./i18n.svelte";
import type { ToolState } from "./status";

export type ToolResult = Awaited<ReturnType<App["callServerTool"]>>;
export type DisplayMode = McpUiDisplayMode;

/** 对外（MCP）的工具名：Kotone 工具名的点换成下划线，前面加 `kotone_`（`crates/kotone-cli/src/mcp.rs`）。 */
export const TOOL_TIER = "kotone_lol_tier";
export const TOOL_SCOUT = "kotone_lol_scout";
export const TOOL_PLAYER = "kotone_lol_player";
export const TOOL_HISTORY = "kotone_lol_history";
export const TOOL_GAME = "kotone_lol_game";
export const TOOL_CHAMPION = "kotone_lol_champion";
/** 来源标签换来源（只给页面，ADR 043 D8）：记在插件设置里。 */
export const TOOL_SOURCE = "kotone_lol_source";

/** 四张大卡片的数据（只给页面，ADR 068 第 8a 期）：自带的自动化放的卡片只带 `{kind, key}`，页面拿它取。 */
export const TOOL_CARD = "kotone_lol_card";

/** 操作客户端的偏好（只给页面，第 4 步 8d-2b；8d-3 起由插件自己的页面 `ui://lol/control` 读写）、英雄列表（排顺序时搜着加）。 */
export const TOOL_CONTROL_GET = "kotone_lol_control_get";
export const TOOL_CONTROL_SET = "kotone_lol_control_set";
export const TOOL_CHAMPIONS = "kotone_lol_champions";

/** 插件的设置（宿主的页面：清单画的表单、自带的自动化、数据开关）。走插件桥的内置插件的设置都是这个样子的地址
 * （`ui://kotone/<插件>/settings`），宿主认得、打开插件页的设置（第 4 步 8d-2b）。 */
export const PAGE_SETTINGS = "ui://kotone/lol/settings";

/** 插件给资源时插的那一行（`plugins/lol/src/app.rs`）：这个 HTML 显示哪一页。 */
export function currentPage(): string {
  return document.querySelector('meta[name="kotone:page"]')?.getAttribute("content") ?? "home";
}

export interface Session {
  context: McpUiHostContext | undefined;
  /** 宿主推来的工具结果（聊天卡片、Claude 里调了 `lol.scout`）；宿主没推（插件页直接打开）时是 null。 */
  initial: Promise<ToolResult | null>;
  /** 之后宿主又推来的结果（例如她又调了一次）。 */
  onResult(listener: (result: ToolResult) => void): void;
  /** 宿主推来的工具参数（`ui/notifications/tool-input`）；结果没来时页面照它自己取（例如单局详情的 gameId）。Kotone 带参数打开整页、
   * 没有现成结果时（她 `ui.open` 带参数、别处跳过来）参数在宿主信息的 `kotonePageArgs` 里（第 4 步 8e）。 */
  input(): Record<string, unknown> | null;
  /** 宿主上下文变了（主题、显示方式……）；已经写到 <html> 上了，页面按需要更新自己。 */
  onContext(listener: (context: McpUiHostContext) => void): void;
  call(tool: string, args?: Record<string, unknown>): Promise<ToolResult>;
  /**
   * 宿主没推结果（`initial` 是 null）、页面自己取第一份时用这个，不用 `call`：取的路上宿主推来了结果（推得晚的宿主），
   * 给推来的那份，不让自己取的（常常是缺省参数）盖掉宿主的。之后玩家自己点的（换分路、刷新）照常用 `call`。
   */
  firstCall(tool: string, args?: Record<string, unknown>): Promise<ToolResult>;
  /** 请宿主换显示方式（卡片上的“打开”）；宿主不支持时什么也不做。 */
  requestDisplayMode(mode: DisplayMode): Promise<void>;
  /** 用宿主打开一个网址（出处链接）。 */
  openLink(url: string): void;
  /**
   * 请宿主打开本插件的另一个页面（`ui://kotone/lol/<页面>?参数`；Kotone 的插件页认，在里面点进去、能返回）。
   * App 里还没有的页面（英雄）先这样开；宿主不认时什么也不发生。
   */
  openPage(uri: string, args: Record<string, string>): void;
}

/** 宿主上下文 → <html>。没给的项不动（规范：host-context-changed 只带变了的项）。 */
function applyContext(context: McpUiHostContext | undefined) {
  if (!context) return;
  if (context.theme) applyDocumentTheme(context.theme);
  if (context.styles?.variables) applyHostStyleVariables(context.styles.variables);
  if (context.styles?.css?.fonts) applyHostFonts(context.styles.css.fonts);
  if (context.locale) setLocale(context.locale);
  if (context.displayMode) document.documentElement.dataset.display = context.displayMode;
}

/** Kotone 带参数打开整页、没有现成结果时给的参数（宿主信息的 `kotonePageArgs`，第 4 步 8e）；别的宿主没有。 */
function pageArgs(context: McpUiHostContext | undefined): Record<string, unknown> | null {
  const args = (context as { kotonePageArgs?: unknown } | undefined)?.kotonePageArgs;
  return args && typeof args === "object" && !Array.isArray(args) ? (args as Record<string, unknown>) : null;
}

/** 显示方式：宿主没说就当聊天卡片（Claude 默认就是 inline）。 */
export function displayOf(context: McpUiHostContext | undefined): DisplayMode {
  return context?.displayMode ?? "inline";
}

/** 宿主说了是因为调工具才打开的（toolInfo，或者推来了工具的输入），最多等这么久它把结果推来，不来就自己取。 */
const RESULT_WAIT_MS = 4000;
/**
 * 宿主上下文里没有 toolInfo（规范里是可选的，ext-apps 的 basic-host 就不带）时，先等这么久看宿主推不推工具的输入或结果：
 * 推了就是因工具打开的，照上面等结果；没推就当是直接打开的，自己取。
 */
const HINT_WAIT_MS = 1000;
/** Kotone 自己的宿主（McpAppFrame）：因工具打开时总带 toolInfo，没带就是插件页直接打开的，不用等。 */
const KOTONE_HOST = "Kotone";

export async function connect(): Promise<Session> {
  document.documentElement.dataset.display ??= "inline";
  const app = new App({ name: "kotone-lol", version: "0.2.0" });
  const listeners: ((result: ToolResult) => void)[] = [];
  const contextListeners: ((context: McpUiHostContext) => void)[] = [];
  let settle!: (result: ToolResult | null) => void;
  let settled = false;
  let input: Record<string, unknown> | null = null;
  /** 宿主推来过几次结果、最后一次是哪个（firstCall 用：取的路上推来了就给推来的）。 */
  let pushes = 0;
  let lastPushed: ToolResult | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const waitFor = (ms: number) => {
    clearTimeout(timer);
    timer = setTimeout(() => settle(null), ms);
  };
  const initial = new Promise<ToolResult | null>((resolve) => {
    settle = (result) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(result);
    };
  });
  // 处理函数要在 connect 之前挂好：握手一完成宿主就会推工具的输入和结果
  app.ontoolresult = (result) => {
    pushes += 1;
    lastPushed = result;
    if (!settled) settle(result);
    else for (const listener of listeners) listener(result);
  };
  let hinting = false;
  app.ontoolinput = (params) => {
    input = params.arguments ?? null;
    // 没带 toolInfo 的宿主推来了工具的输入：是因工具打开的，结果会跟着来，照带了 toolInfo 的等
    if (hinting && !settled) {
      hinting = false;
      waitFor(RESULT_WAIT_MS);
    }
  };
  app.ontoolcancelled = () => settle(null);
  app.onhostcontextchanged = () => {
    const context = app.getHostContext() ?? {};
    applyContext(context);
    for (const listener of contextListeners) listener(context);
  };
  app.onerror = (error) => console.error("[lol app]", error);
  await app.connect();
  const context = app.getHostContext();
  applyContext(context);
  if (context?.toolInfo || input) waitFor(RESULT_WAIT_MS);
  else if (app.getHostVersion()?.name === KOTONE_HOST) settle(null);
  else {
    hinting = true;
    waitFor(HINT_WAIT_MS);
  }
  const call = (tool: string, args: Record<string, unknown> = {}) => app.callServerTool({ name: tool, arguments: args });
  return {
    context,
    initial,
    onResult: (listener) => listeners.push(listener),
    input: () => input ?? pageArgs(app.getHostContext()),
    onContext: (listener) => contextListeners.push(listener),
    call,
    firstCall: async (tool, args = {}) => {
      const before = pushes;
      const pushed = () => (pushes !== before ? lastPushed : null);
      try {
        const own = await call(tool, args);
        return pushed() ?? own;
      } catch (error) {
        const result = pushed();
        if (result) return result;
        throw error;
      }
    },
    requestDisplayMode: async (mode) => {
      if (!app.getHostContext()?.availableDisplayModes?.includes(mode)) return;
      try {
        await app.requestDisplayMode({ mode });
      } catch (error) {
        console.error("[lol app] requestDisplayMode", error);
      }
    },
    openLink: (url) => {
      app.openLink({ url }).catch(() => window.open(url, "_blank", "noopener"));
    },
    openPage: (uri, args) => {
      const url = `${uri}?${new URLSearchParams(args)}`;
      app.openLink({ url }).catch((error) => console.error("[lol app] openPage", error));
    },
  };
}

/** 结果里给模型的那几行字（`{"status","text"}` 的 JSON，或者就是一句话）。 */
export function resultText(result: ToolResult): string {
  return resultStatus(result).text;
}

/** 结果里的状态（`ok` / `not_in_game` / `error`……）、细分的原因和那句话；不是 JSON 时状态是空（出错时 `error`）。 */
export function resultStatus(result: ToolResult): ToolState {
  const block = result.content?.find((c) => c.type === "text");
  const text = block && "text" in block ? String(block.text) : "";
  try {
    const parsed = JSON.parse(text) as { status?: unknown; reason?: unknown; text?: unknown; error?: unknown };
    const status = typeof parsed.status === "string" ? parsed.status : result.isError ? "error" : "";
    const reason = typeof parsed.reason === "string" ? parsed.reason : undefined;
    if (typeof parsed.text === "string") return { status, reason, text: parsed.text };
    if (typeof parsed.error === "string") return { status: "error", text: parsed.error };
    return { status, reason, text: "" };
  } catch {
    // 就是一句话
  }
  return { status: result.isError ? "error" : "", text };
}

/** 自带的自动化放的卡片（第 4 步 8b-2）：卡片上只有 `{kind, key}`，数据要用 `lol.card` 取。 */
export interface CardRef {
  kind: string;
  key?: unknown;
  /** 卡片上那一行字（自带的自动化放进卡片数据，8b-2 审查后）：取不到数据时页面显示它。 */
  summary?: string;
}

/** 卡片数据里自带的自动化放的几项：`{kind, key}`，和那一行字（summary）、每次原地更新都不一样的 rev。 */
const CARD_FIELDS = ["kind", "key", "summary", "rev"];

/** 推来的结果是不是自带的自动化放的只带 `{kind, key}` 的卡片（以前推送的卡片、她调工具的结果都带着整份数据，不是）。 */
export function cardRef(value: unknown): CardRef | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const fields = value as Record<string, unknown>;
  if (typeof fields.kind !== "string" || !Object.keys(fields).every((k) => CARD_FIELDS.includes(k))) return null;
  if (fields.summary !== undefined && typeof fields.summary !== "string") return null;
  return { kind: fields.kind, key: fields.key, summary: fields.summary as string | undefined };
}

/** `lol.card` 说取不到（结构化的那份是 `{status, reason}`）。 */
export function cardMissing(result: ToolResult): boolean {
  const data = result.structuredContent as Record<string, unknown> | undefined;
  return !!data && typeof data === "object" && typeof data.status === "string" && typeof data.reason === "string";
}

/** [`viaCard`] 的几项。 */
export interface CardOptions {
  /**
   * 这张卡片还没显示过数据，又取不到（`lol.card` 说没有：`result`；调用失败：`error`）：`summary` 是卡片上那一行字（卡片没带时
   * 是空的），页面有就显示它（ADR 066 快照：至少是当时那一行字），没有再照 `result` / `error` 显示。
   */
  missing: (summary: string, result?: ToolResult, error?: unknown) => void;
  /** 隔多久再取一次（毫秒；不给就不再取）：卡片原地更新时宿主的推送是主路，这个只是兜底。 */
  everyMs?: number;
  /** 取到的这一份说已经结束了（选英雄结束了、不是今天了）：之后不再取。 */
  over?: (result: ToolResult) => boolean;
}

/** [`viaCard`] 给页面的：收结果的函数，和页面关掉时停下再问。 */
export interface CardShower {
  (result: ToolResult): void;
  stop(): void;
}

/**
 * 页面的 `show` 包一层（第 4 步 8b-2，审查后改过）：推来的是 `{kind, key}` 时用 `lol.card` 取到数据再给 `show`（取的结果和以前
 * 推送的卡片数据一样：插件先读存下的那一刻）；别的照原样给。
 *
 * - 自带的自动化每次原地更新卡片，数据里的 `rev`（或那一行字）都不一样，宿主就再推一次，这里跟着重取；先后取了几次时只用最后一次的。
 * - 取不到（没有、调用失败）：还没显示过数据时交给 `missing`（页面显示卡片上那一行字）；显示过的留着。
 * - 给了 `everyMs` 时隔一会儿再取（兜底）：取不到不停，`over` 说结束了才停；页面看不见时（窗口在后面、卡片滚出了可视区）不取，
 *   看得见了马上补一次。
 */
export function viaCard(session: Session, show: (result: ToolResult) => void, options: CardOptions): CardShower {
  let latest = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;
  let ref: CardRef | null = null;
  /** 这张卡片显示过数据了。 */
  let shownData = false;
  /** 该取了，但页面看不见：看得见了马上取。 */
  let due = false;
  /** 卡片在可视区里（IntersectionObserver 说的；没有它时当在）。 */
  let inView = true;
  const visible = () => document.visibilityState === "visible" && inView;
  const schedule = (mine: number) => {
    if (!options.everyMs || stopped || mine !== latest) return;
    timer = setTimeout(() => {
      if (mine !== latest || stopped) return;
      if (visible()) fetchCard(mine);
      else due = true;
    }, options.everyMs);
  };
  const fetchCard = (mine: number) => {
    const current = ref;
    if (!current) return;
    const args: Record<string, unknown> = { kind: current.kind };
    if (current.key !== undefined && current.key !== null) args.key = current.key;
    session.call(TOOL_CARD, args).then(
      (fetched) => {
        if (mine !== latest || stopped) return;
        if (cardMissing(fetched)) {
          if (!shownData) options.missing(current.summary ?? "", fetched);
          schedule(mine);
          return;
        }
        shownData = true;
        show(fetched);
        if (!options.over?.(fetched)) schedule(mine);
      },
      (error: unknown) => {
        if (mine !== latest || stopped) return;
        if (!shownData) options.missing(current.summary ?? "", undefined, error);
        schedule(mine);
      },
    );
  };
  const wake = () => {
    if (due && visible() && !stopped) {
      due = false;
      fetchCard(latest);
    }
  };
  document.addEventListener("visibilitychange", wake);
  const observer =
    typeof IntersectionObserver === "undefined"
      ? null
      : new IntersectionObserver((entries) => {
          inView = entries.some((e) => e.isIntersecting);
          wake();
        });
  observer?.observe(document.documentElement);
  const shower = ((result: ToolResult) => {
    const mine = ++latest;
    clearTimeout(timer);
    due = false;
    const next = cardRef(result.structuredContent);
    if (next) {
      // 换了一张卡片（kind、key 变了）：之前显示的不算
      if (!ref || ref.kind !== next.kind || ref.key !== next.key) shownData = false;
      ref = next;
      fetchCard(mine);
    } else {
      ref = null;
      shownData = true;
      show(result);
    }
  }) as CardShower;
  shower.stop = () => {
    stopped = true;
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", wake);
    observer?.disconnect();
  };
  return shower;
}
