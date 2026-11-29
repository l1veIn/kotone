import { expect, test } from "@playwright/test";
import { openSettingsTab } from "./nav";

// ADR 040 D3：热键只在「设置 → 热键」改。启动 / 停止本地语音识别的热键在「设置 → 模型 → 语音识别」只显示（只在本地识别时出现）。
// 语音输入的四个热键（频道切换 / 重发 / 文字处理开关 / 切换流程）随语音输入删掉了（ADR 056），原来测它们的部分跟着删了。
test("local recognition: the start hotkey shows read-only in 设置 → 模型 → 语音识别, unset by default", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  // 本地识别（默认）：启动热键在「设置 → 模型 → 语音识别」只显示，默认未设置
  await openSettingsTab(page, "models");
  await expect(page.getByTestId("asr-toggle-hotkey")).toContainText("启动热键");
  await expect(page.getByTestId("hotkey-link-key-kotone.speech-toggle")).toHaveText("未设置");
});
