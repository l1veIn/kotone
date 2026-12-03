// 放歌插件的界面入口（ADR 034、038）：图标、音乐页（左侧栏「插件 → 音乐」，自己占满整块）、她用 ui.open 打开的右侧栏页面、
// 左侧栏底部的小播放条、聊天输入框上面的登录卡片、聊天里工具那一行的名字、以前推送的“登录过期”卡片（ADR 043 D11；4a 起是自带的自动化）。宿主在 apps/desktop/src/lib/pluginUi.ts 里登记。
import { Music } from "@lucide/svelte";
import type { PluginUi } from "$lib/pluginUi";
import { m } from "$lib/paraglide/messages.js";
import MusicPage from "./MusicPage.svelte";
import MusicView from "./MusicView.svelte";
import MusicChatBanner from "./MusicChatBanner.svelte";
import SidebarMiniPlayer from "./SidebarMiniPlayer.svelte";
import MusicLoginPush from "./MusicLoginPush.svelte";
import { PAGE_HOME, PAGE_LOGIN } from "./music";

const ui: PluginUi = {
  icon: Music,
  page: MusicPage,
  sidebarFooter: SidebarMiniPlayer,
  chatBanner: MusicChatBanner,
  views: {
    [PAGE_HOME]: { page: MusicView, title: () => m.plugin_music_name() },
    // 以前推送的“登录过期”卡片（第 4 步 4a 起推送没了：插件自带的自动化放插件自己的卡片，旧地址照 bridge.oldPages 换成它）；4b 删
    [PAGE_LOGIN]: { card: MusicLoginPush, page: MusicLoginPush, title: () => m.plugin_music_login_title() },
  },
  toolLabels: {
    // 第 4 步 4a 改名 music.player（桌面端也有插件清单里的 title“放歌”，同一个字）；旧名留给以前的对话
    "music.player": () => m.plugin_music_tool_music(),
    music: () => m.plugin_music_tool_music(),
  },
};

export default ui;
