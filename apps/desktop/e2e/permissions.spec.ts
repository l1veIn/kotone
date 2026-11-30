import { expect, test } from "@playwright/test";
import { screenshot } from "./screenshot.cjs";

// 「设置 → 权限」（ADR 059 第 3 期）：权限只有一张表。总表（谁在调用 × 四档）、她那一行的规则、按游戏的两个开关（从「游戏列表」
// 挪过来）、同意过的网站、外部 Agent 每条连接的完全信任。界面预览（dev:web 的内存实现）。

async function openPermissions(page: import("@playwright/test").Page) {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-permissions").click();
  await expect(page.getByTestId("advanced-nav-permissions")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("permissions-page")).toBeVisible();
}

test("the permission table shows every caller × the four effects", async ({ page }, testInfo) => {
  await openPermissions(page);
  const table = page.getByTestId("permissions-overview");
  await expect(table.locator("thead")).toContainText("只读");
  await expect(table.locator("thead")).toContainText("动本机");
  await expect(table.locator("thead")).toContainText("动游戏");
  await expect(table.locator("thead")).toContainText("对外");
  for (const row of ["companion", "automationPlayer", "automationCompanion", "automationPlugin", "externalAgent"]) {
    await expect(page.getByTestId(`permissions-row-${row}`)).toBeVisible();
  }
  // 每一格照真实判断数出来：她只读的全允许、动游戏先问；外部 Agent 只读允许；自动化要问的是“保存时问”
  await expect(page.getByTestId("permissions-cell-companion-read")).toHaveText("允许");
  // 动游戏：她看画面操作要看按游戏的规则，和别的先问的混着 → 按工具（悬停看各有几个）
  await expect(page.getByTestId("permissions-cell-companion-game")).toHaveText("按工具");
  await expect(page.getByTestId("permissions-cell-companion-game")).toHaveAttribute("title", /按游戏或网站 1/);
  // 自动化的动游戏只有程序自己按键：按游戏或网站
  await expect(page.getByTestId("permissions-cell-automationPlayer-game")).toHaveText("按游戏或网站");
  await expect(page.getByTestId("permissions-cell-companion-local")).toHaveText("按工具");
  await expect(page.getByTestId("permissions-cell-companion-local")).toHaveAttribute("title", /允许 \d+ · 先问 \d+ · 禁止 0 · 按游戏或网站 0/);
  await expect(page.getByTestId("permissions-cell-externalAgent-read")).toHaveText("允许");
  await expect(page.getByTestId("permissions-row-externalAgent")).toContainText("外部 Agent");
  await screenshot(page, { path: testInfo.outputPath("permissions-page.png"), animations: "disabled" });
});

test("a rule on the page can be changed and saved", async ({ page }) => {
  await openPermissions(page);
  // 她那一行：换权限模式、按工具设一条规则
  const companion = page.getByTestId("permissions-companion");
  await companion.getByTestId("agent-mode-read-only").click();
  await expect(companion.getByTestId("agent-mode-read-only")).toHaveAttribute("aria-pressed", "true");
  await companion.getByTestId("agent-rules").locator("summary").click();
  await companion.getByLabel("发到游戏聊天 的规则").click();
  await page.getByRole("option", { name: "禁止" }).click();
  await expect(companion.getByLabel("发到游戏聊天 的规则")).toHaveText("禁止");
  const saved = await page.evaluate(async () => (await import("/src/lib/agent.ts")).agentState().then((s) => s.permissions));
  expect(saved).toEqual({ mode: "read-only", rules: { "game_chat.send": "deny" } });

  // 按游戏：没设过的游戏是默认——允许自动化输入、让她操作“先问我”（原来 game-profile.spec 里“没写过的配置按默认显示”那两条）
  const generic = page.getByTestId("permissions-game-generic");
  await expect(generic.getByTestId("permissions-game-input")).toHaveAttribute("aria-checked", "true");
  await expect(generic.getByTestId("permissions-game-act")).toHaveAttribute("data-value", "ask");
  await expect(generic.getByTestId("permissions-game-act-off")).toHaveCount(0);
  // 英雄联盟“动游戏”设成禁止（让她操作 不允许、自动化按键关），存进权限表
  const lol = page.getByTestId("permissions-game-lol");
  await expect(lol.getByTestId("permissions-game-act")).toHaveAttribute("data-value", "ask");
  await lol.getByTestId("permissions-game-act").click();
  await page.getByRole("option", { name: /不允许/ }).click();
  await expect(lol.getByTestId("permissions-game-act")).toHaveAttribute("data-value", "deny");
  await lol.getByTestId("permissions-game-input").click();
  await expect(lol.getByTestId("permissions-game-input")).toHaveAttribute("aria-checked", "false");
  // 自动化输入关着：“让她操作”置灰并注明（判断不变）
  await expect(lol.getByTestId("permissions-game-act")).toBeDisabled();
  await expect(lol.getByTestId("permissions-game-act-off")).toBeVisible();
  const games = await page.evaluate(async () => (await import("/src/lib/permissions.ts")).permissionsOverview().then((o) => o.games));
  expect(games.find((g) => g.id === "lol")).toMatchObject({ automationInput: false, act: "deny" });
  // 重新打开这一页：读回的是存进表里的
  await page.getByTestId("advanced-nav-models").click();
  await page.getByTestId("advanced-nav-permissions").click();
  await expect(page.getByTestId("permissions-game-lol").getByTestId("permissions-game-input")).toHaveAttribute("aria-checked", "false");
  await expect(page.getByTestId("permissions-game-lol").getByTestId("permissions-game-act")).toHaveAttribute("data-value", "deny");

  // 同意过的网站：撤销
  const site = page.locator('[data-testid="permissions-site"][data-site="cn.bing.com"]');
  await site.getByTestId("permissions-site-revoke").click();
  await expect(site).toHaveCount(0);
  const sites = await page.evaluate(async () => (await import("/src/lib/permissions.ts")).permissionsOverview().then((o) => o.sites));
  expect(sites).toEqual(["music.163.com"]);
});

test("an external Agent connection can be switched to full trust and back", async ({ page }) => {
  await openPermissions(page);
  const row = page.locator('[data-testid="permissions-external-agent"][data-connection="c-0123456789ab"]');
  await expect(row).toContainText("Claude Code");
  await expect(row).toContainText("信任只在这次运行里有效");
  const toggle = row.getByTestId("permissions-external-trust");
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  const trusted = await page.evaluate(async () => (await import("/src/lib/permissions.ts")).externalAgents());
  expect(trusted[0]).toMatchObject({ connection: "c-0123456789ab", fullTrust: true });
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  const back = await page.evaluate(async () => (await import("/src/lib/permissions.ts")).externalAgents());
  expect(back[0].fullTrust).toBe(false);
});

test("the old place on her page points to Settings → Permissions", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-assistant").click();
  await page.getByTestId("assistant-nav-permissions").click();
  // 只剩她做事的几个习惯，权限本身不在这里了（不留两个入口）
  await expect(page.getByTestId("agent-progress-speech")).toBeVisible();
  await expect(page.getByTestId("assistant-permissions-tab").getByTestId("agent-mode-read-only")).toHaveCount(0);
  await expect(page.getByTestId("assistant-permissions-tab").getByTestId("agent-rules")).toHaveCount(0);
  await expect(page.getByTestId("agent-permissions-moved")).toContainText("设置 → 权限");
  await page.getByTestId("agent-open-permissions").click();
  await expect(page.getByTestId("advanced-nav-permissions")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("permissions-page")).toBeVisible();
});
