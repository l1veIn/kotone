// 原神插件（ADR 047 第 3 期，驱动 BetterGI）：左侧栏「插件」里有它的卡片（默认关）；打开时弹一次“风险和许可”（米哈游的用户协议、
// BetterGI 的 GPL-3.0）；页面上是 BetterGI 在哪、它的通知 Webhook 有没有指向 Kotone（一键填好）、能跑的一条龙配置 / 配置组 / 计划
// 和“跑”按钮（受原神游戏配置的“允许自动化输入”管；BetterGI 开着时只能交计划）、最近的运行、怎么停（没有停止接口，如实说）。
// 浏览器预览的后端是 plugins/genshin/ui/mock.ts（假的 BetterGI；`window.__kotoneGenshin` 切开着 / 不允许自动化输入 / 没找到）。
// 第 4 步 5a（ADR 068）原神走插件桥：BetterGI 在哪成了清单声明的设置（宿主照清单画的表单），以前的推送“BetterGI 的运行”成了
// 自带的自动化“BetterGI 任务进度”（列在「设置」的“这个插件带的自动化”里）；首页还是外壳里的 Svelte（5b 搬进插件）。
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { bundledInstance } from "../../../apps/desktop/e2e/bundledInstance.cjs";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

/** 截图放在仓库的 target/plugin-shots/genshin/；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "genshin", `${name}.png`);

type Knobs = { running?: boolean; automation?: boolean; found?: boolean };

/** “BetterGI 任务进度”（automations/run-progress.luau）在预览里的实例（后端 `automation_get` 给的样子，从脚本的说明生成）。 */
const runProgress = (testInfo: TestInfo) =>
  bundledInstance(join(testInfo.project.testDir, "genshin", "automations", "run-progress.luau"), { id: "genshin", name: "原神", version: "0.2.0" });

/** 打开插件页（插件先打开：清单默认关）。预览里只有英雄联盟的风险说明当作看过了：打开原神时弹一次，`keepDialog` 时留着给测试看。 */
async function openPage(page: Page, testInfo: TestInfo, knobs: Knobs = {}, keepDialog = false) {
  await page.addInitScript((k) => { (globalThis as { __kotoneGenshin?: Knobs }).__kotoneGenshin = k; }, knobs);
  await page.addInitScript((seed) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = seed; }, [runProgress(testInfo)]);
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-genshin");
  await expect(card).toContainText("原神");
  await expect(card.getByTestId("plugins-card-genshin-enabled")).toHaveAttribute("aria-checked", "false");
  await card.getByTestId("plugins-card-genshin-open").click();
  const pluginPage = page.getByTestId("plugin-page-genshin");
  await expect(pluginPage.getByTestId("plugin-genshin-off")).toBeVisible();
  await pluginPage.getByTestId("plugin-genshin-enabled").click();
  const dialog = page.getByTestId("plugin-risk-dialog-genshin");
  await expect(dialog).toBeVisible();
  if (!keepDialog) {
    await dialog.getByTestId("plugin-risk-ok").click();
    await expect(dialog).toHaveCount(0);
  }
  return pluginPage;
}

test("genshin is off by default; turning it on shows the risks once, then where BetterGI is, the webhook and what it can run", async ({ page }, testInfo) => {
  const pluginPage = await openPage(page, testInfo, {}, true);
  // 风险和许可：一个弹窗，风险（米哈游的用户协议、BetterGI 自己的说明）在前，GPL-3.0 在后
  const dialog = page.getByTestId("plugin-risk-dialog-genshin");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("plugin-risk-genshin-bettergi")).toContainText("米哈游的用户协议禁止使用未经许可的第三方工具");
  await expect(dialog.getByTestId("plugin-notice-genshin-bettergi")).toContainText("GPL-3.0");
  await screenshot(page, { path: shot(testInfo, "genshin-risk") });
  await dialog.getByTestId("plugin-risk-ok").click();
  await expect(dialog).toHaveCount(0);

  // BetterGI 在哪、版本、开没开
  await expect(pluginPage.getByTestId("genshin-install")).toContainText("D:\\BetterGI");
  await expect(pluginPage.getByTestId("genshin-install")).toContainText("版本 0.67.0");
  await expect(pluginPage.getByTestId("genshin-running")).toHaveText("BetterGI 没开");

  // 通知 Webhook 没指向 Kotone：地址 + 一键填好
  const webhook = pluginPage.getByTestId("genshin-webhook");
  await expect(webhook).toHaveAttribute("data-to-kotone", "false");
  await expect(webhook).toContainText("没指向 Kotone");
  await expect(webhook.getByTestId("genshin-webhook-url")).toContainText("http://127.0.0.1:38648/genshin/");
  await webhook.getByTestId("genshin-webhook-fill").click();
  await expect(page.getByText("填好了，原来的配置备份在")).toBeVisible();
  await expect(webhook).toHaveAttribute("data-to-kotone", "true");
  await expect(webhook).toContainText("跑完、出错会推到聊天里");
  await expect(webhook.getByTestId("genshin-webhook-fill")).toHaveCount(0);

  // 能跑的：一条龙（选中的那个标出来）、配置组、计划
  const runnable = pluginPage.getByTestId("genshin-runnable");
  await expect(runnable.getByTestId("genshin-dragon").first()).toContainText("默认配置");
  await expect(runnable.getByTestId("genshin-dragon").first()).toContainText("选中的");
  await expect(runnable.getByTestId("genshin-group")).toHaveCount(2);
  await expect(runnable.getByTestId("genshin-plan")).toContainText("早上的日常");
  await screenshot(page, { path: shot(testInfo, "genshin-page") });

  // 跑一条龙：提示已启动，最近的运行里多一条“正在启动”
  await runnable.getByTestId("genshin-run-dragon").first().click();
  await expect(page.getByText("已启动 BetterGI：默认配置")).toBeVisible();
  const recent = pluginPage.getByTestId("genshin-recent");
  await expect(recent.getByTestId("genshin-run").first()).toHaveAttribute("data-status", "starting");
  await expect(recent.getByTestId("genshin-run").nth(1)).toHaveAttribute("data-status", "succeeded");

  // 怎么停：如实说没有停止接口
  await expect(pluginPage.getByTestId("genshin-stop")).toContainText("BetterGI 没有给外部停止的接口");
  await expect(pluginPage.getByTestId("genshin-stop")).toContainText("不会结束它的进程");

  // 设置：插件开关、驱动 BetterGI、BetterGI 在哪；风险在“风险和许可”里
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("genshin-settings")).toBeVisible();
  // BetterGI 在哪：第 4 步 5a 起是清单声明的设置（ADR 066），宿主照清单画的表单里一个选文件夹的格子，空着 = 自己找（以前这一页
  // 自己画的输入框，占位字“自己找”）
  const path = page.locator('[data-testid="plugin-setting-row"][data-field="path"]');
  await expect(path).toHaveAttribute("data-kind", "directory");
  await expect(path).toContainText("BetterGI 在哪");
  await expect(path.getByTestId("plugin-setting-path-description")).toContainText("空着就自己在常见位置");
  await expect(path.getByTestId("plugin-setting-path")).toHaveValue("");
  await expect(page.getByTestId("plugin-risk-link")).toBeVisible();
  // 以前的推送“BetterGI 的运行”成了自带的自动化“BetterGI 任务进度”（ADR 068“推送怎么拆”），列在“这个插件带的自动化”里、默认开；
  // 推送那一栏没有它了
  const progress = page.locator('[data-testid="plugin-automation"][data-automation-id="genshin.run-progress"]');
  await expect(progress).toHaveAttribute("data-plugin", "genshin");
  await expect(progress.getByTestId("plugin-automation-name")).toHaveText("BetterGI 任务进度");
  await expect(progress).toHaveAttribute("data-enabled", "true");
  await expect(progress.getByTestId("plugin-automation-toggle")).toBeChecked();
  await expect(page.getByTestId("plugin-genshin-push-runs-row")).toHaveCount(0);
});

test("while BetterGI is open only plans can be started and the webhook can't be filled", async ({ page }, testInfo) => {
  const pluginPage = await openPage(page, testInfo, { running: true });
  await expect(pluginPage.getByTestId("genshin-running")).toHaveText("BetterGI 开着");
  await expect(pluginPage.getByTestId("genshin-busy-note")).toContainText("只能交给它计划");
  await expect(pluginPage.getByTestId("genshin-run-dragon").first()).toBeDisabled();
  await expect(pluginPage.getByTestId("genshin-run-group").first()).toBeDisabled();
  await expect(pluginPage.getByTestId("genshin-run-plan")).toBeEnabled();
  await expect(pluginPage.getByTestId("genshin-webhook-fill")).toBeDisabled();
  await expect(pluginPage.getByTestId("genshin-webhook")).toContainText("BetterGI 开着时不能改它的配置");
  await pluginPage.getByTestId("genshin-run-plan").click();
  await expect(page.getByText("已启动 BetterGI：早上的日常")).toBeVisible();
});

test("no automation input for Genshin: the run buttons are off and the page says where to turn it on", async ({ page }, testInfo) => {
  const pluginPage = await openPage(page, testInfo, { automation: false });
  await expect(pluginPage.getByTestId("genshin-automation-off")).toContainText("允许自动化输入");
  for (const id of ["genshin-run-dragon", "genshin-run-group", "genshin-run-plan"]) {
    await expect(pluginPage.getByTestId(id).first()).toBeDisabled();
  }
});

test("BetterGI not found: the page says where it looked and links to the setting", async ({ page }, testInfo) => {
  const pluginPage = await openPage(page, testInfo, { found: false });
  const missing = pluginPage.getByTestId("genshin-not-found");
  await expect(missing).toContainText("没找到 BetterGI");
  await expect(missing.getByTestId("genshin-searched")).toContainText("D:\\BetterGI");
  await missing.getByTestId("genshin-open-settings").click();
  await expect(page.getByTestId("genshin-settings")).toBeVisible();
});

// 5a 审查：原神搬上插件桥时关联的游戏丢了（新清单是 always，不写 on_game）；外壳照内置插件表补回（合成的老清单 games），插件信息
// 照旧写着它对应原神。预览里认得的游戏是旧的那份（没有原神），所以显示游戏 id；真的 Kotone 照游戏库显示“原神”。
test("the plugin info still says genshin belongs to the game", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-genshin-menu").click();
  await page.getByTestId("plugins-card-genshin-info").click();
  const dialog = page.getByTestId("plugin-info-dialog-genshin");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("plugin-info-games")).toHaveText("游戏：genshin");
});
