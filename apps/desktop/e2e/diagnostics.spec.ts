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
    "分享前请检查内容",
  );
  await page.keyboard.press("Escape");
  await expect(page.getByText("记录诊断信息", { exact: true })).toBeVisible();
  await expect(page.getByTestId("diagnostics-include-conversations")).not.toBeChecked();
  await expect(page.getByText(/勾选后默认附上本机保存的全部历史对话/)).toBeVisible();
  await expect(page.getByTestId("diagnostics-conversation-notice")).toHaveCount(0);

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

test("can limit conversations to seven days or leave them out", async ({
  page,
}) => {
  await page.goto("/#/settings?onboarding=never");

  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-system").click();

  await page.getByTestId("diagnostics-window").click();
  await page.getByRole("option", { name: "最近 7 天" }).click();
  await page.getByTestId("diagnostics-include-conversations").check();
  await page.getByRole("radio", { name: "仅选定时段" }).check();
  await expect(page.getByTestId("diagnostics-conversation-notice")).toContainText("只附上「最近 7 天」内的对话和后台记录");
  await page.getByTestId("diagnostics-export").click();

  await expect(
    page.getByText("诊断包已导出（最近 7 天，含 2 段对话）：KT-MOCK"),
  ).toBeVisible();
  await page.getByTestId("diagnostics-include-conversations").uncheck();
  await expect(page.getByTestId("diagnostics-conversation-notice")).toHaveCount(0);
  await page.getByTestId("diagnostics-export").click();
  await expect(page.getByText("诊断包已导出（最近 7 天）：KT-MOCK")).toBeVisible();
});

test("English notice distinguishes all saved conversations from the last 24 hours", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("PARAGLIDE_LOCALE", "en"));
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-system").click();
  await page.getByTestId("diagnostics-include-conversations").check();
  await expect(page.getByRole("radio", { name: "All saved conversations" })).toBeChecked();
  const warning = page.getByTestId("diagnostics-conversation-notice");
  await expect(warning).toContainText("Last 24 hours");
  await expect(warning).toContainText("even outside that period");
  await expect(warning).toContainText("voice transcripts");
  await page.getByTestId("diagnostics-export").click();
  await expect(page.getByText(/all 3 saved conversations included/)).toBeVisible();
  await page.getByRole("radio", { name: "Selected period only" }).check();
  await expect(warning).not.toContainText("outside that period");
  await page.getByTestId("diagnostics-window").click();
  await page.getByRole("option", { name: "All", exact: true }).click();
  await expect(warning).toContainText("from all periods");
});

test("Beijing week boundaries and a receipt stay separate from conversation diagnostics", async ({page}) => {
  await page.clock.setFixedTime(new Date("2026-12-13T16:01:00Z"));
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-system").click();
  await page.getByTestId("diagnostics-window").click();
  await page.getByRole("option", { name: "上个完整周" }).click();
  await expect(page.getByTestId("diagnostics-week-dates")).toContainText("2026-12-07 至 2026-12-13");
  await page.getByTestId("diagnostics-include-conversations").check();
  await expect(page.getByRole("radio", { name: "全部历史对话" })).toBeChecked();
  const warning = page.getByTestId("diagnostics-conversation-notice");
  await expect(warning).toContainText("日志和用量按「上个完整周」导出");
  await expect(warning).toContainText("本机仍保存的全部对话和后台记录，包括其他时段的内容");
  await expect(warning).toContainText("语音识别出的文字和私人信息");
  await expect(warning).toContainText("去除附件、工具参数和结果正文");
  await page.getByTestId("diagnostics-export-usage").click();
  await expect(page.getByText("用量凭证已导出（上个完整周，共 3 条记录）")).toBeVisible();
  const receipt = await page.evaluate(async () => {
    const { exportDiagnostics } = await import("/src/lib/ipc.ts");
    return exportDiagnostics("receipt.zip", "lastWeek", true, true, true);
  });
  expect(receipt).toMatchObject({
    usageOnly: true, includeConversations: false, conversationScope: "none", conversationCount: 0,
  });
  await page.getByTestId("diagnostics-window").click();
  await page.getByRole("option", { name: "本周至今" }).click();
  await expect(page.getByTestId("diagnostics-week-dates")).toContainText("2026-12-14 至 现在");
  await page.getByTestId("diagnostics-export").click();
  await expect(page.getByText("诊断包已导出（日志和用量为本周至今，另附全部历史对话，共 3 段）：KT-MOCK")).toBeVisible();
});
