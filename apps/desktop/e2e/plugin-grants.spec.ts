import { expect, test, type Locator, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { screenshot } from "./screenshot.cjs";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

// ADR 067 第 3 期：插件带的自动化能做什么（两档、叫她每天的上限）。拿插件桥的例子 `hello` 作为第三方插件：页面加载前放
// `window.__kotonePluginGrantsSeed`——后端 `plugin_automation_grants` 给的样子，就是 Rust 测试 hellos_grants_match_the_ui_sample
// 比对的那份样本（automation-grants.json，装上还没点“好”），不手抄。真的规矩（第二档被拒、第 21 次 LIMIT_REACHED、卡片进聊天）
// 在 Rust 测试里（apps/desktop/src-tauri/src/automation/grants/tests.rs）。
// - 第三方插件信任连上、它带的自动化出现了就弹说明（不等玩家点开插件页）：带几条、第一档“装上就允许”、第二档每一样“默认关
//   [打开]”、叫她写明会花钱和每天最多几次、接管入口方法单独一行默认关；内置插件第一次打开插件页时弹；
// - 说明弹完才轮到“风险和许可”，两个不叠在一起；
// - 说明里的条目和「设置 → 权限」里那个插件那一行一样（同一份数据、同一个组件）；
// - 在说明里打开一样、点“好”，插件页「设置」和「设置 → 权限」跟着变；插件页能调上限、写着今天叫了几次。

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

/** 一块“能做什么”里的条目：第一档那一行的字，第二档每一样（名字、开没开、默认）。 */
async function items(grants: Locator) {
  const second = grants.getByTestId("plugin-grants-second");
  const rows: string[] = [];
  for (let i = 0; i < (await second.count()); i++) {
    const row = second.nth(i);
    rows.push(`${await row.getAttribute("data-output")}|${await row.getAttribute("data-on")}|${(await row.innerText()).replace(/\s+/g, " ").trim()}`);
  }
  return { first: (await grants.getByTestId("plugin-grants-first").innerText()).replace(/\s+/g, " ").trim(), second: rows };
}

test("a third-party plugin's note pops without opening the plugin page, and the permissions page shows the same row", async ({ page }, testInfo) => {
  await seed(page, [GRANTS]);
  await page.goto("/#/settings?onboarding=never");
  const dialog = page.getByTestId("plugin-grants-dialog");
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
  await expect(dialog).toContainText("「你好」带的自动化能做什么");
  const grants = dialog.getByTestId("plugin-grants");
  await expect(grants.getByTestId("plugin-grants-count")).toHaveText("这个插件带 4 条自动化，会用到：");
  await expect(grants.getByTestId("plugin-grants-first")).toContainText("说一句 · 弹卡片");
  await expect(grants.getByTestId("plugin-grants-first")).toContainText("装上就允许");
  const chat = grants.locator('[data-testid="plugin-grants-second"][data-output="game_chat.send"]');
  const ask = grants.locator('[data-testid="plugin-grants-second"][data-output="ask"]');
  await expect(chat).toContainText("发到游戏聊天");
  await expect(chat).toContainText("默认关");
  await expect(chat).toHaveAttribute("data-on", "false");
  await expect(ask).toContainText("会花钱，每天最多 20 次");
  await expect(ask).toHaveAttribute("data-on", "false");
  // 接管入口方法：单独一行、默认关，写明打开后这个游戏里谁发聊天都经过它
  const methods = grants.getByTestId("plugin-grants-methods");
  await expect(methods).toHaveAttribute("data-on", "false");
  await expect(methods).toContainText("接管hello-game里怎么发游戏聊天");
  await expect(methods.getByTestId("plugin-grants-methods-note")).toContainText("这个游戏里所有人");
  // 没带技能、没声明会连的网站：这两行不显示
  await expect(grants.getByTestId("plugin-grants-skills")).toHaveCount(0);
  await expect(grants.getByTestId("plugin-grants-network")).toHaveCount(0);
  const before = await items(grants);
  await screenshot(page, { path: testInfo.outputPath("plugin-grants-dialog.png"), animations: "disabled" });

  // 「设置 → 权限」那一行：同样的条目
  await page.getByTestId("plugin-grants-later").click();
  await expect(dialog).toHaveCount(0);
  await openPermissions(page);
  const row = page.locator('[data-testid="permissions-plugin"][data-plugin-id="hello"]');
  await expect(row).toBeVisible();
  await expect(row).toContainText("第三方");
  expect(await items(row.getByTestId("plugin-grants"))).toEqual(before);
  await expect(row.getByTestId("plugin-grants-methods")).toHaveAttribute("data-on", "false");
  await expect(row.getByTestId("permissions-plugin-accept")).toBeVisible();
  // “以后再说”：这次运行里打开插件页也不再弹
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "hello");
  await expect(dialog).toHaveCount(0);
});

test("opening a second-tier output, the entry methods and saying OK show up on the plugin page and the permissions page", async ({ page }) => {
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

  // 插件页「设置」里那一块：点过“好”，写着今天叫了几次，能调上限
  await openPlugin(page);
  await page.getByTestId("plugin-settings-button").click();
  const block = page.getByTestId("plugin-automations-grants");
  await expect(block.getByTestId("plugin-grants-state")).toHaveText("已经点过“好”：它带的自动化会运行");
  await expect(block.getByTestId("plugin-grants-accept")).toHaveCount(0);
  await expect(block.locator('[data-testid="plugin-grants-second"][data-output="game_chat.send"]')).toHaveAttribute("data-on", "true");
  await expect(block.getByTestId("plugin-grants-asks-today")).toHaveText("今天已经叫了 0 次");
  const limit = block.getByTestId("plugin-grants-asks-limit");
  await limit.fill("5");
  await limit.press("Enter");
  await limit.blur();
  await expect(block.locator('[data-testid="plugin-grants-second"][data-output="ask"]')).toContainText("每天最多 5 次");

  // 「设置 → 权限」那一行跟着变
  await openPermissions(page);
  const row = page.locator('[data-testid="permissions-plugin"][data-plugin-id="hello"]');
  await expect(row.locator('[data-testid="plugin-grants-second"][data-output="game_chat.send"]')).toHaveAttribute("data-on", "true");
  await expect(row.locator('[data-testid="plugin-grants-second"][data-output="ask"]')).toContainText("每天最多 5 次");
  await expect(row.getByTestId("plugin-grants-methods")).toHaveAttribute("data-on", "true");
  await expect(row.getByTestId("permissions-plugin-accept")).toHaveCount(0);
});

test("a plugin that already got an OK does not pop the note again", async ({ page }) => {
  await seed(page, [{ ...GRANTS, accepted: true }]);
  await openPlugin(page);
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-automations-grants")).toBeVisible();
  await expect(page.getByTestId("plugin-grants-dialog")).toHaveCount(0);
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
  await expect(dialog).toContainText("Kotone 自带的插件");
  await expect(dialog.getByTestId("plugin-grants-first")).toContainText("允许");
  const ask = dialog.locator('[data-testid="plugin-grants-second"][data-output="ask"]');
  await expect(ask).toHaveAttribute("data-on", "true");
  await expect(ask.getByTestId("plugin-grants-default")).toHaveText("默认开");
  await expect(dialog.getByTestId("plugin-grants-methods")).toHaveCount(0);
  // 每条自动化自己的默认（hello 的“叫她说一句”这条默认关）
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
  await expect(row.getByTestId("plugin-grants-count")).toContainText("这个插件不带自动化");
  await expect(row.getByTestId("plugin-grants-first")).toContainText("问你");
  await row.getByTestId("permissions-plugin-accept").click();
  await expect(row.getByTestId("permissions-plugin-accept")).toHaveCount(0);
  // 次数记录坏了：不写“叫了 500 次”
  const hello = page.locator('[data-testid="permissions-plugin"][data-plugin-id="hello"]');
  await expect(hello.getByTestId("plugin-grants-asks-today")).toHaveText("次数记录坏了，今天先不叫琴音");
});
