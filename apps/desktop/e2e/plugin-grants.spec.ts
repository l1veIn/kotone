import { expect, test, type Locator, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { screenshot } from "./screenshot.cjs";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

// ADR 067 第 3 期：插件自带自动化的权限配置面板（两档、调用伙伴每日上限、外部网络访问、可折叠卡片）。
// 拿插件桥的例子 `hello` 作为第三方插件：页面加载前放 `window.__kotonePluginGrantsSeed`——后端
// `plugin_automation_grants` 给的样子（automation-grants.json，装上还没确认），不手抄。
// - 第三方插件信任连上、它带的自动化出现了就弹说明（不等玩家点开插件页）；
// - 说明弹完才轮到“风险和许可”，两个不叠在一起；
// - 未确认状态默认展开并突出确认按钮；已确认状态默认折叠为紧凑摘要卡片头，点击后平滑展开完整配置区；
// - 弹窗、插件页「设置」和「设置 → 权限」共用同一份数据与组件。

const GRANTS = JSON.parse(readFileSync(join(repo, "crates", "kotone-plugin", "examples", "hello", "automation-grants.json"), "utf8"));
const INSTANCE = JSON.parse(readFileSync(join(repo, "crates", "kotone-plugin", "examples", "hello", "automation-instance.json"), "utf8"));
// i18n-ignore-start：hello 插件的字（插件自己写的）
const HELLO = {
  id: "hello", entry: { command: "hello.exe" }, trusted: true, status: "connected",
  kotoneManifest: { source: "server" },
  tools: [{ name: "greet", readOnly: true, title: "打个招呼" }],
};
// i18n-ignore-end

async function seed(page: Page, grants: unknown[], server: Record<string, unknown> = HELLO) {
  await page.addInitScript(({ servers, instances, grants }) => {
    const w = window as unknown as Record<string, unknown>;
    w.__kotoneMcpSeed = servers;
    w.__kotonePluginAutomationSeed = instances;
    w.__kotonePluginGrantsSeed = grants;
  }, { servers: [server], instances: [INSTANCE], grants });
  await page.setViewportSize({ width: 1180, height: 1000 });
}

async function openPermissions(page: Page) {
  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-permissions").click();
}

async function openPlugin(page: Page) {
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "hello");
}

/** 一块权限面板里的条目：第一档那一行的字，第二档每一样（名字、开没开、默认）。 */
async function items(grants: Locator) {
  const second = grants.getByTestId("plugin-grants-second");
  const rows: string[] = [];
  for (let i = 0; i < (await second.count()); i++) {
    const row = second.nth(i);
    rows.push(`${await row.getAttribute("data-output")}|${await row.getAttribute("data-on")}|${(await row.innerText()).replace(/\s+/g, " ").trim()}`);
  }
  return { first: (await grants.getByTestId("plugin-grants-first").innerText()).replace(/\s+/g, " ").trim(), second: rows };
}

test("a third-party plugin's note pops without opening the plugin page, and the permissions page shows the same row expanded when unapproved", async ({ page }, testInfo) => {
  await seed(page, [GRANTS]);
  await page.goto("/#/settings?onboarding=never");
  const dialog = page.getByTestId("plugin-grants-dialog");
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
  await expect(dialog).toContainText("「你好」自带自动化权限");
  const grants = dialog.getByTestId("plugin-grants");
  await expect(grants.getByTestId("plugin-grants-count")).toHaveText("包含 4 条自带自动化，涉及以下权限：");
  await expect(grants.getByTestId("plugin-grants-first")).toContainText("基础输出");
  await expect(grants.getByTestId("plugin-grants-first")).toContainText("说一句 · 卡片");
  await expect(grants.getByTestId("plugin-grants-first")).toContainText("安装后默认允许");
  const chat = grants.locator('[data-testid="plugin-grants-second"][data-output="game_chat.send"]');
  const ask = grants.locator('[data-testid="plugin-grants-second"][data-output="ask"]');
  await expect(chat).toContainText("发到游戏聊天");
  await expect(chat).toContainText("默认关");
  await expect(chat).toHaveAttribute("data-on", "false");
  await expect(ask).toContainText("调用 琴音（每日上限 20 次）");
  await expect(ask).toHaveAttribute("data-on", "false");
  // 模型额度提示收进 HelpTip ⓘ
  const askHelp = ask.getByTestId("plugin-grants-second-ask-help");
  await askHelp.hover();
  await expect(page.getByTestId("plugin-grants-second-ask-help-content")).toContainText("消耗模型额度");
  await page.keyboard.press("Escape");
  // 接管入口方法：单独一行、默认关，写明开启后的影响范围
  const methods = grants.getByTestId("plugin-grants-methods");
  await expect(methods).toHaveAttribute("data-on", "false");
  await expect(methods).toContainText("接管 hello-game 的游戏聊天与语音");
  await expect(methods.getByTestId("plugin-grants-methods-note")).toContainText("发送、读取聊天或开黑语音都将经由此插件");
  // 没带技能、没声明外部网络访问：这两块不显示
  await expect(grants.getByTestId("plugin-grants-skills")).toHaveCount(0);
  await expect(grants.getByTestId("plugin-grants-network")).toHaveCount(0);
  const before = await items(grants);
  await screenshot(page, { path: testInfo.outputPath("plugin-grants-dialog.png"), animations: "disabled" });

  // 「设置 → 权限」那一行：未确认默认展开，展示同样的条目并突出确认按钮
  await page.getByTestId("plugin-grants-later").click();
  await expect(dialog).toHaveCount(0);
  await openPermissions(page);
  const row = page.locator('[data-testid="permissions-plugin"][data-plugin-id="hello"]');
  await expect(row).toBeVisible();
  await expect(row).toContainText("第三方");
  await expect(row.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "true");
  await expect(row.getByTestId("plugin-grants-body")).toBeVisible();
  expect(await items(row.getByTestId("plugin-grants"))).toEqual(before);
  await expect(row.getByTestId("plugin-grants-methods")).toHaveAttribute("data-on", "false");
  await expect(row.getByTestId("permissions-plugin-accept")).toBeVisible();
  // “暂不确认”：这次运行里打开插件页也不再弹
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "hello");
  await expect(dialog).toHaveCount(0);
});

test("opening a second-tier output, the entry methods and confirming collapse the panel by default with summary, and expand to edit", async ({ page }) => {
  await seed(page, [GRANTS]);
  await page.goto("/#/settings?onboarding=never");
  const dialog = page.getByTestId("plugin-grants-dialog");
  const chat = dialog.locator('[data-testid="plugin-grants-second"][data-output="game_chat.send"]');
  await chat.getByTestId("plugin-grants-toggle").click();
  await expect(chat).toHaveAttribute("data-on", "true");
  await dialog.getByTestId("plugin-grants-methods-toggle").click();
  await expect(dialog.getByTestId("plugin-grants-methods")).toHaveAttribute("data-on", "true");
  await dialog.getByTestId("plugin-grants-ok").click();
  await expect(dialog).toHaveCount(0);

  // 插件页「设置」里那一块：已确认默认折叠，显示紧凑摘要；点击展开后可查看今日调用并调上限
  await openPlugin(page);
  await page.getByTestId("plugin-settings-button").click();
  const block = page.getByTestId("plugin-automations-grants");
  await expect(block.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "false");
  await expect(block.getByTestId("plugin-grants-body")).toHaveCount(0);
  await expect(block.getByTestId("plugin-grants-state")).toHaveText("已确认 · 自带自动化可运行");
  await expect(block.getByTestId("plugin-grants-summary")).toHaveText("4 条自带自动化 · 已开启 2 项高级权限");
  await expect(block.getByTestId("plugin-grants-accept")).toHaveCount(0);

  await block.getByTestId("plugin-grants-collapse-toggle").click();
  await expect(block.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "true");
  await expect(block.getByTestId("plugin-grants-body")).toBeVisible();
  await expect(block.locator('[data-testid="plugin-grants-second"][data-output="game_chat.send"]')).toHaveAttribute("data-on", "true");
  await expect(block.getByTestId("plugin-grants-asks-today")).toHaveText("今日已调用 0 次");
  const limit = block.getByTestId("plugin-grants-asks-limit");
  await limit.fill("5");
  await limit.press("Enter");
  await limit.blur();
  await expect(block.locator('[data-testid="plugin-grants-second"][data-output="ask"]')).toContainText("每日上限 5 次");

  // 「设置 → 权限」那一行跟着变：已确认默认折叠，展开后看到同步更新后的开关与上限
  await openPermissions(page);
  const row = page.locator('[data-testid="permissions-plugin"][data-plugin-id="hello"]');
  await expect(row.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "false");
  await expect(row.getByTestId("plugin-grants-summary")).toHaveText("4 条自带自动化 · 已开启 2 项高级权限");
  await expect(row.getByTestId("permissions-plugin-accept")).toHaveCount(0);
  await row.getByTestId("plugin-grants-collapse-toggle").click();
  await expect(row.locator('[data-testid="plugin-grants-second"][data-output="game_chat.send"]')).toHaveAttribute("data-on", "true");
  await expect(row.locator('[data-testid="plugin-grants-second"][data-output="ask"]')).toContainText("每日上限 5 次");
  await expect(row.getByTestId("plugin-grants-methods")).toHaveAttribute("data-on", "true");
});

test("a plugin that already got confirmed does not pop the note again and starts collapsed on its settings page", async ({ page }) => {
  await seed(page, [{ ...GRANTS, accepted: true }]);
  await openPlugin(page);
  await page.getByTestId("plugin-settings-button").click();
  const block = page.getByTestId("plugin-automations-grants");
  await expect(block).toBeVisible();
  await expect(block.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "false");
  await expect(page.getByTestId("plugin-grants-dialog")).toHaveCount(0);
});

test("an approved panel with external network hosts starts collapsed and expands to show monospace host badges and HelpTip", async ({ page }, testInfo) => {
  const withNetwork = structuredClone(GRANTS);
  withNetwork.accepted = true;
  withNetwork.network = ["api.example.com", "cdn.example.net"];
  withNetwork.skills = [{ name: "greeting-guide", description: "How to greet" }];
  await seed(page, [withNetwork]);
  await openPlugin(page);
  await page.getByTestId("plugin-settings-button").click();
  const block = page.getByTestId("plugin-automations-grants");
  await expect(block.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "false");
  await expect(block.getByTestId("plugin-grants-status-dot")).toBeVisible();
  await expect(block.getByTestId("plugin-grants-state")).toHaveText("已确认 · 自带自动化可运行");
  await expect(block.getByTestId("plugin-grants-summary")).toHaveText("4 条自带自动化 · 未开启高级权限");
  await expect(block.getByTestId("plugin-grants-network")).toHaveCount(0);

  await block.getByTestId("plugin-grants-collapse-toggle").click();
  await expect(block.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "true");
  const network = block.getByTestId("plugin-grants-network");
  await expect(network).toContainText("外部网络访问");
  await expect(network.getByTestId("plugin-grants-network-host")).toHaveText(["api.example.com", "cdn.example.net"]);
  await network.getByTestId("plugin-grants-network-help").hover();
  await expect(page.getByTestId("plugin-grants-network-help-content")).toContainText("不受 Kotone 拦截");
  await page.keyboard.press("Escape");
  await expect(block.getByTestId("plugin-grants-skills")).toContainText("附带 1 个技能");
  await expect(block.getByTestId("plugin-grants-skills")).toContainText("greeting-guide");
  await screenshot(page, { path: testInfo.outputPath("plugin-grants-expanded.png"), animations: "disabled" });

  // 展开状态下可直接操作开关并再次收起
  const chat = block.locator('[data-testid="plugin-grants-second"][data-output="game_chat.send"]');
  await chat.getByTestId("plugin-grants-toggle").click();
  await expect(chat).toHaveAttribute("data-on", "true");
  await expect(block.getByTestId("plugin-grants-summary")).toHaveText("4 条自带自动化 · 已开启 1 项高级权限");
  await block.getByTestId("plugin-grants-collapse-toggle").click();
  await expect(block.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "false");
  await expect(block.getByTestId("plugin-grants-body")).toHaveCount(0);
});

test("the note comes first; the risks dialog waits until it is closed", async ({ page }) => {
  // i18n-ignore-start：hello 插件自己写的风险说明
  const risky = { ...HELLO, kotoneManifest: { source: "server", manifest: { risk: "演示用：它会往一个假游戏里发话" } } };
  // i18n-ignore-end
  await seed(page, [GRANTS], risky);
  await page.goto("/#/settings?onboarding=never");
  const dialog = page.getByTestId("plugin-grants-dialog");
  await expect(dialog).toBeVisible();
  await page.getByTestId("plugin-grants-later").click();
  await expect(dialog).toHaveCount(0);
  // 打开插件页：说明已经弹过，现在轮到“风险和许可”，只有它一个
  await openPlugin(page);
  await expect(page.getByTestId("plugin-risk-dialog-hello")).toBeVisible();
  await expect(dialog).toHaveCount(0);
});

test("opening the plugin page while its note is still up does not stack the risks dialog on top", async ({ page }) => {
  // i18n-ignore-start：hello 插件自己写的风险说明
  const risky = { ...HELLO, kotoneManifest: { source: "server", manifest: { risk: "演示用：它会往一个假游戏里发话" } } };
  // i18n-ignore-end
  const builtin = { ...structuredClone(GRANTS), builtin: true };
  await seed(page, [builtin], risky);
  await openPlugin(page);
  // 内置插件第一次打开时弹说明；“风险和许可”等它关掉
  const dialog = page.getByTestId("plugin-grants-dialog");
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId("plugin-risk-dialog-hello")).toHaveCount(0);
  await dialog.getByTestId("plugin-grants-ok").click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("plugin-risk-dialog-hello")).toBeVisible();
});

test("a plugin that comes with Kotone pops the note on first open, with second-tier outputs on and each automation's default written", async ({ page }) => {
  const builtin = structuredClone(GRANTS);
  builtin.builtin = true;
  builtin.methods = null;
  for (const item of builtin.secondTier) {
    item.on = true;
    item.default = true;
  }
  await seed(page, [builtin]);
  await page.goto("/#/settings?onboarding=never");
  // 内置的不在启动时弹，第一次打开插件页才弹
  await expect(page.getByTestId("settings-nav-plugins")).toBeVisible();
  await expect(page.getByTestId("plugin-grants-dialog")).toHaveCount(0);
  await openPlugin(page);
  const dialog = page.getByTestId("plugin-grants-dialog");
  await expect(dialog).toContainText("Kotone 内置插件");
  await expect(dialog.getByTestId("plugin-grants-first")).toContainText("默认允许");
  const ask = dialog.locator('[data-testid="plugin-grants-second"][data-output="ask"]');
  await expect(ask).toHaveAttribute("data-on", "true");
  await expect(ask.getByTestId("plugin-grants-default")).toHaveText("默认开");
  await expect(dialog.getByTestId("plugin-grants-methods")).toHaveCount(0);
  // 每条自动化自己的默认（hello 的“打完招呼叫她说一句”这条默认关）
  await expect(dialog.getByTestId("plugin-grants-automation-defaults").last()).toContainText("打完招呼叫她说一句：默认关");
  await dialog.getByTestId("plugin-grants-ok").click();
  await expect(dialog).toHaveCount(0);
});

test("a third-party plugin without automations gets a first-tier row on the permissions page; a corrupted count says so", async ({ page }) => {
  const bare = {
    ...structuredClone(GRANTS), plugin: "weather", name: "天气", automations: [], secondTier: [], methods: null, // i18n-ignore
    firstTier: [{ output: "ask_player", automations: [] }],
    asks: { ...GRANTS.asks, used: false },
  };
  const broken = structuredClone(GRANTS);
  broken.accepted = true;
  broken.asks = { ...broken.asks, today: 500, broken: true };
  await seed(page, [broken, bare]);
  await page.goto("/#/settings?onboarding=never");
  // 不带自动化的不弹说明
  await expect(page.getByTestId("settings-nav-advanced")).toBeVisible();
  await expect(page.getByTestId("plugin-grants-dialog")).toHaveCount(0);
  await openPermissions(page);
  const row = page.locator('[data-testid="permissions-plugin"][data-plugin-id="weather"]');
  await expect(row.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "true");
  await expect(row.getByTestId("plugin-grants-count")).toContainText("此插件不包含自带自动化");
  await expect(row.getByTestId("plugin-grants-first")).toContainText("问你");
  await row.getByTestId("permissions-plugin-accept").click();
  await expect(row.getByTestId("permissions-plugin-accept")).toHaveCount(0);
  // 次数记录损坏：展开后不写“今日已调用 500 次”
  const hello = page.locator('[data-testid="permissions-plugin"][data-plugin-id="hello"]');
  await expect(hello.getByTestId("plugin-grants")).toHaveAttribute("data-expanded", "false");
  await hello.getByTestId("plugin-grants-collapse-toggle").click();
  await expect(hello.getByTestId("plugin-grants-asks-today")).toHaveText("调用计数异常，今日已暂停调用 琴音");
});

test("built-in plugins default to Unlimited ask quota, can be capped numerically, and returned to Unlimited", async ({ page }) => {
  const builtin = structuredClone(GRANTS);
  builtin.builtin = true;
  builtin.accepted = true;
  builtin.methods = null;
  builtin.asks = { ...builtin.asks, limit: null, unlimited: true };
  for (const item of builtin.secondTier) {
    item.on = true;
    item.default = true;
  }
  await seed(page, [builtin]);
  await openPlugin(page);
  await page.getByTestId("plugin-settings-button").click();
  const block = page.getByTestId("plugin-automations-grants");
  await block.getByTestId("plugin-grants-collapse-toggle").click();
  const ask = block.locator('[data-testid="plugin-grants-second"][data-output="ask"]');
  await expect(ask).toContainText("调用 琴音（每日不限）");
  await expect(block.getByTestId("plugin-grants-asks-unlimited")).toHaveText("不限");

  // 输入数值上限
  const limit = block.getByTestId("plugin-grants-asks-limit");
  await limit.fill("10");
  await limit.press("Enter");
  await limit.blur();
  await expect(ask).toContainText("调用 琴音（每日上限 10 次）");
  await expect(block.getByTestId("plugin-grants-asks-unlimited")).toHaveCount(0);

  // 点击“设为不限”恢复不限
  await block.getByTestId("plugin-grants-asks-set-unlimited").click();
  await expect(ask).toContainText("调用 琴音（每日不限）");
  await expect(block.getByTestId("plugin-grants-asks-unlimited")).toHaveText("不限");
});

test("ask quota-hit cards render in chat stream and resolve with one-click decisions", async ({ page }) => {
  const quotas = [
    {
      id: "q-1",
      automationId: "hello.greet-ask",
      automationName: "打完招呼叫她说一句",
      pluginId: "hello",
      pluginName: "你好",
      limitKind: "daily",
      reason: "已达到每日调用上限（20 次）",
      promptPreview: "请跟小明打个招呼",
      createdAtMs: Date.now() - 2000,
      status: "pending",
    },
    {
      id: "q-2",
      automationId: "custom.watch",
      automationName: "血量提醒",
      pluginId: null,
      pluginName: null,
      limitKind: "per_match",
      reason: "本局已调用 3 次，达到单局上限",
      promptPreview: "提醒玩家注意血量",
      createdAtMs: Date.now() - 1000,
      status: "pending",
    },
    {
      id: "q-3",
      automationId: "custom.state",
      automationName: "状态观察",
      pluginId: null,
      pluginName: null,
      limitKind: "per_hour",
      reason: "这 1 小时已经叫过她 3 次",
      promptPreview: "检查当前状态",
      createdAtMs: Date.now(),
      status: "pending",
    },
  ];
  await page.addInitScript((seedQuotas) => {
    (window as unknown as Record<string, unknown>).__kotoneAskQuotaSeed = seedQuotas;
  }, quotas);
  await page.setViewportSize({ width: 1180, height: 900 });
  await page.goto("/#/assistant?onboarding=never");

  const card1 = page.locator('[data-testid="ask-quota-card"][data-quota-id="q-1"]');
  const card2 = page.locator('[data-testid="ask-quota-card"][data-quota-id="q-2"]');
  const card3 = page.locator('[data-testid="ask-quota-card"][data-quota-id="q-3"]');
  await expect(card1).toBeVisible();
  await expect(card1).toContainText("你好 · 打完招呼叫她说一句");
  await expect(card1).toContainText("每日上限");
  await expect(card1.getByTestId("ask-quota-preview")).toContainText("请跟小明打个招呼");

  await card1.getByTestId("ask-quota-allow-once").click();
  await expect(card1).toHaveAttribute("data-status", "allowed_once");
  await expect(card1.getByTestId("ask-quota-status")).toHaveText("已本次放行");

  await card2.getByTestId("ask-quota-lift-today").click();
  await expect(card2).toHaveAttribute("data-status", "lifted_today");
  await expect(card2.getByTestId("ask-quota-status")).toHaveText("已解除今日限制");

  await card3.getByTestId("ask-quota-keep").click();
  await expect(card3).toHaveAttribute("data-status", "kept");
  await expect(card3.getByTestId("ask-quota-status")).toHaveText("已保持限制");
});
