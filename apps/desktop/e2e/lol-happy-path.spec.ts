import { expect, test, type Page } from "@playwright/test";
import { openSettingsTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

// ADR 051 英雄联盟玩家的 happy path：不管从哪存的 DeepSeek Key，她都换成 DeepSeek，文字识别、语音合成、联网搜索跟着换；
// 聊天页不再显示静态的“准备好了吗”清单（v0.2 改为填完 Key 后自动触发 kotone-first-meet 主动把脉与配置引导）。
// 三种起点：新用户、0.1.x 用户（以前给提醒助手配的是千问）、0.1.x 就配过 DeepSeek。

const settingsOf = (page: Page) => page.evaluate(async () => (await import("/src/lib/ipc/browserMock.ts")).getSettings());

/** 装成 Windows：默认是管理员身份（ADR 044 的说明框已经看过）。 */
async function open(page: Page, query: string, elevation: { elevated?: boolean; runAsAdminOnStart?: boolean } = {}) {
  await page.addInitScript((seed) => {
    (window as unknown as { __kotoneElevationSeed: unknown }).__kotoneElevationSeed = {
      status: { supported: true, elevated: seed.elevated ?? true, adminPromptRevision: 1 },
      settings: { adminPromptRevision: 1, runAsAdminOnStart: seed.runAsAdminOnStart ?? true },
    };
  }, elevation);
  await page.goto(`/${query}`);
}

async function addDeepSeekInConnections(page: Page) {
  await openSettingsTab(page, "connections");
  await page.getByTestId("connection-preset-deepseek").click();
  const editor = page.getByTestId("connection-editor");
  await expect(editor.getByTestId("connection-deepseek-note")).toContainText("换成 DeepSeek");
  await expect(editor.getByTestId("connection-use-after-save")).toHaveCount(0);
  await editor.getByTestId("connection-api-key").fill("sk-test-123");
  await editor.getByTestId("connection-save").click();
  await expect(page.getByText(/换成了 DeepSeek/).first()).toBeVisible();
}

async function backToChat(page: Page) {
  await page.getByTestId("sidebar-new-chat").click();
  await expect(page.getByTestId("assistant-tasks")).toBeVisible();
}

test("a · new user: one key in onboarding → she and everything else on DeepSeek → enters chat with first-meet prompt", async ({ page }, testInfo) => {
  await open(page, "#/settings?onboarding=always&mockModels=none");
  await page.getByTestId("onboarding-add-key").click();
  await page.getByTestId("onboarding-key-input").fill("sk-test-123");
  await page.getByTestId("onboarding-key-submit").click();
  await expect(page.getByTestId("onboarding-call-key-value")).toHaveText("Ctrl + ~");
  await page.getByTestId("onboarding-enter-chat").click();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);

  const s = await settingsOf(page);
  expect(s.connections.find((c) => c.id === s.assistant.connectionId)?.provider).toBe("deepseek");
  expect(s.ocr.activeModelId).toBe("deepseek-ocr");
  expect(s.assistant.ttsModelId).toBe("deepseek-tts");
  expect(s.search.activeModelId).toBe("deepseek-search");
  await expect(page.getByTestId("composer-model")).toHaveAttribute("data-model", "deepseek-flash");
  await expect(page.getByTestId("chat-ready")).toHaveCount(0);
  await expect(page.getByTestId("assistant-request")).toHaveValue(/kotone-first-meet/);
  await screenshot(page, { path: testInfo.outputPath("a-chat.png") });
});

test("b1 · 0.1.x user whose reminders used Qwen: the old Qwen is not her model; the onboarding puts her on DeepSeek", async ({ page }) => {
  await open(page, "#/settings?onboarding=always&mockOldConfig=withoutHer&mockLegacyReminder=qwen&mockModels=none");
  const before = await settingsOf(page);
  expect(before.assistant.connectionId).toBe("");
  expect(before.assistant.hotkey).toBe("");
  expect(before.connections.map((c) => c.id)).toContain("original-qwen");
  await page.getByTestId("onboarding-add-key").click();
  await page.getByTestId("onboarding-key-input").fill("sk-test-123");
  await page.getByTestId("onboarding-key-submit").click();
  await expect(page.getByTestId("onboarding-connected")).toBeVisible();
  await page.getByTestId("onboarding-call-key-recommended").click();
  await page.getByTestId("onboarding-enter-chat").click();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);

  const s = await settingsOf(page);
  expect(s.ui).not.toHaveProperty("legacyUpgrade");
  expect(s.connections.find((c) => c.id === s.assistant.connectionId)?.provider).toBe("deepseek");
  expect(s.assistant.hotkey).toBe("Ctrl+Backquote");
  expect(s.assistant).not.toHaveProperty("companionBindings");
  expect(s.connections.map((c) => c.id)).toContain("original-qwen");
  expect(s.activeModelId).toBe("deepseek-asr");
  expect(s.ocr.activeModelId).toBe("deepseek-ocr");
  await backToChat(page);
  await expect(page.getByTestId("composer-model")).toHaveAttribute("data-model", "deepseek-flash");
  await expect(page.getByTestId("chat-ready")).toHaveCount(0);
});

test("b2 · 0.1.x user who is on the old Qwen: adding DeepSeek in 「API 连接」 switches her; picking Qwen again is respected", async ({ page }, testInfo) => {
  await open(page, "#/settings?onboarding=never&mockOldConfig=withHer&mockLegacyReminder=qwen");
  await expect(page.getByTestId("composer-model")).toHaveAttribute("data-model", "qwen-turbo");
  await screenshot(page, { path: testInfo.outputPath("b2-before.png") });
  const before = await settingsOf(page);

  expect(before.ui).not.toHaveProperty("legacyUpgrade");
  expect(before.assistant.connectionId).toBe("original-qwen");
  await addDeepSeekInConnections(page);
  const s = await settingsOf(page);
  expect(s.connections.find((c) => c.id === s.assistant.connectionId)?.provider).toBe("deepseek");
  expect(s.assistant.hotkey).toBe("Ctrl+Backquote");
  expect(s.ocr.activeModelId).toBe("deepseek-ocr");
  expect(s.assistant.ttsModelId).toBe("deepseek-tts");
  expect(s.search.activeModelId).toBe("deepseek-search");
  await expect(page.locator('[data-testid^="connection-card-deepseek-"]')).toContainText("琴音在用");

  await backToChat(page);
  await expect(page.getByTestId("composer-model")).toHaveAttribute("data-model", "deepseek-flash");

  // 玩家自己在“她用的模型”里换回千问：照他的，不换回去
  await page.getByTestId("composer-model").click();
  await page.getByTestId("composer-model-original-qwen-qwen-turbo").click();
  await expect(page.getByTestId("composer-model")).toHaveAttribute("data-model", "qwen-turbo");
  expect((await settingsOf(page)).assistant.connectionId).toBe("original-qwen");
});

test("b4 · 0.1.x user who never set her up adds DeepSeek in 「API 连接」: she is switched on", async ({ page }) => {
  await open(page, "#/settings?mockOldConfig=withoutHer&mockLegacyReminder=qwen");
  await expect(page.getByTestId("assistant-page")).toBeVisible();
  await addDeepSeekInConnections(page);
  const s = await settingsOf(page);
  expect(s.ui).not.toHaveProperty("legacyUpgrade");
  expect(s.connections.find((c) => c.id === s.assistant.connectionId)?.provider).toBe("deepseek");
  expect(s.assistant.hotkey).toBe("");
  await backToChat(page);
  await expect(page.getByTestId("composer-model")).toHaveAttribute("data-model", "deepseek-flash");
});

test("c2 · 0.1.x user who already had DeepSeek goes through the onboarding: ends on DeepSeek", async ({ page }) => {
  await open(page, "#/settings?onboarding=always&mockOldConfig=withoutHer&mockLegacyReminder=deepseek&mockModels=none");
  await page.getByTestId("onboarding-add-key").click();
  await page.getByTestId("onboarding-key-input").fill("sk-test-123");
  await page.getByTestId("onboarding-key-submit").click();
  await page.getByTestId("onboarding-call-key-recommended").click();
  await page.getByTestId("onboarding-enter-chat").click();
  const s = await settingsOf(page);
  expect(s.connections.find((c) => c.id === s.assistant.connectionId)?.provider).toBe("deepseek");
  expect(s.assistant.connectionId).not.toBe("original-deepseek");
  await backToChat(page);
  await expect(page.getByTestId("chat-ready")).toHaveCount(0);
});

test("a DeepSeek key that fails its test in 「API 连接」 is kept but she is not switched", async ({ page }) => {
  await open(page, "?mockCompanionCheck=fail#/settings?onboarding=never&mockOldConfig=withHer&mockLegacyReminder=qwen");
  await openSettingsTab(page, "connections");
  await page.getByTestId("connection-preset-deepseek").click();
  await page.getByTestId("connection-api-key").fill("sk-wrong");
  await page.getByTestId("connection-save").click();
  await expect(page.getByText(/Key 没通过测试，琴音没换/).first()).toBeVisible();
  const card = page.locator('[data-testid^="connection-card-deepseek-"]');
  await expect(card.getByTestId("connection-check-result")).toContainText("模型列表里没有");
  const s = await settingsOf(page);
  expect(s.assistant.connectionId).toBe("original-qwen");
  expect(s.ocr.activeModelId).toBe("");
});
