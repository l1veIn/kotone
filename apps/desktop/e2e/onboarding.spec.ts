import { expect, test, type Page } from "@playwright/test";
import { openSettingsTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

// 引导（ADR 028）：新用户 欢迎 → 填 DeepSeek Key → 已连接、设呼叫键 → 聊天；0.1.x 升级用户先看升级欢迎页。
// （“只想用语音输入？”进语音输入的四步引导随语音输入删掉了，ADR 056。）主路径的验收在 copilot-flow.spec.ts，这里补各种出错和边界情况。

const mockSettings = (page: Page) => page.evaluate(async () => (await import("/src/lib/ipc/browserMock.ts")).getSettings());
const mockConnections = (page: Page) => page.evaluate(async () => (await import("/src/lib/ipc/browserMock.ts")).listConnections());

// “只想用语音输入？”那条路（引导录热键、说第一句）随语音输入删掉了（ADR 056）；剩下“引导可以重走”这一条
test("onboarding can be reopened from 设置 → 系统", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await openSettingsTab(page, "system");
  await page.getByTestId("reopen-onboarding").click();
  await expect(page.getByTestId("onboarding-welcome")).toBeVisible();
  // 欢迎页上没有“只想用语音输入？”了
  await expect(page.getByTestId("onboarding-voice-only")).toHaveCount(0);
});

test("with one DeepSeek key and no local model, everything runs on DeepSeek and “你能做什么？” waits in the composer", async ({ page }, testInfo) => {
  // 刚装好：一个本地模型都没有，语音识别也用 DeepSeek
  await page.goto("/#/settings?onboarding=always&mockModels=none");
  await screenshot(page, { path: testInfo.outputPath("welcome.png") });
  await page.getByTestId("onboarding-add-key").click();
  await expect(page.getByTestId("onboarding-key-step")).toBeVisible();
  await expect(page.getByTestId("onboarding-key-submit")).toBeDisabled();
  await page.getByTestId("onboarding-key-input").fill("sk-test-123");
  await expect(page.getByTestId("onboarding-key-input")).toHaveAttribute("type", "password");
  await page.getByTestId("onboarding-key-submit").click();
  await expect(page.getByTestId("onboarding-connected")).toBeVisible();
  const settings = await mockSettings(page);
  expect(settings.assistant.connectionId).toMatch(/^deepseek-/);
  expect(settings.sttEngine).toBe("deepseek-asr");
  expect(settings.ocr.activeModelId).toBe("deepseek-ocr");
  expect(settings.ui.firstRunCompleted).toBe(true);
  // Key 只存进凭据库，不在设置里
  expect(JSON.stringify(settings)).not.toContain("sk-test-123");
  await page.getByTestId("onboarding-enter-chat").click();
  await expect(page.getByTestId("onboarding")).toBeHidden();
  // 只预填，不替玩家发出（D2）；玩家自己点发送（浏览器预览不接 AI）
  const composer = page.getByTestId("assistant-request");
  await expect(composer).toHaveValue("你能做什么？");
  await expect(page.getByTestId("agent-send-error")).toHaveCount(0);
  await page.getByTestId("agent-send").click();
  await expect(page.getByTestId("agent-send-error")).toContainText("仅预览");
});

test("a key that does not work is explained, leaves nothing behind, and “稍后配置” lands on the chat key card", async ({ page }) => {
  await page.goto("/#/settings?onboarding=always&mockCompanionCheck=fail");
  await page.getByTestId("onboarding-add-key").click();
  await page.getByTestId("onboarding-key-input").fill("sk-wrong");
  await page.getByTestId("onboarding-key-submit").click();
  await expect(page.getByTestId("onboarding-key-error")).toContainText("模型列表里没有");
  await expect(page.getByTestId("onboarding-key-step")).toBeVisible();
  // 测试没过：刚建的连接删掉，什么都没换
  expect(await mockConnections(page)).toEqual([]);
  const settings = await mockSettings(page);
  expect(settings.assistant.connectionId).toBe("");
  expect(settings.ocr.activeModelId).toBe("");
  // 返回欢迎页，或稍后配置：进聊天页，页上就是 Key 卡片，引导记为完成（D14）
  await page.getByTestId("onboarding-key-back").click();
  await expect(page.getByTestId("onboarding-welcome")).toBeVisible();
  await page.getByTestId("onboarding-later").click();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  await page.getByTestId("sidebar-new-chat").click();
  await expect(page.getByTestId("chat-unconfigured")).toBeVisible();
  await expect(page.getByTestId("chat-key-input")).toHaveAttribute("type", "password");
  expect((await mockSettings(page)).ui.firstRunCompleted).toBe(true);
});

test("auto and never modes respect the persisted state", async ({ page }) => {
  // 每次换 ?search 都是一次真正的重新打开（只改 #hash 不会重新加载页面，mock 状态也不会重置）。
  // 新用户已完成引导（mock 默认）：auto 不弹
  await page.goto("/?case=auto#/settings");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  await page.goto("/?case=never#/settings?onboarding=never");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  // 0.1.x 用户：还没选过时 auto 弹升级欢迎（即使 firstRunCompleted 为真）；never 不弹，落在聊天页（语音输入页随 ADR 056 删掉了）
  await page.goto("/?mockLegacyUpgrade=pending#/settings");
  await expect(page.getByTestId("onboarding-upgrade")).toBeVisible();
  await page.goto("/?mockLegacyUpgrade=pending&case=never#/settings?onboarding=never");
  await expect(page.getByTestId("assistant-page")).toBeVisible();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  // 选过“继续使用语音输入法”之后：不再弹，落在聊天页
  await page.goto("/?mockLegacyUpgrade=dismissed#/settings");
  await expect(page.getByTestId("assistant-page")).toBeVisible();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
});

test("a local model that is not downloaded is shown with a recoverable download instead of a start button", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  // 下载和启动在「设置 → 模型 → 语音识别」（交接第十一节第 6 条；语音输入页上那张只读的卡片随 ADR 056 删掉了）
  await openSettingsTab(page, "models");
  await expect(page.getByTestId("model-category-asr")).toHaveAttribute("aria-selected", "true");
  const runtime = page.getByTestId("models-asr-runtime");
  await expect(runtime).toContainText("还没下载");
  await expect(page.getByTestId("asr-start")).toBeDisabled();
  // X-ASR 行带下载按钮；下好以后就能启动
  await expect(page.getByText("X-ASR 流式中英标点（int8，480ms 低延迟）", { exact: true })).toBeVisible();
  const xAsr = "x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05";
  await page.getByTestId(`model-download-${xAsr}`).click();
  await expect(page.getByTestId(`model-row-${xAsr}`)).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("asr-start")).toBeEnabled();
  await page.getByTestId("asr-start").click();
  await expect(runtime).toHaveAttribute("data-asr-state", "local-running");
});

test("a failed model download keeps an inline error and retry action", async ({ page }) => {
  await page.goto("/#/settings?mockDownload=fail");
  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-models").click();
  await page.getByRole("button", { name: "下载", exact: true }).first().click();

  const guide = page.getByTestId("manual-download-dialog");
  await expect(guide).toBeVisible();
  await expect(guide.getByText(/网络连接失败/)).toBeVisible();
  await guide.getByRole("button", { name: "关闭", exact: true }).click();
  await expect(page.getByTestId("manual-download-dialog")).toHaveCount(0);
  await expect(page.getByText(/下载失败：网络连接失败/)).toBeVisible();
  await expect(page.getByRole("button", { name: "重试", exact: true }).first()).toBeVisible();
  await expect(page.getByRole("button", { name: "手动下载", exact: true }).first()).toBeVisible();
});

test("a legacy upgrade that keeps voice input stays quiet; the welcome says the reminder assistant is gone", async ({ page }) => {
  await page.goto("/#/settings?mockLegacyUpgrade=pending");
  const upgrade = page.getByTestId("onboarding-upgrade");
  await expect(upgrade.getByRole("heading")).toHaveText("Kotone 0.2：多了一位游戏陪玩");
  // 提醒助手退掉了（ADR 052）：欢迎页说清楚，摘要里不再写“提醒助手照旧”
  await expect(upgrade).toContainText("「提醒助手」不再单独有了");
  await expect(upgrade).toContainText("在「自动化」里看得到");
  await expect(page.getByTestId("onboarding-upgrade-summary")).not.toContainText("提醒助手");
  await expect(page.getByTestId("onboarding-welcome")).toHaveCount(0);
  await page.getByTestId("onboarding-keep-voice").click();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  await expect(page.getByTestId("assistant-page")).toBeVisible();
  // 侧栏完整（D4），但角色没启用：对话列表是空的说明，点聊天是 Key 卡片
  await expect(page.getByTestId("sidebar-conversations-empty")).toBeVisible();
  await expect(page.getByTestId("settings-nav-game")).toHaveText("游戏适配");
  await expect(page.getByTestId("settings-nav-legacy-reminders")).toHaveCount(0);
  // 还没启用她：「设置」里不指向唤醒、交互这些，角色页也没有这四个分页（以前是「设置」里没有陪玩组）
  await page.getByTestId("settings-nav-advanced").click();
  await expect(page.getByTestId("advanced-companion-moved")).toHaveCount(0);
  await expect(page.getByTestId("advanced-nav-models")).toHaveAttribute("aria-current", "page");
  await page.getByTestId("settings-nav-assistant").click();
  await expect(page.getByTestId("assistant-nav-identity")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("assistant-nav-call")).toHaveCount(0);
  await page.getByTestId("settings-nav-advanced").click();
  const settings = await mockSettings(page);
  expect(settings.ui.legacyUpgrade).toBe("dismissed");
  expect(settings.assistant.hotkey).toBe("");
});

test("an upgraded user picks a call key; her connection and call key are the same fields as a new user's", async ({ page }) => {
  await page.goto("/#/settings?mockLegacyUpgrade=pending&mockLegacyReminder=configured&mockModels=none");
  const original = await mockSettings(page);
  // 旧提醒助手的键和连接读取时就清掉了（ADR 052），连接还在「API 连接」里
  expect(original.assistant.hotkey).toBe("");
  expect(original.assistant.connectionId).toBe("");
  expect(original.connections.map((c) => c.id)).toContain("original-reminder");
  await page.getByTestId("onboarding-meet-companion").click();
  await page.getByTestId("onboarding-key-input").fill("sk-test-123");
  await page.getByTestId("onboarding-key-submit").click();
  await expect(page.getByTestId("onboarding-connected")).toBeVisible();
  // 升级用户的呼叫键默认空、推荐 ~；不能和别的热键相同（停下热键）
  await expect(page.getByTestId("onboarding-call-key-value")).toHaveText("未设置");
  await expect(page.getByTestId("onboarding-connected")).toContainText("你原来的语音输入热键不受影响");
  await page.getByTestId("onboarding-call-key-record").click();
  await page.keyboard.press("Control+Shift+F12");
  await expect(page.getByTestId("onboarding-call-key-conflict")).toContainText("停下");
  await expect(page.getByTestId("onboarding-enter-chat")).toBeDisabled();
  await page.getByTestId("onboarding-call-key-record").click();
  await page.keyboard.press("Control+Alt+F10");
  await expect(page.getByTestId("onboarding-call-key-value")).toHaveText("Ctrl + Alt + F10");
  await page.getByTestId("onboarding-enter-chat").click();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);

  const next = await mockSettings(page);
  expect(next.ui.legacyUpgrade).toBe("notNeeded");
  expect(next.assistant.hotkey).toBe("Ctrl+Alt+F10");
  expect(next.assistant.connectionId).toMatch(/^deepseek-/);
  expect(next.assistant).not.toHaveProperty("companionBindings");
  // 第一次设的呼叫键写进「设置 → 热键」那张表（ADR 040 D3 的例外）
  expect(next.hotkeys?.bindings).toContainEqual({ key: "Ctrl+Alt+F10", command: "kotone.call" });
  expect(next.connections).toContainEqual(original.connections[0]);
  expect(next.sttEngine).toBe(original.sttEngine);
  expect(next.activeModelId).toBe(original.activeModelId);
  expect(next.activeProfileId).toBe(original.activeProfileId);
  // 没有「提醒助手」页了
  await expect(page.getByTestId("settings-nav-legacy-reminders")).toHaveCount(0);
});

test("a legacy key that fails the test leaves no connection behind and the user can still keep voice input", async ({ page }) => {
  await page.goto("/#/settings?mockLegacyUpgrade=pending&mockLegacyReminder=configured&mockCompanionCheck=fail");
  await expect(page.getByTestId("onboarding-upgrade")).toBeVisible();
  const original = await mockConnections(page);
  await page.getByTestId("onboarding-meet-companion").click();
  await page.getByTestId("onboarding-key-input").fill("sk-invalid");
  await page.getByTestId("onboarding-key-submit").click();
  await expect(page.getByTestId("onboarding-key-error")).toBeVisible();
  expect(await mockConnections(page)).toEqual(original);
  expect((await mockSettings(page)).ui.legacyUpgrade).toBe("pending");
  expect((await mockSettings(page)).assistant.connectionId).toBe("");
  // 返回升级欢迎页，或在 Key 页直接“继续使用语音输入法”
  await page.getByTestId("onboarding-key-back").click();
  await expect(page.getByTestId("onboarding-upgrade")).toBeVisible();
  await page.getByTestId("onboarding-meet-companion").click();
  await expect(page.getByTestId("onboarding-key-input")).toHaveValue("");
  await page.getByTestId("onboarding-key-later").click();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  await expect(page.getByTestId("assistant-page")).toBeVisible();
  expect((await mockSettings(page)).ui.legacyUpgrade).toBe("dismissed");
  expect(await mockConnections(page)).toEqual(original);
});
