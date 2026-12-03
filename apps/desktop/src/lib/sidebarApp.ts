// 左侧栏底部的固定位置（ADR 066 第 3 期，“侧栏的固定位置”）：插件在清单里声明 `[sidebar] uri = "ui://<id>/<页>"`，
// Kotone 在左侧栏底部用很小的 `inline` 尺寸显示这个 MCP App。同一时间只给一个插件：
// - 玩家在那个插件的设置里点了“放到侧栏底部”：设置 `ui.sidebarApp` 记着它（它没开 / 没有小页面时不算）；
// - 没选过（或选的那个现在不能放）：给先开的那个——这个窗口里先放上去的一直放着，直到它不能放了。这个“先放上去的”只记在这个窗口里，
//   不存进设置：重开 Kotone（或窗口重新加载、换语言）以后按插件清单的顺序挑（第三方插件是加进 mcp.json 的顺序）。
// 能放的：走插件桥（0.2 清单）的插件，开着、清单里有 `[sidebar]`；第三方的还要信任了、没连不上。
// 第 4 步 4b（ADR 068）起内置插件也在这里一起排：网易云在放歌时的小播放条（以前外壳里画的那一块）是网易云清单的
// `[sidebar]`。内置插件排在第三方前面（插件列表的顺序），所以没选过时是网易云占着；玩家在别的插件的设置里点“放到左侧栏底部”
// 就换成那个（网易云的插件页里也有同一个按钮换回来）。内置插件的小页面没有东西可显示时（网易云没在放歌）报高度 0，这一块收起来，
// 位置还是它的（SidebarPluginApp）。
import { isRemote } from "./mcpServers";
import { bridgeOf } from "./pluginUi";
import { pluginEnabled, type PluginInfo } from "./plugins";
import type { Settings } from "./ipc/contracts";
import { updateSettings } from "./ipc";
import { settingsStore } from "./stores/ui";

export interface SidebarApp {
  plugin: PluginInfo;
  uri: string;
  /** Kotone 自己带的插件（走插件桥的内置插件）：不标“第三方”。 */
  builtin: boolean;
}

/** 能放进侧栏底部的插件（按插件清单的顺序）。 */
export function sidebarCandidates(plugins: PluginInfo[], settings: Settings | null | undefined): SidebarApp[] {
  return (plugins ?? []).flatMap((plugin): SidebarApp[] => {
    if (!pluginEnabled(settings, plugin.manifest)) return [];
    if (!isRemote(plugin)) {
      const uri = bridgeOf(plugin)?.sidebar?.uri;
      return uri ? [{ plugin, uri, builtin: true }] : [];
    }
    const remote = plugin.remote;
    const uri = remote.sidebar?.uri;
    if (!uri || remote.kind !== "bridge" || !remote.trusted || remote.status === "failed") return [];
    return [{ plugin, uri, builtin: false }];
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
