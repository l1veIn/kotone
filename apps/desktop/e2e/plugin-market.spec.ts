import { expect, test, type Page } from "@playwright/test";

async function openPlugins(page: Page, marketSeed?: unknown[], mcpSeed?: unknown[]) {
  await page.addInitScript(
    ({ market, mcp }) => {
      const w = window as unknown as Record<string, unknown>;
      if (market !== undefined) w.__kotoneMarketSeed = market;
      if (mcp !== undefined) w.__kotoneMcpSeed = mcp;
    },
    { market: marketSeed, mcp: mcpSeed },
  );
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugins-page")).toBeVisible();
}

test("former built-ins only prompt previous users and install from the market without losing settings", async ({ page }) => {
  await openPlugins(page, [{ id: "cs2", name: "CS2", version: "0.2.0", npm: "@kotone-plugins/cs2" }]);
  await expect(page.getByTestId("plugins-card-lol")).toBeVisible();
  for (const id of ["cs2", "genshin"]) {
    await expect(page.getByTestId(`plugins-card-${id}`)).toHaveCount(0);
    await expect(page.getByTestId(`plugins-migration-${id}`)).toHaveCount(0);
  }
  await page.evaluate(async () => {
    const { updateSettings } = await import("/src/lib/ipc.ts");
    const { settingsStore } = await import("/src/lib/stores/ui.ts");
    settingsStore.set(await updateSettings({ plugins: {
      cs2: { enabled: true, settings: { write_cfg: false } }, genshin: { enabled: false },
    } }));
  });
  await expect(page.getByTestId("plugins-migration-cs2")).toContainText("原有设置已保留");
  await expect(page.getByTestId("plugins-migration-genshin")).toHaveCount(0);
  await page.getByTestId("plugins-migration-install-cs2").click();
  await expect(page.getByTestId("plugins-grid-third-party").getByTestId("plugins-card-cs2")).toBeVisible();
  await expect(page.getByTestId("plugins-migration-cs2")).toHaveCount(0);
  expect(await page.evaluate(async () => (await (await import("/src/lib/ipc.ts")).getSettings()).plugins?.cs2))
    .toMatchObject({ enabled: true, settings: { write_cfg: false } });
});

test("unlisted replacements offer local installation and refresh, and installed plugins need no migration", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("PARAGLIDE_LOCALE", "en"));
  await openPlugins(page, [], [{ id: "cs2", entry: { command: "cs2.exe" }, trusted: true, status: "connected" }]);
  await page.evaluate(async () => {
    const { updateSettings } = await import("/src/lib/ipc.ts");
    const { settingsStore } = await import("/src/lib/stores/ui.ts");
    settingsStore.set(await updateSettings({ plugins: { cs2: { enabled: true }, genshin: { enabled: true } } }));
  });
  await expect(page.getByTestId("plugins-card-cs2")).toBeVisible();
  await expect(page.getByTestId("plugins-migration-cs2")).toHaveCount(0);
  const notice = page.getByTestId("plugins-migration-genshin");
  await expect(notice).toContainText("Genshin Impact");
  await expect(notice).toContainText("isn’t listed");
  await expect(page.getByTestId("plugins-migration-install-genshin")).toHaveCount(0);
  await notice.getByRole("button", { name: "Refresh" }).click();
  await expect(notice).toContainText(".zip.sha256");
  await notice.getByRole("button", { name: "From local" }).click();
  const dialog = page.getByTestId("plugin-install-dialog");
  await expect(dialog.getByTestId("plugin-install-tab-local")).toHaveAttribute("aria-selected", "true");
  await dialog.getByTestId("plugin-install-local-path").fill("C:\\plugins\\genshin.zip");
  await dialog.getByTestId("plugin-install-submit").click();
  await expect(page.getByTestId("plugins-card-genshin")).toBeVisible();
  await expect(notice).toHaveCount(0);
});

test("switches to plugin market, searches, switches registry mirror, views details and installs", async ({ page }) => {
  await openPlugins(page);

  await page.getByTestId("plugins-tab-market").click();
  const market = page.getByTestId("plugin-market-view");
  await expect(market).toBeVisible();

  await expect(market.getByTestId("plugin-market-card-apex-stats")).toBeVisible();
  await expect(market.getByTestId("plugin-market-card-steam-deals")).toBeVisible();
  await expect(market.getByTestId("plugin-market-card-obs-scene")).toBeVisible();

  // 搜索过滤
  await market.getByTestId("plugin-market-search").fill("obs");
  await expect(market.getByTestId("plugin-market-card-obs-scene")).toBeVisible();
  await expect(market.getByTestId("plugin-market-card-apex-stats")).toHaveCount(0);

  await market.getByTestId("plugin-market-search").fill("");
  await expect(market.getByTestId("plugin-market-card-apex-stats")).toBeVisible();

  // 切换下载源（npmmirror <-> npmjs）并刷新
  const registry = market.getByTestId("plugin-market-registry");
  await expect(registry).toHaveValue("https://registry.npmmirror.com");
  await registry.selectOption("https://registry.npmjs.org");
  await market.getByTestId("plugin-market-refresh").click();

  // 打开详情弹窗并安装
  await market.getByTestId("plugin-market-card-apex-stats-detail").click();
  const detail = page.getByTestId("plugin-market-detail-dialog");
  await expect(detail).toBeVisible();
  await expect(detail.getByTestId("plugin-market-detail-name")).toHaveText("Apex 战绩助手");
  await expect(detail).toContainText("@kotone-plugins/apex-stats");
  await detail.getByTestId("plugin-market-detail-install").click();
  await expect(detail).toHaveCount(0);

  // 市场卡片变为已安装，已安装页出现第三方插件卡片
  await expect(market.getByTestId("plugin-market-card-apex-stats-installed")).toBeVisible();
  await page.getByTestId("plugins-tab-installed").click();
  await expect(page.getByTestId("plugins-grid-third-party").getByTestId("plugins-card-apex-stats")).toBeVisible();
});

test("unified install dialog installs from npm, Git repo, and local package with progress", async ({ page }) => {
  await openPlugins(page);

  // 1) 从 npm 安装
  await page.getByTestId("plugins-install-button").click();
  const dialog = page.getByTestId("plugin-install-dialog");
  await expect(dialog).toBeVisible();
  await dialog.getByTestId("plugin-install-tab-npm").click();
  await dialog.getByTestId("plugin-install-npm-package").fill("@kotone-plugins/demo-npm");
  await dialog.getByTestId("plugin-install-npm-registry").selectOption("https://registry.npmjs.org");
  await dialog.getByTestId("plugin-install-submit").click();
  await expect(dialog.getByTestId("plugin-install-progress")).toBeVisible();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("plugins-grid-third-party").getByTestId("plugins-card-demo-npm")).toBeVisible();

  // 2) 从 Git 仓库安装
  await page.getByTestId("plugins-install-button").click();
  await dialog.getByTestId("plugin-install-tab-git").click();
  await dialog.getByTestId("plugin-install-git-repo").fill("https://github.com/acme/demo-git");
  await dialog.getByTestId("plugin-install-git-mirror").fill("https://gh-proxy.com/");
  await dialog.getByTestId("plugin-install-submit").click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("plugins-grid-third-party").getByTestId("plugins-card-demo-git")).toBeVisible();

  // 3) 从本地安装
  await page.getByTestId("plugins-install-button").click();
  await dialog.getByTestId("plugin-install-tab-local").click();
  await dialog.getByTestId("plugin-install-local-path").fill("C:\\plugins\\demo-local.zip");
  await dialog.getByTestId("plugin-install-local-sha256").fill("a".repeat(64));
  await dialog.getByTestId("plugin-install-command").fill("bin/demo-local.exe");
  await dialog.getByTestId("plugin-install-submit").click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("plugins-grid-third-party").getByTestId("plugins-card-demo-local")).toBeVisible();
});

test("shows update badge, upgrades from card menu and market, and uninstalls with confirmation", async ({ page }) => {
  await openPlugins(page, [
    {
      id: "steam-deals",
      name: "Steam 特惠雷达",
      description: "关注愿望单史低价格变动。",
      author: "Kotone Community",
      npm: "@kotone-plugins/steam-deals",
      version: "1.2.0",
      installed: true,
      installedVersion: "1.0.0",
      updateAvailable: true,
      source: "market",
      tags: ["steam"],
    },
  ]);

  // 市场标签和已安装卡片均提示可更新
  await expect(page.getByTestId("plugins-market-update-badge")).toHaveText("1");
  const card = page.getByTestId("plugins-card-steam-deals");
  await expect(card).toBeVisible();
  await expect(card.getByTestId("plugins-card-steam-deals-update-badge")).toContainText("1.2.0");

  // 从市场标签页看到可更新状态并更新
  await page.getByTestId("plugins-tab-market").click();
  await expect(page.getByTestId("plugin-market-card-steam-deals-updatable")).toContainText("1.0.0");
  await expect(page.getByTestId("plugin-market-card-steam-deals-updatable")).toContainText("1.2.0");

  // 切回已安装卡片，通过 “⋯” 菜单更新
  await page.getByTestId("plugins-tab-installed").click();
  await card.getByTestId("plugins-card-steam-deals-menu").click();
  await page.getByTestId("plugins-card-steam-deals-update").click();
  await expect(card.getByTestId("plugins-card-steam-deals-update-badge")).toHaveCount(0);
  await expect(page.getByTestId("plugins-market-update-badge")).toHaveCount(0);

  // 通过 “⋯” 菜单卸载（带确认弹窗）
  await card.getByTestId("plugins-card-steam-deals-menu").click();
  await page.getByTestId("plugins-card-steam-deals-uninstall").click();
  const confirmDialog = page.getByTestId("plugin-uninstall-dialog");
  await expect(confirmDialog).toBeVisible();
  await confirmDialog.getByTestId("plugin-uninstall-confirm").click();
  await expect(confirmDialog).toHaveCount(0);
  await expect(page.getByTestId("plugins-card-steam-deals")).toHaveCount(0);

  // 市场中恢复为“安装”按钮
  await page.getByTestId("plugins-tab-market").click();
  await expect(page.getByTestId("plugin-market-card-steam-deals-install")).toBeVisible();
});

test("uses market registry data:image icon across market card, installed card, and plugin info dialog", async ({ page }) => {
  const marketIcon =
    "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCA0OCA0OCI+PHJlY3Qgd2lkdGg9IjQ4IiBoZWlnaHQ9IjQ4IiByeD0iMTIiIGZpbGw9IiMyNTYzZWIiLz48L3N2Zz4=";

  await openPlugins(page, [
    {
      id: "brand-demo",
      name: "品牌图标示例",
      description: "验证市场图标会同步显示在已安装卡片与详情弹窗中。",
      author: "l1veIn",
      npm: "@kotone-plugins/brand-demo",
      version: "0.2.0",
      icon: marketIcon,
      tags: ["demo"],
    },
  ]);

  await page.getByTestId("plugins-tab-market").click();
  const marketLogo = page.getByTestId("plugin-market-card-brand-demo-logo");
  await expect(marketLogo).toHaveAttribute("data-logo", "file");
  await expect(marketLogo).toHaveAttribute("src", marketIcon);

  await page.getByTestId("plugin-market-card-brand-demo-install").click();
  await expect(page.getByTestId("plugin-market-card-brand-demo-installed")).toBeVisible();

  await page.getByTestId("plugins-tab-installed").click();
  const installedLogo = page.getByTestId("plugins-card-brand-demo-logo");
  await expect(installedLogo).toHaveAttribute("data-logo", "file");
  await expect(installedLogo).toHaveAttribute("src", marketIcon);

  await page.getByTestId("plugins-card-brand-demo-menu").click();
  await page.getByTestId("plugins-card-brand-demo-info").click();
  const dialog = page.getByTestId("plugin-info-dialog-brand-demo");
  await expect(dialog).toBeVisible();
  const infoLogo = dialog.getByTestId("plugin-info-logo");
  await expect(infoLogo).toHaveAttribute("data-logo", "file");
  await expect(infoLogo).toHaveAttribute("src", marketIcon);
});
