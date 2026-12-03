// dev:web（浏览器预览、Playwright）里的原神插件（第 4 步 5b 起页面是插件自己的 MCP App：app/home.html、app/cards/run.html）：清单照
// 桌面端合成的老清单（plugins/host/builtin.rs 的 `BridgePlugin::new`：名字、说明、默认关、数据开关和许可照 plugin.toml；清单里写的中文
// 就是键，英文在 messages/en.json），插件页要的 `bridge`（翻译、首页、旧地址 → 现在的）和清单声明的设置表单（BetterGI 在哪）；工具照
// 后端回（content 是给她的一段字，页面要的对象在 structuredContent；“驱动 BetterGI”关着时宿主回 `{status: "disabled"}`），用一份假的
// BetterGI（假路径、假配置名，不碰任何真东西）。apps/desktop/src/lib/ipc/pluginsMock.ts 引它；页面本身由 vite.config.ts 的
// mcpAppsDevServer 给。
// 测试切状态：`window.__kotoneGenshin = { running?: boolean, automation?: boolean, found?: boolean, sourceOffByDefault?: boolean }`
// （`sourceOffByDefault`：把“驱动 BetterGI”当成默认关的数据开关，测插件页“用不了”那一行照默认值算；页面加载前放）。
import en from "../messages/en.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";
import { getSettings } from "$lib/ipc/browserMock";

const BOTH: PluginVisibility[] = ["model", "app"];
export const GENSHIN_ID = "genshin";
/** 首页（清单 `[[pages]]`）。 */
export const HOME_PAGE = "ui://genshin/home";
/** 插件的卡片（自带的自动化“BetterGI 任务进度”放的，MCP App）。 */
export const RUN_CARD = "ui://genshin/cards/run";
/** 页面、卡片 → 代理地址里的那一段（和后端一样是 uri 的最后一段；卡片的文件在 app/cards/ 下）。 */
export const GENSHIN_PAGES: Record<string, string> = { [HOME_PAGE]: "home", [RUN_CARD]: "run" };

type RunKind = "dragon" | "group" | "plan" | "task";
type RunStatus = "starting" | "running" | "succeeded" | "partial" | "cancelled" | "failed" | "unknown";

/** 一次运行（卡片的数据，和后端的 `runs::Run` 一致）。 */
interface GenshinRun {
  key: string;
  kind: RunKind;
  name: string;
  status: RunStatus;
  message: string;
  step: string;
  error: string;
  byKotone: boolean;
  startedAtMs: number;
  finishedAtMs: number | null;
}

// i18n-ignore-start：下面的中文是插件 crate 自己的字（清单里的中文就是键，英文在 messages/en.json；工具的回执照 Rust 原样回）和示例
// 数据（假的 BetterGI：路径、配置名、计划名、日志），不是宿主界面的字；一直到文件末尾
export const genshinManifest: PluginManifest = {
  id: GENSHIN_ID,
  name: "原神",
  description: "驱动你装的 BetterGI：一键跑一条龙、配置组或计划，跑完在聊天里告诉你",
  // 关联原神：和外壳合成的老清单一样（内置插件表补的，插件信息、自动化页按游戏分组照它）
  games: ["genshin"],
  adapter: null,
  enabledByDefault: false,
  sources: [{
    id: "bettergi",
    name: "驱动 BetterGI",
    description: "启动 BetterGI 跑一条龙、配置组或计划；读它的配置、运行记录和日志；收它的通知",
    enabledByDefault: !(globalThis as { __kotoneGenshin?: { sourceOffByDefault?: boolean } }).__kotoneGenshin?.sourceOffByDefault,
    risk: "驱动 BetterGI 等于用第三方工具替你操作原神的键盘鼠标。米哈游的用户协议禁止使用未经许可的第三方工具，BetterGI 自己的说明也写着“用户条款上明确说明第三方软件 / 模拟操作是封号理由之一，当前方案还是存在被检测的可能”。跑不跑、跑什么由你定；Kotone 只替你启动它、读它的记录，不读游戏内存、不改游戏文件。github.com/babalae/better-genshin-impact",
  }],
  // 首页是插件自己的 MCP App（`bridge.pages`），合成的老清单里不再列页面（和桌面端一样）
  pages: [],
  agent: { overview: "", rule: "" },
  notices: [{
    id: "bettergi",
    title: "BetterGI（GPL-3.0）",
    body: "BetterGI 是你自己装的开源工具，按 GPL-3.0 发布。Kotone 不带它、不改它，也不用它的代码：只隔着进程调它——用它的命令行启动、读它写的文件、收它的通知 Webhook。它的配置和日志只在你电脑上读，不发给别人。",
    links: ["https://github.com/babalae/better-genshin-impact", "https://www.gnu.org/licenses/gpl-3.0.html"],
  }],
  // 以前的推送“BetterGI 的运行”成了这几件事和自带的自动化“BetterGI 任务进度”（ADR 068“推送怎么拆”）
  pushes: [],
  events: [
    { type: "genshin.run_started", label: "BetterGI 开始跑了", needs: ["bettergi"], data: { kind: "kind", name: "name", byKotone: "byKotone", run: "run" } },
    { type: "genshin.run_updated", label: "BetterGI 的进度变了", needs: ["bettergi"], data: { kind: "kind", name: "name", status: "status", note: "note", run: "run" } },
    { type: "genshin.run_finished", label: "BetterGI 跑完了", needs: ["bettergi"], data: { kind: "kind", name: "name", result: "result", message: "message", note: "note", run: "run" } },
    { type: "genshin.run_failed", label: "BetterGI 出错了", needs: ["bettergi"], data: { kind: "kind", name: "name", message: "message", note: "note", run: "run" } },
  ],
};

/** 插件页要的、走插件桥的内置插件多出来的那些（和桌面端 `builtin::describe` 一样）。 */
export const genshinBridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: [{ uri: HOME_PAGE, title: "原神" }],
  library: false,
  // 工具的显示名（清单 [[tools]] title）
  tools: [
    { name: "genshin.list", title: "列出 BetterGI 的任务" },
    { name: "genshin.status", title: "BetterGI 的状态" },
    { name: "genshin.run", title: "让 BetterGI 跑任务" },
    { name: "genshin.stop", title: "怎么停下 BetterGI" },
    { name: "genshin.webhook", title: "一键填好 BetterGI 的通知地址" },
    { name: "genshin.cleanup", title: "改回 BetterGI 的通知地址" },
  ],
  oldPages: { "ui://kotone/genshin/run": RUN_CARD, "ui://kotone/genshin/home": HOME_PAGE },
};

/** 清单声明的设置（`[settings]`）：宿主照它画的表单（和桌面端 `plugin_settings_form` 回的一样）。 */
export function genshinSettingsForm() {
  return {
    plugin: GENSHIN_ID,
    version: 1,
    groups: [],
    fields: [
      { key: `plugin.${GENSHIN_ID}.path`, kind: "directory", label: "BetterGI 在哪", description: "BetterGI 的文件夹（有 BetterGI.exe 的那个）。空着就自己在常见位置（例如 D:\\BetterGI）和开始菜单的快捷方式里找", default: "", required: false, common: true, tags: ["BetterGI", "目录", "路径"] },
    ],
    values: { path: "" },
    secrets: {},
  };
}

/** 工具（和桌面端老表里的一格一格一样）。 */
export const genshinTools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  { name: "genshin.list", needs: ["bettergi"], visibility: BOTH, page: null },
  { name: "genshin.status", needs: ["bettergi"], visibility: BOTH, page: null },
  { name: "genshin.run", needs: ["bettergi"], visibility: BOTH, page: null },
  { name: "genshin.stop", needs: ["bettergi"], visibility: BOTH, page: null },
  { name: "genshin.webhook", needs: ["bettergi"], visibility: ["app"], page: null },
];

interface Knobs { running?: boolean; automation?: boolean; found?: boolean; sourceOffByDefault?: boolean }
const knobs = (): Knobs => (globalThis as { __kotoneGenshin?: Knobs }).__kotoneGenshin ?? {};

const DIR = "D:\\BetterGI";
const URL = "http://127.0.0.1:38648/genshin/0123456789abcdef0123456789abcdef";
let webhookToKotone = false;
let runs: GenshinRun[] = [{
  key: "run:1", kind: "dragon", name: "默认配置", status: "succeeded", message: "一条龙和配置组任务结束", step: "", error: "",
  byKotone: true, startedAtMs: Date.now() - 3_600_000, finishedAtMs: Date.now() - 1_800_000,
}];
/** 预览里 BetterGI 被“启动”过的（测试看页面点了“跑”以后有没有真的调到 genshin.run）：`window.__kotoneGenshinStarted`。 */
const started: { kind: string; name: string }[] = typeof window !== "undefined"
  ? ((window as unknown as { __kotoneGenshinStarted?: { kind: string; name: string }[] }).__kotoneGenshinStarted ??= [])
  : [];
const LISTS = {
  status: "ok",
  oneDragon: [{ name: "默认配置", selected: true }, { name: "周末", selected: false }],
  groups: [{ name: "锄地", projects: 6 }, { name: "钓鱼", projects: 2 }],
  plans: [{ id: "pln_morning", name: "早上的日常", description: "每天 8 点" }],
  plansSupported: true,
};
const STOP = "BetterGI 没有给外部停止的接口，Kotone 不能替你停，也不会结束它的进程。要停请在 BetterGI 的窗口里点停止（它的“停止任意独立任务”热键默认没设，可以在 BetterGI 的热键设置里设一个）。";
const NOT_ALLOWED = "「原神」在「设置 → 权限」里设成了不允许自动化输入。BetterGI 会替你操作游戏的键盘鼠标，要先去「设置 → 权限」里打开“允许自动化输入”";
const BUSY = "BetterGI 已经开着：它开着时 Kotone 只能交给它计划。";

function status(): Record<string, unknown> {
  const k = knobs();
  if (k.found === false) return { status: "not_found", text: "没找到 BetterGI", searched: ["C:\\BetterGI", "D:\\BetterGI"] };
  const current = runs.filter((r) => r.status === "starting" || r.status === "running");
  return {
    status: "ok",
    install: { dir: DIR, exe: `${DIR}\\BetterGI.exe`, version: "0.67.0", found: "common" },
    running: !!k.running,
    webhook: { url: URL, listening: true, error: "", enabled: webhookToKotone, configured: webhookToKotone, toKotone: webhookToKotone,
      lastNoticeAtMs: webhookToKotone ? Date.now() - 60_000 : null, lastTestAtMs: null },
    external: null,
    health: null,
    plans: { supported: true, queue: { active: [], pending: 0 }, recent: [] },
    current,
    last: runs.find((r) => !current.includes(r)) ?? null,
    recent: runs.filter((r) => !current.includes(r)),
    log: [{ time: "09:00:00", level: "INF", text: "一条龙启动" }, { time: "09:30:00", level: "INF", text: "一条龙和配置组任务结束" }],
    stop: STOP,
    automation: k.automation === false ? { allowed: false, text: NOT_ALLOWED } : { allowed: true },
  };
}

/** 走插件桥的工具回的样子：content 是给她的一段字（JSON），页面要的在 structuredContent。 */
const out = (value: Record<string, unknown>, brief?: Record<string, unknown>): PluginToolResult =>
  ({ content: JSON.stringify(brief ?? value), structuredContent: value });

export async function genshinCall(tool: string, args: Record<string, unknown>): Promise<PluginToolResult> {
  const config = (await getSettings()).plugins?.genshin ?? {};
  // “驱动 BetterGI”关着：宿主回以前那句（和桌面端 `BridgePlugin::call` 一样，不叫插件）
  if (config.sources?.bettergi === false) {
    return { content: { status: "disabled", text: `${genshinManifest.name}插件的“${genshinManifest.sources[0].name}”关着` } };
  }
  const k = knobs();
  if (k.found === false && tool !== "genshin.stop") return out({ ...status() });
  switch (tool) {
    case "genshin.status": {
      const full = status();
      return out({ ...full }, { status: "ok", running: full.running, webhookToKotone });
    }
    case "genshin.list":
      return out(structuredClone(LISTS));
    case "genshin.stop":
      return out({ status: "no_stop_api", text: STOP, hotkey: "" });
    case "genshin.webhook":
      if (k.running) return out({ status: "busy", text: "BetterGI 开着时不能改它的配置" });
      webhookToKotone = true;
      return out({ status: "filled", url: URL, backup: "%KOTONE_HOME%\\plugins\\genshin\\data\\backups\\config-1.json" });
    case "genshin.run": {
      // 原神不允许自动化输入（插件经桥问宿主 kotone/game_input.allowed）：不启动
      if (k.automation === false) return out({ status: "not_allowed", text: NOT_ALLOWED });
      const kind = String(args.kind ?? "");
      if (k.running && kind !== "plan") return out({ status: "busy", text: BUSY });
      const name = typeof args.name === "string" ? args.name : "";
      const plan = LISTS.plans.find((p) => p.id === name);
      const shown = plan?.name ?? name;
      started.push({ kind, name });
      runs = [{ key: `run:${Date.now()}`, kind: kind as RunKind, name: shown, status: "starting", message: "", step: "", error: "",
        byKotone: true, startedAtMs: Date.now(), finishedAtMs: null }, ...runs];
      // 经宿主打开 BetterGI（desktop.open）：不回进程号
      return out({ status: "started", kind, name: shown, forwarded: !!k.running, webhookToKotone, notes: [] });
    }
    default:
      return out({ status: "error", text: tool });
  }
}
// i18n-ignore-end
