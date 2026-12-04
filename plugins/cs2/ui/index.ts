// CS2 插件的界面入口（ADR 036 D9、ADR 047 第 3 期）：图标、插件的 App（左侧栏「插件 → CS2」）、她用 ui.open 打开的页面、
// 两种卡片（这一局 / 比赛结束；下包倒数）。宿主在 apps/desktop/src/lib/pluginUi.ts 里登记。
// 第 4 步 7a 起 CS2 走插件桥：以前推送的卡片成了自带的自动化放的 `ui://cs2/cards/bomb` / `ui://cs2/cards/match`（插件自己的地址，
// 数据和以前一样），7b 做成插件的 MCP App 以前还用这里的 Svelte 卡片（pluginUi.ts `viewOf` 的过渡）；以前对话里的旧地址照旧。
import { Crosshair } from "@lucide/svelte";
import type { PluginUi } from "$lib/pluginUi";
import { m } from "$lib/paraglide/messages.js";
import BombCard from "./BombCard.svelte";
import Cs2Page from "./Cs2Page.svelte";
import Cs2Settings from "./Cs2Settings.svelte";
import Cs2View from "./Cs2View.svelte";
import MatchCard from "./MatchCard.svelte";
import { CARD_CS2_BOMB, CARD_CS2_MATCH, PAGE_CS2_BOMB, PAGE_CS2_HOME, PAGE_CS2_MATCH } from "./cs2";

const ui: PluginUi = {
  icon: Crosshair,
  page: Cs2Page,
  settings: Cs2Settings,
  views: {
    [PAGE_CS2_HOME]: { page: Cs2View, title: () => m.plugin_cs2_name() },
    [PAGE_CS2_MATCH]: { card: MatchCard, page: MatchCard, title: () => m.plugin_cs2_section_match() },
    [PAGE_CS2_BOMB]: { card: BombCard, page: BombCard, title: () => m.plugin_cs2_card_bomb_title() },
    [CARD_CS2_BOMB]: { card: BombCard, page: BombCard, title: () => m.plugin_cs2_card_bomb_title() },
    [CARD_CS2_MATCH]: { card: MatchCard, page: MatchCard, title: () => m.plugin_cs2_section_match() },
  },
  toolLabels: {
    "cs2.state": () => m.plugin_cs2_tool_state(),
    "cs2.rounds": () => m.plugin_cs2_tool_rounds(),
  },
};

export default ui;
