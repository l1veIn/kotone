import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { openSettingsTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

// 查找设置（ADR 073 第 3 期，“玩家能看到什么变化”第二条）：「设置」分页那一排右边的小按钮打开一个只读的查找框，查三类配置
// （Kotone 自己的、插件的设置、插件带的自动化的参数），每项给名字、说明、现在的值、默认值、改没改过；`secret` 只有 `***`；
// 不在这里改值，“去改”跳到它原来的位置（插件的设置 → 插件页，参数 → 「自动化」页，Kotone 自己的 → 设置说明里写的位置）。
// 浏览器预览的目录是 browserMock 的 `configCatalogSearch`（hello 插件的设置和它带的那条自动化的参数、说话队列、语音音量）；
// 后端的目录怎么拼、查、改、撤销在 Rust 测试里（kotone-core config::ops、桌面端 foundation::config_cmd::tests）。
// 另：回执上那句摘要换语言（英文界面里插件的名字和值照插件自己的 messages/en.json 换）。

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const helloFile = (...parts: string[]) =>
  JSON.parse(readFileSync(join(repo, "crates", "kotone-plugin", "examples", "hello", ...parts), "utf8"));

// i18n-ignore-start：hello 插件清单里的字（插件自己写的）
const HELLO = {
  id: "hello", name: "你好", entry: { command: "hello.exe" }, trusted: true, status: "connected",
  kotoneManifest: { source: "server" },
  tools: [{ name: "greet", readOnly: true, title: "打个招呼" }],
  i18n: { default: null, messages: { en: helloFile("messages", "en.json") } },
};
// i18n-ignore-end

async function open(page: Page, locale = "") {
  await page.addInitScript(({ servers, locale }) => {
    (window as unknown as Record<string, unknown>).__kotoneMcpSeed = servers;
    if (sessionStorage.getItem("kotone.test.seeded")) return;
    sessionStorage.setItem("kotone.test.seeded", "1");
    if (locale) localStorage.setItem("PARAGLIDE_LOCALE", locale);
  }, { servers: [HELLO], locale });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await openSettingsTab(page, "models");
}

async function search(page: Page, query: string) {
  const dialog = page.getByTestId("config-search-dialog");
  if (!(await dialog.isVisible())) await page.getByTestId("config-search-button").click();
  await expect(dialog).toBeVisible();
  await page.getByTestId("config-search-input").fill(query);
  return dialog;
}

const item = (page: Page, key: string) => page.locator(`[data-testid="config-search-item"][data-key="${key}"]`);

test("Find a setting lists Kotone's, plugin and automation entries read-only, and Change goes where each one lives", async ({ page }, testInfo) => {
  await open(page);
  // 入口：分页那一排右边一个小按钮
  await expect(page.getByTestId("config-search-button")).toHaveText("查找设置");
  const dialog = await search(page, "");
  // 空关键词列出全部（三类都有）
  await expect(dialog.getByTestId("config-search-item")).toHaveCount(9);
  const sources = await dialog.getByTestId("config-search-source").allTextContents();
  expect(new Set(sources)).toEqual(new Set(["Kotone", "插件 · 你好", "自动化 · 你好"]));
  // 只读：没有输入框以外能改值的东西
  await expect(dialog.locator("select, input[type=number]")).toHaveCount(0);

  // 按词查：说明、现在的值、默认值、改没改过
  await search(page, "合并");
  await expect(dialog.getByTestId("config-search-item")).toHaveCount(2);
  const merge = item(page, "kotone.output.speech.merge_window_ms");
  await expect(merge.getByTestId("config-search-label")).toHaveText("低紧急度提醒合并等待");
  await expect(merge.getByTestId("config-search-values")).toHaveText("现在：300 · 默认：300");
  await expect(merge).toHaveAttribute("data-modified", "false");
  const most = item(page, "kotone.output.speech.merge_max_items");
  await expect(most.getByTestId("config-search-changed")).toHaveText("改过");
  // 说话队列在设置页上没有位置：不给“去改”
  await expect(merge.getByTestId("config-search-nowhere")).toBeVisible();
  await expect(merge.getByTestId("config-search-open")).toHaveCount(0);

  // 只看改过的
  await search(page, "");
  await page.getByTestId("config-search-modified").check();
  await expect.poll(async () => (await dialog.getByTestId("config-search-item").evaluateAll(
    (rows) => rows.map((r) => r.getAttribute("data-key")),
  )).sort()).toEqual([
    "kotone.assistant.call_mode", "kotone.output.speech.merge_max_items", "plugin.hello.token", "plugin.hello.tone",
  ]);
  // secret：只有 ***
  await expect(item(page, "plugin.hello.token").getByTestId("config-search-values")).toHaveText("现在：*** · 默认：（空）");
  await screenshot(page, { path: testInfo.outputPath("config-search.png") });
  await page.getByTestId("config-search-modified").uncheck();

  // 选项写名字不写 id（one-shot → 说一句就走）；结构化的值（热键表）不摊开 JSON，只说去原来的位置看
  await search(page, "呼叫以后怎么听");
  await expect(item(page, "kotone.assistant.call_mode").getByTestId("config-search-values")).toHaveText("现在：说一句就走 · 默认：自动");
  await search(page, "热键表");
  const bindings = item(page, "kotone.hotkeys.bindings");
  await expect(bindings.getByTestId("config-search-values")).toHaveText("结构化的值：去原来的位置看");
  await expect(bindings).not.toContainText("kotone.call");

  // 插件的设置 → 那个插件的页面
  await search(page, "语气");
  await item(page, "plugin.hello.tone").getByTestId("config-search-open").click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "hello");

  // 自动化的参数 → 「自动化」页
  await openSettingsTab(page, "models");
  await search(page, "怎么告诉你");
  await item(page, "automation.hello.greet-aloud.how").getByTestId("config-search-open").click();
  await expect(page.getByTestId("automation-page")).toBeVisible();

  // Kotone 自己的、有位置的 → 设置说明里写的位置（语音音量在她的「交互」）
  await openSettingsTab(page, "models");
  await search(page, "音量");
  await item(page, "kotone.assistant.speech_volume").getByTestId("config-search-open").click();
  await expect(page.getByTestId("assistant-nav-reply")).toHaveAttribute("aria-current", "page");

  // 查不到
  await openSettingsTab(page, "models");
  await search(page, "没有这种设置");
  await expect(dialog.getByTestId("config-search-none")).toBeVisible();
});

test("in English, plugin entries and the receipt summary use the plugin's own English; Kotone's own labels stay as they are", async ({ page }) => {
  await open(page, "en");
  await expect(page.getByTestId("config-search-button")).toHaveText("Find a setting");
  const dialog = await search(page, "plugin.hello.tone");
  const tone = item(page, "plugin.hello.tone");
  await expect(tone.getByTestId("config-search-label")).toHaveText("Tone");
  await expect(tone.getByTestId("config-search-source")).toHaveText("Plugin · Hello");
  await expect(tone.getByTestId("config-search-values")).toHaveText("Now: Formal · Default: Casual");
  await expect(dialog).toBeVisible();

  const summary = await page.evaluate(async () => {
    const catalog = await import("/src/lib/configCatalog.ts");
    // i18n-ignore-start：后端的回执（目录里的名字是中文）
    return catalog.receiptSummary("把语气 「随意」 → 「正式」；把一次最多合并几条 3 → 5", [
      { key: "plugin.hello.tone", label: "语气", before: "随意", after: "正式" },
      { key: "kotone.output.speech.merge_max_items", label: "一次最多合并几条", before: 3, after: 5 },
    ]);
    // i18n-ignore-end
  });
  // Kotone 自己的名字目录里只有中文，英文界面里照写
  expect(summary).toBe("Tone: Casual → Formal; 一次最多合并几条: 3 → 5"); // i18n-ignore

  // 收尾小修 11c：插件带的自动化那一条的开关写“Turned off / on”，名字照插件自己的文字（hello 没翻译这条的名字，照写）
  const switched = await page.evaluate(async () => {
    const catalog = await import("/src/lib/configCatalog.ts");
    // i18n-ignore-start：后端的回执
    return [false, true].map((after) => catalog.receiptSummary(after ? "打开了「打完招呼告诉你一声」" : "关掉了「打完招呼告诉你一声」", [
      { key: "automation.hello.greet-aloud.enabled", label: "打完招呼告诉你一声", before: !after, after, switch: true },
    ]));
    // i18n-ignore-end
  });
  expect(switched).toEqual(["Turned off “打完招呼告诉你一声”", "Turned on “打完招呼告诉你一声”"]); // i18n-ignore
  // 中文界面用后端那句
  expect(await page.evaluate(async () => {
    const catalog = await import("/src/lib/configCatalog.ts");
    // i18n-ignore-start：后端的回执
    return catalog.receiptSummary("关掉了「出装提醒」", [{ key: "automation.lol.enemy-item.enabled", label: "出装提醒", before: true, after: false, switch: true }], "zh-CN");
  })).toBe("关掉了「出装提醒」");
  // i18n-ignore-end
});
