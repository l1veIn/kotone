// dev:web（浏览器预览、Playwright）里的游戏库（ADR 069 第 4 期）：插件清单照 plugin.toml（清单里写的中文就是键，英文在
// messages/en.json），工具照插件 crate 回（src/page.rs、src/lib.rs 的样子）。数据从插件自己的 data/ 读：自带的游戏
// （games.json）、聊天按键（chat.json）、热词（hotwords/*.txt）、图标（icons/）；玩家改的只记在内存里。
// “本机的游戏”是三个假的（国服英雄联盟、原神、Steam 的 Dota 2），不碰任何真东西；打开、切到前台、更新只回一句话。
// 预览里没有游戏在跑（`running` 空）。测试可以在页面加载前放 `window.__kotoneGameLibrarySeed`：
//   { games?: 覆盖或加的游戏（带 chat / hotwords）, installed?: 本机的游戏 }
// apps/desktop/src/lib/ipc/pluginsMock.ts 引它；页面本身（app/main.html）由 vite.config.ts 的 mcpAppsDevServer 给。
import builtinGames from "../data/games.json";
import builtinChat from "../data/chat.json";
import en from "../messages/en.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";

// i18n-ignore-start：下面的中文是插件 crate 自己的字（清单里的中文就是键，英文在 messages/en.json；工具的错误照 Rust 原样回），
// 不是宿主界面的字；一直到文件末尾
export const GAME_LIBRARY_PAGE = "ui://game-library/main";
const ANY = "*";

export const gameLibraryManifest: PluginManifest = {
  id: "game-library",
  name: "游戏库",
  description: "找到电脑里装了的游戏，帮你启动、切到前台、关掉、去更新；游戏开了、关了、切前后台时告诉自动化和别的插件",
  games: [],
  adapter: null,
  enabledByDefault: true,
  sources: [],
  pages: [],
  agent: { overview: "", rule: "" },
  // 清单 [[events]]（后端 `builtin::event_specs` 放进 `plugins_list` 的清单里）
  events: [
    { type: "game-library.started", label: "游戏开了", data: { game: "游戏 id（lol、cs2……）", name: "游戏的名字" }, needs: [] },
    { type: "game-library.stopped", label: "游戏关了", data: { game: "游戏 id", name: "游戏的名字", playedSeconds: "这次开了多久（秒），从 startedAt 算起", elapsedSeconds: "同 playedSeconds", startedAt: "这次是什么时候开的" }, needs: [] },
    { type: "game-library.focused", label: "游戏切到了前台", data: { game: "游戏 id" }, needs: [] },
    { type: "game-library.unfocused", label: "游戏切到了后台", data: { game: "游戏 id" }, needs: [] },
  ],
};

/** `plugins_list` 里走插件桥的内置插件多出来的那些（后端 `builtin::describe`）。 */
export const gameLibraryBridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: [{ uri: GAME_LIBRARY_PAGE, title: "游戏库" }],
  library: true,
};

const AUTOMATION_AND_PAGE: PluginVisibility[] = ["model", "app"];
export const gameLibraryTools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  ...["find", "launch", "focus", "update", "state", "export", "import"].map((n) => ({
    name: `game-library.${n}`, needs: [], visibility: AUTOMATION_AND_PAGE, page: null,
  })),
  ...["close", "channel.next"].map((n) => ({ name: `game-library.${n}`, needs: [], visibility: ["model"] as PluginVisibility[], page: null })),
  ...["games", "save", "remove", "icon", "console"].map((n) => ({
    name: `game-library.${n}`, needs: [], visibility: ["app"] as PluginVisibility[], page: null,
  })),
];

type Keys = Record<string, unknown> & { console?: { cfg_dir: string; trigger_key?: string } };
interface Game {
  id: string;
  name: string;
  processNames: string[];
  launchPath: string;
  icon: string | null;
  needsElevatedInput: boolean;
  exclusiveFullscreen: boolean;
  builtin: boolean;
  chat: Keys;
  hotwords: string[];
  chatRegion?: { x: number; y: number; width: number; height: number };
}
interface Installed {
  id: string;
  name: string;
  source: string;
  installDir: string;
  launch: string | null;
  processNames: string[];
  needsAdmin: boolean;
}
type Seed = { games?: Partial<Game>[]; installed?: Installed[] };

const hotwordFiles = import.meta.glob<string>("../data/hotwords/*.txt", { query: "?raw", import: "default", eager: true });
const iconFiles = import.meta.glob<string>("../data/icons/*.webp", { query: "?inline", import: "default", eager: true });
// 1×1 的 PNG：本机游戏的“程序图标”
const PROGRAM_ICON = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

const chatData = builtinChat as Record<string, Keys>;
const words = (id: string) => (hotwordFiles[`../data/hotwords/${id}.txt`] ?? "").split(/\r?\n/).map((w) => w.trim()).filter(Boolean);

function shipped(id: string): Game | null {
  const g = (builtinGames as Record<string, unknown>[]).find((x) => x.id === id);
  if (!g) return null;
  return {
    id,
    name: String(g.name),
    processNames: [...(g.processNames as string[])],
    // 预览里给英雄联盟填的启动路径（和以前的预览数据一样）
    launchPath: id === "lol" ? "C:\\Riot Games\\Riot Client\\RiotClientServices.exe" : "",
    icon: (g.icon as string | undefined) ?? null,
    needsElevatedInput: g.needsElevatedInput !== false,
    exclusiveFullscreen: g.exclusiveFullscreen !== false,
    builtin: true,
    chat: structuredClone(chatData[id] ?? chatData[ANY]),
    hotwords: words(id),
  };
}

// 示例数据（本机的游戏）
const INSTALLED: Installed[] = [
  { id: "tencent:lol", name: "英雄联盟（国服）", source: "tencent", installDir: "C:\\WeGameApps\\英雄联盟", launch: "\"C:\\WeGameApps\\英雄联盟\\WeGameLauncher\\launcher.exe\"", processNames: ["League of Legends.exe"], needsAdmin: true },
  { id: "hoyo:hk4e_cn", name: "原神", source: "hoyoplay", installDir: "D:\\miHoYo Launcher\\games\\Genshin Impact Game", launch: "\"D:\\miHoYo Launcher\\games\\Genshin Impact Game\\YuanShen.exe\"", processNames: ["YuanShen.exe"], needsAdmin: true },
  { id: "steam:570", name: "Dota 2", source: "steam", installDir: "D:\\SteamLibrary\\steamapps\\common\\dota 2 beta", launch: "steam://rungameid/570", processNames: [], needsAdmin: false },
];
const STEAM_DIRS: Record<string, string> = { dota2: "D:\\SteamLibrary\\steamapps\\common\\dota 2 beta", cs2: "D:\\SteamLibrary\\steamapps\\common\\Counter-Strike Global Offensive" };

interface State {
  games: Game[];
  any: { chat: Keys; hotwords: string[] };
  installed: Installed[];
  icons: Record<string, string | null>;
  console: Record<string, string | null>;
}
let state: State | null = null;

function current(): State {
  if (state) return state;
  const seed = ((globalThis as { __kotoneGameLibrarySeed?: Seed }).__kotoneGameLibrarySeed ?? {}) as Seed;
  const games = (builtinGames as { id: string }[]).map((g) => shipped(g.id)!);
  for (const extra of seed.games ?? []) {
    const i = games.findIndex((g) => g.id === extra.id);
    const base = i >= 0 ? games[i] : { ...shipped("lol")!, id: extra.id!, name: extra.id!, processNames: [], launchPath: "", icon: null, builtin: false, chat: structuredClone(chatData[ANY]), hotwords: [] };
    const merged = { ...base, ...structuredClone(extra) } as Game;
    if (i >= 0) games[i] = merged; else games.push(merged);
  }
  const icons: Record<string, string | null> = {};
  for (const g of games) icons[g.id] = g.icon ? (iconFiles[`../data/icons/${g.icon}`] ?? null) : null;
  state = {
    games,
    any: { chat: structuredClone(chatData[ANY]), hotwords: [] },
    installed: structuredClone(seed.installed ?? INSTALLED),
    icons,
    console: {},
  };
  return state;
}

const ok = (data: unknown, text?: string): PluginToolResult =>
  ({ content: { status: "ok", text: text ?? JSON.stringify(data) }, structuredContent: data });

function view(g: Game) {
  const { icon, ...rest } = g;
  return structuredClone({ ...rest, icon });
}

function target(id: string): { game: Game | null; installed: Installed | null } {
  const s = current();
  const installed = s.installed.find((g) => g.id === id) ?? null;
  const game = s.games.find((g) => g.id === id) ?? null;
  return { game, installed };
}

function consoleStatus(id: string) {
  const s = current();
  const game = s.games.find((g) => g.id === id);
  const keys = game?.chat.console ?? null;
  if (!keys) throw new Error(`「${game?.name ?? id}」的按键数据没有控制台通道`);
  const installDir = STEAM_DIRS[id] ?? null;
  const writtenAt = s.console[id] ?? null;
  return {
    supported: true,
    installDir,
    cfgDir: installDir ? `${installDir}\\${keys.cfg_dir.replaceAll("/", "\\")}` : null,
    enabled: writtenAt !== null,
    writtenAt,
    keyMismatch: false,
    triggerKey: keys.trigger_key ?? "F23",
    gameRunning: false,
    needsRestart: false,
  };
}

function decode(data: string): string {
  const bytes = Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
  return new TextDecoder().decode(bytes);
}

/** 游戏库的工具（页面经桥调；自动化的那几个在预览里也走这里）。认不得的工具是 null。 */
export function gameLibraryCall(tool: string, args: Record<string, unknown>): PluginToolResult | null {
  const s = current();
  const id = typeof args.game === "string" ? args.game : "";
  switch (tool) {
    case "game-library.games":
      return ok({ games: s.games.map(view), default: structuredClone(s.any), running: [], foreground: null });
    case "game-library.find": {
      const query = typeof args.query === "string" ? args.query : "";
      return ok({ games: structuredClone(query ? s.installed.filter((g) => g.name.includes(query)) : s.installed) });
    }
    case "game-library.state":
      return ok({ playing: [] });
    case "game-library.icon": {
      if (id in s.icons) return ok({ dataUrl: s.icons[id] });
      return ok({ dataUrl: s.installed.some((g) => g.id === id) ? PROGRAM_ICON : null });
    }
    case "game-library.launch": {
      const { game, installed } = target(id);
      if (!game && !installed) throw new Error(`游戏库里没有 ${id}`);
      return ok({ launched: true, alreadyRunning: false, game: (installed ?? game)!.name, via: installed?.source ?? "launchPath" });
    }
    case "game-library.focus":
      throw new Error("预览里没有游戏在跑");
    case "game-library.update": {
      const { game, installed } = target(id);
      if (!installed) throw new Error(`「${game?.name ?? id}」不是经启动器装的，Kotone 不知道怎么更新它`);
      return installed.source === "steam"
        ? ok({ game: installed.name, needsUpdate: false, state: "ok", opened: null })
        : ok({ game: installed.name, needsUpdate: null, opened: installed.source });
    }
    case "game-library.export": {
      const game = s.games.find((g) => g.id === id);
      if (!game) throw new Error(`游戏库里没有 ${id}`);
      return ok({ kotoneGame: 1, id: game.id, name: game.name, processNames: game.processNames, launchPath: game.launchPath, chat: game.chat, hotwords: game.hotwords });
    }
    case "game-library.import": {
      if (typeof args.data !== "string") throw new Error("预览里只能导入文件的内容");
      let data: Record<string, unknown>;
      try {
        data = JSON.parse(decode(args.data));
      } catch {
        throw new Error("预览里只认导出的小 JSON（.kprofile 要在桌面端导入）");
      }
      const gid = String(data.id ?? "");
      if (!/^[a-z0-9][a-z0-9_-]{0,63}$/.test(gid)) throw new Error("导入的文件没有合法的 id");
      const existing = s.games.find((g) => g.id === gid);
      const game: Game = {
        ...(existing ?? { id: gid, icon: null, needsElevatedInput: true, exclusiveFullscreen: true, builtin: false }),
        id: gid,
        name: String(data.name ?? existing?.name ?? gid),
        processNames: Array.isArray(data.processNames) ? (data.processNames as string[]) : existing?.processNames ?? [],
        launchPath: typeof data.launchPath === "string" ? data.launchPath : existing?.launchPath ?? "",
        chat: (data.chat as Keys) ?? existing?.chat ?? structuredClone(chatData[ANY]),
        hotwords: Array.isArray(data.hotwords) ? (data.hotwords as string[]) : existing?.hotwords ?? [],
      } as Game;
      if (existing) Object.assign(existing, game); else { s.games.push(game); s.icons[gid] = null; }
      return ok({ imported: view(existing ?? game) });
    }
    case "game-library.save": {
      if (id === ANY) {
        if (args.chat) s.any.chat = structuredClone(args.chat as Keys);
        if (Array.isArray(args.hotwords)) s.any.hotwords = [...(args.hotwords as string[])];
        return ok({ saved: { id: ANY, ...structuredClone(s.any) } });
      }
      const game = s.games.find((g) => g.id === id);
      if (!game) throw new Error(`游戏库里没有 ${id}`);
      const procs = Array.isArray(args.processNames) ? (args.processNames as string[]) : null;
      for (const p of procs ?? []) {
        const other = s.games.find((g) => g.id !== id && g.processNames.some((q) => q.toLowerCase() === p.toLowerCase()));
        if (other) throw new Error(`${p} 已经是「${other.name}」的进程`);
      }
      if (typeof args.name === "string" && args.name.trim()) game.name = args.name.trim();
      if (procs) game.processNames = procs;
      if (typeof args.launchPath === "string") game.launchPath = args.launchPath.trim();
      if (typeof args.needsElevatedInput === "boolean") game.needsElevatedInput = args.needsElevatedInput;
      if (typeof args.exclusiveFullscreen === "boolean") game.exclusiveFullscreen = args.exclusiveFullscreen;
      if (args.chat) game.chat = structuredClone(args.chat as Keys);
      if (Array.isArray(args.hotwords)) game.hotwords = [...(args.hotwords as string[])];
      if (args.chatRegion === null) delete game.chatRegion;
      if (args.icon === null) { game.icon = null; s.icons[id] = null; }
      else if (args.icon && typeof args.icon === "object") {
        const icon = args.icon as { extension: string; data: string };
        game.icon = `${id}.${icon.extension}`;
        s.icons[id] = `data:image/${icon.extension === "jpg" ? "jpeg" : icon.extension};base64,${icon.data}`;
      }
      return ok({ saved: view(game) });
    }
    case "game-library.remove": {
      const i = s.games.findIndex((g) => g.id === id);
      if (i < 0) throw new Error(`游戏库里没有 ${id}`);
      const original = shipped(id);
      if (original) {
        s.games[i] = original;
        s.icons[id] = original.icon ? (iconFiles[`../data/icons/${original.icon}`] ?? null) : null;
        return ok({ result: "reset" });
      }
      s.games.splice(i, 1);
      delete s.icons[id];
      return ok({ result: "deleted" });
    }
    case "game-library.console": {
      if (typeof args.enabled === "boolean") {
        consoleStatus(id);
        s.console[id] = args.enabled ? "2026-11-22 01:00:00 +08:00" : null;
      }
      return ok(consoleStatus(id));
    }
    default:
      return null;
  }
}
// i18n-ignore-end
