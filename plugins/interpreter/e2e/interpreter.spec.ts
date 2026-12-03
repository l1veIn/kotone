// 同传插件（ADR 021、038）：左侧栏「插件」里有它的卡片（默认开），点开它的页面：设好听哪个程序、译成什么、怎么显示
// （写进 config.json `plugins.interpreter.settings`），点“开始”就替你对她说那句话、她的耳朵开始听；“停止”就不听了。
// 浏览器预览模拟后台任务和译文（ipc/interpreterMock.ts），桌面版读取后台任务与同传插件的实况。
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

/** 截图放在仓库的 target/plugin-shots/step4/（实现记录用）；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "step4", `${name}.png`);

/** 页面里的设置（字符串形式求值：这个目录的测试按 CommonJS 编译，函数里的 import() 会被改写）。 */
async function settings(page: Page): Promise<Record<string, unknown> & {
  plugins?: Record<string, { enabled?: boolean; settings?: Record<string, unknown> }>;
}> {
  return page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.getSettings())");
}

test("interpreter is a plugin: on by default, set the program, language and display, start and stop interpreting", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();

  // 左侧栏「插件」：同传的卡片，默认开
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-interpreter");
  await expect(card).toContainText("同传");
  await expect(card.getByTestId("plugins-card-interpreter-enabled")).toHaveAttribute("aria-checked", "true");

  // 点卡片进插件的 App：还没在听
  await card.getByTestId("plugins-card-interpreter-open").click();
  const pluginPage = page.getByTestId("plugin-page-interpreter");
  await expect(pluginPage.getByRole("heading", { name: "同传", exact: true })).toBeVisible();
  await expect(pluginPage.getByTestId("plugin-interpreter-off")).toHaveCount(0);
  const listening = pluginPage.getByTestId("interpreter-listening");
  await expect(listening).toHaveText("没在听");
  await expect(pluginPage.getByTestId("interpreter-app")).toHaveAttribute("placeholder", "现在的游戏");
  await expect(pluginPage.getByTestId("interpreter-target")).toContainText("中文");
  // 2026-11-26 起默认气泡（悬浮窗里一行，ADR 043 D11）
  await expect(pluginPage).toContainText("气泡");
  await expect(pluginPage.getByTestId("interpreter-setup")).toBeVisible();
  await expect(pluginPage.getByTestId("interpreter-recent")).toContainText("原话和译文会出现在这里");
  await page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.setActiveModel('deepseek-asr', 'deepseek-asr'))");

  // 听 Discord、译成日语、用弹幕：写进插件自己的设置
  await pluginPage.getByTestId("interpreter-app").fill("Discord.exe");
  await pluginPage.getByTestId("interpreter-app").press("Enter");
  await pluginPage.getByTestId("interpreter-target").click();
  await page.getByRole("option", { name: "日语" }).click();
  await expect(pluginPage.getByTestId("interpreter-target")).toContainText("日语");
  await pluginPage.getByTestId("interpreter-options").click();
  const options = page.getByTestId("interpreter-settings");
  await options.getByTestId("interpreter-display").click();
  await page.getByRole("option", { name: "弹幕" }).click();
  await expect(options.getByTestId("interpreter-display")).toContainText("弹幕");
  await page.getByTestId("plugin-settings-button").click();
  await expect.poll(async () => (await settings(page)).plugins?.interpreter?.settings).toEqual({
    app: "Discord.exe",
    target: "日语",
    display: "danmaku",
  });

  // 开始：替你对她说那句话，她的耳朵在听 Discord
  await pluginPage.getByTestId("interpreter-start").click();
  await expect(page.getByText("帮我盯着队友说的话，当同传：听 Discord.exe，每句外语翻成日语，用弹幕显示。")).toBeVisible();
  await expect(listening).toHaveText("正在听：Discord.exe");
  await page.evaluate("import('/src/lib/plugins.ts').then(p => p.pluginCall('interpreter', 'interpreter.show', { text: '左から来る。', heard: 'They’re coming from the left.', app: 'Discord.exe' }))");
  await expect(pluginPage.getByTestId("interpreter-original")).toHaveText("They’re coming from the left.");
  await expect(pluginPage.getByTestId("interpreter-translation")).toHaveText("左から来る。");
  await screenshot(page, { path: shot(testInfo, "interpreter-page") });

  // 停止：对她说“停止同传”，不听了
  await pluginPage.getByTestId("interpreter-stop").click();
  await expect(page.getByText("已替你对她说：停止同传")).toBeVisible();
  await expect(listening).toHaveText("没在听");

  // 关掉插件：只剩开关和一句说明；设置还在
  await pluginPage.getByTestId("interpreter-options").click();
  await options.getByTestId("plugin-interpreter-enabled").click();
  await expect(options.getByTestId("plugin-interpreter-enabled")).toHaveAttribute("aria-checked", "false");
  await page.getByTestId("plugin-settings-button").click();
  await expect(pluginPage.getByTestId("plugin-interpreter-off")).toBeVisible();
  await expect(pluginPage.getByTestId("interpreter-settings")).toHaveCount(0);
  await expect(pluginPage.getByTestId("interpreter-start")).toHaveCount(0);
  await expect.poll(async () => (await settings(page)).plugins?.interpreter).toMatchObject({
    enabled: false,
    settings: { app: "Discord.exe", target: "日语", display: "danmaku" },
  });
});

// ADR 061 第 3 期：“开始 / 停止”替你对她说一句，只在你刚在同传页面上点了的那一次里能用（第 4 步 6a 起按钮的工具叫
// interpreter.page.start / stop：以前的名字让给了“开始听”的新工具，断言照旧）。不点、只用脚本点（不是你点的）
// 直接调都被拒，她的耳朵不开；之后你真的点“开始”照常。
test("start and stop speak for you only right after you click on the interpreter page", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  const pluginPage = page.getByTestId("plugin-page-interpreter");
  await expect(pluginPage).toBeVisible();
  await page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.setActiveModel('deepseek-asr', 'deepseek-asr'))");
  const listening = pluginPage.getByTestId("interpreter-listening");
  await expect(listening).toHaveText("没在听");
  const call = (tool: string) =>
    page.evaluate(`import('/src/lib/plugins.ts').then(p => p.pluginCall('interpreter', '${tool}')).then(() => 'ok', (e) => String(e?.message ?? e))`);

  // 没点直接调
  expect(await call("interpreter.page.start")).toContain("不能替玩家说话");
  expect(await call("interpreter.page.stop")).toContain("不能替玩家说话");
  // 脚本点的不算
  await page.evaluate("document.querySelector('[data-testid=\"plugin-page-interpreter\"]').click()");
  expect(await call("interpreter.page.start")).toContain("不能替玩家说话");
  await expect(listening).toHaveText("没在听");

  // 你真的点了“开始”：照常替你说、她开始听
  await pluginPage.getByTestId("interpreter-start").click();
  await expect(page.getByText("帮我盯着队友说的话，当同传：听 现在的游戏，每句外语翻成中文，用气泡显示。")).toBeVisible();
  await expect(listening).toHaveText("正在听：TslGame.exe");
  // 那次点击用掉了：接着直接调停止被拒，还在听
  expect(await call("interpreter.page.stop")).toContain("不能替玩家说话");
  await expect(listening).toHaveText("正在听：TslGame.exe");
});

test("empty program means the current game, and her ui.open lands on the interpreter page in the right sidebar", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  // 旧对话里的“去看看：设置 → 插件 → 同传”
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  const pluginPage = page.getByTestId("plugin-page-interpreter");
  await expect(pluginPage).toBeVisible();
  await page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.setActiveModel('deepseek-asr', 'deepseek-asr'))");
  await pluginPage.getByTestId("interpreter-start").click();
  await expect(page.getByText("帮我盯着队友说的话，当同传：听 现在的游戏，每句外语翻成中文，用气泡显示。")).toBeVisible();
  await expect(pluginPage.getByTestId("interpreter-listening")).toHaveText("正在听：TslGame.exe");

  // 她打开插件的页面：玩家正在插件页，不切过去（共享资源评估第二节第 6 条）；点提示上的“打开”在聊天页的右侧栏打开
  expect(await page.evaluate("window.kotoneUiOpen({ uri: 'ui://kotone/interpreter/home' })")).toBe("waiting");
  await expect(pluginPage).toBeVisible();
  await page.locator("[data-sonner-toast]").filter({ hasText: "同传" }).getByRole("button", { name: "打开" }).click();
  const view = page.getByTestId("plugin-view-interpreter");
  await expect(view.getByTestId("interpreter-stop")).toBeVisible();
  await expect(view.getByTestId("interpreter-listening")).toHaveText("正在听：TslGame.exe");
});

test("the page says which recognition interpreting uses: SenseVoice to download, then online DeepSeek with its cost", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  const pluginPage = page.getByTestId("plugin-page-interpreter");
  await expect(pluginPage.getByTestId("interpreter-setup")).toBeVisible();
  await pluginPage.getByTestId("interpreter-options").click();
  const options = page.getByTestId("interpreter-settings");
  const recognizer = options.getByTestId("interpreter-recognizer");

  // 预览里选的是本地 X-ASR（只认中英文）、SenseVoice 没下载：还不能用，说清楚下一步
  await expect(recognizer).toHaveText("还不能用");
  await expect(options).toContainText("下载 SenseVoice 多语言");

  // 换成 DeepSeek 在线识别：同传也用它，不用下载；写明队友的声音会发出去、每句计费
  await page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.setActiveModel('deepseek-asr', 'deepseek-asr'))");
  await expect(recognizer).toHaveAttribute("data-online", "true");
  await expect(recognizer).toContainText("DeepSeek");
  await expect(recognizer).toContainText("在线");
  await expect(options).toContainText("队友说的每一句都会发给它识别，每句计费");
  await screenshot(page, { path: shot(testInfo, "interpreter-recognizer-online") });

  // “去 设置 → 模型 换”：换模型只有一个地方
  await options.getByTestId("interpreter-open-models").click();
  await expect(page.getByTestId("plugin-page-interpreter")).toHaveCount(0);
});
