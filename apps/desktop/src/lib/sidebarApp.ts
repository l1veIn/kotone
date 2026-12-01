// 左侧栏底部的固定位置（ADR 066 第 3 期，“侧栏的固定位置”）：插件在清单里声明 `[sidebar] uri = "ui://<id>/<页>"`，
// Kotone 在左侧栏底部用很小的 `inline` 尺寸显示这个 MCP App。同一时间只给一个插件：
// - 玩家在那个插件的设置里点了“放到侧栏底部”：设置 `ui.sidebarApp` 记着它（它没开 / 没有小页面时不算）；
// - 没选过（或选的那个现在不能放）：给先开的那个——这个窗口里先放上去的一直放着，直到它不能放了。这个“先放上去的”只记在这个窗口里，
//   不存进设置：重开 Kotone（或窗口重新加载、换语言）以后按插件清单的顺序挑（第三方插件是加进 mcp.json 的顺序）。
// 能放的：走插件桥（0.2 清单）的第三方插件，开着、信任了、没连不上、清单里有 `[sidebar]`。
// 现在内置插件的 `sidebarFooter`（例如网易云在放歌时的小播放条，`pluginUi.ts`）照旧，在它上面；这里的不抢它的位置。
// 内置插件迁到插件桥（ADR 068）以后再一起排。
import { isRemote, type RemotePluginInfo } from "./mcpServers";
import { pluginEnabled, type PluginInfo } from "./plugins";
import type { Settings } from "./ipc/contracts";
import { updateSettings } from "./ipc";
import { settingsStore } from "./stores/ui";

export interface SidebarApp {
  plugin: RemotePluginInfo;
  uri: string;
}

/** 能放进侧栏底部的插件（按插件清单的顺序）。 */
export function sidebarCandidates(plugins: PluginInfo[], settings: Settings | null | undefined): SidebarApp[] {
  return (plugins ?? []).flatMap((plugin) => {
    if (!isRemote(plugin)) return [];
    const remote = plugin.remote;
    const uri = remote.sidebar?.uri;
    if (!uri || remote.kind !== "bridge" || !remote.trusted || remote.status === "failed") return [];
    if (!pluginEnabled(settings, plugin.manifest)) return [];
    return [{ plugin, uri }];
  });
}

/** 这个窗口里先放上去的那个（没选过时一直给它，直到它不能放了）。 */
let first: string | null = null;

/** 现在放哪个：玩家选的（能放的话），不然先开的那个；都没有是 null。 */
export function sidebarHolder(plugins: PluginInfo[], settings: Settings | null | undefined): SidebarApp | null {
  const candidates = sidebarCandidates(plugins, settings);
  const chosen = settings?.ui?.sidebarApp?.trim();
  const picked = (chosen && candidates.find((c) => c.plugin.manifest.id === chosen)) || candidates.find((c) => c.plugin.manifest.id === first) || candidates[0] || null;
  if (picked && !(chosen && picked.plugin.manifest.id === chosen)) first = picked.plugin.manifest.id;
  return picked;
}

/** 玩家在插件的设置里点了“放到侧栏底部”。 */
export async function chooseSidebarApp(id: string): Promise<void> {
  settingsStore.set(await updateSettings({ ui: { sidebarApp: id } } as never));
}
