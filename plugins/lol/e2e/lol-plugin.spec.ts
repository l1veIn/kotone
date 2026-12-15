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
  // 第 4 步 8d-2b 起页面是 0.2 清单里的（插件自己的命名空间）；8e 起插件页是通用的 BridgePluginPage：App 自己带导航（清单
  // `[ui] app_nav`），没有宿主那一排页面切换
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", "ui://lol/home");
  await expect(page.getByTestId("bridge-plugin-tab")).toHaveCount(0);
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
  // 插件关着，卡片照样能点开：不放 App，说插件关着（第 4 步 8e 起和 CS2、原神一样是通用插件页的那一句；以前英雄联盟自己的
  // 插件页在这里放插件的开关）；「设置」里数据开关变灰
  await card.getByTestId("plugins-card-lol-open").click();
  await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveCount(0);
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-settings").getByTestId("plugin-lol-source-client")).toBeDisabled();
  // 回「插件」用卡片上的开关打开：整页换成 App
  await page.getByTestId("plugin-page-back").click();
  await card.getByTestId("plugins-card-lol-enabled").click();
  expect((await settings(page)).plugins?.lol?.enabled).toBe(true);
  await card.getByTestId("plugins-card-lol-open").click();
  const pluginPage = page.getByTestId("bridge-plugin-app");
  await expect(pluginPage).toHaveAttribute("data-uri", "ui://lol/home");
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
  await expect(page.locator('[data-testid="bridge-plugin-page"][data-plugin-id="lol"]')).toBeVisible();
});

// 第 4 步 8b-1（ADR 068）：对局中的六个推送（关键等级、出成装了、技能转好了、资源快刷了、对面阵亡、你阵亡时）删了，成了自带的
// 自动化，列在插件「设置」的“这个插件带的自动化”里、默认开。8b-2：剩下的五个推送（开局战绩、这局总结、今天的状态、选英雄、海克斯
// 三选一）也成了自带的自动化，推送那一栏整个没有了；三选一看不看画面成了英雄联盟设置里的一个开关（watchAugments，默认开）。
const IN_GAME = ["enemy-ult", "enemy-item", "spell-ready", "objective", "enemies-down", "my-death"];
const CARDS = ["opening", "summary", "today", "champ-select", "augment-pick"];
const ELEVEN = [...IN_GAME, ...CARDS];
const luau = (testInfo: TestInfo, id: string) => join(testInfo.project.testDir, "lol", "automations", `${id}.luau`);

for (const [locale, modes] of [
  ["zh-CN", ["跟随全局", "仅语音", "仅弹幕", "语音 + 弹幕", "仅聊天记录"]],
  ["en", ["Use global settings", "Voice only", "Floating text only", "Voice and floating text", "Chat history only"]],
] as const) {
  test(`item alerts save recipients and a localized delivery choice (${locale})`, async ({ page }, testInfo) => {
    const item = bundledInstance(luau(testInfo, "enemy-item"), { id: "lol", name: "英雄联盟", version: "0.2.1" });
    await page.addInitScript(({ locale, item }) => {
      localStorage.setItem("PARAGLIDE_LOCALE", locale);
      (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = [item];
    }, { locale, item });
    await open(page);
    await openPlugin(page, "lol");
    await page.getByTestId("plugin-settings-button").click();
    const row = page.locator('[data-testid="plugin-automation"][data-automation-id="lol.enemy-item"]');
    await row.getByTestId("plugin-automation-params-toggle").click();
    const form = row.getByTestId("plugin-automation-params");
    const field = (name: string) => form.getByTestId(`plugin-setting-${name}`);
    for (const group of ["include_self", "include_allies", "include_enemies", "remind_slot"]) {
      await expect(field(group)).toBeChecked();
    }
    await expect(form).toContainText(locale === "en" ? "Active item slot reminder" : "主动装备换格提醒");
    await field("remind_slot").click();
    await field("include_allies").click();
    const first = locale === "en" ? "First completed item per champion only" : "仅每位英雄的第一件成装";
    await field("scope").click();
    await page.getByRole("option", { name: first, exact: true }).click();
    await field("item_aliases").fill("多米尼克=大穿甲，帽子=大帽");
    await expect(field("delivery")).toContainText(modes[0]);
    await field("delivery").click();
    for (const name of modes) await expect(page.getByRole("option", { name, exact: true })).toBeVisible();
    await page.getByRole("option", { name: modes[3], exact: true }).click();
    await form.getByTestId("plugin-settings-save").click();
    await expect(row.getByTestId("plugin-automation-values")).toContainText(modes[3]);
    await expect(row.getByTestId("plugin-automation-values")).not.toContainText(/true|false/);
    await expect(field("include_allies")).not.toBeChecked();
    await expect(field("remind_slot")).not.toBeChecked();
    await expect(field("include_self")).toBeChecked();
    await expect(field("include_enemies")).toBeChecked();
    await expect(field("scope")).toContainText(first);
    await expect(field("item_aliases")).toHaveValue("多米尼克=大穿甲，帽子=大帽");
    await expect(row.getByTestId("plugin-automation-values")).toContainText("多米尼克=大穿甲");
  });
}

test("the eleven old pushes are bundled automations in the plugin's settings, on by default, and there is no push section", async ({ page }, testInfo) => {
  const seed = ELEVEN.map((id) => bundledInstance(luau(testInfo, id), { id: "lol", name: "英雄联盟", version: "0.2.1" }));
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
  const seed = [...ELEVEN, ...SHOUTS].map((id) => bundledInstance(luau(testInfo, id), { id: "lol", name: "英雄联盟", version: "0.2.1" }));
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

// 第 4 步 8e（改派来的两件，对所有走插件桥的插件都一样，只加入口）：插件信息里“自带的自动化”一组列出每条、开着还是关着，点一条
// 去「自动化」页；插件「设置」里清单声明的热键（`[[resources]] kind = "hotkey"`，英雄联盟的一键喊话）一行“去绑键”，点了去
// 「设置 → 热键」（绑键还在那里，hotkeys-page.spec.ts）。
test("the plugin info lists its bundled automations with on / off, and the settings point a declared hotkey to the hotkeys page", async ({ page }, testInfo) => {
  const seed = [
    ...ELEVEN.map((id) => bundledInstance(luau(testInfo, id), { id: "lol", name: "英雄联盟", version: "0.2.1" })),
    ...SHOUTS.map((id) => bundledInstance(luau(testInfo, id), { id: "lol", name: "英雄联盟", version: "0.2.1" }, { enabled: id !== "shout-premade" })),
  ];
  await page.addInitScript((items) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = items; }, seed);
  await open(page);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-lol-menu").click();
  await page.getByTestId("plugins-card-lol-info").click();
  const dialog = page.getByTestId("plugin-info-dialog-lol");
  const group = dialog.getByTestId("plugin-info-automations");
  await expect(group).toHaveAttribute("data-count", String(ELEVEN.length + SHOUTS.length));
  // 和插件「设置」里那一节同一个说法（“插件自带的自动化”，8e 审查）
  await expect(group).toContainText(`插件自带的自动化（${ELEVEN.length + SHOUTS.length} 条）`);
  await group.locator("summary").click();
  const premade = group.locator('[data-testid="plugin-info-automations-item"][data-automation-id="lol.shout-premade"]');
  await expect(premade).toHaveAttribute("data-enabled", "false");
  await expect(premade).toContainText("喊开黑情况");
  await expect(premade).toContainText("关着");
  const opening = group.locator('[data-testid="plugin-info-automations-item"][data-automation-id="lol.opening"]');
  await expect(opening).toHaveAttribute("data-enabled", "true");
  await expect(opening).toContainText("开着");
  await screenshot(dialog, { path: shot(testInfo, "lol-info-automations") });
  // 点一条：关掉弹窗，去「自动化」页（开关、参数在那里改；这里不改任何东西）
  await opening.getByRole("button").click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("heading", { level: 1, name: "自动化" })).toBeVisible();

  await openPlugin(page, "lol");
  await page.getByTestId("plugin-settings-button").click();
  const hotkey = page.getByTestId("plugin-settings").locator('[data-testid="plugin-hotkey"][data-hotkey-id="shout"]');
  await expect(hotkey).toContainText("一键喊话");
  // 还没绑键：写怎么绑，按钮是“去绑键”（绑了的样子见 plugins/voice-input/e2e，8e 审查）
  await expect(hotkey).toHaveAttribute("data-bound", "false");
  await expect(hotkey.getByTestId("plugin-hotkey-key")).toHaveCount(0);
  await expect(hotkey.getByTestId("plugin-hotkey-hint")).toHaveText("还没绑键：在「设置 → 热键」加一个热键，选“运行一条自动化”。");
  await expect(hotkey.getByTestId("plugin-hotkey-bind")).toHaveText("去绑键");
  await hotkey.getByTestId("plugin-hotkey-bind").click();
  await expect(page.getByTestId("hotkeys-page")).toBeVisible();
});

// 第 4 步 8d-2b：“三选一时看画面”成了 0.2 清单声明的设置（宿主照清单画的表单，`plugin.lol.watch_augments`，默认关闭、推荐手动触发），
// 改了按“保存”才存（和别的插件的表单一样）。
test("海斗三选一 defaults to manual trigger (watch_augments off); the manifest's settings form writes plugins.lol.settings.watch_augments", async ({ page }) => {
  await open(page);
  await openPlugin(page, "lol");
  await page.getByTestId("plugin-settings-button").click();
  const row = page.locator('[data-testid="plugin-setting-row"][data-field="watch_augments"]');
  await expect(row).toHaveAttribute("data-kind", "boolean");
  await expect(row).toContainText("三选一时看画面");
  const watch = row.getByTestId("plugin-setting-watch_augments");
  await watch.scrollIntoViewIfNeeded();
  await expect(watch).not.toBeChecked();
  const stored = () => page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.getSettings()).then((s) => s.plugins?.lol?.settings?.watch_augments ?? null)");
  await watch.click();
  await expect(watch).toBeChecked();
  await page.getByTestId("plugin-settings-save").click();
  await expect.poll(stored).toBe(true);
  await watch.click();
  await expect(watch).not.toBeChecked();
  await page.getByTestId("plugin-settings-save").click();
  await expect.poll(stored).toBe(false);
});
