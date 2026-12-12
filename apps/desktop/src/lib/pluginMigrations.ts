// 从内置转到市场的插件。只认旧版本实际写进对话、热键和设置位置的名字和地址。
// 即使还没安装，也要认出旧卡片，插件读不到时 PluginCard 会显示保存的摘要。
import { m } from "./paraglide/messages.js";

import migrations from "../../../../crates/kotone-plugin/src/host/market/migrations.json";

const names: Record<string, () => string> = {
  genshin: m.system_plugins_migration_genshin,
};

export const MARKET_MIGRATIONS = migrations.map(({ id, oldName }) => ({
  id,
  oldName,
  name: names[id] ?? (() => oldName),
}));

const oldPages = new Map<string, { plugin: string; uri: string }>();
for (const { id, oldPages: aliases } of migrations) {
  for (const [old, uri] of Object.entries(aliases)) {
    if (uri) oldPages.set(old, { plugin: id, uri });
  }
}

export function movedMarketPage(uri: string) {
  return oldPages.get(uri) ?? null;
}
