// 英雄联盟插件的 App（ADR 038 第 1 步）：从左侧栏「插件」的卡片点开；插件页有“读客户端数据”开关（风险提示在“风险和许可”弹窗里，ADR 043 D8）；
// 关掉它写的是设置 plugins.lol.sources.client，游戏配置页里插件给的小节和“游戏事件”跟着变；
// 「插件」里有它的卡片（卡片上的开关只开关插件），插件整个关掉时 App 里的数据开关变灰。由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";
import { bundledInstance, readHeader } from "../../../apps/desktop/e2e/bundledInstance.cjs";

/** 插件的 App（ADR 038）：左侧栏「插件」→ 点它的卡片；左侧栏亮的是「插件」。
 * （和 apps/desktop/e2e/nav.ts 的 openPlugin 一样：这个目录的测试按 CommonJS 编译，导入不了那边的 ES 模块。） */
async function openPlugin(page: Page, id: string) {
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId(`plugins-card-${id}-open`).click();
  await expect(page.locator(`[data-testid="plugin-page"][data-plugin-id="${id}"]`)).toBeVisible();
  await expect(page.getByTestId("settings-nav-plugins")).toHaveAttribute("aria-current", "page");
}

/** 截图放在仓库的 target/plugin-shots/step1/（实现记录用）；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "step1", `${name}.png`);

async function open(page: Page) {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
}

/** 页面里的设置（字符串形式求值：这个目录的测试按 CommonJS 编译，函数里的 import() 会被改写）。 */
async function settings(page: Page): Promise<{ plugins?: Record<string, { enabled?: boolean; sources?: Record<string, boolean> }> }> {
  return page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.getSettings())");
}

test("the League of Legends plugin opens from 插件 with the client-data switch (its risk is behind 风险和许可)", async ({ page }, testInfo) => {
  await open(page);
  await expect(page.getByTestId("app-sidebar")).not.toContainText("英雄联盟");
  await openPlugin(page, "lol");
  // 开着时整页是 App（从“主页”开始）；开关在顶栏的“设置”里
  await expect(page.getByTestId("plugin-app-name")).toHaveText("英雄联盟");
  // 第 4 步 8d-2b 起页面是 0.2 清单里的（插件自己的命名空间）
  await expect(page.getByTestId("plugin-page-lol")).toHaveAttribute("data-start", "ui://lol/home");
  await page.getByTestId("plugin-settings-button").click();
  const pluginPage = page.getByTestId("plugin-settings");
  const client = pluginPage.getByTestId("plugin-lol-source-client");
  await expect(client).toHaveAttribute("aria-checked", "true");
  // 8d-2b 起数据开关是宿主统一画的那一节（和 CS2 7b、原神 5b 一样）：插件本身的开关在「插件」的卡片上，设置里没有
  await expect(page.getByTestId("plugin-sources").getByTestId("plugin-lol-source-client")).toHaveCount(1);
  await expect(pluginPage.getByTestId("plugin-lol-enabled")).toHaveCount(0);
  // 风险提示不在开关下面，在栏上的“风险和许可”弹窗里（ADR 043 D8）
  await expect(pluginPage.getByTestId("plugin-lol-source-client-risk")).toHaveCount(0);
  await expect(page.getByTestId("plugin-risk-link")).toBeVisible();
  await expect(pluginPage).toContainText("读客户端数据");
  await screenshot(page, { path: shot(testInfo, "lol-plugin-page") });

  // 关掉“读客户端数据”：写进插件的设置
  await client.click();
  await expect(client).toHaveAttribute("aria-checked", "false");
  expect((await settings(page)).plugins?.lol?.sources?.client).toBe(false);

  // 以前这里接着看游戏配置页里英雄联盟那一节（同一个开关、游戏事件）：游戏配置页删了，游戏库的页面不再嵌别的插件的东西
  // （ADR 066 的表：gameSection 挪进英雄联盟自己的设置；ADR 069 第 4 期），那一段删了。
});

test("插件 lists the plugin as a card; turning the whole plugin off greys out its data switch", async ({ page }, testInfo) => {
  await open(page);
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-lol");
  await expect(card).toContainText("英雄联盟");
  await screenshot(page, { path: shot(testInfo, "settings-plugins") });

  // 卡片上的开关：只关插件，不进 App
  await card.getByTestId("plugins-card-lol-enabled").click();
  await expect(card.getByTestId("plugins-card-lol-off")).toBeVisible();
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
  expect((await settings(page)).plugins?.lol?.enabled).toBe(false);
  // 插件关着，卡片照样能点开：整页是它的设置（能把它打开；数据开关变灰）
  await card.getByTestId("plugins-card-lol-open").click();
  const pluginPage = page.getByTestId("plugin-page-lol");
  await expect(pluginPage).toHaveAttribute("data-start", "");
  await expect(pluginPage.getByTestId("plugin-lol-source-client")).toBeDisabled();
  await expect(pluginPage.getByTestId("plugin-lol-enabled")).toHaveAttribute("aria-checked", "false");
  await pluginPage.getByTestId("plugin-lol-enabled").click();
  expect((await settings(page)).plugins?.lol?.enabled).toBe(true);
  // 打开了：整页换成 App
  await expect(pluginPage).toHaveAttribute("data-start", "ui://lol/home");
  await expect(pluginPage.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
});

test("a settings location 插件 → 英雄联盟 opens the plugin page", async ({ page }) => {
  await open(page);
  const target = await page.evaluate(`import('/src/lib/stores/navigation.ts').then((nav) => [
    nav.parseLocation("设置 → 插件，或插件 → 英雄联盟"), nav.parseLocation("插件 → 英雄联盟"), nav.parseLocation("插件"),
  ])`);
  expect(target).toEqual([
    { page: "plugins" },
    { page: "plugin", id: "lol" },
    { page: "plugins" },
  ]);
  await page.evaluate(`import('/src/lib/stores/navigation.ts').then((nav) => nav.openLocation("插件 → 英雄联盟"))`);
  await expect(page.getByTestId("plugin-page-lol")).toBeVisible();
});

// 第 4 步 8b-1（ADR 068）：对局中的六个推送（关键等级、出成装了、技能转好了、资源快刷了、对面阵亡、你阵亡时）删了，成了自带的
// 自动化，列在插件「设置」的“这个插件带的自动化”里、默认开。8b-2：剩下的五个推送（开局战绩、这局总结、今天的状态、选英雄、海克斯
// 三选一）也成了自带的自动化，推送那一栏整个没有了；三选一看不看画面成了英雄联盟设置里的一个开关（watchAugments，默认开）。
const IN_GAME = ["enemy-ult", "enemy-item", "spell-ready", "objective", "enemies-down", "my-death"];
const CARDS = ["opening", "summary", "today", "champ-select", "augment-pick"];
const ELEVEN = [...IN_GAME, ...CARDS];
const luau = (testInfo: TestInfo, id: string) => join(testInfo.project.testDir, "lol", "automations", `${id}.luau`);

test("the eleven old pushes are bundled automations in the plugin's settings, on by default, and there is no push section", async ({ page }, testInfo) => {
  const seed = ELEVEN.map((id) => bundledInstance(luau(testInfo, id), { id: "lol", name: "英雄联盟", version: "0.2.0" }));
  await page.addInitScript((items) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = items; }, seed);
  await open(page);
  await openPlugin(page, "lol");
  await page.getByTestId("plugin-settings-button").click();
  for (const id of ELEVEN) {
    const row = page.locator(`[data-testid="plugin-automation"][data-automation-id="lol.${id}"]`);
    await expect(row).toHaveAttribute("data-plugin", "lol");
    await expect(row.getByTestId("plugin-automation-name")).toHaveText(readHeader(luau(testInfo, id)).header.name as string);
    await expect(row).toHaveAttribute("data-enabled", "true");
    await expect(row.getByTestId("plugin-automation-toggle")).toBeChecked();
    await expect(page.getByTestId(`plugin-lol-push-${id}-row`)).toHaveCount(0);
  }
  await expect(page.locator('[data-testid="plugin-automation"][data-plugin="lol"]')).toHaveCount(ELEVEN.length);
  // 推送那一栏整个没有了
  await expect(page.getByTestId("plugin-lol-pushes")).toHaveCount(0);
  await expect(page.locator('[data-testid$="-row"][data-testid^="plugin-lol-push-"]')).toHaveCount(0);
  await screenshot(page, { path: shot(testInfo, "lol-eleven-automations") });
});

// 第 4 步 8b-3（ADR 068）：四条一键喊话（以前清单 [[commands]] 的热键预设）成了自带的自动化，和那十一条列在一起、默认开、名字照旧；
// 热键触发（按一下），没有默认键——绑键在「设置 → 热键」（`apps/desktop/e2e/hotkeys-page.spec.ts`）。
const SHOUTS = ["shout-enemy-flash", "shout-enemy-records", "shout-ally-records", "shout-premade"];

test("the four one-key shouts are bundled automations in the plugin's settings, on by default, triggered by a key", async ({ page }, testInfo) => {
  const seed = [...ELEVEN, ...SHOUTS].map((id) => bundledInstance(luau(testInfo, id), { id: "lol", name: "英雄联盟", version: "0.2.0" }));
  await page.addInitScript((items) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = items; }, seed);
  await open(page);
  await openPlugin(page, "lol");
  await page.getByTestId("plugin-settings-button").click();
  const names = ["喊对面闪现", "喊对面战绩", "喊我方战绩", "喊开黑情况"];
  for (const [i, id] of SHOUTS.entries()) {
    const { header } = readHeader(luau(testInfo, id));
    expect(header.name).toBe(names[i]);
    expect(header.hotkey).toEqual({ press: "tap" });
    const row = page.locator(`[data-testid="plugin-automation"][data-automation-id="lol.${id}"]`);
    await expect(row.getByTestId("plugin-automation-name")).toHaveText(names[i]);
    await expect(row).toHaveAttribute("data-enabled", "true");
    await expect(row.getByTestId("plugin-automation-toggle")).toBeChecked();
  }
  await expect(page.locator('[data-testid="plugin-automation"][data-plugin="lol"]')).toHaveCount(ELEVEN.length + SHOUTS.length);
  await screenshot(page, { path: shot(testInfo, "lol-shout-automations") });
});

// 第 4 步 8d-2b：“三选一时看画面”成了 0.2 清单声明的设置（宿主照清单画的表单，`plugin.lol.watch_augments`，以前外壳手画的开关
// watchAugments，升级时改名），改了按“保存”才存（和别的插件的表单一样）。
test("海斗三选一 looks at the screen by default; the manifest's settings form writes plugins.lol.settings.watch_augments", async ({ page }) => {
  await open(page);
  await openPlugin(page, "lol");
  await page.getByTestId("plugin-settings-button").click();
  const row = page.locator('[data-testid="plugin-setting-row"][data-field="watch_augments"]');
  await expect(row).toHaveAttribute("data-kind", "boolean");
  await expect(row).toContainText("三选一时看画面");
  const watch = row.getByTestId("plugin-setting-watch_augments");
  await watch.scrollIntoViewIfNeeded();
  await expect(watch).toBeChecked();
  const stored = () => page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.getSettings()).then((s) => s.plugins?.lol?.settings?.watch_augments ?? null)");
  await watch.click();
  await expect(watch).not.toBeChecked();
  await page.getByTestId("plugin-settings-save").click();
  await expect.poll(stored).toBe(false);
  await watch.click();
  await expect(watch).toBeChecked();
  await page.getByTestId("plugin-settings-save").click();
  await expect.poll(stored).toBe(true);
});
