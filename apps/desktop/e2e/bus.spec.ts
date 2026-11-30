import { expect, test, type Page } from "@playwright/test";

// ADR 057 第 3 期：表示“发生了一件事”的都走一个 Tauri 事件 `kotone://bus`（载荷是总线上的事件），界面按 `type` 自己挑：
// 「游戏列表」看游戏的事刷新（以前是 `kotone://game`）、“听”的状态看 `hearing.status`（以前是 `kotone://hearing`）、
// 「自动化」看 `automation.saved` / `automation.deleted`（以前另发 `kotone://automations-updated`）。界面行为和以前一样。

declare global {
  interface Window {
    busTest: {
      calls: string[];
      bus(type: string, source: Record<string, unknown>, data?: unknown, game?: string): Promise<void>;
      legacy(name: string): Promise<void>;
    };
  }
}

async function openNative(page: Page) {
  await page.route("**/__bus-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__bus-test#/settings?onboarding=never");
  await page.evaluate(async () => {
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    let seq = 0;
    const bridge = {
      calls: [] as string[],
      async bus(type: string, source: Record<string, unknown>, data: unknown = {}, game?: string) {
        seq += 1;
        await emit("kotone://bus", { id: `evt_test_${seq}`, seq, type, version: 1, source, timeMs: Date.now(), game, data });
      },
      async legacy(name: string) { await emit(name, null); },
    };
    Object.assign(window, { busTest: bridge });
    mockWindows("settings");
    mockIPC(async (command, args) => {
      bridge.calls.push(command);
      if (command === "get_startup_options") return { onboarding: "never" };
      if (command === "game_state") return { playing: [], events: [] };
      if (command === "automation_saved_list") return { automations: [], max: 100, templates: [] };
      if (command === "automation_runs") return { running: 0, pending: 0, maxRunning: 3, runs: [] };
      if (command === "update_settings") return browser.updateSettings(args.patch);
      if (command === "plugins_list") return (await import("/src/lib/ipc/pluginsMock.ts")).listPlugins();
      if (command.startsWith("plugin:")) return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      return typeof browser[method] === "function" ? browser[method]() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  });
}

const count = (page: Page, command: string) =>
  page.evaluate((c) => window.busTest.calls.filter((x) => x === c).length, command);

test("the game list refreshes on game events from the bus, not on Kotone's own", async ({ page }) => {
  await openNative(page);
  await page.getByTestId("settings-nav-game").click();
  await expect.poll(() => count(page, "game_state")).toBeGreaterThan(0);
  const before = await count(page, "game_state");
  await page.evaluate(() => window.busTest.bus("game.started", { kind: "plugin", id: "game-library" }, {}, "lol"));
  await expect.poll(() => count(page, "game_state")).toBe(before + 1);
  // 第三方插件、游戏插件报的也算游戏的事
  await page.evaluate(() => window.busTest.bus("zzz-od.run_finished", { kind: "plugin", id: "zzz-od" }, { to: "success" }, "zzz"));
  await expect.poll(() => count(page, "game_state")).toBe(before + 2);
  // Kotone 自己报的（下载进度、听的状态……）不让游戏列表刷新
  await page.evaluate(() => window.busTest.bus("model.download.progress", { kind: "kotone" }, { id: "m" }));
  await page.waitForTimeout(300);
  expect(await count(page, "game_state")).toBe(before + 2);
  // 旧名字不再有人听
  await page.evaluate(() => window.busTest.legacy("kotone://game"));
  await page.waitForTimeout(300);
  expect(await count(page, "game_state")).toBe(before + 2);
});

test("the automation page reloads when the bus says an automation was saved or deleted", async ({ page }) => {
  await openNative(page);
  await page.getByTestId("settings-nav-automation").click();
  await expect.poll(() => count(page, "automation_saved_list")).toBeGreaterThan(0);
  const before = await count(page, "automation_saved_list");
  await page.evaluate(() => window.busTest.bus("automation.saved", { kind: "kotone" }, { id: "a-1", name: "拿龙提醒" }));
  await expect.poll(() => count(page, "automation_saved_list")).toBeGreaterThan(before);
  const saved = await count(page, "automation_saved_list");
  await page.evaluate(() => window.busTest.bus("automation.deleted", { kind: "kotone" }, { id: "a-1" }));
  await expect.poll(() => count(page, "automation_saved_list")).toBeGreaterThan(saved);
  // 执行记录变了、确认变了这些只让页面刷新的照旧经 `kotone://automations-updated`
  const deleted = await count(page, "automation_saved_list");
  await page.evaluate(() => window.busTest.legacy("kotone://automations-updated"));
  await expect.poll(() => count(page, "automation_saved_list")).toBeGreaterThan(deleted);
  // 别的事不刷新
  const settled = await count(page, "automation_saved_list");
  await page.evaluate(() => window.busTest.bus("automation.finished", { kind: "kotone" }, { id: "run-1" }));
  await page.waitForTimeout(300);
  expect(await count(page, "automation_saved_list")).toBe(settled);
});

test("hearing status arrives as hearing.status on the bus", async ({ page }) => {
  await openNative(page);
  await page.waitForFunction(() => window.busTest.calls.includes("hearing_status"));
  const status = { ready: true, phase: "loaded", restartNeeded: false, engineId: "e", engineName: "引擎", modelId: "m",
    stage: null, asrLocal: true, error: null, listenModelId: null, listenOnline: false, listenError: null };
  await page.evaluate((data) => window.busTest.bus("hearing.status", { kind: "kotone" }, data), status);
  const seen = await page.evaluate(async () => {
    const { runtimeStore } = await import("/src/lib/stores/runtime.ts");
    let value: unknown = null;
    runtimeStore.subscribe((v) => { value = v; })();
    return value;
  });
  expect(seen).toMatchObject({ ready: true, phase: "loaded", modelId: "m" });
});

test("wake model download progress arrives as wake.model.progress on the bus", async ({ page }) => {
  await openNative(page);
  const got = await page.evaluate(async () => {
    const { subscribeWakeModel } = await import("/src/lib/wake.ts");
    const seen: unknown[] = [];
    await subscribeWakeModel((progress) => seen.push(progress));
    await window.busTest.bus("wake.model.progress", { kind: "kotone" }, { downloadedBytes: 10, totalBytes: 100 });
    await window.busTest.bus("model.download.progress", { kind: "kotone" }, { id: "m" });
    await window.busTest.bus("wake.model.progress", { kind: "kotone" }, { downloadedBytes: 100, totalBytes: 100 });
    // 旧名字不再有人听
    await window.busTest.legacy("kotone://wake-model");
    await new Promise((resolve) => setTimeout(resolve, 100));
    return seen;
  });
  expect(got).toEqual([{ downloadedBytes: 10, totalBytes: 100 }, { downloadedBytes: 100, totalBytes: 100 }]);
});
