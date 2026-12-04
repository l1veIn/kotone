// 英雄联盟插件的“操作客户端”（ADR 038 第 3.5 步，照 LeagueAkari）：数据开关默认关，风险提示写着 LeagueAkari #523；
// 开了以后能设自动接受对局、自动选 / 禁英雄（排好顺序、锁不锁定、等几秒）。偏好经插件的 lol.control_get / lol.control_set 读写
// （存插件数据目录的 control.json，第 4 步 8d-2b 起）：这里照 lol.control_get 看存了什么。
// 第 4 步 8d-3 起偏好在插件自己的 App 页 `ui://lol/control`（以前外壳在插件设置里手画的一节，LolSettings / ControlSettings 删了）：
// 插件设置里数据开关下面那一节只剩一行“打开”，点了回到插件页、App 从那一页开始。下面每条测试对着以前测设置里那一节的同一件事，
// 改成在 App 页上测：
// - “默认关、开了才能改”：关着时 App 页只写关着、给“去设置”，不显示偏好；开了以后显示（以前是设置那一节里的同一句、同一组控件）；
// - “存进 lol.control_set”：同样的操作（接受等几秒且夹到 8、搜着加两个、上移、锁定、禁英雄加了又移除），同样的存法；
// - “插件关着”：页面打不开，设置那一节写插件关着（以前同一句），插件再打开照存着的显示；
// - 新加：读不到存着的偏好、“读客户端数据”关着（以前在设置那一节里有、没有 e2e），照 8d-2b 的显示规矩。
// 浏览器预览的英雄列表来自 apps/desktop/src/lib/ipc/lolStatsMock.ts。由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type FrameLocator, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

const CONTROL = "ui://lol/control";

/** 插件的 App（ADR 038）：左侧栏「插件」→ 点它的卡片；左侧栏亮的是「插件」。
 * （和 apps/desktop/e2e/nav.ts 的 openPlugin 一样：这个目录的测试按 CommonJS 编译，导入不了那边的 ES 模块。） */
async function openPlugin(page: Page, id: string) {
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId(`plugins-card-${id}-open`).click();
  await expect(page.locator(`[data-testid="plugin-page"][data-plugin-id="${id}"]`)).toBeVisible();
  await expect(page.getByTestId("settings-nav-plugins")).toHaveAttribute("aria-current", "page");
}

/** 截图放在仓库的 target/plugin-shots/step4-8d3/（实现记录用）；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "step4-8d3", `${name}.png`);

/** 插件页的设置（顶栏的“设置”）。 */
async function settings(page: Page) {
  await page.setViewportSize({ width: 1440, height: 1100 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await openPlugin(page, "lol");
  await page.getByTestId("plugin-settings-button").click();
  const pluginPage = page.getByTestId("plugin-settings");
  await expect(pluginPage).toBeVisible();
  return pluginPage;
}

/** 设置里去操作客户端那一页的一行（清单 `[[settings.pages]]`，第 4 步 8e 起是宿主通用的；以前是外壳里英雄联盟自己的那一节）。 */
const ENTRY = `[data-testid="plugin-settings-page"][data-uri="${CONTROL}"]`;

/** 设置里那一行点“打开”：回到插件页，App 从操作客户端那一页开始（返回 App 那一层）。 */
async function openControl(page: Page): Promise<FrameLocator> {
  await page.getByTestId("plugin-settings").locator(ENTRY).getByTestId("plugin-settings-page-open").click();
  await expect(page.locator('[data-testid="plugin-page"][data-plugin-id="lol"]')).toHaveAttribute("data-view", "app");
  const frame = page.locator('[data-testid="bridge-plugin-page"][data-plugin-id="lol"]').locator(`[data-testid="mcp-app-frame"][data-uri="${CONTROL}"]`);
  await expect(frame).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = frame.frameLocator('[data-testid="mcp-app-iframe"]').frameLocator("iframe");
  await expect(app.getByTestId("lol-app-control")).toBeVisible({ timeout: 15_000 });
  return app;
}

interface LolSettings {
  sources?: Record<string, boolean>;
  settings?: {
    autoAccept?: boolean;
    acceptDelaySeconds?: number;
    pick?: { enabled?: boolean; champions?: number[]; lockIn?: boolean; delaySeconds?: number };
    ban?: { enabled?: boolean; champions?: number[] };
  };
}

/** 数据开关照设置 plugins.lol.sources，偏好照插件的 lol.control_get（8d-2b 起）。 */
async function lolConfig(page: Page): Promise<LolSettings> {
  const settings = (await page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.getSettings())")) as {
    plugins?: Record<string, LolSettings>;
  };
  const prefs = (await page.evaluate(
    "import('/src/lib/plugins.ts').then((p) => p.pluginCall('lol', 'lol.control_get')).then((r) => r.structuredContent)",
  )) as LolSettings["settings"];
  return { sources: settings.plugins?.lol?.sources, settings: prefs };
}

// 风险提示（LeagueAkari #523）不在开关下面，在插件的“风险和许可”弹窗里（ADR 043 D8，e2e/plugin-risk.spec.ts）
test("操作客户端 is off by default; the page only shows the preferences when it is on", async ({ page }) => {
  const pluginPage = await settings(page);
  const toggle = pluginPage.getByTestId("plugin-lol-source-control");
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect(pluginPage.getByTestId("plugin-lol-source-control-risk")).toHaveCount(0);
  // 设置里那一节只剩去那一页的一行（以前的偏好控件不在设置里了）
  await expect(pluginPage.locator(ENTRY)).toContainText("操作客户端");
  await expect(pluginPage.getByTestId("lol-control-auto-accept")).toHaveCount(0);

  let app = await openControl(page);
  await expect(app.getByTestId("lol-control-off")).toBeVisible();
  // 页面上面没有开关：说清是数据开关关着、点“去设置”打开（8d-3 审查：以前写的是旧设置那一节的“先打开上面的”）
  await expect(app.getByTestId("lol-control-off")).toContainText("数据开关“操作客户端”关着：点“去设置”打开它，这里的偏好才会生效。");
  await expect(app.getByTestId("lol-control-off")).not.toContainText("上面");
  await expect(app.getByTestId("lol-control-off")).not.toContainText("风险");
  await expect(app.getByTestId("lol-control")).toHaveCount(0);
  // “去设置”回到插件页的设置，打开开关
  await app.getByTestId("lol-control-open-settings").click();
  await expect(page.getByTestId("plugin-settings")).toBeVisible();
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  expect((await lolConfig(page)).sources?.control).toBe(true);

  app = await openControl(page);
  await expect(app.getByTestId("lol-control")).toBeVisible();
  await expect(app.getByTestId("lol-control-off")).toHaveCount(0);
  await expect(app.getByTestId("lol-control-needs-client")).toHaveCount(0);
  // 偏好都还是关的：列表、锁定、等几秒都灰着
  await expect(app.getByTestId("lol-control-auto-accept")).toHaveAttribute("aria-checked", "false");
  await expect(app.getByTestId("lol-control-accept-delay")).toBeDisabled();
  await expect(app.getByTestId("lol-control-pick-champions-search")).toBeDisabled();
  await expect(app.getByTestId("lol-control-note")).toContainText("LeagueAkari");
});

test("auto-accept, an ordered pick list with lock-in, and a ban list are saved through lol.control_set", async ({ page }, testInfo) => {
  const pluginPage = await settings(page);
  await pluginPage.getByTestId("plugin-lol-source-control").click();
  const app = await openControl(page);
  await expect(app.getByTestId("lol-control")).toBeVisible();

  // 自动接受，等 3 秒（超过 8 秒的夹到 8）
  await app.getByTestId("lol-control-auto-accept").click();
  const delay = app.getByTestId("lol-control-accept-delay");
  await expect(delay).toBeEnabled();
  await delay.fill("3");
  await delay.press("Enter");
  await delay.blur();
  await expect.poll(async () => (await lolConfig(page)).settings?.acceptDelaySeconds).toBe(3);
  await delay.fill("99");
  await delay.blur();
  await expect.poll(async () => (await lolConfig(page)).settings?.acceptDelaySeconds).toBe(8);
  await expect(delay).toHaveValue("8");
  expect((await lolConfig(page)).settings?.autoAccept).toBe(true);

  // 自动选：搜着加两个（亚索、艾瑞莉娅），把艾瑞莉娅挪到最前面，打开锁定
  const pick = app.getByTestId("lol-control-pick");
  await app.getByTestId("lol-control-pick-enabled").click();
  const search = pick.getByTestId("lol-control-pick-champions-search");
  await search.fill("亚索");
  await pick.locator('[data-testid="lol-control-pick-champions-add"][data-champion="157"]').click();
  await search.fill("艾瑞");
  await pick.locator('[data-testid="lol-control-pick-champions-add"][data-champion="39"]').click();
  const items = pick.getByTestId("lol-control-pick-champions-item");
  await expect(items).toHaveCount(2);
  await expect(items.nth(0)).toContainText("亚索");
  await expect.poll(async () => (await lolConfig(page)).settings?.pick?.champions).toEqual([157, 39]);
  await items.nth(1).getByTestId("lol-control-pick-champions-up").click();
  await expect(items.nth(0)).toContainText("艾瑞莉娅");
  await expect.poll(async () => (await lolConfig(page)).settings?.pick?.champions).toEqual([39, 157]);
  // 已经在列表里的不会再出现在候选里
  await search.fill("艾瑞");
  await expect(pick.locator('[data-testid="lol-control-pick-champions-add"][data-champion="39"]')).toHaveCount(0);
  await search.fill("");
  await app.getByTestId("lol-control-pick-lock").click();
  await expect.poll(async () => (await lolConfig(page)).settings?.pick?.lockIn).toBe(true);
  expect((await lolConfig(page)).settings?.pick?.enabled).toBe(true);

  // 自动禁：加一个劫，再移除、重新加，顺序整份替换
  const ban = app.getByTestId("lol-control-ban");
  await app.getByTestId("lol-control-ban-enabled").click();
  const banSearch = ban.getByTestId("lol-control-ban-champions-search");
  await banSearch.fill("劫");
  await ban.locator('[data-testid="lol-control-ban-champions-add"][data-champion="238"]').click();
  await banSearch.fill("盲僧");
  await ban.locator('[data-testid="lol-control-ban-champions-add"][data-champion="64"]').click();
  await expect.poll(async () => (await lolConfig(page)).settings?.ban?.champions).toEqual([238, 64]);
  await ban.getByTestId("lol-control-ban-champions-item").nth(0).getByTestId("lol-control-ban-champions-remove").click();
  await expect.poll(async () => (await lolConfig(page)).settings?.ban?.champions).toEqual([64]);

  // 别的偏好没被覆盖
  const final = (await lolConfig(page)).settings;
  expect(final?.autoAccept).toBe(true);
  expect(final?.pick).toMatchObject({ enabled: true, champions: [39, 157], lockIn: true });
  expect(final?.ban).toMatchObject({ enabled: true, champions: [64] });

  await screenshot(page, { path: shot(testInfo, "lol-control-page"), fullPage: true });
});

// 8d-3 审查：插件回得慢时连点上移 / 删除 / 上移，每一下都照上一下改完的样子算、一个一个排着存，一下都不丢（以前每一下都照还没回的
// 旧样子算，后发的盖掉先发的：这里会存成 [39, 157, 238]）。
test("rapid reorder and remove clicks while saves are slow are all kept", async ({ page }) => {
  const pluginPage = await settings(page);
  await pluginPage.getByTestId("plugin-lol-source-control").click();
  const app = await openControl(page);
  const pick = app.getByTestId("lol-control-pick");
  await app.getByTestId("lol-control-pick-enabled").click();
  const search = pick.getByTestId("lol-control-pick-champions-search");
  for (const [query, id] of [["亚索", 157], ["艾瑞", 39], ["劫", 238]] as const) {
    await search.fill(query);
    await pick.locator(`[data-testid="lol-control-pick-champions-add"][data-champion="${id}"]`).click();
  }
  await expect.poll(async () => (await lolConfig(page)).settings?.pick?.champions).toEqual([157, 39, 238]);

  await page.evaluate(() => { (window as unknown as { __kotoneLolControlSlowMs?: number }).__kotoneLolControlSlowMs = 1500; });
  const items = pick.getByTestId("lol-control-pick-champions-item");
  // 劫上移 → [157, 238, 39]；删亚索 → [238, 39]；艾瑞莉娅上移 → [39, 238]（每一下插件 1.5 秒才回：三下都在第一下存好以前点完）
  await items.nth(2).getByTestId("lol-control-pick-champions-up").click();
  await items.nth(0).getByTestId("lol-control-pick-champions-remove").click();
  await items.nth(1).getByTestId("lol-control-pick-champions-up").click();
  await expect(items).toHaveCount(2);
  await expect(items.nth(0)).toHaveAttribute("data-champion", "39");
  await expect(items.nth(1)).toHaveAttribute("data-champion", "238");
  await expect.poll(async () => (await lolConfig(page)).settings?.pick?.champions, { timeout: 15_000 }).toEqual([39, 238]);
  // 都存好以后页面照插件回的显示，还是这个顺序
  await page.waitForTimeout(500);
  await expect(items).toHaveCount(2);
  await expect(items.nth(0)).toHaveAttribute("data-champion", "39");
  expect((await lolConfig(page)).settings?.pick?.enabled).toBe(true);
  await page.evaluate(() => { delete (window as unknown as { __kotoneLolControlSlowMs?: number }).__kotoneLolControlSlowMs; });
});

// 8d-2b 审查：插件关着时插件不在，lol.control_get 拿不到存着的偏好——设置那一节只写“插件关着”、不给打开（页面打不开），不当成
// 默认值显示全关、也不让改（不然一改就把存着的盖掉）；插件再打开，那一页照存着的显示。
test("with the plugin off the client-control section says so and the stored preferences come back", async ({ page }) => {
  const pluginPage = await settings(page);
  await pluginPage.getByTestId("plugin-lol-source-control").click();
  let app = await openControl(page);
  await app.getByTestId("lol-control-auto-accept").click();
  await expect.poll(async () => (await lolConfig(page)).settings?.autoAccept).toBe(true);

  await page.getByTestId("plugin-settings-button").click();
  await page.evaluate("import('/src/lib/plugins.ts').then((p) => p.setPluginEnabled('lol', false))");
  const section = page.locator(ENTRY);
  await expect(section.getByTestId("plugin-settings-page-off")).toBeVisible();
  await expect(section.getByTestId("plugin-settings-page-off")).toContainText("插件关着");
  await expect(section.getByTestId("plugin-settings-page-open")).toHaveCount(0);
  await expect(section.getByTestId("lol-control-auto-accept")).toHaveCount(0);

  await page.evaluate("import('/src/lib/plugins.ts').then((p) => p.setPluginEnabled('lol', true))");
  await expect(section.getByTestId("plugin-settings-page-off")).toHaveCount(0);
  app = await openControl(page);
  await expect(app.getByTestId("lol-control")).toBeVisible();
  await expect(app.getByTestId("lol-control-auto-accept")).toHaveAttribute("aria-checked", "true");
});

// 8d-2b 的另外两种：读不到存着的偏好时只写一句为什么、不显示（不让改）；“读客户端数据”关着时上面提醒一句、照样能改
test("unreadable preferences are not shown as defaults, and a missing client source is pointed out", async ({ page }) => {
  const pluginPage = await settings(page);
  await pluginPage.getByTestId("plugin-lol-source-control").click();
  await page.evaluate(() => { (window as unknown as { __kotoneLolControlFails?: boolean }).__kotoneLolControlFails = true; });
  let app = await openControl(page);
  await expect(app.getByTestId("lol-control-unavailable")).toBeVisible();
  await expect(app.getByTestId("lol-control")).toHaveCount(0);
  await expect(app.getByTestId("lol-control-off")).toHaveCount(0);

  await page.evaluate(() => { delete (window as unknown as { __kotoneLolControlFails?: boolean }).__kotoneLolControlFails; });
  await page.getByTestId("plugin-settings-button").click();
  await pluginPage.getByTestId("plugin-lol-source-client").click();
  await expect(pluginPage.getByTestId("plugin-lol-source-client")).toHaveAttribute("aria-checked", "false");
  app = await openControl(page);
  await expect(app.getByTestId("lol-control-needs-client")).toBeVisible();
  await expect(app.getByTestId("lol-control-auto-accept")).toBeEnabled();
});

// 在客户端里发聊天（ADR 041 第 2 期）：选英雄、房间里经客户端的聊天接口发，不按键。默认开（只在有人要发时发），
// 风险提示写出处（屏蔽词 #480、WeGame 去掉的一键喊话 #524、Riot 说客户端接口不正式支持第三方），在“风险和许可”弹窗里
// （ADR 043 D8，e2e/plugin-risk.spec.ts）；关掉写进设置。
test("在客户端里发聊天 is on by default and can be turned off", async ({ page }) => {
  const pluginPage = await settings(page);
  const toggle = pluginPage.getByTestId("plugin-lol-source-chat");
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await expect(pluginPage.getByTestId("plugin-lol-source-chat-risk")).toHaveCount(0);
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect.poll(async () => (await lolConfig(page)).sources?.chat).toBe(false);
});
