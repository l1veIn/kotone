import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { bundledInstance } from "./bundledInstance.cjs";
import { screenshot } from "./screenshot.cjs";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

// ADR 067 第 2 期：插件带的自动化（实例）。拿插件桥的例子 `hello` 带的那条（crates/kotone-plugin/examples/hello/automations/
// greet-aloud.luau，一个 enum 参数）。浏览器预览：页面加载前放 `window.__kotonePluginAutomationSeed`——后端 `automation_get` 给的样子，
// 就是 Rust 测试 hellos_instance_matches_the_ui_sample 比对的那份样本（automation-instance.json），不手抄；hello 这个服务器放
// `window.__kotoneMcpSeed`（插件页从 mcp.json 进来）。迁移、复制、权限的真规矩在 Rust 测试里（apps/desktop/src-tauri/src/automation/
// bundled/tests.rs、crates/kotone-script）。
// - 「自动化」页按插件分组、插件页「设置」里“这个插件带的自动化”都看得到同一条，能开关、能用设置那套表单调参数；
// - 点“看源码”读到整个 .luau 文件；
// - “改源码”：编辑器里写明会复制，改了程序存下就是一条普通自动化，标“不再跟着插件更新”，原来那条关掉；
// - 插件升级重置了参数的写一行字；第三方插件带的、要允许工具的写“要先在权限里允许”；
// - 删掉插件时问要不要留下复制出来的那些，默认留下。

const SAMPLE = JSON.parse(readFileSync(join(repo, "crates", "kotone-plugin", "examples", "hello", "automation-instance.json"), "utf8"));
// i18n-ignore-start：hello 插件的字（插件自己写的）
const HELLO = {
  id: "hello", entry: { command: "hello.exe" }, trusted: true, status: "connected",
  kotoneManifest: { source: "server" },
  tools: [{ name: "greet", readOnly: true, title: "打个招呼" }],
};
// i18n-ignore-end

async function seed(page: Page, instances: unknown[], copies: unknown[] = []) {
  await page.addInitScript(({ servers, instances, copies }) => {
    (window as unknown as Record<string, unknown>).__kotoneMcpSeed = servers;
    (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = instances;
    (window as unknown as Record<string, unknown>).__kotoneAutomationSeed = copies;
  }, { servers: [HELLO], instances, copies });
  await page.setViewportSize({ width: 1180, height: 1000 });
}

async function openLibrary(page: Page) {
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-automation").click();
  await page.getByTestId("automation-nav-rules").click();
  return page.getByTestId("automation-page");
}

async function openPluginSettings(page: Page) {
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "hello");
  await page.getByTestId("plugin-settings-button").click();
}

test("hello's automation shows up grouped by plugin and on the plugin page; it toggles and takes params", async ({ page }, testInfo) => {
  await seed(page, [SAMPLE]);
  const automation = await openLibrary(page);
  // 「自动化」页：不在普通列表里，在“插件带的自动化”里按插件分组
  await expect(automation.locator('[data-testid="automation-item"][data-automation-id="hello.greet-aloud"]')).toHaveCount(0);
  const group = automation.locator('[data-testid="automation-plugin-group"][data-plugin="hello"]');
  await expect(group).toContainText("0.1.0");
  const item = group.locator('[data-testid="plugin-automation"][data-automation-id="hello.greet-aloud"]');
  await expect(item).toContainText("打完招呼告诉你一声");
  await expect(item).toHaveAttribute("data-enabled", "true");
  await expect(item.getByTestId("plugin-automation-values")).toContainText("怎么告诉你：say");
  // 关掉、再打开
  await item.getByTestId("plugin-automation-toggle").click();
  await expect(item).toHaveAttribute("data-enabled", "false");
  await item.getByTestId("plugin-automation-toggle").click();
  await expect(item).toHaveAttribute("data-enabled", "true");
  // 调参数：和插件设置同一个表单
  await item.getByTestId("plugin-automation-params-toggle").click();
  const params = item.getByTestId("plugin-automation-params");
  await expect(params.locator('[data-field="how"]')).toHaveAttribute("data-kind", "enum");
  await expect(params.getByTestId("plugin-setting-how-help-content")).toHaveCount(0);
  await params.getByTestId("plugin-setting-how-help").hover();
  await expect(params.getByTestId("plugin-setting-how-help-content")).toContainText("只在聊天里记一行");
  await page.keyboard.press("Escape");
  await expect(params.getByTestId("plugin-setting-how-help-content")).toHaveCount(0);
  await params.getByTestId("plugin-setting-how").click();
  await page.getByRole("option", { name: "line" }).click();
  await params.getByTestId("plugin-settings-save").click();
  await expect(item.getByTestId("plugin-automation-values")).toContainText("怎么告诉你：line");
  // 看源码：整个 .luau 文件
  await item.getByTestId("plugin-automation-source-toggle").click();
  const source = item.getByTestId("plugin-automation-source");
  await expect(source).toContainText("--[[kotone");
  await expect(source).toContainText('line("hello 打了个招呼")');
  await screenshot(page, { path: testInfo.outputPath("plugin-automations-library.png"), animations: "disabled" });

  // 插件页「设置」里同一条（调过的参数在）
  await openPluginSettings(page);
  const onPlugin = page.getByTestId("plugin-automations");
  await expect(page.getByTestId("plugin-automations-slot")).toBeVisible();
  const same = onPlugin.locator('[data-testid="plugin-automation"][data-automation-id="hello.greet-aloud"]');
  await expect(same.getByTestId("plugin-automation-values")).toContainText("怎么告诉你：line");
  await expect(same.getByTestId("plugin-automation-edit")).toHaveCount(0);
  await same.getByTestId("plugin-automation-toggle").click();
  await expect(same).toHaveAttribute("data-enabled", "false");
  await same.getByTestId("plugin-automation-params-toggle").click();
  const form = same.getByTestId("plugin-automation-params");
  await form.getByTestId("plugin-setting-how").click();
  await page.getByRole("option", { name: "say" }).click();
  await form.getByTestId("plugin-settings-save").click();
  await expect(same.getByTestId("plugin-automation-values")).toContainText("怎么告诉你：say");
  await screenshot(page, { path: testInfo.outputPath("plugin-automations-plugin-page.png"), animations: "disabled" });
  // 回到「自动化」页：直达触发规则，开关和参数是同一份
  await page.getByTestId("plugin-automations-open").click();
  await expect(page.getByTestId("automation-nav-rules")).toHaveAttribute("aria-current", "page");
  const back = page.locator('[data-testid="plugin-automation"][data-automation-id="hello.greet-aloud"]');
  await expect(back).toHaveAttribute("data-enabled", "false");
  await expect(back.getByTestId("plugin-automation-values")).toContainText("怎么告诉你：say");
});

test("editing its source makes an ordinary copy that no longer follows the plugin, and turns the instance off", async ({ page }) => {
  await seed(page, [SAMPLE]);
  const automation = await openLibrary(page);
  const item = automation.locator('[data-testid="plugin-automation"][data-automation-id="hello.greet-aloud"]');
  await item.getByTestId("plugin-automation-edit").click();
  const editor = automation.getByTestId("automation-editor");
  await expect(editor.getByTestId("automation-editor-fork-note")).toContainText("不再跟着插件更新");
  await editor.getByTestId("automation-source-toggle").click();
  // 不改程序就存：界面先拦下，说在列表里开关、调参数（给你看的话不带工具名；带工具名的那句只回给她和外部 Agent）
  await editor.getByTestId("automation-save").click();
  await expect(editor).toContainText("程序没改。只想开关、调参数，在列表里改就行");
  await expect(editor).not.toContainText("automation.set_params");
  await editor.getByTestId("automation-source").fill('say("我自己改的")');
  await editor.getByTestId("automation-save").click();
  await expect(editor).toHaveCount(0);
  const copy = automation.locator('[data-testid="automation-item"]').filter({ hasText: "打完招呼告诉你一声" });
  await expect(copy).toHaveCount(1);
  await expect(copy.getByTestId("automation-item-forked")).toHaveText("不再跟着插件更新");
  await expect(copy.getByTestId("automation-item-update")).toHaveCount(0);
  await expect(item.getByTestId("plugin-automation-update")).toHaveCount(0);
  await expect(item).toHaveAttribute("data-enabled", "false");
});

test("only an exact source and declared older plugin version get an update notice", async ({ page }) => {
  const item = structuredClone(SAMPLE);
  const note = "可以只在聊天记录里显示。";
  item.instance.pluginVersion = "0.2.1";
  item.instance.update = { from: ["0.2.0", "0.2.1"], note };
  const origin = { plugin: "hello", automation: "greet-aloud", pluginVersion: "0.2.0" };
  const copy = { name: item.name, source: item.action.source };
  await seed(page, [item], [
    { ...copy, name: "我的招呼", forkedFrom: origin },
    { ...copy, forkedFrom: { ...origin, plugin: "hello-other" } },
    { ...copy, forkedFrom: { ...origin, automation: "greet" } },
    { ...copy, forkedFrom: { ...origin, pluginVersion: "0.2.1" } },
    { ...copy, forkedFrom: { ...origin, pluginVersion: "0.1.0" } },
    copy, // 同名、同源码的独立规则没有复制记录，不能推测关联。
  ]);
  const automation = await openLibrary(page);
  await expect(automation.getByTestId("automation-item-forked")).toHaveCount(5);
  await expect(automation.getByTestId("automation-item-update")).toHaveCount(1);
  const notice = automation.getByTestId("automation-item").filter({ hasText: "我的招呼" }).getByTestId("automation-item-update");
  await expect(notice).toContainText("原版有更新（插件 0.2.1）");
  await expect(notice).toContainText(note);
  await expect(notice).toContainText("可以继续用副本");
  await expect(notice).toContainText("先关闭副本");
  await expect(notice.getByRole("button", { name: "查看原版" })).toBeVisible();
  await openPluginSettings(page);
  await expect(page.getByTestId("plugin-automations").getByTestId("plugin-automation-update")).toContainText(note);
});

test("viewing the localized item alert update finds the disabled original without enabling it", async ({ page }) => {
  const item = bundledInstance(join(repo, "plugins", "lol", "automations", "enemy-item.luau"),
    { id: "lol", name: "英雄联盟", version: "0.2.1" }, { enabled: false });
  await page.addInitScript(() => localStorage.setItem("PARAGLIDE_LOCALE", "en"));
  await seed(page, [item], [{
    name: "My custom build", source: 'line("custom")',
    forkedFrom: { plugin: "lol", automation: "enemy-item", pluginVersion: "0.2.0" },
  }]);
  const automation = await openLibrary(page);
  const original = automation.locator('[data-testid="plugin-automation"][data-automation-id="lol.enemy-item"]');
  const originalNote = original.getByTestId("plugin-automation-update");
  await expect(original).toHaveAttribute("data-enabled", "false");
  await expect(originalNote).toContainText("custom nicknames");
  await automation.getByTestId("automation-filter-mine").click();
  await automation.getByTestId("automation-rules-search").fill("My custom build");
  await expect(original).toHaveCount(0);
  const notice = automation.getByTestId("automation-item-update");
  await expect(notice).toContainText("Item alerts");
  await expect(notice).toContainText("custom nicknames");
  await expect(notice).toContainText("turn off your copy");
  await notice.getByRole("button", { name: "View original" }).click();
  await expect(original).toBeFocused();
  await expect(originalNote).toBeInViewport();
  await expect(original.getByTestId("plugin-automation-toggle")).not.toBeChecked();
  await expect(original).toHaveAttribute("data-enabled", "false");
  await expect(automation.getByTestId("automation-editor")).toHaveCount(0);
  await expect(automation.getByTestId("automation-item").filter({ hasText: "My custom build" })).toHaveCount(1);
});

test("a reset after an upgrade and a third-party plugin that still needs permission each get a line", async ({ page }) => {
  const upgraded = structuredClone(SAMPLE);
  upgraded.instance.pluginVersion = "0.2.0";
  upgraded.instance.notice = { version: "0.2.0", params: ["怎么告诉你"] };
  upgraded.instance.blocked = "needsPermission";
  upgraded.on.enabled = false;
  await seed(page, [upgraded]);
  const automation = await openLibrary(page);
  const item = automation.locator('[data-testid="plugin-automation"][data-automation-id="hello.greet-aloud"]');
  await expect(item.getByTestId("plugin-automation-notice")).toHaveText("插件升级到 0.2.0 以后，「怎么告诉你」对不上新版本，已恢复默认");
  await expect(item).toHaveAttribute("data-blocked", "needsPermission");
  await expect(item.getByTestId("plugin-automation-blocked")).toContainText("要先在权限里允许");
  // 调一次参数，那行字就没了
  await item.getByTestId("plugin-automation-params-toggle").click();
  const params = item.getByTestId("plugin-automation-params");
  await params.getByTestId("plugin-setting-how").click();
  await page.getByRole("option", { name: "line" }).click();
  await params.getByTestId("plugin-settings-save").click();
  await expect(item.getByTestId("plugin-automation-notice")).toHaveCount(0);
});

// ADR 070 第 2 期：插件关着时它带的自动化在「自动化」页灰掉、写明插件关着（热键也不登记，Rust 测试 plugin_off_frees_the_key）；
// 参数的字里的“{名字}”换成她现在的名字（语音输入的“让{名字}知道我发了什么”）。
test("a plugin that is off greys its automations out; {名字} in a param becomes her name", async ({ page }) => {
  const off = structuredClone(SAMPLE);
  off.instance.blocked = "pluginOff";
  off.instance.fields[0].description = "开着：卡片上那一句也告诉{名字}"; // i18n-ignore：插件写的字
  await seed(page, [off]);
  const automation = await openLibrary(page);
  const item = automation.locator('[data-testid="plugin-automation"][data-automation-id="hello.greet-aloud"]');
  await expect(item).toHaveAttribute("data-blocked", "pluginOff");
  await expect(item).toHaveClass(/opacity-60/);
  await expect(item.getByTestId("plugin-automation-blocked")).toContainText("插件关着，它带的自动化不跑");
  await item.getByTestId("plugin-automation-params-toggle").click();
  const params = item.getByTestId("plugin-automation-params");
  await params.getByTestId("plugin-setting-how-help").click();
  await expect(params.getByTestId("plugin-setting-how-help-content")).toHaveText("开着：卡片上那一句也告诉琴音"); // i18n-ignore
  await page.keyboard.press("Escape");
});

test("removing the plugin asks whether to keep the copies, keeping them by default", async ({ page }) => {
  await seed(page, [SAMPLE]);
  const automation = await openLibrary(page);
  await automation.locator('[data-testid="plugin-automation"][data-automation-id="hello.greet-aloud"]').getByTestId("plugin-automation-edit").click();
  const editor = automation.getByTestId("automation-editor");
  await editor.getByTestId("automation-source-toggle").click();
  await editor.getByTestId("automation-source").fill('say("留着的")');
  await editor.getByTestId("automation-save").click();
  await expect(editor).toHaveCount(0);
  await openPluginSettings(page);
  await page.getByTestId("remote-plugin-remove").click();
  const dialog = page.getByTestId("remote-plugin-remove-dialog");
  await expect(dialog.getByTestId("remote-plugin-remove-copies")).toContainText("1 条");
  await expect(dialog.getByTestId("remote-plugin-remove-keep-copies")).toHaveAttribute("data-state", "checked");
  await dialog.getByTestId("remote-plugin-remove-confirm").click();
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
  const library = await (async () => {
    await page.getByTestId("settings-nav-automation").click();
    await page.getByTestId("automation-nav-rules").click();
    return page.getByTestId("automation-page");
  })();
  await expect(library.getByTestId("automation-plugin-section")).toHaveCount(0);
  await expect(library.locator('[data-testid="automation-item"]').filter({ hasText: "打完招呼告诉你一声" })).toHaveCount(1);
});

test("an automation from a plugin that needs a tool allowed says so on the plugin page", async ({ page }) => {
  const waiting = structuredClone(SAMPLE);
  waiting.needsConfirm = true;
  waiting.tools = [{ name: "settings.update", title: "改设置", state: "confirm", reason: "会修改设置" }];
  await seed(page, [waiting]);
  await page.goto("/#/settings?onboarding=never");
  await openPluginSettings(page);
  const item = page.getByTestId("plugin-automations").locator('[data-testid="plugin-automation"][data-automation-id="hello.greet-aloud"]');
  await expect(item.getByTestId("plugin-automation-needs-confirm")).toHaveText("这条要先在权限里允许才会运行");
});
