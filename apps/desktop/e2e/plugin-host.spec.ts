import { expect, test, type Page } from "@playwright/test";

// 插件桥的新宿主管的插件（ADR 065 第 4 期）：插件页写它们的状态（六种之一）、出错原因，出错时有“重启”按钮。
// - 只在新宿主里的：内置的（进程内）一张卡片放在上面一组，第三方的（独立进程）放在第三方一组；
// - 和老列表里同一个 id 的：并进那张老卡片（状态那一行换成新宿主的），不另画、也不藏掉；
// - 新宿主里没有插件时界面完全不变。正式版里新宿主现在一个插件都没有（调试版按开发配置 KOTONE_DEV_PLUGINS 装了才有）。
// 浏览器预览：页面加载前放 `window.__kotonePluginHostSeed`（后端 `plugin_host_list` 的样子）当作新宿主里有这些插件。

type Seed = Record<string, unknown>[];

// i18n-ignore-start：后端给的原因（示例）
const HELLO_ERROR = {
  id: "hello", name: "你好", status: "error", reason: "10 分钟内崩了 3 次，停下了：连接断了",
  transport: "stdio", activation: "always", crashes: 3, sources: [],
};
const STEAM_RUNNING = {
  id: "steam", name: "Steam", status: "running", transport: "stdio", activation: "always", crashes: 0, sources: [],
};
const FARM_RETRYING = {
  id: "farm", name: "农场", status: "retrying", reason: "崩了（第 1 次），1 秒后重启：连接断了",
  transport: "in_process", activation: "on_demand", crashes: 1, sources: [],
};
/** 和老列表里的英雄联盟同一个 id（第 4 步迁过来时就是这样）。 */
const LOL_ERROR = {
  id: "lol", name: "英雄联盟", status: "error", reason: "起不来：握手失败",
  transport: "in_process", activation: "always", crashes: 3, sources: [],
};
// i18n-ignore-end

async function open(page: Page, seed?: Seed) {
  if (seed) {
    await page.addInitScript((plugins) => {
      (window as unknown as { __kotonePluginHostSeed: unknown }).__kotonePluginHostSeed = plugins;
    }, seed);
  }
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugins-page")).toBeVisible();
}

test("new-host plugins show their state and the reason; an errored one has a restart button", async ({ page }) => {
  await open(page, [HELLO_ERROR, STEAM_RUNNING, FARM_RETRYING]);
  const hello = page.getByTestId("plugins-host-card-hello");
  await expect(hello).toBeVisible();
  await expect(hello).toHaveAttribute("data-status", "error");
  await expect(page.getByTestId("plugins-host-hello-status")).toHaveText("出错");
  await expect(page.getByTestId("plugins-host-hello-reason")).toHaveText(HELLO_ERROR.reason);
  await expect(hello.getByText("第三方")).toBeVisible();
  const restart = page.getByTestId("plugins-host-hello-restart");
  await expect(restart).toHaveText("重启");

  // 运行中的：没有原因、没有“重启”
  await expect(page.getByTestId("plugins-host-steam-status")).toHaveText("运行中");
  await expect(page.getByTestId("plugins-host-steam-reason")).toHaveCount(0);
  await expect(page.getByTestId("plugins-host-steam-restart")).toHaveCount(0);
  // 重试中的：写原因，自己会重启，不给按钮；内置的不标“第三方”
  await expect(page.getByTestId("plugins-host-farm-status")).toHaveText("重试中");
  await expect(page.getByTestId("plugins-host-farm-reason")).toContainText("1 秒后重启");
  await expect(page.getByTestId("plugins-host-farm-restart")).toHaveCount(0);
  await expect(page.getByTestId("plugins-host-card-farm").getByText("第三方")).toHaveCount(0);

  // 点“重启”：回到运行中，原因和按钮都没了
  await restart.click();
  await expect(page.getByTestId("plugins-host-hello-status")).toHaveText("运行中");
  await expect(page.getByTestId("plugins-host-hello-reason")).toHaveCount(0);
  await expect(page.getByTestId("plugins-host-hello-restart")).toHaveCount(0);
});

test("built-in new-host plugins sit with the built-ins, third-party ones in the third-party group", async ({ page }) => {
  await open(page, [HELLO_ERROR, STEAM_RUNNING, FARM_RETRYING]);
  const grid = page.getByTestId("plugins-grid");
  const thirdParty = page.getByTestId("plugins-grid-third-party");
  await expect(grid.getByTestId("plugins-host-card-farm")).toBeVisible();
  await expect(thirdParty.getByTestId("plugins-host-card-hello")).toBeVisible();
  await expect(thirdParty.getByTestId("plugins-host-card-steam")).toBeVisible();
  await expect(grid.getByTestId("plugins-host-card-hello")).toHaveCount(0);
});

test("a new-host plugin with the same id as an existing card merges into that card instead of hiding", async ({ page }) => {
  await open(page, [LOL_ERROR]);
  const card = page.getByTestId("plugins-card-lol");
  await expect(card).toBeVisible();
  // 不另画一张，也不藏掉：状态写在老卡片上
  await expect(page.getByTestId("plugins-host-card-lol")).toHaveCount(0);
  await expect(card.getByTestId("plugins-host-lol-status")).toHaveText("出错");
  await expect(card.getByTestId("plugins-host-lol-reason")).toHaveText(LOL_ERROR.reason);
  // “重启”点得到（卡片本身点了会进插件，按钮在它上面），点了不进插件
  await card.getByTestId("plugins-host-lol-restart").click();
  await expect(card.getByTestId("plugins-host-lol-status")).toHaveText("运行中");
  await expect(page.getByTestId("plugins-page")).toBeVisible();
  await expect(card.getByTestId("plugins-host-lol-restart")).toHaveCount(0);
});

test("without new-host plugins the plugins page is unchanged", async ({ page }) => {
  await open(page);
  await expect(page.getByTestId("plugins-card-lol")).toBeVisible();
  await expect(page.locator('[data-testid^="plugins-host-"]')).toHaveCount(0);
  await expect(page.getByTestId("plugins-grid-third-party")).toHaveCount(0);
});
