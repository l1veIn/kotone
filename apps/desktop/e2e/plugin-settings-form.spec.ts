import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { screenshot } from "./screenshot.cjs";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

// ADR 066 第 2 期：设置由清单声明，Kotone 照清单画表单（所有插件同一种）。拿插件桥的例子 `hello`（第三方那样从 mcp.json
// 进来，清单 crates/kotone-plugin/examples/hello/plugin.toml：一个文字、一个 enum、一个 secret，`[settings.test]`）。浏览器
// 预览：页面加载前放 `window.__kotoneMcpSeed`（hello 这个服务器）和 `window.__kotonePluginSettingsSeed`（后端
// `plugin_settings_form` 给的表单的样子；`reject` 模拟保存前测试不过）。查值、必填、保存前测试、secret 不进 config.json 和诊断包、
// settings_changed、migrate 的真规矩在 Rust 测试里（crates/kotone-plugin/tests/settings.rs）。
// - 插件页「设置」最上面是表单（在第三方插件原来的设置上面），第三方的标出来源；
// - secret 遮住（密码框，只显示存了没有）；
// - 保存前测试不过：写出原因，什么都没存；能用的就存上；
// - 插件这时起不来（按游戏启动但游戏没开……）：不试，直接存，表单上说一句；
// - 插件报了失效：一条“重新登录”，点了让你重新填；
// - 按条件显示、分组、“更多”；
// - 还在老宿主里的内置插件（英雄联盟）没有表单，设置照旧。

// i18n-ignore-start：hello 插件清单里的字（插件自己写的）
const HELLO = {
  id: "hello", entry: { command: "hello.exe" }, trusted: true, status: "connected",
  kotoneManifest: { source: "server" },
  tools: [{ name: "greet", readOnly: true, title: "打个招呼" }],
};
/** 后端 `settings_form("hello")` 的样子：和 Rust 测试 the_hello_form_matches_the_sample 比对的是同一份样本，不手抄。 */
const FORM = JSON.parse(readFileSync(join(repo, "crates", "kotone-plugin", "examples", "hello", "settings-form.json"), "utf8"));
const REJECT = { secret: "token", value: "wrong", message: "口令不对，换一个再存" };
/** 按条件显示、必填、数、“更多”（一个假想的农场插件）。 */
const FARM = {
  id: "farm", entry: { command: "farm.exe" }, trusted: true, status: "connected", kotoneManifest: { source: "server" },
  tools: [{ name: "status", readOnly: true }],
};
const FARM_FORM = {
  plugin: "farm", version: 1,
  fields: [
    { key: "plugin.farm.mode", kind: "enum", label: "怎么登录", description: "游客不用登录；账号要填登录信息", options: ["guest", "account"], default: "guest", required: false, common: true },
    { key: "plugin.farm.cookie", kind: "secret", label: "登录信息", description: "账号登录用", required: true, showIf: { field: "plugin.farm.mode", equals: "account" }, common: true },
    { key: "plugin.farm.minutes", kind: "number", label: "提前几分钟提醒", description: "调大了提醒得早", default: 5, min: 0, max: 60, required: false, common: false },
    { key: "plugin.farm.auto", kind: "boolean", label: "自动收菜", description: "熟了就收", default: false, required: false, common: true },
  ],
  groups: [], values: { mode: "guest", minutes: 5, auto: false }, secrets: { cookie: { set: false } },
};
// i18n-ignore-end

async function openSettings(page: Page, id: string, servers: unknown[], forms: Record<string, unknown>) {
  await page.addInitScript(({ servers, forms }) => {
    (window as unknown as Record<string, unknown>).__kotoneMcpSeed = servers;
    (window as unknown as Record<string, unknown>).__kotonePluginSettingsSeed = forms;
  }, { servers, forms });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId(`plugins-card-${id}-open`).click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", id);
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-settings-form")).toBeVisible();
}

test("the plugin page draws hello's form from its manifest, on top of the old settings; the secret is masked", async ({ page }, testInfo) => {
  await openSettings(page, "hello", [HELLO], { hello: { form: FORM, reject: REJECT } });
  const form = page.getByTestId("plugin-settings-form");
  await expect(form.getByTestId("plugin-setting-row")).toHaveCount(3);
  await expect(form.locator('[data-field="greeting"]')).toHaveAttribute("data-kind", "string");
  await expect(form.locator('[data-field="tone"]')).toHaveAttribute("data-kind", "enum");
  await expect(form.locator('[data-field="token"]')).toHaveAttribute("data-kind", "secret");
  // 默认状态下长说明收进 ⓘ 气泡，不平铺占用页面；hover / click 展开完整说明，按 Esc 关闭
  const toneHelp = form.getByTestId("plugin-setting-tone-help");
  const toneTip = form.getByTestId("plugin-setting-tone-help-content");
  await expect(toneHelp).toBeVisible();
  await expect(toneHelp).toHaveAttribute("aria-expanded", "false");
  await expect(toneTip).toHaveCount(0);
  await expect(form.getByText(/句末用句号/)).toHaveCount(0);
  await toneHelp.hover();
  await expect(toneHelp).toHaveAttribute("aria-expanded", "true");
  await expect(toneTip).toBeVisible();
  await expect(toneTip).toContainText("句末用句号");
  await page.keyboard.press("Escape");
  await expect(toneTip).toHaveCount(0);
  await expect(toneHelp).toHaveAttribute("aria-expanded", "false");
  // 点击固定，移开鼠标不关闭，按 Esc 关闭
  await toneHelp.click();
  await expect(toneTip).toBeVisible();
  await page.mouse.move(10, 10);
  await page.waitForTimeout(220);
  await expect(toneTip).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(toneTip).toHaveCount(0);
  await expect(form.getByTestId("plugin-setting-tone")).toHaveAttribute("data-value", "随意");
  await expect(form.getByTestId("plugin-setting-greeting")).toHaveValue("你好");
  // secret 在分组“账号”里、遮住（密码框），只说没填
  const group = form.locator('[data-testid="plugin-settings-group"][data-group="account"]');
  await expect(group).toContainText("账号");
  await expect(group.getByTestId("plugin-setting-token")).toHaveAttribute("type", "password");
  await expect(group.getByTestId("plugin-setting-token-state")).toHaveText("没填");
  // 第三方插件：标出这些字是它写的
  await expect(form.getByTestId("plugin-settings-form-source")).toContainText("hello");
  // 排列：表单 → 自动化的位置（空着）→ 第三方原来的设置
  const order = await page.getByTestId("plugin-settings").evaluate((root) => {
    const at = (id: string) => [...root.querySelectorAll("[data-testid]")].findIndex((el) => el.getAttribute("data-testid") === id);
    return [at("plugin-settings-form"), at("plugin-automations-slot"), at("remote-plugin-settings")];
  });
  expect(order[0]).toBeGreaterThanOrEqual(0);
  expect(order[0]).toBeLessThan(order[1]);
  expect(order[1]).toBeLessThan(order[2]);
  await expect(page.getByTestId("plugin-automations-slot")).toBeHidden();
  // 没改的时候不能存
  await expect(form.getByTestId("plugin-settings-save")).toBeDisabled();
  await screenshot(page, { path: testInfo.outputPath("plugin-settings-form.png"), animations: "disabled" });
});

test("a failing settings test saves nothing and says why; a working one saves", async ({ page }) => {
  await openSettings(page, "hello", [HELLO], { hello: { form: FORM, reject: REJECT } });
  const form = page.getByTestId("plugin-settings-form");
  await form.getByTestId("plugin-setting-tone").click();
  await page.getByRole("option", { name: "正式" }).click();
  await expect(form.getByTestId("plugin-setting-tone")).toHaveAttribute("data-value", "正式");
  await form.getByTestId("plugin-setting-token").fill("wrong");
  await form.getByTestId("plugin-settings-save").click();
  const error = form.getByTestId("plugin-settings-form-error");
  await expect(error).toHaveAttribute("data-kind", "test");
  await expect(error).toContainText("口令不对");
  // 什么都没存：口令还是“没填”，改的还在、能再存
  await expect(form.getByTestId("plugin-setting-token-state")).toHaveText("没填");
  await expect(form.getByTestId("plugin-settings-save")).toBeEnabled();
  // 回到插件页再进来：语气还是原来的（没存）
  await page.getByTestId("plugin-settings-button").click();
  await page.getByTestId("plugin-settings-button").click();
  await expect(form.getByTestId("plugin-setting-tone")).toHaveAttribute("data-value", "随意");

  // 换一个能用的：存上，口令显示“已存”，输入框空了（不回显）
  await form.getByTestId("plugin-setting-tone").click();
  await page.getByRole("option", { name: "正式" }).click();
  await form.getByTestId("plugin-setting-token").fill("right");
  await form.getByTestId("plugin-settings-save").click();
  await expect(form.getByTestId("plugin-settings-form-error")).toHaveCount(0);
  await expect(form.getByTestId("plugin-setting-token-state")).toHaveText("已存");
  await expect(form.getByTestId("plugin-setting-token")).toHaveValue("");
  await expect(form.getByTestId("plugin-setting-tone")).toHaveAttribute("data-value", "正式");
  await expect(form.getByTestId("plugin-settings-save")).toBeDisabled();
});

test("a plugin that cannot run right now saves without the test and says so", async ({ page }) => {
  await openSettings(page, "hello", [HELLO], { hello: { form: FORM, reject: REJECT, offline: true } });
  const form = page.getByTestId("plugin-settings-form");
  // wrong 在测试里过不了，但插件没在运行、这次不试：存下了，说一句
  await form.getByTestId("plugin-setting-token").fill("wrong");
  await form.getByTestId("plugin-settings-save").click();
  await expect(form.getByTestId("plugin-settings-form-untested")).toContainText("没法先试，已经存下");
  await expect(form.getByTestId("plugin-settings-form-error")).toHaveCount(0);
  await expect(form.getByTestId("plugin-setting-token-state")).toHaveText("已存");
});

test("when the plugin says a secret no longer works, the form asks to log in again", async ({ page }) => {
  // i18n-ignore-start：插件给的原因
  const expired = { ...FORM, secrets: { token: { set: true, invalid: "口令过期了" } } };
  // i18n-ignore-end
  await openSettings(page, "hello", [HELLO], { hello: { form: expired } });
  const form = page.getByTestId("plugin-settings-form");
  const banner = form.getByTestId("plugin-settings-relogin");
  await expect(banner).toHaveAttribute("data-field", "token");
  await expect(banner).toContainText("口令过期了");
  await banner.getByTestId("plugin-settings-relogin-button").click();
  await expect(form.getByTestId("plugin-setting-token")).toBeFocused();
  await form.getByTestId("plugin-setting-token").fill("fresh");
  await form.getByTestId("plugin-settings-save").click();
  await expect(form.getByTestId("plugin-settings-relogin")).toHaveCount(0);
  await expect(form.getByTestId("plugin-setting-token-state")).toHaveText("已存");
});

test("show_if, required, numbers and the 'more' fold", async ({ page }) => {
  await openSettings(page, "farm", [FARM], { farm: { form: FARM_FORM } });
  const form = page.getByTestId("plugin-settings-form");
  // 游客：登录信息不显示；“提前几分钟”收在“更多”里
  await expect(form.locator('[data-field="cookie"]')).toHaveCount(0);
  await expect(form.locator('[data-field="minutes"]')).toHaveCount(0);
  await form.getByTestId("plugin-settings-more").click();
  await expect(form.locator('[data-field="minutes"]')).toBeVisible();
  await expect(form.locator('[data-field="minutes"]')).toContainText("范围 0 到 60");
  await expect(form.getByTestId("plugin-setting-minutes")).toHaveAttribute("max", "60");
  await form.getByTestId("plugin-setting-minutes-help").hover();
  await expect(form.getByTestId("plugin-setting-minutes-help-content")).toContainText("调大了提醒得早");
  await page.keyboard.press("Escape");
  // 换成账号：登录信息出来了，必填，没填存不上
  await form.getByTestId("plugin-setting-mode").click();
  await page.getByRole("option", { name: "account" }).click();
  await expect(form.locator('[data-field="cookie"]')).toHaveAttribute("data-required", "true");
  await expect(form.getByTestId("plugin-setting-cookie-required")).toBeVisible();
  await form.getByTestId("plugin-setting-auto").click();
  await form.getByTestId("plugin-settings-save").click();
  await expect(form.getByTestId("plugin-setting-cookie-error")).toBeVisible();
  await form.getByTestId("plugin-setting-cookie").fill("c-1");
  await form.getByTestId("plugin-settings-save").click();
  await expect(form.getByTestId("plugin-setting-cookie-error")).toHaveCount(0);
  await expect(form.getByTestId("plugin-setting-cookie-state")).toHaveText("已存");
  await expect(form.getByTestId("plugin-setting-auto")).toHaveAttribute("aria-checked", "true");
});

// 以前这里查“还在老宿主里的内置插件没有表单、设置照旧”（最后一个是英雄联盟）。第 4 步 8d-2b 英雄联盟也搬上插件桥，老宿主里一个
// 内置插件都没有了：改查它搬过来以后——表单照清单画（“三选一时看画面”），“操作客户端”那一节照旧接在下面（8d-3 起偏好搬进插件
// 自己的 App 页 ui://lol/control，这一节只剩去那一页的一行，plugins/lol/e2e/lol-control.spec.ts 查）。
test("the last built-in plugin to move (League of Legends) gets the manifest's form; its client-control entry stays below", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-lol-open").click();
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-settings")).toBeVisible();
  const form = page.getByTestId("plugin-settings-form");
  await expect(form).toHaveCount(1);
  await expect(form.locator('[data-testid="plugin-setting-row"][data-field="watch_augments"]')).toHaveAttribute("data-kind", "boolean");
  // 去操作客户端那一页的入口（清单 `[[settings.pages]]`，第 4 步 8e 起是通用的；以前是外壳里英雄联盟自己的那一行）
  const entry = page.getByTestId("plugin-settings").locator('[data-testid="plugin-settings-page"][data-uri="ui://lol/control"]');
  await expect(entry).toContainText("操作客户端");
  await expect(entry).toContainText("照 LeagueAkari");
  await expect(entry.getByTestId("plugin-settings-page-open")).toBeVisible();
});
