import { expect, test, type Page } from "@playwright/test";
import { openCompanionTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

// ADR 067“用量按来源记”：「用量」页本月按来源分组——伙伴（对话、后台的事）、每个插件（它自己和它带的自动化）、你写的自动化、
// 她写的自动化、每个外部 Agent、你自己（试听）、Kotone 自己；没记来源的旧记录单独一组“以前的（没记来源）”，不猜是谁花的。

const totals = (cny: number, requests = 1) => ({
  requests, inputTokens: 0, cacheHitTokens: 0, outputTokens: 0, characters: 0, audioMs: 0, images: 0, hitRate: null, cost: { CNY: cny }, unpriced: 0,
});

const bySource = [
  { group: { kind: "companion" }, totals: totals(0.5, 3), items: [
    { source: { kind: "companion", background: false }, totals: totals(0.3) },
    { source: { kind: "companion", background: true }, totals: totals(0.2, 2) },
  ] },
  { group: { kind: "plugin", id: "lol" }, totals: totals(0.25, 2), items: [
    { source: { kind: "plugin", id: "lol" }, totals: totals(0.05) },
    { source: { kind: "automation", id: "lol.enemy-item", author: { kind: "plugin", id: "lol" } }, totals: totals(0.2) },
  ] },
  { group: { kind: "playerAutomations" }, totals: totals(0.04, 2), items: [
    { source: { kind: "automation", id: "a-ward", author: { kind: "player" } }, totals: totals(0.03) },
    { source: { kind: "automation", id: "hotkey", author: { kind: "player" } }, totals: totals(0.01) },
    // 临时程序（没存成自动化的，账本里记的是执行 id）后端已经按作者合成一项
    { source: { kind: "automation", id: "adhoc", author: { kind: "player" } }, totals: totals(0.005) },
  ] },
  { group: { kind: "companionAutomations" }, totals: totals(0.02), items: [
    { source: { kind: "automation", id: "b-water", author: { kind: "companion" } }, totals: totals(0.02) },
  ] },
  { group: { kind: "externalAgent", name: "Claude" }, totals: totals(0.06), items: [
    { source: { kind: "externalAgent", name: "Claude" }, totals: totals(0.06) },
  ] },
  { group: { kind: "externalAgent", name: "未知外部 Agent" }, totals: totals(0.003), items: [
    { source: { kind: "externalAgent", name: "未知外部 Agent" }, totals: totals(0.003) },
  ] },
  { group: { kind: "player" }, totals: totals(0.001), items: [{ source: { kind: "player" }, totals: totals(0.001) }] },
  { group: { kind: "kotone" }, totals: totals(0.002), items: [{ source: { kind: "kotone" }, totals: totals(0.002) }] },
  { group: { kind: "legacy" }, totals: totals(1.5, 40), items: [{ source: null, totals: totals(1.5, 40) }] },
];

async function openUsage(page: Page) {
  await page.route("**/__usage-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__usage-test#/settings?onboarding=never");
  await page.evaluate(async (bySource) => {
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    mockWindows("settings");
    mockIPC(async (command, args) => {
      if (command === "get_startup_options") return { onboarding: "never" };
      if (command === "update_settings") return browser.updateSettings(args.patch);
      if (command === "plugins_list") return (await import("/src/lib/ipc/pluginsMock.ts")).listPlugins();
      if (command === "automation_saved_list") {
        return { automations: [
          { id: "a-ward", name: "Ward reminder", description: "", params: [], action: { kind: "program", code: "" }, createdBy: "user" },
          { id: "b-water", name: "Drink water", description: "", params: [], action: { kind: "program", code: "" }, createdBy: "companion" },
          { id: "lol.enemy-item", name: "Enemy items", description: "", params: [], action: { kind: "program", code: "" }, createdBy: "user" },
        ], max: 100, templates: [] };
      }
      if (command === "usage_summary") {
        const all = bySource.reduce((sum, g) => sum + g.totals.cost.CNY, 0);
        const month = { requests: 51, inputTokens: 0, cacheHitTokens: 0, outputTokens: 0, characters: 0, audioMs: 0, images: 0, hitRate: null, cost: { CNY: all }, unpriced: 0 };
        return { today: month, month, byKind: [], byModel: [], bySource, days: [], priceSource: "test", note: "", ledger: null };
      }
      if (command.startsWith("plugin:")) return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      return typeof browser[method] === "function" ? browser[method]() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  }, bySource);
  await openCompanionTab(page, "usage");
  return page.getByTestId("usage-settings");
}

test("the usage page groups this month's spending by who spent it, with old records in their own group", async ({ page }, testInfo) => {
  const usage = await openUsage(page);
  const list = usage.getByTestId("usage-by-source");
  await expect(usage).toContainText("本月按来源");
  const groups = list.locator(":scope > li");
  await expect(groups).toHaveCount(9);
  // 伙伴：她的名字，下面分“对话”“后台的事”
  const companion = usage.getByTestId("usage-source-companion");
  await expect(companion).toContainText("对话");
  await expect(companion).toContainText("后台的事");
  await expect(companion).toContainText("¥0.5");
  // 插件：插件名，它自己和它带的自动化（自动化显示名字，不显示 id）
  const plugin = usage.getByTestId("usage-source-plugin");
  await expect(plugin).toContainText("插件 · 英雄联盟");
  await expect(plugin).toContainText("它自己");
  await expect(plugin).toContainText("自动化 · Enemy items");
  // 你写的自动化：按名字；热键直接调的工具写“热键”
  const mine = usage.getByTestId("usage-source-playerAutomations");
  await expect(mine).toContainText("你写的自动化");
  await expect(mine).toContainText("Ward reminder");
  await expect(mine).toContainText("热键");
  await expect(mine).toContainText("临时程序");
  await expect(mine).not.toContainText("adhoc");
  await expect(usage.getByTestId("usage-source-companionAutomations")).toContainText("写的自动化");
  const agents = usage.getByTestId("usage-source-externalAgent");
  await expect(agents.first()).toContainText("外部 Agent · Claude");
  // 没报名字的外部 Agent：只写“外部 Agent”，不写成“外部 Agent · 未知外部 Agent”
  await expect(agents.nth(1)).toContainText("外部 Agent");
  await expect(agents.nth(1)).not.toContainText("未知");
  await expect(usage.getByTestId("usage-source-player")).toContainText("你自己（试听）");
  await expect(usage.getByTestId("usage-source-kotone")).toContainText("Kotone 自己");
  // 旧记录：明确的一组，排在最后，说明不知道是谁花的
  const legacy = usage.getByTestId("usage-source-legacy");
  await expect(legacy).toContainText("以前的（没记来源）");
  await expect(legacy).toContainText("不知道是谁花的");
  await expect(legacy).toContainText("¥1.5");
  await expect(groups.last()).toHaveAttribute("data-testid", "usage-source-legacy");
  await screenshot(usage, { path: testInfo.outputPath("usage-by-source.png"), animations: "disabled" });
});
