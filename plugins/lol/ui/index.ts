// 英雄联盟插件的界面入口（ADR 038）：图标、插件页面、设置、游戏配置页里的小节、游戏中心适配器开没开。宿主在
// apps/desktop/src/lib/pluginUi.ts 里登记。
// 第 4 步 8d-2b 起英雄联盟走插件桥（过渡，8d-3 收）：页面、卡片是 0.2 清单里的 MCP App（`ui://lol/…`，宿主照 `bridge.pages`
// / `bridge.cards` 打开；以前对话里记着的 `ui://kotone/lol/*` 照 `bridge.oldPages` 改过来），这里不再按地址登记页面（以前的
// `views`）、不再把自带的自动化放的新地址对到旧页面（以前的 `newPages`）。还留着：插件页（LolPage：App 自己有顶栏，不用宿主通用插件页
// 那一排切换）、设置里去“操作客户端”页的一行（ControlEntry：8d-3 起偏好在插件自己的 App 页 `ui://lol/control`，以前外壳手画的 LolSettings
// 删了）、游戏配置页的小节、聊天里工具那一行的名字。
import { Swords } from "@lucide/svelte";
import type { PluginUi } from "$lib/pluginUi";
import { sourceEnabled } from "$lib/plugins";
import { m } from "$lib/paraglide/messages.js";
import LolPage from "./LolPage.svelte";
import ControlEntry from "./ControlEntry.svelte";
import GameSection from "./GameSection.svelte";
import { BRIDGE_MATCH } from "./types";

const ui: PluginUi = {
  icon: Swords,
  page: LolPage,
  settings: ControlEntry,
  gameSection: GameSection,
  // lol 适配器靠“读客户端数据”拿选英雄、加载、对局中这些阶段和局内的事
  adapterOn: (settings, plugin) => sourceEnabled(settings, plugin.manifest, "client"),
  eventsOffNote: () => m.plugin_lol_events_off(),
  toolLabels: {
    "lol.match": () => m.plugin_lol_tool_match(),
    "lol.spell": () => m.plugin_lol_tool_spell(),
    "lol.scout": () => m.plugin_lol_tool_scout(),
    "lol.player": () => m.plugin_lol_tool_player(),
    "lol.game": () => m.plugin_lol_tool_game(),
    "lol.champion": () => m.plugin_lol_tool_champion(),
    "lol.tier": () => m.plugin_lol_tool_tier(),
    "lol.client": () => m.plugin_lol_tool_client(),
    "lol.champions": () => m.plugin_lol_tool_champions(),
    "lol.augment_ocr": () => m.plugin_lol_tool_augment_ocr(),
    "lol.import": () => m.plugin_lol_tool_import(),
  },
  // 她 `ui.open` 整页带了参数（看某个人的战绩、某一局、某个英雄、某一路的强度榜）：宿主替页面调这个工具（以前旧地址的页面就是工具的
  // `page`；8d-2b 起工具的 `page` 是结果卡片）
  pageTools: {
    [BRIDGE_MATCH]: "lol.scout",
    "ui://lol/player": "lol.player",
    "ui://lol/game": "lol.game",
    "ui://lol/champion": "lol.champion",
    "ui://lol/tier": "lol.tier",
  },
};

export default ui;
