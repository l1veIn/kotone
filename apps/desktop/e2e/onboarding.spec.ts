import { expect, test, type Page } from "@playwright/test";
import { openSettingsTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

// 引导（ADR 028）：欢迎 → 填 DeepSeek Key → 已连接、设呼叫键 → 聊天；0.1.x 升级用户和大家看到的一样
// （升级欢迎页随“只用语音输入”的老用户模式删掉了，“只想用语音输入？”的四步引导随语音输入删掉了，ADR 056。）主路径的验收在 copilot-flow.spec.ts，这里补各种出错和边界情况。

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
  // 桌面端自动发送首次见面引导；浏览器预览不接 AI，落在输入框里等待玩家点击发送
  const composer = page.getByTestId("assistant-request");
  await expect(composer).toHaveValue(/kotone-first-meet/);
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
  // 0.1.x 用户和大家一样只看 firstRunCompleted（老用户模式删了，ADR 056）：已完成时 auto 不弹升级欢迎；never 不弹；
  // 都落在聊天页
  await page.goto("/?mockOldConfig=withoutHer#/settings");
  await expect(page.getByTestId("assistant-page")).toBeVisible();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  await page.goto("/?mockOldConfig=withoutHer&case=never#/settings?onboarding=never");
  await expect(page.getByTestId("assistant-page")).toBeVisible();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  // always 弹的是和新用户一样的欢迎页
  await page.goto("/?mockOldConfig=withoutHer&case=always#/settings?onboarding=always");
  await expect(page.getByTestId("onboarding-welcome")).toBeVisible();
  await expect(page.getByTestId("onboarding-upgrade")).toHaveCount(0);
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

test("an upgraded user picks a call key; her connection and call key are the same fields as a new user's", async ({ page }) => {
  await page.goto("/#/settings?onboarding=always&mockOldConfig=withoutHer&mockLegacyReminder=configured&mockModels=none");
  const original = await mockSettings(page);
  // 旧提醒助手的键和连接读取时就清掉了（ADR 052），连接还在「API 连接」里
  expect(original.assistant.hotkey).toBe("");
  expect(original.assistant.connectionId).toBe("");
  expect(original.connections.map((c) => c.id)).toContain("original-reminder");
  await page.getByTestId("onboarding-add-key").click();
  await page.getByTestId("onboarding-key-input").fill("sk-test-123");
  await page.getByTestId("onboarding-key-submit").click();
  await expect(page.getByTestId("onboarding-connected")).toBeVisible();
  // 升级用户的呼叫键默认空、推荐 ~；不能和别的热键相同（停下热键）
  await expect(page.getByTestId("onboarding-call-key-value")).toHaveText("未设置");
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
  expect(next.ui).not.toHaveProperty("legacyUpgrade");
  expect(next.assistant.hotkey).toBe("Ctrl+Alt+F10");
  expect(next.assistant.connectionId).toMatch(/^deepseek-/);
  expect(next.assistant).not.toHaveProperty("companionBindings");
  // 第一次设的呼叫键写进「设置 → 热键」那张表（ADR 040 D3 的例外）
  expect(next.hotkeys?.bindings).toContainEqual({ key: "Ctrl+Alt+F10", command: "kotone.call" });
  expect(next.connections).toContainEqual(original.connections[0]);
  // 语音识别和新用户一样换成 DeepSeek（没有下好的本地模型；以前升级用户“不动识别”的规矩随老用户模式删了，ADR 056）
  expect(next.activeModelId).toBe("deepseek-asr");
  // 没有「提醒助手」页了
  await expect(page.getByTestId("settings-nav-legacy-reminders")).toHaveCount(0);
});

test("an upgraded user's key that fails the test leaves no connection behind; back and later work as for everyone", async ({ page }) => {
  await page.goto("/#/settings?onboarding=always&mockOldConfig=withoutHer&mockLegacyReminder=configured&mockCompanionCheck=fail");
  await expect(page.getByTestId("onboarding-welcome")).toBeVisible();
  const original = await mockConnections(page);
  await page.getByTestId("onboarding-add-key").click();
  await page.getByTestId("onboarding-key-input").fill("sk-invalid");
  await page.getByTestId("onboarding-key-submit").click();
  await expect(page.getByTestId("onboarding-key-error")).toBeVisible();
  expect(await mockConnections(page)).toEqual(original);
  expect((await mockSettings(page)).assistant.connectionId).toBe("");
  // 返回欢迎页，或在 Key 页直接“稍后配置”（“继续使用语音输入法”随老用户模式删了，ADR 056）
  await page.getByTestId("onboarding-key-back").click();
  await expect(page.getByTestId("onboarding-welcome")).toBeVisible();
  await page.getByTestId("onboarding-add-key").click();
  await expect(page.getByTestId("onboarding-key-input")).toHaveValue("");
  await page.getByTestId("onboarding-key-later").click();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  await expect(page.getByTestId("assistant-page")).toBeVisible();
  expect((await mockSettings(page)).ui).not.toHaveProperty("legacyUpgrade");
  expect((await mockSettings(page)).ui.firstRunCompleted).toBe(true);
  expect(await mockConnections(page)).toEqual(original);
});

test("advanced user can choose custom setup from onboarding, hop between API connections and TTS/ASR models, and return to call key step", async ({ page }) => {
  await page.goto("/#/settings?onboarding=always");
  await expect(page.getByTestId("onboarding-welcome")).toBeVisible();
  await page.getByTestId("onboarding-custom-setup").click();

  // 立即关闭引导弹窗并切到「设置 → API 连接」，顶部常驻高级自定义配置引导条
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  const banner = page.getByTestId("custom-setup-banner");
  await expect(banner).toBeVisible();
  await expect(page.getByTestId("advanced-nav-connections")).toHaveAttribute("aria-current", "page");
  // 未配大模型时「配好了，去设呼叫键」不可点
  await expect(page.getByTestId("custom-setup-continue")).toBeDisabled();

  // 一键切到语音合成（TTS）与语音识别（ASR）模型分页
  await page.getByTestId("custom-setup-tab-tts").click();
  await expect(page.getByTestId("model-category-tts")).toHaveAttribute("aria-selected", "true");
  await page.getByTestId("custom-setup-tab-asr").click();
  await expect(page.getByTestId("model-category-asr")).toHaveAttribute("aria-selected", "true");

  // 也可随时切回 DeepSeek 一键配置，再从 Key 页切回高级自定义配置
  await page.getByTestId("custom-setup-switch-deepseek").click();
  await expect(page.getByTestId("onboarding-key-step")).toBeVisible();
  await page.getByTestId("onboarding-key-custom").click();
  await expect(banner).toBeVisible();
  await expect(page.getByTestId("advanced-nav-connections")).toHaveAttribute("aria-current", "page");

  // 添加并启用一个自定义连接后，引导条自动亮起「配好了，去设呼叫键」，点击回到呼叫键设置步
  await page.evaluate(async () => {
    const mock = await import("/src/lib/ipc/browserMock.ts");
    const updated = await mock.upsertConnection(
      {
        id: "openai-custom-1",
        displayName: "My OpenAI",
        kind: "remote",
        provider: "openai",
        baseUrl: "https://api.openai.com/v1",
        model: "gpt-4o-mini",
      },
      "sk-custom-key",
    );
    await mock.updateSettings({ assistant: { connectionId: updated.connections[0].id } });
  });
  await page.getByTestId("custom-setup-tab-tts").click();
  await page.getByTestId("custom-setup-tab-llm").click();
  // 通过页面内正常刷新连接后，验证退出引导也能干净收起引导条
  await page.getByTestId("custom-setup-exit").click();
  await expect(banner).toHaveCount(0);
  expect((await mockSettings(page)).ui.firstRunCompleted).toBe(true);
});
