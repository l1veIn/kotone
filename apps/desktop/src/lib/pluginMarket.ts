// 插件市场前端封装：对应后端 `plugins/host/market_cmd.rs`，浏览器预览走 `ipc/pluginMarketMock.ts`。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { writable, type Readable } from "svelte/store";
import { isTauri } from "./ipc";
import * as marketMock from "./ipc/pluginMarketMock";
import { loadMcpStatus } from "./mcpServers";
import { listPlugins } from "./plugins";
import { previewPluginRemoved } from "./automation";

export const MARKET_PROGRESS_EVENT = "kotone://plugin-market-progress";
export const DEFAULT_NPM_REGISTRY = "https://registry.npmmirror.com";
export const OFFICIAL_NPM_REGISTRY = "https://registry.npmjs.org";

export type MarketInstallSourceKind = "market" | "npm" | "git" | "local";
export type MarketProgressStage =
  | "fetching_metadata"
  | "downloading"
  | "verifying"
  | "extracting"
  | "validating"
  | "configuring"
  | "done";

export interface MarketProgress {
  stage: MarketProgressStage;
  pluginId?: string | null;
  message: string;
  percent?: number | null;
}

export interface MarketPluginItem {
  id: string;
  name: string;
  description: string;
  author: string;
  npm?: string | null;
  repo?: string | null;
  version: string;
  kotone?: string | null;
  icon?: string | null;
  tags: string[];
  homepage?: string | null;
  latestZipUrl?: string | null;
  sha256?: string | null;
  installed: boolean;
  installedVersion?: string | null;
  updateAvailable: boolean;
  source?: MarketInstallSourceKind | null;
}

export interface MarketListResult {
  version: number;
  updated: string;
  registry: string;
  plugins: MarketPluginItem[];
}

export interface MarketUpdateItem {
  id: string;
  name: string;
  installedVersion?: string | null;
  version: string;
  source?: MarketInstallSourceKind | null;
  npm?: string | null;
  repo?: string | null;
  latestZipUrl?: string | null;
  sha256?: string | null;
}

export interface MarketCheckUpdatesResult {
  registry: string;
  updated: string;
  updates: MarketUpdateItem[];
}

export interface MarketInstallResult {
  install: {
    id: string;
    name: string;
    version: string;
    dir: string;
    source: MarketInstallSourceKind;
    upgraded: boolean;
    previousVersion?: string | null;
    command?: string | null;
    args: string[];
    sha256?: string | null;
    integrity?: string | null;
  };
  remote?: unknown;
}

const marketStore = writable<MarketListResult | null>(null);
export const marketListStore: Readable<MarketListResult | null> = { subscribe: marketStore.subscribe };

export async function listPluginMarket(registry?: string, mirror?: string): Promise<MarketListResult> {
  const result = isTauri
    ? await invoke<MarketListResult>("plugin_market_list", { registry: registry ?? null, mirror: mirror ?? null })
    : await marketMock.listMarket(registry);
  marketStore.set(result);
  return result;
}

export async function checkPluginMarketUpdates(registry?: string): Promise<MarketCheckUpdatesResult> {
  if (!isTauri) return marketMock.checkUpdates(registry);
  return invoke<MarketCheckUpdatesResult>("plugin_market_check_updates", { registry: registry ?? null });
}

export async function installPluginFromMarket(params: {
  sourceKind: "market" | "npm" | "git" | "local" | "update";
  target: string;
  registry?: string;
  mirror?: string;
  sha256?: string;
  command?: string;
}): Promise<MarketInstallResult> {
  const result = isTauri
    ? await invoke<MarketInstallResult>("plugin_market_install", {
        sourceKind: params.sourceKind,
        target: params.target,
        registry: params.registry ?? null,
        mirror: params.mirror ?? null,
        sha256: params.sha256 ?? null,
        command: params.command ?? null,
      })
    : await marketMock.installPlugin(params);
  await Promise.all([listPlugins(), loadMcpStatus()]);
  try {
    await listPluginMarket(params.registry, params.mirror);
  } catch {
    // 市场列表刷新失败不影响本地安装结果
  }
  return result;
}

export async function uninstallMarketPlugin(id: string, keepCopies = true): Promise<void> {
  if (isTauri) await invoke("plugin_market_uninstall", { id, keepCopies });
  else {
    await marketMock.uninstallPlugin(id, keepCopies);
    previewPluginRemoved(id, keepCopies);
  }
  await Promise.all([listPlugins(), loadMcpStatus()]);
  let currentRegistry: string | undefined;
  marketStore.update((cur) => {
    if (!cur) return cur;
    currentRegistry = cur.registry;
    return {
      ...cur,
      plugins: cur.plugins.map((p) =>
        p.id === id ? { ...p, installed: false, installedVersion: null, updateAvailable: false, source: null } : p,
      ),
    };
  });
  if (currentRegistry) {
    try {
      await listPluginMarket(currentRegistry);
    } catch {
      // 忽略市场离线时的列表刷新错误
    }
  }
}

export function onPluginMarketProgress(handler: (progress: MarketProgress) => void): Promise<UnlistenFn> {
  if (!isTauri) return Promise.resolve(marketMock.onProgress(handler));
  return listen<MarketProgress>(MARKET_PROGRESS_EVENT, (event) => handler(event.payload));
}
