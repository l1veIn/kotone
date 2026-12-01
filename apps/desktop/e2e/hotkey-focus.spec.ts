import { expect, test } from "@playwright/test";
import { openSettingsTab } from "./nav";

test("a configured Tab hotkey does not install a browser-local listener", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  // 热键在「设置 → 热键」改（ADR 040 D3）；以前拿语音输入热键试，语音输入随 ADR 056 删掉了，换成启动 / 停止本地语音识别热键；
  // 它又随 ADR 063 第 2 期删掉了，换成停下热键
  await openSettingsTab(page, "hotkeys");

  const input = page.getByTestId("hotkey-input-kotone.stop");
  await input.fill("Tab");
  await input.press("Enter");
  await expect(page.getByTestId("hotkey-status-kotone.stop")).toContainText("Tab");

  const clear = page.getByTestId("hotkey-clear-kotone.stop");
  await clear.focus();
  await expect(clear).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(clear).not.toBeFocused();
});
