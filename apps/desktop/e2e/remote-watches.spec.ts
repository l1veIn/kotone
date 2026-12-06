import { expect, test, type Page } from "@playwright/test";
import { screenshot } from "./screenshot.cjs";
import { BASE_TEMPLATE_COUNT } from "./nav";

// 第三方插件的“事件”（ADR 065 第 5 期：观察项挪进插件桥）：插件设置里的一块只显示——0.2 清单（和 Kotone 带的适配清单）的事件、
// Kotone 照观察项替插件查的规则和样子；0.1 清单的插件写“这个插件要升级到新标准”（卡片上也说），事件不加载。自动化的
// “当……的时候”能选到适配清单的事件、模板“一条龙跑完放一行字”按 Kotone 的适配清单找到玩家起的插件 id。
// 浏览器预览用 ipc/mcpServersMock（不连任何服务器）。

/** 一个用着 Kotone 预设（绝区零一条龙）的第三方插件，玩家给它起名 longzhu。 */
function onedragon(extra: Record<string, unknown> = {}) {
  return {
    id: "longzhu",
    entry: { type: "http", url: "http://127.0.0.1:23001/mcp" },
    status: "connected",
    trusted: true,
    tools: [
      { name: "get_run_status", readOnly: true, title: "查询运行状态" },
      { name: "run_one_dragon", readOnly: false, title: "运行一条龙" },
    ],
    kotoneManifest: {
      source: "preset",
      preset: "zzz-onedragon",
      manifest: {
        games: ["zzz"],
        events: [
          { name: "run_finished", label: "一条龙跑完了", data: { from: "之前的状态", to: "现在的状态" } },
          { name: "run_failed", label: "一条龙出错了", data: { from: "之前的状态", to: "现在的状态" } },
        ],
        watches: [
          { event: "run_finished", tool: "get_run_status", everySeconds: 30, compare: "changed", field: "state", to: ["success"] },
          { event: "run_failed", tool: "get_run_status", everySeconds: 30, compare: "changed", field: "state", to: ["failed"] },
        ],
      },
    },
    ...extra,
  };
}

async function seed(page: Page, servers: unknown[]) {
  await page.addInitScript((list) => {
    (window as unknown as { __kotoneMcpSeed: unknown }).__kotoneMcpSeed = list;
  }, servers);
}

async function openEvents(page: Page) {
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-longzhu-open").click();
  const risk = page.getByTestId("plugin-risk-dialog-longzhu");
  if (await risk.isVisible().catch(() => false)) await risk.getByTestId("plugin-risk-ok").click();
  await page.getByTestId("plugin-settings-button").click();
  const events = page.getByTestId("remote-plugin-events");
  await expect(events).toBeVisible();
  return events;
}

const row = (events: ReturnType<Page["getByTestId"]>, event: string) => events.locator(`[data-testid="remote-plugin-event"][data-event="${event}"]`);

test("the Events block lists the events Kotone watches for the plugin, read-only", async ({ page }, testInfo) => {
  await seed(page, [onedragon()]);
  const events = await openEvents(page);
  await expect(events).toHaveAttribute("data-upgrade", "false");
  await expect(events.getByTestId("remote-plugin-event")).toHaveCount(2);
  const finished = row(events, "run_finished");
  await expect(finished).toContainText("一条龙跑完了");
  await expect(finished).toContainText("longzhu.run_finished");
  await expect(finished.getByTestId("remote-plugin-event-from")).toHaveText("Kotone 带的");
  await expect(finished).toContainText("每 30 秒调一次 get_run_status，结果里的 state 变成 success 时算");
  // 观察项由 Kotone 照清单替插件跑：没有开关、不用确认；绝区零没开，插件还没起来
  await expect(events.getByRole("switch")).toHaveCount(0);
  await expect(finished).toHaveAttribute("data-state", "waiting");
  await expect(finished.getByTestId("remote-plugin-event-status")).toHaveText("等插件起来");
  await expect(events).toContainText("只交给「自动化」");
  await expect(events.getByTestId("remote-plugin-upgrade")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("remote-watch-events.png"), animations: "disabled", fullPage: true });
});

test("while the game runs the watches are being checked", async ({ page }) => {
  await seed(page, [onedragon({ gameRunning: true })]);
  const events = await openEvents(page);
  await expect(row(events, "run_finished")).toHaveAttribute("data-state", "polling");
  await expect(row(events, "run_failed").getByTestId("remote-plugin-event-status")).toHaveText("在查");
});

test("a plugin written to standard 0.1 keeps its tools and is told to upgrade, here and on its card", async ({ page }, testInfo) => {
  await seed(page, [{
    ...onedragon({ id: "oldfarm", entry: { type: "http", url: "http://127.0.0.1:23002/mcp" } }),
    kotoneManifest: {
      source: "server",
      manifest: {
        standard: "0.1", games: ["zzz"],
        events: [{ name: "farm_finished", label: "体力用完了", data: {} }],
        watches: [{ event: "farm_finished", tool: "get_run_status", everySeconds: 30, compare: "changed", field: "state" }],
      },
    },
  }]);
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugins-card-oldfarm-status")).toHaveText("这个插件要升级到新标准");
  await page.getByTestId("plugins-card-oldfarm-open").click();
  const risk = page.getByTestId("plugin-risk-dialog-oldfarm");
  if (await risk.isVisible().catch(() => false)) await risk.getByTestId("plugin-risk-ok").click();
  await page.getByTestId("plugin-settings-button").click();
  const events = page.getByTestId("remote-plugin-events");
  await expect(events).toHaveAttribute("data-upgrade", "true");
  const upgrade = events.getByTestId("remote-plugin-upgrade");
  await expect(upgrade).toContainText("这个插件要升级到新标准");
  await expect(upgrade).toContainText("工具照常能用");
  await expect(upgrade.getByTestId("remote-plugin-upgrade-events")).toContainText("体力用完了");
  await expect(events.getByTestId("remote-plugin-event")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("remote-plugin-upgrade.png"), animations: "disabled", fullPage: true });
});

test("automations can pick third-party events, and the OneDragon template finds the plugin by its preset", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 1100 });
  await seed(page, [onedragon()]);
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-automation").click();
  await page.getByTestId("automation-nav-rules").click();
  const automation = page.getByTestId("automation-page");
  await automation.getByTestId("automation-new").click();
  const templates = automation.getByTestId("automation-template");
  // 有用着一条龙预设的插件：比总会列的样子多一个，多的就是“一条龙跑完放一行字”
  await expect(templates).toHaveCount(BASE_TEMPLATE_COUNT + 1);
  await expect(templates.and(automation.locator('[data-template="onedragon-push"]'))).toHaveCount(1);
  const template = automation.locator('[data-template="onedragon-push"]');
  await expect(template).toContainText("一条龙跑完放一行字");
  await template.click();
  const editor = automation.getByTestId("automation-editor");
  // 触发照模板填好，事件名换成玩家起的插件 id
  await expect(editor.getByTestId("automation-trigger-enabled")).toBeChecked();
  await expect(editor.getByTestId("automation-trigger-event")).toHaveAttribute("data-value", "longzhu.run_finished");
  await expect(editor.getByTestId("automation-trigger-event")).toContainText("一条龙跑完了（第三方插件 longzhu）");
  // 观察项由 Kotone 照清单替插件跑：插件开着就会发生，不用先打开
  await expect(editor.getByTestId("automation-trigger-off")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("remote-watch-template.png"), animations: "disabled", fullPage: true });
  await editor.getByLabel("自动化名字").fill("一条龙推一行");
  await editor.getByTestId("automation-save").click();
  const saved = automation.getByTestId("automation-item").filter({ hasText: "一条龙推一行" });
  await expect(saved).toBeVisible();

  // 选“任何游戏”时不挂在游戏上的才列；选了它挂的游戏（这里预览没有绝区零的游戏配置，就用模板带的）才有它的事件
  await automation.getByTestId("automation-new").click();
  await automation.locator('[data-template="push"]').click();
  await editor.getByTestId("automation-trigger-enabled").check();
  await editor.getByTestId("automation-trigger-event").click();
  await expect(page.getByRole("option", { name: /第三方插件 longzhu/ })).toHaveCount(0);
});

test("without a plugin using the OneDragon preset the template is not offered", async ({ page }) => {
  await seed(page, [{ ...onedragon(), kotoneManifest: { ...onedragon().kotoneManifest, preset: null, source: "server" } }]);
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-automation").click();
  await page.getByTestId("automation-nav-rules").click();
  const automation = page.getByTestId("automation-page");
  await automation.getByTestId("automation-new").click();
  // 没有：只有总会列的那些，没有“一条龙跑完放一行字”
  await expect(automation.getByTestId("automation-template")).toHaveCount(BASE_TEMPLATE_COUNT);
  await expect(automation.locator('[data-template="onedragon-push"]')).toHaveCount(0);
});

// ---------- 065 第 5 期审查补的 ----------

test("a 0.2 third-party plugin's data switches and notices show up like a built-in plugin's", async ({ page }, testInfo) => {
  await seed(page, [{
    id: "steam",
    entry: { command: "C:\Tools\kotone-plugin-steam.exe" },
    status: "connected",
    trusted: true,
    tools: [{ name: "steam.recent", readOnly: true }],
    kotoneManifest: {
      source: "server",
      manifest: {
        standard: "0.2", games: [],
        events: [{ name: "recently_played", label: "玩了一个 Steam 游戏", data: { to: "最近玩的时间" } }],
        watches: [{ event: "recently_played", tool: "steam.recent", everySeconds: 120, compare: "changed", field: "lastPlayed" }],
      },
    },
    sources: [{ id: "activity", name: "玩游戏、解锁成就的事件", description: "玩了一个游戏时发事件", enabledByDefault: false, risk: "只读本机文件" }],
    notices: [{ id: "data", title: "数据从哪来", body: "只读本机的 Steam 文件", links: ["https://github.com/l1veIn/kotone-plugin-steam"] }],
  }]);
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-steam-open").click();
  const risk = page.getByTestId("plugin-risk-dialog-steam");
  if (await risk.isVisible().catch(() => false)) await risk.getByTestId("plugin-risk-ok").click();
  await page.getByTestId("plugin-settings-button").click();
  const sources = page.getByTestId("remote-plugin-sources");
  await expect(sources).toBeVisible();
  const toggle = sources.getByTestId("plugin-steam-source-activity");
  await expect(sources).toContainText("玩游戏、解锁成就的事件");
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect(toggle).toBeChecked();
  // 第一次打开有风险的开关：弹“风险和许可”（和内置插件一样），风险说明和许可都在里面
  const dialog = page.getByTestId("plugin-risk-dialog-steam");
  if (!(await dialog.isVisible().catch(() => false))) await page.getByTestId("plugin-risk-link").click();
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("plugin-risk-steam-activity")).toContainText("只读本机文件");
  await expect(dialog.getByTestId("plugin-risk-notices")).toContainText("数据从哪来");
  await screenshot(page, { path: testInfo.outputPath("remote-plugin-sources.png"), animations: "disabled" });
});

test("an untrusted plugin's watches wait for trust", async ({ page }) => {
  await seed(page, [onedragon({ trusted: false })]);
  const events = await openEvents(page);
  await expect(row(events, "run_finished")).toHaveAttribute("data-state", "blocked");
  await expect(row(events, "run_finished").getByTestId("remote-plugin-event-status")).toContainText("信任以后才查");
});

test("a watch that stopped after five failures says why, here and on the card, and retries", async ({ page }) => {
  await seed(page, [onedragon({ gameRunning: true, stoppedWatches: { run_finished: "后端未就绪" } })]);
  const events = await openEvents(page);
  const finished = row(events, "run_finished");
  await expect(finished).toHaveAttribute("data-state", "stopped");
  await expect(finished.getByTestId("remote-plugin-event-status")).toHaveText("停了：连续 5 次没查成，停下了：后端未就绪");
  await page.getByTestId("plugin-page-back").click();
  await expect(page.getByTestId("plugins-card-longzhu-status")).toHaveText("事件“一条龙跑完了”停了");
  await page.getByTestId("plugins-card-longzhu-open").click();
  await page.getByTestId("plugin-settings-button").click();
  await row(events, "run_finished").getByTestId("remote-plugin-event-retry").click();
  await expect(row(events, "run_finished")).toHaveAttribute("data-state", "polling");
});

test("a leftover manifest.json of your own is pointed out", async ({ page }) => {
  await seed(page, [onedragon({ kotoneManifest: { ...onedragon().kotoneManifest, staleLocal: true } })]);
  const events = await openEvents(page);
  await expect(events.getByTestId("remote-plugin-stale-local")).toContainText("不再读它");
});

test("a 0.1 plugin's events are not offered for new automations (they can't arrive until it upgrades)", async ({ page }) => {
  await seed(page, [{
    ...onedragon({ id: "oldfarm", entry: { type: "http", url: "http://127.0.0.1:23002/mcp" } }),
    kotoneManifest: { source: "server", manifest: { standard: "0.1", games: [], events: [{ name: "farm_finished", label: "体力用完了", data: {} }] } },
  }]);
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-automation").click();
  await page.getByTestId("automation-nav-rules").click();
  const automation = page.getByTestId("automation-page");
  await automation.getByTestId("automation-new").click();
  await automation.locator('[data-template="push"]').click();
  const editor = automation.getByTestId("automation-editor");
  await editor.getByTestId("automation-trigger-enabled").check();
  // 要升级的插件的事不在能选的里面（不会发生）；事件目录里照样有它（标着要升级），已存的自动化编辑时认得（后端
  // `legacy_events_stay_in_the_catalog_marked_off`、automationTriggers.ts 的 legacyEvents）
  await editor.getByTestId("automation-trigger-event").click();
  await expect(page.getByRole("option", { name: /体力用完了/ })).toHaveCount(0);
});
