// 原神插件（ADR 047 第 3 期，驱动 BetterGI）：左侧栏「插件」里有它的卡片（默认关）；打开时弹一次“风险和许可”（米哈游的用户协议、
// BetterGI 的 GPL-3.0）；页面上是 BetterGI 在哪、它的通知 Webhook 有没有指向 Kotone（一键填好）、能跑的一条龙配置 / 配置组 / 计划
// 和“跑”按钮（受原神游戏配置的“允许自动化输入”管；BetterGI 开着时只能交计划）、最近的运行、怎么停（没有停止接口，如实说）。
// 浏览器预览的后端是 plugins/genshin/e2e/mock.ts（假的 BetterGI；`window.__kotoneGenshin` 切开着 / 不允许自动化输入 / 没找到）。
// 第 4 步 5a（ADR 068）原神走插件桥：BetterGI 在哪成了清单声明的设置（宿主照清单画的表单），以前的推送“BetterGI 的运行”成了
// 自带的自动化“BetterGI 任务进度”（列在「设置」的“这个插件带的自动化”里）。
// 第 4 步 5b：首页是插件自己的 MCP App（plugins/genshin/app/home.html，「插件」里点开看到；页面由 apps/desktop/vite.config.ts 的
// mcpAppsDevServer 在 127.0.0.1 的另一个端口上给）；插件开关在「插件」的卡片上（和别的走插件桥的插件一样，页面里没有自己的开关）；
// 页面上点“跑”调的是她调的那个 genshin.run，宿主先在 Kotone 窗口里问一次（会动游戏）；数据开关用不了的原因写在插件页上面；
// “BetterGI 任务进度”的卡片聊天里完整、悬浮窗里只有摘要、插件关着时旧卡片退回摘要；旧首页地址落到新页面。
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Frame, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { bundledInstance } from "../../../apps/desktop/e2e/bundledInstance.cjs";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const HOME = "ui://genshin/home";
const OLD_HOME = "ui://kotone/genshin/home";
const RUN_CARD = "ui://genshin/cards/run";
const OLD_RUN_CARD = "ui://kotone/genshin/run";

/** 截图放在仓库的 target/plugin-shots/genshin/；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "genshin", `${name}.png`);

type Knobs = { running?: boolean; automation?: boolean; found?: boolean };

/** “BetterGI 任务进度”（automations/run-progress.luau）在预览里的实例（后端 `automation_get` 给的样子，从脚本的说明生成）。 */
const runProgress = (testInfo: TestInfo) =>
  bundledInstance(join(testInfo.project.testDir, "genshin", "automations", "run-progress.luau"), { id: "genshin", name: "原神", version: "0.2.0" });

/** 一页的那一层 iframe（沙盒代理页里面，地址是 /<密钥>/app/genshin/<页面>）。 */
async function appFrame(page: Page, name: "home" | "run"): Promise<Frame> {
  const pattern = new RegExp(`/app/genshin/${name}$`);
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  return page.frames().filter((f) => pattern.test(f.url())).at(-1)!;
}

/** 预览里 BetterGI 被“启动”过的（plugins/genshin/e2e/mock.ts：页面点了“跑”以后真的调到了 genshin.run）。 */
const started = (page: Page) => page.evaluate(() => (window as unknown as { __kotoneGenshinStarted?: { kind: string; name: string }[] }).__kotoneGenshinStarted ?? []);
const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls?: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

/** 新宿主报的原神（插件页上面那一行“用不了”照它）：`reason` 给了就是“驱动 BetterGI”用不了。 */
const hostStatus = (reason?: string) => [{
  id: "genshin", name: "原神", status: "running", transport: "in_process", activation: "always", crashes: 0,
  sources: [{ source: "bettergi", available: !reason, ...(reason ? { reason } : {}) }],
}];

/**
 * 打开插件页（插件先在「插件」的卡片上打开：清单默认关；开关第 5b 起交给宿主）。预览里只有英雄联盟的风险说明当作看过了：点开原神时
 * 弹一次，`keepDialog` 时留着给测试看。`host`：新宿主报的状态（数据开关用不了的原因）。回首页那一层 iframe。
 */
async function openPage(page: Page, testInfo: TestInfo, knobs: Knobs = {}, options: { keepDialog?: boolean; host?: unknown; checkOff?: boolean } = {}) {
  await page.addInitScript((k) => { (globalThis as { __kotoneGenshin?: Knobs }).__kotoneGenshin = k; }, knobs);
  await page.addInitScript((seed) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = seed; }, [runProgress(testInfo)]);
  if (options.host) await page.addInitScript((seed) => { (globalThis as Record<string, unknown>).__kotonePluginHostSeed = seed; }, options.host);
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-genshin");
  await expect(card).toContainText("原神");
  await expect(card.getByTestId("plugins-card-genshin-enabled")).toHaveAttribute("aria-checked", "false");
  if (options.checkOff) {
    // 关着时点开：宿主说它关着、指到「插件」里的开关，不放页面（5b：页面里不再有自己的“启用原神插件”按钮），也不弹风险
    await card.getByTestId("plugins-card-genshin-open").click();
    await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "genshin");
    await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
    await expect(page.getByTestId("plugin-risk-dialog-genshin")).toHaveCount(0);
    await expect(page.locator('iframe:not([data-testid="sidebar-plugin-app"] iframe)')).toHaveCount(0);
    await page.getByTestId("plugin-page-back").click();
  }
  await card.getByTestId("plugins-card-genshin-enabled").click();
  await expect(card.getByTestId("plugins-card-genshin-enabled")).toHaveAttribute("aria-checked", "true");
  await card.getByTestId("plugins-card-genshin-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "genshin");
  const dialog = page.getByTestId("plugin-risk-dialog-genshin");
  await expect(dialog).toBeVisible();
  if (!options.keepDialog) {
    await dialog.getByTestId("plugin-risk-ok").click();
    await expect(dialog).toHaveCount(0);
  }
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  return appFrame(page, "home");
}

test("genshin is off by default; turning it on shows the risks once, then where BetterGI is, the webhook and what it can run", async ({ page }, testInfo) => {
  const app = await openPage(page, testInfo, {}, { keepDialog: true, checkOff: true });
  // 风险和许可：一个弹窗，风险（米哈游的用户协议、BetterGI 自己的说明）在前，GPL-3.0 在后
  const dialog = page.getByTestId("plugin-risk-dialog-genshin");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("plugin-risk-genshin-bettergi")).toContainText("米哈游的用户协议禁止使用未经许可的第三方工具");
  await expect(dialog.getByTestId("plugin-notice-genshin-bettergi")).toContainText("GPL-3.0");
  await screenshot(page, { path: shot(testInfo, "genshin-risk") });
  await dialog.getByTestId("plugin-risk-ok").click();
  await expect(dialog).toHaveCount(0);

  // BetterGI 在哪、版本、开没开
  await expect(app.getByTestId("genshin-install")).toContainText("D:\\BetterGI");
  await expect(app.getByTestId("genshin-install")).toContainText("版本 0.67.0");
  await expect(app.getByTestId("genshin-running")).toHaveText("BetterGI 没开");
  // 数据开关好好的：插件页上面没有“用不了”那一行
  await expect(page.getByTestId("bridge-plugin-source-unavailable")).toHaveCount(0);

  // 通知 Webhook 没指向 Kotone：地址 + 一键填好
  const webhook = app.getByTestId("genshin-webhook");
  await expect(webhook).toHaveAttribute("data-to-kotone", "false");
  await expect(webhook).toContainText("没指向 Kotone");
  await expect(webhook.getByTestId("genshin-webhook-url")).toContainText("http://127.0.0.1:38648/genshin/");
  await webhook.getByTestId("genshin-webhook-fill").click();
  await expect(app.getByText("填好了，原来的配置备份在")).toBeVisible();
  await expect(webhook).toHaveAttribute("data-to-kotone", "true");
  await expect(webhook).toContainText("跑完、出错会推到聊天里");
  await expect(webhook.getByTestId("genshin-webhook-fill")).toHaveCount(0);

  // 能跑的：一条龙（选中的那个标出来）、配置组、计划
  const runnable = app.getByTestId("genshin-runnable");
  await expect(runnable.getByTestId("genshin-dragon").first()).toContainText("默认配置");
  await expect(runnable.getByTestId("genshin-dragon").first()).toContainText("选中的");
  await expect(runnable.getByTestId("genshin-group")).toHaveCount(2);
  await expect(runnable.getByTestId("genshin-plan")).toContainText("早上的日常");
  await screenshot(page, { path: shot(testInfo, "genshin-page") });

  // 跑一条龙：和旧页面一样点了就调 genshin.run（ADR 066：记为玩家在页面上点的；插件照旧查原神“允许自动化输入”）；提示已启动，
  // 最近的运行里多一条“正在启动”
  await runnable.getByTestId("genshin-run-dragon").first().click();
  await expect(app.getByText("已启动 BetterGI：默认配置")).toBeVisible();
  expect(await started(page)).toEqual([{ kind: "dragon", name: "默认配置" }]);
  const recent = app.getByTestId("genshin-recent");
  await expect(recent.getByTestId("genshin-run").first()).toHaveAttribute("data-status", "starting");
  await expect(recent.getByTestId("genshin-run").nth(1)).toHaveAttribute("data-status", "succeeded");
  // 页面只调这个插件的工具
  const used = await calls(page);
  expect(used).toContainEqual({ plugin: "genshin", tool: "genshin.run" });
  expect(used.filter((c) => c.tool.startsWith("genshin.")).every((c) => c.plugin === "genshin")).toBe(true);

  // 怎么停：如实说没有停止接口
  await expect(app.getByTestId("genshin-stop")).toContainText("BetterGI 没有给外部停止的接口");
  await expect(app.getByTestId("genshin-stop")).toContainText("不会结束它的进程");

  // 设置：驱动 BetterGI、BetterGI 在哪；风险在“风险和许可”里（5b：插件开关在「插件」的卡片上，这里是宿主的插件设置）
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  // BetterGI 在哪：第 4 步 5a 起是清单声明的设置（ADR 066），宿主照清单画的表单里一个选文件夹的格子，空着 = 自己找（以前这一页
  // 自己画的输入框，占位字“自己找”）
  const path = page.locator('[data-testid="plugin-setting-row"][data-field="path"]');
  await expect(path).toHaveAttribute("data-kind", "directory");
  await expect(path).toContainText("BetterGI 在哪");
  await path.getByTestId("plugin-setting-path-help").hover();
  await expect(page.getByTestId("plugin-setting-path-help-content")).toContainText("空着就自己在常见位置");
  await page.keyboard.press("Escape");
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

  // 数据开关“驱动 BetterGI”：以前在插件自己的设置那一块（GenshinSettings，5b 删），现在宿主照清单画（插件本身的开关在「插件」的卡片上）
  const sources = page.getByTestId("plugin-sources");
  await expect(sources).toContainText("驱动 BetterGI");
  const source = sources.getByTestId("plugin-genshin-source-bettergi");
  await expect(source).toBeChecked();
  await expect(sources.getByTestId("plugin-genshin-enabled")).toHaveCount(0);
  // 关掉：首页说它关着、指到设置（宿主回 disabled，插件不叫）
  await source.click();
  await expect(source).not.toBeChecked();
  await page.getByTestId("plugin-app-name").click();
  await app.getByTestId("genshin-refresh").click();
  await expect(app.getByTestId("genshin-disabled")).toContainText("“驱动 BetterGI”关着");
  await app.getByTestId("genshin-disabled").getByTestId("genshin-open-settings").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  await page.getByTestId("plugin-genshin-source-bettergi").click();
  await expect(page.getByTestId("plugin-genshin-source-bettergi")).toBeChecked();
  await page.getByTestId("plugin-app-name").click();
  await app.getByTestId("genshin-refresh").click();
  await expect(app.getByTestId("genshin-install")).toContainText("D:\\BetterGI");
});

test("while BetterGI is open only plans can be started and the webhook can't be filled", async ({ page }, testInfo) => {
  const app = await openPage(page, testInfo, { running: true });
  await expect(app.getByTestId("genshin-running")).toHaveText("BetterGI 开着");
  await expect(app.getByTestId("genshin-busy-note")).toContainText("只能交给它计划");
  await expect(app.getByTestId("genshin-run-dragon").first()).toBeDisabled();
  await expect(app.getByTestId("genshin-run-group").first()).toBeDisabled();
  await expect(app.getByTestId("genshin-run-plan")).toBeEnabled();
  await expect(app.getByTestId("genshin-webhook-fill")).toBeDisabled();
  await expect(app.getByTestId("genshin-webhook")).toContainText("BetterGI 开着时不能改它的配置");
  await app.getByTestId("genshin-run-plan").click();
  await expect(app.getByText("已启动 BetterGI：早上的日常")).toBeVisible();
});

test("no automation input for Genshin: the run buttons are off and the page says where to turn it on", async ({ page }, testInfo) => {
  const app = await openPage(page, testInfo, { automation: false });
  await expect(app.getByTestId("genshin-automation-off")).toContainText("允许自动化输入");
  for (const id of ["genshin-run-dragon", "genshin-run-group", "genshin-run-plan"]) {
    await expect(app.getByTestId(id).first()).toBeDisabled();
  }
  // “去「设置 → 权限」”：和旧页面一样打开「设置 → 权限」（页面经 ui/open-link 开宿主白名单里的 ui://kotone/settings/permissions）
  await app.getByTestId("genshin-open-permissions").click();
  await expect(page.getByTestId("advanced-nav-permissions")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
});

test("an App can open only the whitelisted Kotone settings page through ui/open-link", async ({ page }, testInfo) => {
  const app = await openPage(page, testInfo, { automation: false });
  // 白名单外的 Kotone 设置页、拼错的：宿主回错误、不切页面（所有插件同一条规矩，$lib/mcpApps 的 APP_SETTINGS_LINKS）
  const answers = await app.evaluate(`Promise.all(["ui://kotone/settings/system", "ui://kotone/settings/permissions/x"].map((url) => new Promise((resolve) => {
    const id = 9000 + Math.floor(Math.random() * 1000);
    const listen = (event) => {
      if (event.data && event.data.id === id) { window.removeEventListener("message", listen); resolve(event.data.error ? "error" : (event.data.result && event.data.result.isError ? "isError" : "ok")); }
    };
    window.addEventListener("message", listen);
    window.parent.postMessage({ jsonrpc: "2.0", id, method: "ui/open-link", params: { url } }, "*");
  })))`);
  expect(answers).toEqual(["isError", "isError"]);
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "genshin");
});

test("BetterGI not found: the page says where it looked and links to the setting; the plugin page says why 驱动 BetterGI isn't available", async ({ page }, testInfo) => {
  // i18n-ignore-start：插件经桥报的原因（插件 crate 里的字，genshin.rs 的 NOT_FOUND_REASON）
  const reason = "没找到 BetterGI：在插件的设置里填它的目录（有 BetterGI.exe 的那个），或者装在常见位置（例如 D:\\BetterGI）";
  // i18n-ignore-end
  const app = await openPage(page, testInfo, { found: false }, { host: hostStatus(reason) });
  const missing = app.getByTestId("genshin-not-found");
  await expect(missing).toContainText("没找到 BetterGI");
  await expect(missing.getByTestId("genshin-searched")).toContainText("D:\\BetterGI");
  // 数据开关用不了的原因：插件页上面一行（插件报的，宿主照它的翻译显示）
  const unavailable = page.getByTestId("bridge-plugin-source-unavailable");
  await expect(unavailable).toHaveAttribute("data-source", "bettergi");
  await expect(unavailable).toHaveText(`「驱动 BetterGI」现在用不了：${reason}`);
  await screenshot(page, { path: shot(testInfo, "genshin-not-found") });
  await missing.getByTestId("genshin-open-settings").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  await expect(page.locator('[data-testid="plugin-setting-row"][data-field="path"]')).toBeVisible();
});

test("the reason 驱动 BetterGI isn't available is translated with the plugin's own messages; a system error in brackets stays as is", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  // i18n-ignore-start：插件经桥报的原因（插件 crate 里的字：genshin.rs 的 NOT_FOUND_REASON、port_reason）
  const notFound = "没找到 BetterGI：在插件的设置里填它的目录（有 BetterGI.exe 的那个），或者装在常见位置（例如 D:\\BetterGI）";
  const port = "开不了接收 BetterGI 通知的本机端口（address in use）";
  const unknown = "插件没翻译的一句（address in use）";
  // i18n-ignore-end
  const english = await page.evaluate(`Promise.all([import("/src/lib/ipc/pluginsMock.ts"), import("/src/lib/pluginI18n.ts")])
    .then(async ([plugins, i18n]) => {
      const genshin = (await plugins.listPlugins()).find((p) => p.manifest.id === "genshin");
      const messages = i18n.pluginMessagesOf(genshin);
      return [${JSON.stringify(notFound)}, ${JSON.stringify(port)}, ${JSON.stringify(unknown)}].map((r) => i18n.sourceReasonText(messages, r, "en"));
    })`);
  expect(english).toEqual([
    "BetterGI not found: enter its folder (the one with BetterGI.exe) in the plugin's settings, or install it in a common place (for example D:\\BetterGI)",
    // 固定的一句换成英文，括号里的系统错误照原样
    "Couldn't open the local port that receives BetterGI's notifications (address in use)",
    // 插件没给翻译的：整句照原样
    unknown,
  ]);
});

test("a data switch that is off by default and never touched doesn't show as 用不了 on the plugin page; turned on, it does", async ({ page }) => {
  // i18n-ignore-start：插件经桥报的原因（插件 crate 里的字）
  const reason = "开不了接收 BetterGI 通知的本机端口（address in use）";
  // i18n-ignore-end
  await page.addInitScript(() => { (globalThis as { __kotoneGenshin?: Knobs }).__kotoneGenshin = { sourceOffByDefault: true }; });
  await page.addInitScript((seed) => { (globalThis as Record<string, unknown>).__kotonePluginHostSeed = seed; }, hostStatus(reason));
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-genshin");
  await card.getByTestId("plugins-card-genshin-enabled").click();
  await expect(card.getByTestId("plugins-card-genshin-enabled")).toHaveAttribute("aria-checked", "true");
  await card.getByTestId("plugins-card-genshin-open").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  // 数据开关没动过、清单默认关：不算开着，没有“用不了”那一行（新宿主照样报它不可用）
  await expect(page.getByTestId("bridge-plugin-source-unavailable")).toHaveCount(0);
  // 在设置里打开它：有那一行
  await page.getByTestId("plugin-settings-button").click();
  await page.getByTestId("plugin-genshin-source-bettergi").click();
  const risk = page.getByTestId("plugin-risk-dialog-genshin");
  // 有风险的开关刚打开：“风险和许可”弹一次（没看过时），点好
  await risk.getByTestId("plugin-risk-ok").click();
  await expect(risk).toHaveCount(0);
  await page.getByTestId("plugin-app-name").click();
  await expect(page.getByTestId("bridge-plugin-source-unavailable")).toHaveText(`「驱动 BetterGI」现在用不了：${reason}`);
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

test("her ui.open with the old genshin page address lands on the new page", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  // 后端的 ui.open 只打开开着的插件的页面（plugins::resolve_page）：先打开插件
  await page.evaluate(`import("/src/lib/plugins.ts").then((plugins) => plugins.setPluginEnabled("genshin", true))`);
  // 玩家在原神的插件页（第一次点开先看过风险和许可）
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-genshin").getByTestId("plugins-card-genshin-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "genshin");
  await page.getByTestId("plugin-risk-dialog-genshin").getByTestId("plugin-risk-ok").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  // 她打开以前的首页地址（ui://kotone/genshin/home，热键里也记着它）：玩家正在插件页，不切过去；点提示上的“打开”在右侧栏打开新页面
  expect(await page.evaluate(`window.kotoneUiOpen({ uri: ${JSON.stringify(OLD_HOME)} })`)).toBe("waiting");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "genshin");
  await page.locator("[data-sonner-toast]").filter({ hasText: "原神" }).getByRole("button", { name: "打开" }).click();
  const sidebar = page.getByTestId("sidebar-plugin-page");
  await expect(sidebar).toHaveAttribute("data-uri", HOME);
  await expect(sidebar.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "genshin");
  const app = await appFrame(page, "home");
  await expect(app.getByTestId("genshin-install")).toContainText("D:\\BetterGI");
});

// ---------------------------------------------------------------- “BetterGI 任务进度”的卡片

const T = 1_800_000_000_000;
const KEY = `run:${T - 60_000}`;
// i18n-ignore-start：示例对话、卡片（自带的自动化“BetterGI 任务进度”放的：summary 照 automations/run-progress.luau，data 是一次运行）
const SUMMARY = "BetterGI 的一条龙「默认配置」跑完了：一条龙和配置组任务结束";
const RUN = { key: KEY, kind: "dragon", name: "默认配置", status: "succeeded", message: "一条龙和配置组任务结束", step: "", error: "",
  byKotone: true, startedAtMs: T - 60_000, finishedAtMs: T - 1_000 };
const progress = (uri: string) => ({
  role: "notice", text: "原神：BetterGI 任务进度", atMs: T - 500,
  push: { plugin: "genshin", pluginName: "原神", trigger: "run-progress", title: "BetterGI 任务进度", key: KEY, summary: SUMMARY,
    card: { title: "BetterGI 任务进度", ui: { uri }, structuredContent: RUN } },
});
const conversationWith = (uri: string) => ({
  version: 1, id: "c1", title: "原神日常", createdAtMs: T - 600_000, updatedAtMs: T,
  messages: [{ role: "user", text: "跑一下原神日常", source: "voice", atMs: T - 600_000 }, { role: "assistant", text: "交给 BetterGI 了。", atMs: T - 599_000 },
    progress(uri)],
});
// i18n-ignore-end

/** 聊天页或悬浮窗（`window`）：对话里有一张“BetterGI 任务进度”卡片（`uri`，默认是现在的地址），原神开着（`on: false` 关着）。
 * 字符串形式求值（这个目录的测试按 CommonJS 编译，函数里的 import() 会被改写）。和游戏语音、网易云的 e2e 同一个做法。 */
async function openWithCard(page: Page, window: "settings" | "floating", options: { uri?: string; on?: boolean } = {}) {
  const conversation = conversationWith(options.uri ?? RUN_CARD);
  const path = window === "floating" ? "/__genshin-floating-test" : "/__genshin-chat-test";
  await page.route(`**${path}`, (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto(window === "floating" ? `${path}#/floating` : `${path}#/settings?onboarding=never`);
  await page.evaluate(`(async () => {
    const conversation = ${JSON.stringify(conversation)};
    const T = ${T};
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    await browser.updateSettings({ assistant: { connectionId: "test-ai" }, plugins: { genshin: { enabled: ${options.on !== false} } } });
    const state = { current: "c1", running: null, notReadyReason: null, permissions: { mode: "default", rules: {} },
      conversations: [{ id: "c1", title: conversation.title, createdAtMs: conversation.createdAtMs, updatedAtMs: T, messageCount: conversation.messages.length }] };
    mockWindows(${JSON.stringify(window)});
    mockIPC(async (command, args) => {
      const a = args ?? {};
      switch (command) {
        case "floating_current": return null;
        case "bubble_snapshot": return null;
        case "agent_state": return structuredClone(state);
        case "agent_conversation": return a.id === "c1" ? structuredClone(conversation) : null;
        case "agent_held_cards": return [];
        case "agent_tools": return { tools: [] };
        case "automation_runs": return { runs: [] };
        case "usage_conversation": return null;
        case "hearing_status": return { ready: true, phase: "unloaded", restartNeeded: false, engineId: "fixture", engineName: "fixture",
          modelId: "fixture", interactionMode: "dictation", stage: null, asrLocal: false, error: null };
        case "list_connections": return [{ id: "test-ai", displayName: "test", provider: "test", kind: "remote", baseUrl: "https://example.invalid", model: "test", hasApiKey: true }];
        case "get_startup_options": return { onboarding: "never" };
        case "update_settings": return browser.updateSettings(a.patch);
        case "plugins_list": return plugins.listPlugins();
        case "plugin_app": return plugins.pluginApp(a.uri, a.plugin);
        case "plugin_resource": return plugins.pluginResource(a.plugin, a.uri);
        case "plugin_call": return plugins.pluginCall(a.plugin, a.tool, a.arguments);
      }
      if (command.startsWith("plugin:") || command.startsWith("floating_") || command === "auto_card_open") return null;
      const method = command.replace(/_([a-z])/g, (_all, letter) => letter.toUpperCase());
      const fn = browser[method];
      return typeof fn === "function" ? fn() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
    window.showProgress = () => emit("kotone://floating", { shown: true, her: false, lines: [], since: T, ring: null, corner: "bottom-right", maxHeight: 420,
      revision: 2, mini: { conversationId: "c1", focus: "genshin:" + ${JSON.stringify(KEY)}, key: ${JSON.stringify(KEY)} } });
    window.setFloatingCardMode = async (mode) => {
      const next = await browser.updateSettings({ output: { bubble: { cardMode: mode } } });
      await emit("kotone://settings-changed", structuredClone(next));
    };
  })()`);
}

test("in the chat the BetterGI task progress card is the plugin's own app in full", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await openWithCard(page, "settings");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"][data-uri="${RUN_CARD}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-open")).toContainText("BetterGI 任务进度");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-display", "inline");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "genshin");
  const inline = await appFrame(page, "run");
  // 和以前的 RunCard 一样：跑的是什么、名字、现在怎样、BetterGI 最后说的话、是不是 Kotone 启动的
  const run = inline.getByTestId("genshin-run");
  await expect(run).toHaveAttribute("data-status", "succeeded");
  await expect(run).toContainText("一条龙");
  await expect(run).toContainText("默认配置");
  await expect(inline.getByTestId("genshin-run-status")).toHaveText("跑完了");
  await expect(inline.getByTestId("genshin-run-message")).toHaveText("一条龙和配置组任务结束");
  await expect(run).toContainText("Kotone 启动的");
  await screenshot(page, { path: shot(testInfo, "genshin-run-card") });
});

test("in the floating window (and so in game) the BetterGI task progress card supports full mode and summary-only mode", async ({ page }) => {
  await page.setViewportSize({ width: 460, height: 640 });
  await openWithCard(page, "floating");
  await expect(page.getByTestId("floating")).toBeAttached();
  await page.evaluate("window.showProgress()");
  const turn = page.locator(`[data-testid="floating-turn"][data-push="genshin:${KEY}"]`);
  await expect(turn).toBeVisible();
  const card = turn.locator(`[data-testid="plugin-card"][data-uri="${RUN_CARD}"]`);
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-open")).toContainText("BetterGI 任务进度");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await page.evaluate('window.setFloatingCardMode("summary")');
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(SUMMARY);
  await expect(card.getByTestId("mcp-app-frame")).toHaveCount(0);
  await expect(page.locator("iframe")).toHaveCount(0);
  expect(page.frames().some((f) => /\/app\/genshin\//.test(f.url()))).toBe(false);
});

test("when the genshin plugin is off an old BetterGI card in the chat falls back to its saved summary and title", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  // 旧对话里的卡片（5a 以前的旧地址），原神关着：页面拿不到（宿主不给关着的插件的页面），卡片显示存下的名字和摘要，不留一块“打不开”
  await openWithCard(page, "settings", { uri: OLD_RUN_CARD, on: false });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"][data-uri="${RUN_CARD}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("plugin-card-open")).toContainText("BetterGI 任务进度");
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(SUMMARY);
  await expect(card.getByTestId("plugin-card-summary")).toHaveAttribute("data-fallback", "true");
  await expect(card.getByTestId("plugin-card-body")).toBeHidden();
  await expect(card.getByTestId("mcp-app-failed")).toBeHidden();
});

test("an old BetterGI card (old address from before 5a) shows as the plugin's own card when the plugin is on", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await openWithCard(page, "settings", { uri: OLD_RUN_CARD });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"][data-uri="${RUN_CARD}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "genshin");
  const inline = await appFrame(page, "run");
  await expect(inline.getByTestId("genshin-run")).toHaveAttribute("data-status", "succeeded");
});
