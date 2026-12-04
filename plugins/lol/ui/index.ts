// 英雄联盟插件的界面入口（ADR 038）：图标、插件页面、设置、游戏配置页里的小节、游戏中心适配器开没开，
// 以及按 `ui://` 地址的页面。宿主在 apps/desktop/src/lib/pluginUi.ts 里登记。
// 页面都是插件的 MCP App（ADR 039 D5，plugins/lol/app 打成的独立 HTML）：插件页、右侧栏是 fullscreen，聊天卡片是 inline，
// 在 Kotone 和 Claude 这类宿主里是同一个 App。设置（数据开关、操作客户端）还是宿主里的 Svelte。
// 原来的两个覆盖层（选英雄、海克斯评分）改成了卡片（ADR 043 D7）：选英雄、海克斯三选一都是一张卡片（App 的一页）；第 4 步 8b 起
// 卡片都是插件自带的自动化放的（新地址 `ui://lol/cards/…`，8d 以前由下面 `newPages` 对到旧页面）。
import { Swords } from "@lucide/svelte";
import type { PluginUi } from "$lib/pluginUi";
import { sourceEnabled } from "$lib/plugins";
import { m } from "$lib/paraglide/messages.js";
import LolPage from "./LolPage.svelte";
import LolSettings from "./LolSettings.svelte";
import GameSection from "./GameSection.svelte";
import {
  PAGE_AUGMENT_OCR, PAGE_AUGMENT_PICK, PAGE_CHAMP_SELECT, PAGE_CHAMPION, PAGE_ENEMY_BUILD, PAGE_GAME, PAGE_LOL_HOME, PAGE_MATCH, PAGE_PLAYER,
  PAGE_TIER, PAGE_TODAY, CARD_AUGMENT_OCR, CARD_AUGMENT_PICK, CARD_CHAMP_SELECT, CARD_ENEMY_BUILD, CARD_OPENING, CARD_SUMMARY,
  CARD_TODAY,
} from "./types";

const ui: PluginUi = {
  icon: Swords,
  page: LolPage,
  settings: LolSettings,
  gameSection: GameSection,
  // lol 适配器靠“读客户端数据”拿选英雄、加载、对局中这些阶段和局内的事
  adapterOn: (settings, plugin) => sourceEnabled(settings, plugin.manifest, "client"),
  eventsOffNote: () => m.plugin_lol_events_off(),
  views: {
    [PAGE_LOL_HOME]: { app: true, title: () => m.plugin_lol_page_home() },
    [PAGE_MATCH]: { app: true, title: () => m.plugin_lol_page_match() },
    [PAGE_PLAYER]: { app: true, title: () => m.plugin_lol_page_player() },
    [PAGE_GAME]: { app: true, title: () => m.plugin_lol_page_game() },
    [PAGE_CHAMPION]: { app: true, title: () => m.plugin_lol_page_champion() },
    [PAGE_TIER]: { app: true, title: () => m.plugin_lol_page_tier() },
    // 只在卡片里出现的几页（ADR 043 D7；以前推送的卡片，老对话里的照旧是这几个地址）
    [PAGE_CHAMP_SELECT]: { app: true, title: () => m.plugin_lol_page_champ_select() },
    [PAGE_AUGMENT_OCR]: { app: true, title: () => m.plugin_lol_page_augment_ocr() },
    [PAGE_TODAY]: { app: true, title: () => m.plugin_lol_page_today() },
    [PAGE_AUGMENT_PICK]: { app: true, title: () => m.plugin_lol_page_augment_pick() },
    [PAGE_ENEMY_BUILD]: { app: true, title: () => m.plugin_lol_page_enemy_build() },
  },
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
  // 自带的自动化放的卡片写的是新地址（plugins/lol/automations/*.luau）：8d 上插件桥以前由旧页面接住。第 4 步 8b-1“我阵亡时看对面
  // 装备”（数据一样）；8b-2 卡片那五条：四张大卡片只带 {kind, key}，旧页面自己用 lol.card 取（app/src/host.ts 的 viaCard），三选一、
  // 问要不要下载的卡片数据一样
  newPages: {
    [CARD_ENEMY_BUILD]: PAGE_ENEMY_BUILD,
    [CARD_OPENING]: PAGE_MATCH,
    [CARD_SUMMARY]: PAGE_GAME,
    [CARD_TODAY]: PAGE_TODAY,
    [CARD_CHAMP_SELECT]: PAGE_CHAMP_SELECT,
    [CARD_AUGMENT_PICK]: PAGE_AUGMENT_PICK,
    [CARD_AUGMENT_OCR]: PAGE_AUGMENT_OCR,
  },
};

export default ui;
