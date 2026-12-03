// 同传插件旧推送“这局的同传”的卡片（ADR 043 D11，后端 plugins/interpreter/src/pushes.rs）：地址和卡片里的数据。
// 第 4 步 6b 起首页、设置都在插件自己的 MCP App 和清单 [settings] 里（这里原来的页面工具、偏好读写删了）；这份随推送在 6c 删。

/** 推送“这局的同传”的卡片。 */
export const PAGE_LINES = "ui://kotone/interpreter/lines";

/** “这局的同传”卡片里的数据：一局一张，lines 只留最近的几句，total 是一共几句。 */
export interface LinesCardData {
  target: string;
  startedAtMs: number;
  total: number;
  lines: { text: string; heard?: string; app?: string; atMs: number }[];
}
