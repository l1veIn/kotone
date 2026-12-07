/**
 * 浏览器预览 / E2E 用的插件市场模拟（对应后端 `plugins/host/market_cmd.rs`）。
 * 支持 `window.__kotoneMarketSeed` 注入自定义市场目录与已安装版本。
 */
import type {
  MarketCheckUpdatesResult,
  MarketInstallResult,
  MarketInstallSourceKind,
  MarketListResult,
  MarketPluginItem,
  MarketProgress,
} from "../pluginMarket";
import { previewPluginRemoved } from "../automation";
import { installedServerVersion, remove as removeMcpServer, upsertMarketServer } from "./mcpServersMock";

interface SeedState {
  plugins?: Partial<MarketPluginItem>[];
  updated?: string;
}

// i18n-ignore-start：浏览器预览的插件市场示例数据
const DEFAULT_ENTRIES: MarketPluginItem[] = [
  {
    id: "apex-stats",
    name: "Apex 战绩助手",
    description: "查询 Apex Legends 实时段位、赛季数据与武器统计。",
    author: "Kotone Community",
    npm: "@kotone-plugins/apex-stats",
    repo: "https://github.com/kotone-plugins/apex-stats",
    version: "0.4.0",
    kotone: ">=0.2",
    tags: ["apex", "fps", "stats"],
    homepage: "https://github.com/kotone-plugins/apex-stats",
    installed: false,
    installedVersion: null,
    updateAvailable: false,
    source: null,
  },
  {
    id: "steam-deals",
    name: "Steam 特惠雷达",
    description: "关注愿望单史低价格变动并在特惠开始时提醒你。",
    author: "Kotone Community",
    npm: "@kotone-plugins/steam-deals",
    repo: "https://github.com/kotone-plugins/steam-deals",
    version: "1.2.0",
    kotone: ">=0.2",
    tags: ["steam", "deals"],
    homepage: "https://github.com/kotone-plugins/steam-deals",
    installed: false,
    installedVersion: null,
    updateAvailable: false,
    source: null,
  },
  {
    id: "obs-scene",
    name: "OBS 场景切换",
    description: "通过本地 WebSocket 联动 OBS 切换直播与录屏场景。",
    author: "Kotone Community",
    npm: "@kotone-plugins/obs-scene",
    repo: "https://github.com/kotone-plugins/obs-scene",
    version: "0.2.1",
    kotone: ">=0.2",
    tags: ["obs", "stream"],
    homepage: "https://github.com/kotone-plugins/obs-scene",
    installed: false,
    installedVersion: null,
    updateAvailable: false,
    source: null,
  },
];
// i18n-ignore-end

let catalog: MarketPluginItem[] | null = null;
let seededInitialServers = false;
const progressListeners = new Set<(progress: MarketProgress) => void>();

function compareSemver(a: string, b: string): number {
  const pa = a.replace(/^v/, "").split(".").map((n) => parseInt(n, 10) || 0);
  const pb = b.replace(/^v/, "").split(".").map((n) => parseInt(n, 10) || 0);
  for (let i = 0; i < 3; i++) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

function ensureCatalog(): MarketPluginItem[] {
  if (!catalog) {
    const seed = (globalThis as { __kotoneMarketSeed?: SeedState | MarketPluginItem[] }).__kotoneMarketSeed;
    const raw = Array.isArray(seed) ? seed : seed?.plugins;
    const base = raw ?? DEFAULT_ENTRIES;
    catalog = base.map((item) => ({
      id: item.id ?? "demo-plugin",
      name: item.name ?? item.id ?? "demo-plugin",
      description: item.description ?? "",
      author: item.author ?? "Community",
      npm: item.npm ?? null,
      repo: item.repo ?? null,
      version: item.version ?? "0.2.0",
      kotone: item.kotone ?? ">=0.2",
      icon: item.icon ?? null,
      tags: [...(item.tags ?? [])],
      homepage: item.homepage ?? null,
      latestZipUrl: item.latestZipUrl ?? null,
      sha256: item.sha256 ?? null,
      installed: !!item.installed,
      installedVersion: item.installedVersion ?? null,
      updateAvailable: !!item.updateAvailable,
      source: item.source ?? null,
    }));
  }
  if (!seededInitialServers) {
    seededInitialServers = true;
    const hasSeed = !!(globalThis as { __kotoneMarketSeed?: unknown }).__kotoneMarketSeed;
    if (hasSeed) {
      for (const item of catalog) {
        if (item.installed && !installedServerVersion(item.id)) {
          upsertMarketServer({
            id: item.id,
            name: item.name,
            version: item.installedVersion ?? item.version,
            description: item.description,
            websiteUrl: item.homepage,
            command: `${item.id}.exe`,
          });
        }
      }
    }
  }
  return catalog;
}

function syncWithMcp(items: MarketPluginItem[]): MarketPluginItem[] {
  return items.map((item) => {
    const mcpVer = installedServerVersion(item.id);
    const installedVersion = mcpVer ?? (item.installed ? item.installedVersion : null);
    const installed = !!installedVersion;
    const updateAvailable = installed && compareSemver(item.version, installedVersion) > 0;
    return {
      ...item,
      installed,
      installedVersion,
      updateAvailable,
      source: installed ? (item.source ?? "market") : null,
    };
  });
}

function emitProgress(progress: MarketProgress): void {
  for (const listener of progressListeners) listener(progress);
}

export function onProgress(handler: (progress: MarketProgress) => void): () => void {
  progressListeners.add(handler);
  return () => {
    progressListeners.delete(handler);
  };
}

export async function listMarket(registry?: string): Promise<MarketListResult> {
  const list = syncWithMcp(ensureCatalog());
  catalog = list;
  return {
    version: 1,
    updated: "2026-12-07T00:00:00Z",
    registry: registry?.trim() || "https://registry.npmmirror.com",
    plugins: structuredClone(list),
  };
}

export async function checkUpdates(registry?: string): Promise<MarketCheckUpdatesResult> {
  const res = await listMarket(registry);
  return {
    registry: res.registry,
    updated: res.updated,
    updates: res.plugins
      .filter((p) => p.installed && p.updateAvailable)
      .map((p) => ({
        id: p.id,
        name: p.name,
        installedVersion: p.installedVersion,
        version: p.version,
        source: p.source,
        npm: p.npm,
        repo: p.repo,
        latestZipUrl: p.latestZipUrl,
        sha256: p.sha256,
      })),
  };
}

function normalizeId(raw: string): string {
  return (
    raw
      .trim()
      .toLowerCase()
      .replace(/^npm:/, "")
      .replace(/^https?:\/\/github\.com\//, "")
      .replace(/^@[^/]+\//, "")
      .split(/[/\\]/)
      .pop()
      ?.replace(/(@.*|\.zip|\.git)$/i, "")
      .replace(/[^a-z0-9-]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 32) || "custom-plugin"
  );
}

export async function installPlugin(params: {
  sourceKind: "market" | "npm" | "git" | "local" | "update";
  target: string;
  registry?: string;
  mirror?: string;
  sha256?: string;
  command?: string;
}): Promise<MarketInstallResult> {
  const list = syncWithMcp(ensureCatalog());
  const target = params.target.trim();
  if (!target) throw new Error("target is required");

  let entry = list.find((p) => p.id === target);
  if ((params.sourceKind === "market" || params.sourceKind === "update") && !entry) {
    throw new Error(`not found: ${target}`);
  }

  const id = entry?.id ?? normalizeId(target);
  const name = entry?.name ?? id;
  const version = entry?.version ?? "0.2.0";
  const previousVersion = entry?.installedVersion ?? installedServerVersion(id);
  const upgraded = !!previousVersion;
  const source: MarketInstallSourceKind =
    params.sourceKind === "update" ? (entry?.source ?? "market") : params.sourceKind;

  // i18n-ignore-start：模拟后端安装进度阶段
  const stages: [MarketProgress["stage"], string, number][] = [
    ["fetching_metadata", `正在获取 ${name} 元数据…`, 15],
    ["downloading", `正在下载 ${name} v${version}…`, 45],
    ["verifying", "正在校验包完整性…", 65],
    ["extracting", "正在解包…", 80],
    ["validating", "正在按插件标准 0.2 检查插件包…", 90],
    ["configuring", "正在写入启动配置…", 96],
    ["done", `已安装 ${name} v${version}`, 100],
  ];
  // i18n-ignore-end
  for (const [stage, message, percent] of stages) {
    emitProgress({ stage, pluginId: id, message, percent });
    await new Promise((r) => setTimeout(r, 15));
  }

  const cmd = params.command?.trim() || `${id}.exe`;
  upsertMarketServer({
    id,
    name,
    version,
    description: entry?.description ?? target,
    websiteUrl: entry?.homepage,
    command: cmd,
  });

  if (entry) {
    entry.installed = true;
    entry.installedVersion = version;
    entry.updateAvailable = false;
    entry.source = source;
  } else {
    list.push({
      id,
      name,
      description: target,
      author: "External",
      npm: source === "npm" ? target : null,
      repo: source === "git" ? target : null,
      version,
      kotone: ">=0.2",
      tags: [source],
      installed: true,
      installedVersion: version,
      updateAvailable: false,
      source,
    });
  }
  catalog = list;

  return {
    install: {
      id,
      name,
      version,
      dir: `C:\\Users\\me\\.kotone\\plugins\\${id}\\package`,
      source,
      upgraded,
      previousVersion,
      command: cmd,
      args: ["--stdio"],
      sha256: params.sha256?.trim() || "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
      integrity: source === "npm" || source === "market" ? "sha512-mock" : null,
    },
  };
}

export async function uninstallPlugin(id: string, keepCopies = true): Promise<void> {
  await removeMcpServer(id);
  previewPluginRemoved(id, keepCopies);
  const list = ensureCatalog();
  for (const item of list) {
    if (item.id === id) {
      item.installed = false;
      item.installedVersion = null;
      item.updateAvailable = false;
      item.source = null;
    }
  }
  catalog = list;
}
