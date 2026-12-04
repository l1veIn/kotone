// ADR 028 的界面结构下常用的跳转（不是测试文件，供各 spec 引用）。
import { expect, type Page } from "@playwright/test";

/** 角色页里原来是「设置」陪玩组的分页（交接第十一节第 8 条）：唤醒 = call、交互 = reply、权限、用量。 */
const COMPANION_TABS = new Set(["call", "reply", "permissions", "usage"]);

/**
 * 「设置」的某个分页：models / connections / sound / tuning / appearance / system / browser。
 * call / reply / permissions / usage 搬进了角色页（唤醒 · 交互 · 权限 · 用量），这里转去 openCompanionTab。
 */
export async function openSettingsTab(page: Page, tab: string) {
  if (COMPANION_TABS.has(tab)) return openCompanionTab(page, tab);
  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId(`advanced-nav-${tab}`).click();
  await expect(page.getByTestId(`advanced-nav-${tab}`)).toHaveAttribute("aria-current", "page");
}

/** 角色页（左侧栏她的那一项）的某个分页：identity / memory / skills / call / reply / permissions / usage。 */
export async function openCompanionTab(page: Page, tab: string) {
  await page.getByTestId("settings-nav-assistant").click();
  await page.getByTestId(`assistant-nav-${tab}`).click();
  await expect(page.getByTestId(`assistant-nav-${tab}`)).toHaveAttribute("aria-current", "page");
}

/**
 * 离开当前页、去一个和设置无关的页（左侧栏「游戏列表」）：测“换页再回来”的地方用。
 * （以前拿语音输入页的分页当这一页，语音输入随 ADR 056 删掉了。）
 */
export async function openElsewhere(page: Page) {
  await page.getByTestId("settings-nav-game").click();
  await expect(page.getByTestId("settings-nav-game")).toHaveAttribute("aria-current", "page");
}

/** 回到聊天：侧栏对话列表里的当前对话（浏览器预览有示例对话）。 */
export async function openChat(page: Page) {
  await page.getByTestId("sidebar-conversations").getByTestId("agent-conversation").first().click();
  await expect(page.getByTestId("assistant-tasks")).toBeVisible();
}

/** 某个插件的 App（ADR 038）：左侧栏「插件」→ 点它的卡片。返回 App 的容器。 */
export async function openPlugin(page: Page, id: string) {
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId(`plugins-card-${id}-open`).click();
  const pluginPage = page.locator(`[data-testid="plugin-page"][data-plugin-id="${id}"]`);
  await expect(pluginPage).toBeVisible();
  // 插件的 App 从「插件」点进来：左侧栏亮的是「插件」
  await expect(page.getByTestId("settings-nav-plugins")).toHaveAttribute("aria-current", "page");
  return pluginPage;
}

/**
 * 「新建自动化」里不要插件预设、总会列出来的样子有几个（后端 `kotone_script::library::templates()`，浏览器预览是
 * `src/lib/automation.ts` 的 `previewTemplates`，两份一样）：说一句、放一行字、让她做、空白程序，加 ADR 067 第 5 期的提醒和 7 条
 * 按键连点类 = 12。要插件预设的（一条龙跑完放一行字）只在加了用着那份预设的插件时多列一个。加减样子时改这里。
 */
export const BASE_TEMPLATE_COUNT = 12;
