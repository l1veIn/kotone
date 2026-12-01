import { expect, test } from "@playwright/test";
import { openSettingsTab } from "./nav";

// ADR 040 D3：热键只在「设置 → 热键」改。以前「设置 → 模型 → 语音识别」（本地识别时）显示启动 / 停止本地语音识别的热键；
// ADR 063 第 2 期删了这个热键：加载 / 卸下本地识别只在这一页和托盘上点。
// 语音输入的四个热键（频道切换 / 重发 / 文字处理开关 / 切换流程）随语音输入删掉了（ADR 056），原来测它们的部分跟着删了。
test("local recognition: 设置 → 模型 → 语音识别 has the load button and no start hotkey any more", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await openSettingsTab(page, "models");
  await expect(page.getByTestId("asr-start")).toBeVisible();
  await expect(page.getByTestId("asr-toggle-hotkey")).toHaveCount(0);
  await expect(page.getByTestId("hotkey-link-key-kotone.speech-toggle")).toHaveCount(0);
});
