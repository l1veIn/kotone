// 同传插件在外壳里还剩的界面（ADR 021、038、071）：第 4 步 6b 起首页是插件自己的 MCP App（app/home.html，`ui://interpreter/home`，
// 插件页由宿主的 BridgePluginPage 放，图标是走桥插件统一的那个），旧的 Svelte 首页、设置都删了。这里只留 6c 才删的两样：
// - 旧推送“这局的同传”的卡片（`ui://kotone/interpreter/lines`，ADR 043 D11）：旧对话里的、旧后台还在推的照旧显示（聊天里的卡片和
//   点开以后右侧栏里是同一个组件）；
// - 旧工具 `interpreter.show` 在聊天、后台的事里的名字（清单里它没有 title）。
// ADR 071 第 3 期（6c）随推送、`interpreter.show` 一起删掉这整个文件夹（预览假后端 mock.ts 留着）。
// 宿主在 apps/desktop/src/lib/pluginUi.ts 里登记。
import type { PluginUi } from "$lib/pluginUi";
import { m } from "$lib/paraglide/messages.js";
import LinesCard from "./LinesCard.svelte";
import { PAGE_LINES } from "./interpreter";

const ui: PluginUi = {
  views: {
    [PAGE_LINES]: { card: LinesCard, page: LinesCard, title: () => m.plugin_interpreter_push_lines_title() },
  },
  toolLabels: {
    "interpreter.show": () => m.plugin_interpreter_tool_show(),
  },
};

export default ui;
