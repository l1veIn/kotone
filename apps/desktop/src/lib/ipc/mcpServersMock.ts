/**
 * dev:web 的第三方插件（MCP 方案第 2 期）：照桌面端 `plugins/host/mcp_servers_cmd.rs` / `plugins/host/third_party.rs` 在内存里模拟
 * `mcp.json` 里的服务器——粘贴的配置认出候选、从 Claude Desktop / VS Code 导入（两份示例配置）、加 / 删 / 信任 /
 * 重新连接 / 填 Key。加进来的服务器“连上”以后有两个工具（`<id>.echo` 标了只读、`<id>.add` 没标）。
 * 测试可以在页面加载前放 `window.__kotoneMcpSeed`（服务器列表）当作手改 `mcp.json` 加的（没信任），
 * 放 `window.__kotoneMcpFileSeed`（`{fileError?, problems?}`）当作 `mcp.json` 读不出来、有没加进来的项。
 * 服务器可以带 `kotoneManifest`（它的清单、问题，照后端 `Server::manifest_view`）：`manifest.standard` 是 `0.1` 的当 0.1 清单
 * （ADR 065 第 5 期：只给工具，事件和观察项不加载，`needsUpgrade`）；别的（缺省 0.2、Kotone 带的适配清单）的观察项由 Kotone
 * 替插件跑，连上了就“在查”（挂在游戏上的还要 `gameRunning`），不然“等插件起来”。`tools` 换掉默认的两个工具（写 `readOnly`，
 * 可以写 `visibility`：给伙伴 / 页面，照后端 0.2 清单的 `visible_to` 换算）。`pages` 是它的 MCP App 页面（ADR 066：地址照它自己的
 * `ui://<id>/…`），内容由 Vite 开发服务器给（vite.config.ts 的 mcpAppsDevServer，`hello` 的是 crates/kotone-plugin/examples/hello/app）。
 * 不连任何真的服务器。
 */
import type { PluginInfo } from "../plugins";
import type { KotoneManifestInfo, PluginMessages, McpCandidate, McpFileStatus, McpImportSource, McpProblem, RemoteInfo, RemoteWatch, TrustFacts } from "../mcpServers";
import { getSettings } from "./browserMock";

interface MockServer {
  id: string;
  entry: Record<string, unknown>;
  trusted: boolean;
  /** 填了的 Key。 */
  keys: Record<string, string>;
  status: RemoteInfo["status"];
  error?: string | null;
  /** 有 MCP App 页面（`ui://<id>/app`）。 */
  app?: boolean;
  title?: string;
  icon?: string;
  /** 服务器说的版本、一句话说明、主页（握手时的 serverInfo；没写时版本 1.0.0，没有说明和主页）。 */
  version?: string;
  description?: string;
  websiteUrl?: string;
  /** 它的清单（没写 = 没有清单）。`manifest` 里没写的字段用默认值。 */
  kotoneManifest?: Partial<Omit<KotoneManifestInfo, "manifest">> & { manifest?: Partial<KotoneManifestInfo["manifest"]> };
  /** 换掉默认的两个工具（echo、add）。`visibility` 不写 = 伙伴和页面都给。 */
  tools?: { name: string; readOnly: boolean; title?: string; description?: string; visibility?: ("model" | "app")[] }[];
  /** 它的 MCP App 页面（`ui://<id>/…`）；写了就不用 `app` 那个默认的 `ui://<id>/app`。`slug` 是回环代理里的那一段（不写按顺序 r0、r1……；
   * vite.config.ts 给 `hello` 的 `mini` 这一段的是侧栏小页面 mini.html）。 */
  pages?: { uri: string; title: string; slug?: string }[];
  cards?: { uri: string; title: string; slug?: string }[];
  /** 0.2 清单的 `[sidebar]`（ADR 066 第 3 期）：侧栏小页面的地址，要在 `pages` 里。 */
  sidebar?: string;
  /** 插件清单里的名字（0.2 清单的 `name`；不写用 id）。 */
  name?: string;
  /** 装进来的包里的 `messages/<BCP47>.json`（ADR 066“国际化”，照后端 `Server::messages`）。 */
  i18n?: PluginMessages;
  /** 它挂的游戏开着（等游戏的插件这时才起来，观察项“在查”）。 */
  gameRunning?: boolean;
  /** 连续失败停下了的观察项：事件名 → 原因（点“重试”清掉）。 */
  stoppedWatches?: Record<string, string>;
  /** 0.2 清单的数据开关和许可说明（照后端：接桥的才带进插件清单）。 */
  sources?: { id: string; name: string; description?: string; enabledByDefault?: boolean; risk?: string }[];
  notices?: { id: string; title: string; body: string; links?: string[] }[];
}

type RawWatch = { event: string; tool: string; arguments?: Record<string, unknown>; everySeconds?: number; compare: "changed" | "new";
  field?: string; to?: string | string[]; list?: string | null; id?: string };

function toolsOf(s: MockServer): { name: string; readOnly: boolean; title?: string; description?: string; visibility?: ("model" | "app")[] }[] {
  return s.tools ?? [
    { name: "echo", readOnly: true, title: "Echo", description: "Echo the text back" },
    { name: "add", readOnly: false, title: "Add", description: "Add a note" },
  ];
}

/** 照后端 `Server::watches_view`：0.1 清单的没有；没信任的“不能查”；停下的说原因；别的连上了就“在查”（挂在游戏上的要游戏
 * 开着），不然“等插件起来”。 */
function watchesOf(s: MockServer, enabled: boolean): RemoteWatch[] {
  const m = kotoneManifest(s);
  if (m.needsUpgrade) return [];
  const games = m.manifest.games.length > 0;
  const running = enabled && s.status === "connected" && (!games || !!s.gameRunning);
  // i18n-ignore-start：预览里模拟后端说的原因
  const status = (event: string): RemoteWatch["status"] =>
    s.stoppedWatches?.[event] ? { state: "stopped", reason: `连续 5 次没查成，停下了：${s.stoppedWatches[event]}` }
      : !s.trusted ? { state: "blocked", reason: "还没信任这个插件：在它的设置里信任以后才查" }
      : { state: running ? "polling" : "waiting" };
  // i18n-ignore-end
  return (m.manifest.watches as unknown as RawWatch[]).map((w) => {
    const every = w.everySeconds ?? 60;
    return {
      ...w, arguments: w.arguments ?? {}, everySeconds: every, to: w.to === undefined ? undefined : Array.isArray(w.to) ? w.to : [w.to],
      type: `${s.id}.${w.event}`, label: m.manifest.events.find((e) => e.name === w.event)?.label ?? "",
      intervalSeconds: Math.max(every, 10), from: m.source, readOnly: true, digest: "", on: true, confirmed: true, allowUnmarked: false,
      status: status(w.event), lastError: s.stoppedWatches?.[w.event] ?? null, failures: s.stoppedWatches?.[w.event] ? 5 : 0, sent: 0,
    } as RemoteWatch;
  });
}

/** `remote_watch_retry`：停下的重新查。 */
export async function retryWatch(id: string, event: string): Promise<void> {
  const s = all().find((x) => x.id === id);
  if (s?.stoppedWatches) delete s.stoppedWatches[event];
}

/** 照后端 `Server::manifest_view`：没写的用默认值（没有清单）；0.1 清单的事件、观察项不加载，另给 `legacyEvents`。 */
function kotoneManifest(s: MockServer): KotoneManifestInfo {
  const seed = s.kotoneManifest ?? {};
  const standard = seed.manifest?.standard ?? "0.2";
  const legacy = (seed.source ?? "none") !== "none" && standard === "0.1";
  const events = seed.manifest?.events ?? [];
  return {
    source: "none", local: false, newerStandard: false, unknown: [], problems: [], unknownGames: [], hostStandard: "0.2",
    localPath: `C:\\Users\\me\\.kotone\\plugins\\${s.id}\\package\\plugin.toml`,
    needsUpgrade: legacy, bridge: !legacy && seed.source === "server",
    legacyEvents: legacy ? events.map((e) => ({ name: e.name, label: e.label })) : [],
    ...seed,
    manifest: {
      games: [], risk: null, ...seed.manifest, standard,
      events: legacy ? [] : events, watches: legacy ? [] : (seed.manifest?.watches ?? []),
    },
  };
}

let servers: MockServer[] | null = null;
let file: { fileError: string | null; problems: McpProblem[] } | null = null;

function fileState(): { fileError: string | null; problems: McpProblem[] } {
  if (!file) {
    const seed = (globalThis as { __kotoneMcpFileSeed?: Partial<McpFileStatus> }).__kotoneMcpFileSeed;
    file = { fileError: seed?.fileError ?? null, problems: Array.isArray(seed?.problems) ? [...seed.problems] : [] };
  }
  return file;
}

/** `mcp_servers_status`。 */
export async function status(): Promise<McpFileStatus> {
  const state = fileState();
  return { path: "C:\\Users\\me\\.kotone\\mcp.json", fileError: state.fileError, problems: [...state.problems] };
}

/** `mcp_servers_reload`：预览里没有文件，读不出来的照旧读不出来。 */
export async function reload(): Promise<void> {
  if (fileState().fileError) throw new Error(fileState().fileError ?? "");
}

function all(): MockServer[] {
  if (!servers) {
    const seed = (globalThis as { __kotoneMcpSeed?: MockServer[] }).__kotoneMcpSeed;
    servers = Array.isArray(seed) ? seed.map((s) => ({ ...s, keys: s.keys ?? {}, trusted: s.trusted ?? false, status: s.status ?? "notConnected" })) : [];
  }
  return servers;
}

const SECRET = /KEY|TOKEN|SECRET|PASSWORD|PASSWD|AUTH|CREDENTIAL|COOKIE|BEARER/i;
const placeholders = (text: string) => [...text.matchAll(/\$\{input:([A-Za-z0-9_.-]{1,64})\}/g)].map((x) => x[1]);

function strings(entry: Record<string, unknown>): string[] {
  const values = (key: string) => Object.values((entry[key] as Record<string, unknown>) ?? {}).map(String);
  return [String(entry.command ?? ""), String(entry.url ?? ""), ...((entry.args as unknown[]) ?? []).map(String), ...values("env"), ...values("headers")];
}

function facts(entry: Record<string, unknown>): TrustFacts | { error: string } {
  if (String(entry.type ?? "").toLowerCase() === "sse") return { error: "HTTP+SSE" };
  const keys = [...new Set(strings(entry).flatMap(placeholders))].sort();
  if (typeof entry.url === "string" && !entry.command) {
    return { kind: "http", summary: entry.url, url: entry.url, headerNames: Object.keys((entry.headers as object) ?? {}), keys };
  }
  if (typeof entry.command !== "string" || !entry.command) return { error: "command / url" };
  const args = ((entry.args as unknown[]) ?? []).map(String);
  const runner = /^(npx|uvx|bunx|pipx)$/i.test(entry.command);
  return {
    kind: "stdio",
    summary: [entry.command, ...args].join(" "),
    command: entry.command,
    args,
    cwd: (entry.cwd as string) ?? null,
    package: runner ? (args.find((a) => !a.startsWith("-")) ?? null) : null,
    envNames: Object.keys((entry.env as object) ?? {}),
    keys,
  };
}

/** 明文写着的 Key 换成 `${input:名字}`（和后端 `split_secrets` 一样的规矩）。 */
function splitSecrets(entry: Record<string, unknown>): { entry: Record<string, unknown>; moved: [string, string][] } {
  const out = JSON.parse(JSON.stringify(entry)) as Record<string, unknown>;
  const moved: [string, string][] = [];
  for (const field of ["env", "headers"]) {
    const map = out[field] as Record<string, unknown> | undefined;
    if (!map) continue;
    for (const [name, value] of Object.entries(map)) {
      if (typeof value === "string" && value.trim() && !placeholders(value).length && SECRET.test(name)) {
        moved.push([name, value]);
        map[name] = `\${input:${name}}`;
      }
    }
  }
  return { entry: out, moved };
}

function suggestName(entry: Record<string, unknown>): string {
  const f = facts(entry);
  if ("error" in f) return "mcp-server";
  if (f.kind === "http") {
    const host = (f.url ?? "").split("://")[1]?.split(/[/:?]/)[0] ?? "";
    if (host === "localhost" || /^[\d.]+$/.test(host)) return "local";
    return host.split(".").find((l) => !["www", "mcp", "api", "mcp-api"].includes(l)) ?? host;
  }
  const base = (f.package ?? f.command ?? "").split("/").pop()!.split("@").find(Boolean) ?? "";
  return base.replace(/^(server-|mcp-server-|mcp-)/, "").replace(/(-mcp-server|-mcp|-server)$/, "") || "mcp-server";
}

const BUILT_IN = ["lol", "game-voice", "music", "interpreter", "voice-input", "kotone", "connection", "settings", "game", "browser"];

function suggestId(name: string, taken: (id: string) => boolean): string {
  let id = name.toLowerCase().replace(/[_ .]+/g, "-").replace(/[^a-z0-9-]/g, "").replace(/-+/g, "-").replace(/^-|-$/g, "").slice(0, 28);
  if (!id) id = "mcp-server";
  const usable = (c: string) => !BUILT_IN.includes(c) && !taken(c);
  if (usable(id)) return id;
  for (let n = 2; ; n++) if (usable(`${id}-${n}`)) return `${id}-${n}`;
}

function candidate(name: string, entry: Record<string, unknown>, taken: (id: string) => boolean): McpCandidate {
  const shown = name || suggestName(entry);
  const { moved } = splitSecrets(entry);
  const f = facts(entry);
  const warnings = "envFile" in entry ? ["envFile"] : [];
  const out: McpCandidate = { name: shown, id: suggestId(shown, taken), entry, warnings, movedKeys: moved.map(([k]) => k) };
  if ("error" in f) out.error = f.error;
  else {
    out.facts = { ...f, keys: [...new Set([...f.keys, ...out.movedKeys])].sort() };
    out.alreadyAdded = all().find((s) => JSON.stringify(splitSecrets(s.entry).entry) === JSON.stringify(splitSecrets(entry).entry))?.id ?? null;
  }
  return out;
}

const looksLikeServer = (v: unknown) => !!v && typeof v === "object" && ("command" in (v as object) || "url" in (v as object));

export async function preview(text: string): Promise<{ servers: McpCandidate[] }> {
  let value: unknown;
  const cleaned = text.replace(/^\s*\/\/.*$/gm, "").replace(/,(\s*[}\]])/g, "$1").trim();
  try { value = JSON.parse(cleaned); } catch {
    try { value = JSON.parse(`{${cleaned.replace(/,\s*$/, "")}}`); } catch { throw new Error("JSON"); }
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("JSON");
  const root = value as Record<string, unknown>;
  const map = (root.mcpServers ?? root.servers ?? (root.mcp as Record<string, unknown> | undefined)?.servers) as Record<string, Record<string, unknown>> | undefined;
  const ids: string[] = [];
  const taken = (id: string) => all().some((s) => s.id === id) || ids.includes(id);
  const list: [string, Record<string, unknown>][] = map
    ? Object.entries(map)
    : looksLikeServer(root) ? [["", root]]
    : Object.values(root).every(looksLikeServer) ? (Object.entries(root) as [string, Record<string, unknown>][]) : [];
  if (!list.length) throw new Error("mcpServers / servers");
  return { servers: list.map(([name, entry]) => { const c = candidate(name, entry, taken); ids.push(c.id); return c; }) };
}

export async function importSources(): Promise<{ sources: McpImportSource[] }> {
  const taken = (id: string) => all().some((s) => s.id === id);
  return {
    sources: [
      {
        source: "claude-desktop", name: "Claude Desktop",
        files: [{ path: "C:\\Users\\me\\AppData\\Roaming\\Claude\\claude_desktop_config.json", servers: [
          candidate("time", { command: "uvx", args: ["mcp-server-time", "--local-timezone=Asia/Shanghai"] }, taken),
          candidate("github", { command: "npx", args: ["-y", "@modelcontextprotocol/server-github"], env: { GITHUB_PERSONAL_ACCESS_TOKEN: "ghp_example" } }, taken),
        ] }],
      },
      {
        source: "vscode", name: "VS Code",
        files: [{ path: "C:\\Users\\me\\AppData\\Roaming\\Code\\User\\mcp.json", servers: [
          candidate("weather", { type: "http", url: "https://weather.example.com/mcp", headers: { Authorization: "Bearer ${input:token}" } }, taken),
        ] }],
      },
    ],
  };
}

export async function add(id: string, entry: Record<string, unknown>): Promise<void> {
  if (all().some((s) => s.id === id) || BUILT_IN.includes(id) || !/^[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?$/.test(id)) throw new Error(id);
  const { entry: clean, moved } = splitSecrets(entry);
  const f = facts(clean);
  if ("error" in f) throw new Error(f.error);
  const keys = Object.fromEntries(moved);
  const missing = f.keys.some((k) => !(k in keys));
  all().push({ id, entry: clean, trusted: true, keys, status: missing ? "failed" : "connected", error: missing ? "key" : null });
}

/** 插件市场安装/更新时登记或更新第三方插件记录（预览）。 */
export function upsertMarketServer(opts: {
  id: string;
  name: string;
  version: string;
  description?: string;
  websiteUrl?: string | null;
  command: string;
}): void {
  const list = all();
  const idx = list.findIndex((s) => s.id === opts.id);
  const next: MockServer = {
    ...(idx >= 0 ? list[idx] : { keys: {} }),
    id: opts.id,
    name: opts.name,
    title: opts.name,
    version: opts.version,
    description: opts.description ?? "",
    websiteUrl: opts.websiteUrl ?? undefined,
    entry: { command: opts.command, args: ["--stdio"] },
    trusted: true,
    keys: idx >= 0 ? list[idx].keys : {},
    status: "connected",
    error: null,
    kotoneManifest: { source: "local", manifest: { standard: "0.2", games: [], events: [] } },
  };
  if (idx >= 0) list[idx] = next;
  else list.push(next);
}

/** 预览：按 id 查找当前已登记的第三方插件版本。 */
export function installedServerVersion(id: string): string | null {
  return all().find((s) => s.id === id)?.version ?? null;
}

export async function remove(id: string): Promise<void> {
  // 没加进来的项：只从 mcp.json 删掉这一项（和后端一样，同名的内置插件不受影响）
  const state = fileState();
  if (state.problems.some((p) => p.id === id)) {
    state.problems = state.problems.filter((p) => p.id !== id);
    return;
  }
  servers = all().filter((s) => s.id !== id);
}

export async function trust(id: string, trusted: boolean): Promise<void> {
  const s = all().find((x) => x.id === id);
  if (s) s.trusted = trusted;
}

export async function reconnect(id: string): Promise<{ connected: boolean; error?: string }> {
  const s = all().find((x) => x.id === id);
  if (!s) throw new Error(id);
  const f = facts(s.entry);
  const missing = "error" in f ? [] : f.keys.filter((k) => !(k in s.keys));
  s.status = missing.length ? "failed" : "connected";
  s.error = missing.length ? `key: ${missing.join(", ")}` : null;
  return s.error ? { connected: false, error: s.error } : { connected: true };
}

export async function setKey(id: string, name: string, value: string | null): Promise<void> {
  const s = all().find((x) => x.id === id);
  if (!s) throw new Error(id);
  if (value && value.trim()) s.keys[name] = value.trim();
  else delete s.keys[name];
  s.status = "notConnected";
}

/** 它的 MCP App 页面（后端 `Server::app_pages`；代理路径里的那一段是 `page_slug`，预览里按顺序编 r0、r1……）。 */
function pagesOf(s: MockServer): { uri: string; title: string; slug: string }[] {
  if (s.pages?.length) return s.pages.map((p, i) => ({ ...p, slug: p.slug ?? `r${i}` }));
  return s.app ? [{ uri: `ui://${s.id}/app`, title: "App", slug: "r0" }] : [];
}

/** 哪个开着的第三方插件给了这个 `ui://` 页面（照后端 `plugins/host/apps.rs` 的 `remote_owner`：写了插件就只看它；没写、
 * 又有两个插件给了同一个地址时不猜，报错）。 */
export async function remotePage(uri: string, plugin?: string | null): Promise<{ id: string; slug: string } | null> {
  const settings = await getSettings();
  const owners: { id: string; slug: string }[] = [];
  for (const s of all()) {
    if (plugin && s.id !== plugin) continue;
    if ((settings.plugins?.[s.id]?.enabled ?? true) === false) continue;
    const page = pagesOf(s).find((p) => p.uri === uri)
      ?? s.cards?.map((c, i) => ({ ...c, slug: c.slug ?? `c${i}` })).find((c) => c.uri === uri);
    if (page) owners.push({ id: s.id, slug: page.slug });
  }
  if (owners.length > 1) throw new Error(`${uri}: ${owners.map((o) => o.id).join(", ")}`);
  return owners[0] ?? null;
}

/** 预览里第三方插件的工具被调了（页面调的：宿主已经查过同一个插件、给页面）。`hello.greet` 照 hello 插件回话，别的回一句。 */
export async function remoteCall(id: string, tool: string, args: Record<string, unknown>): Promise<{ content: unknown; structuredContent?: unknown } | null> {
  const s = all().find((x) => x.id === id);
  const spec = s ? toolsOf(s).find((t) => `${s.id}.${t.name}` === tool) : undefined;
  if (!s || !spec) return null;
  if (!(spec.visibility ?? ["model", "app"]).includes("app")) throw new Error(`${tool} 不给页面用`); // i18n-ignore：和后端说的一样
  if (tool === "hello.greet") {
    greetings += 1;
    const name = typeof args.name === "string" && args.name.trim() ? args.name.trim() : "你"; // i18n-ignore：hello 插件的话
    const text = `你好，${name}！`; // i18n-ignore：hello 插件的话
    return { content: text, structuredContent: { text, name, count: greetings } };
  }
  return { content: `${tool} ok` };
}
let greetings = 0;

/** 插件清单里的第三方插件（`plugins_list` 的后半截）。 */
export async function remotePlugins(): Promise<PluginInfo[]> {
  const settings = await getSettings();
  return all().map((s) => {
    const enabled = settings.plugins?.[s.id]?.enabled ?? true;
    const f = facts(s.entry);
    const known = s.status === "connected" || !!s.app || !!s.pages?.length;
    const tools = known ? toolsOf(s).map((t, i) => ({
      name: `${s.id}.${t.name}`, readOnly: t.readOnly, visibility: t.visibility ?? (["model", "app"] as const),
      page: s.app && i === 0 ? `ui://${s.id}/app` : null, title: t.title ?? t.name, description: t.description ?? null,
    })) : [];
    const watches = watchesOf(s, enabled);
    const kotone = kotoneManifest(s);
    const remote: RemoteInfo = {
      status: enabled ? s.status : "notConnected",
      error: s.error ?? null,
      trusted: s.trusted,
      server: known ? {
        name: s.id, title: s.title ?? null, version: s.version ?? "1.0.0", description: s.description ?? null,
        icons: s.icon ? [{ src: s.icon }] : [], websiteUrl: s.websiteUrl ?? null,
      } : null,
      pages: pagesOf(s),
      cards: s.cards,
      toolCount: tools.length,
      skippedTools: [],
      keys: "error" in f ? [] : f.keys.map((name) => ({ name, filled: name in s.keys })),
      fingerprint: "mock",
      toolList: tools.map((t) => ({ ...t, visibility: [...t.visibility] })),
      kotoneManifest: kotone,
      kind: kotone.needsUpgrade ? "legacy" : kotone.bridge ? "bridge" : "plain",
      needsUpgrade: !!kotone.needsUpgrade,
      watches,
      sidebar: s.sidebar && kotone.bridge ? { uri: s.sidebar, slug: pagesOf(s).find((p) => p.uri === s.sidebar)?.slug ?? "" } : null,
      i18n: kotone.bridge ? (s.i18n ?? null) : null,
      watchStopped: (() => {
        const stopped = watches.find((w) => w.status.state === "stopped");
        return stopped && "reason" in stopped.status ? { label: stopped.label, reason: stopped.status.reason } : null;
      })(),
      ...("error" in f ? { configError: f.error } : { config: f }),
    };
    return {
      manifest: {
        id: s.id, name: s.name ?? s.id, description: "error" in f ? f.error : f.summary, games: kotoneManifest(s).manifest.games, adapter: null,
        enabledByDefault: true,
        sources: kotone.bridge ? (s.sources ?? []).map((x) => ({ description: "", enabledByDefault: true, risk: "", ...x })) : [],
        notices: kotone.bridge ? (s.notices ?? []).map((x) => ({ links: [], ...x })) : [],
        pages: [],
      },
      enabled,
      sources: {},
      tools: tools.map((t) => ({ name: t.name, visibility: [...t.visibility], page: t.page, available: enabled })),
      remote,
    } as PluginInfo;
  });
}
