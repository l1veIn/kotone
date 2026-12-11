import { expect, test } from "@playwright/test";

test("exports a privacy-safe diagnostic package from the advanced page", async ({
  page,
}) => {
  await page.goto("/#/settings?onboarding=never");

  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-system").click();

  await expect(page.getByText("不包含录音、识别文本和热词，可安全分享给测试群管理员")).toHaveCount(0);
  await page.getByTestId("system-diagnostics-help").hover();
  await expect(page.getByTestId("system-diagnostics-help-content")).toContainText(
    "不包含录音、识别文本和热词，可安全分享给测试群管理员",
  );
  await page.keyboard.press("Escape");
  await expect(page.getByText("记录诊断信息", { exact: true })).toBeVisible();

  await page.getByTestId("diagnostics-export").click();

  await expect(
    page.getByText("诊断包已导出（最近 24 小时）：KT-MOCK"),
  ).toBeVisible();
});

test("clear diagnostics asks for confirmation and can stop recording", async ({
  page,
}) => {
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-system").click();

  await page.getByTestId("diagnostics-clear").click();
  await expect(page.getByTestId("diagnostics-clear-dialog")).toBeVisible();
  await page.getByTestId("diagnostics-stop-recording").check();
  await page.getByTestId("diagnostics-clear-confirm").click();
  await expect(page.getByText("本地诊断信息已清除")).toBeVisible();
});

test("can export a 7-day diagnostic package with conversations included", async ({
  page,
}) => {
  await page.goto("/#/settings?onboarding=never");

  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-system").click();

  await page.getByTestId("diagnostics-window").click();
  await page.getByRole("option", { name: "最近 7 天" }).click();
  await page.getByTestId("diagnostics-include-conversations").check();
  await page.getByTestId("diagnostics-export").click();

  await expect(
    page.getByText("诊断包已导出（最近 7 天，含 2 段对话）：KT-MOCK"),
  ).toBeVisible();
});
