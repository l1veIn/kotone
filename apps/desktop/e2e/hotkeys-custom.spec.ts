// 「设置 → 热键」“自己加的”那一组（ADR 040 第 3 期；ADR 063：热键只剩两种）——“加一个热键”就地展开表单，只有两种：
// 叫{名字}（可以带一句话，就是快捷指令；不带就是又一个呼叫键）、运行一条自动化（按一下 / 按住）。录键，保存；运行自动化那行
// 写自动化的名字，按住的标“按住”；按不了的（权限里设成禁止 / 每次问）写原因。0.2.0 以前加的“调一个工具”只能删。
// 停下热键和 Esc 是固定的系统键，标“固定”。
// 浏览器预览里的后端是 ipc/hotkeysMock.ts（照 hotkey_bind.rs / hotkey_custom.rs 写）；真正的规矩在 Rust 里有单元测试。
import { expect, test, type Page } from "@playwright/test";
import { openSettingsTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

type Binding = {
  key: string; id?: string; command?: string; say?: string; automation?: string; press?: string; tool?: string;
  args?: Record<string, unknown>; label?: string; when?: string;
};
const table = (page: Page) => page.evaluate(async () =>
  ((await import("/src/lib/ipc/browserMock.ts")).getSettings()).then((s) => s.hotkeys.bindings as Binding[]));
const entry = async (page: Page, id: string) => (await table(page)).find((b) => b.id === id);

async function open(page: Page) {
  await page.goto("/#/settings?onboarding=never");
  await openSettingsTab(page, "hotkeys");
}

async function startAdding(page: Page) {
  await page.getByTestId("hotkeys-add").click();
  const form = page.getByTestId("custom-hotkey-form");
  await expect(form).toBeVisible();
  return form;
}

async function setKey(page: Page, key: string) {
  await page.getByTestId("custom-key").fill(key);
  await expect(page.getByTestId("custom-key-conflict")).toHaveCount(0);
}

async function pick(page: Page, testid: string, option: string) {
  await page.getByTestId(testid).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

test("manual bindings hide event-only plugin handlers and keep explicit multi-trigger actions", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await page.addInitScript(() => {
    const event = { event: ["game.offer"], enabled: true };
    const item = (id: string, name: string, on: typeof event | null, hotkey: boolean) => ({
      id: "game." + id, name, on, action: { kind: "program", source: "return true" },
      instance: { plugin: "game", automation: id, enabled: true, fields: [], values: {}, changed: [],
        hotkey: hotkey ? { press: "tap" } : null },
      params: [], tools: [], createdAtMs: 0, updatedAtMs: 0,
    });
    Object.assign(window, {
      __kotonePluginAutomationSeed: [
        item("pick", "仅事件处理", event, false),
        item("scan", "单次识别", null, true),
        item("both", "热键和事件", event, true),
      ],
      __kotoneAutomationSeed: [{ name: "自定义兼用", source: "return true", on: event }],
    });
  });
  await open(page);
  async function chooseScan(selector: string) {
    await page.getByTestId(selector).click();
    await expect(page.getByRole("option", { name: "仅事件处理" })).toHaveCount(0);
    await expect(page.getByRole("option", { name: "热键和事件" })).toBeVisible();
    await expect(page.getByRole("option", { name: "自定义兼用" })).toBeVisible();
    await page.getByRole("option", { name: "单次识别" }).click();
    await expect(page.getByTestId(selector)).toContainText("单次识别");
  }
  await startAdding(page);
  await page.getByTestId("custom-kind-automation").click();
  await chooseScan("custom-automation");
  await page.getByTestId("custom-cancel").click();
  await page.getByTestId("radial-editor-sector-0").click();
  await page.getByTestId("radial-kind-automation").click();
  await chooseScan("radial-automation-select");
});

/** 把一条热键直接放进表里（她或外部 Agent 经 settings.update 写的、0.2.0 以前留下的）。真窗口里各窗口收到
 * kotone://settings-changed 刷新设置，这里直接放进界面的设置。 */
async function putBinding(page: Page, binding: Binding, rules: Record<string, string> = {}) {
  await page.evaluate(async ([binding, rules]) => {
    const [ipc, { settingsStore }] = await Promise.all([import("/src/lib/ipc.ts"), import("/src/lib/stores/ui.ts")]);
    const current = await ipc.getSettings();
    settingsStore.set(await ipc.updateSettings({
      agent: { permissions: { mode: "default", rules } },
      hotkeys: { bindings: [...current.hotkeys.bindings, binding] },
    } as never));
  }, [binding, rules] as const);
}

test("“加一个热键” offers exactly two kinds: call her (with a line) and run an automation", async ({ page }, testInfo) => {
  await open(page);
  await expect(page.getByTestId("hotkeys-add")).toHaveText("加一个热键");
  const form = await startAdding(page);
  const kinds = form.getByRole("radiogroup", { name: "做什么" }).getByRole("radio");
  await expect(kinds).toHaveCount(2);
  await expect(kinds.nth(0)).toHaveAttribute("data-testid", "custom-kind-say");
  await expect(kinds.nth(0)).toHaveText("叫琴音");
  await expect(kinds.nth(1)).toHaveAttribute("data-testid", "custom-kind-automation");
  await expect(kinds.nth(1)).toHaveText("运行一条自动化");
  await expect(page.getByTestId("custom-kind-tool")).toHaveCount(0);
  await expect(page.getByTestId("custom-kind-page")).toHaveCount(0);
  await page.getByTestId("custom-kind-automation").click();
  await expect(page.getByRole("radiogroup", { name: "怎么按" }).getByRole("radio")).toHaveText(["按一下", "按住"]);
  await screenshot(form, { path: testInfo.outputPath("custom-hotkey-form.png"), animations: "disabled" });
});

test("add a quick command, a tap and a hold automation; the automation rows say which automation", async ({ page }) => {
  await open(page);
  // 叫她带一句话（快捷指令）：默认就是这一种
  let form = await startAdding(page);
  await expect(page.getByTestId("custom-kind-say")).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("custom-save")).toBeDisabled();
  await page.getByTestId("custom-say").fill("帮我看看队友说了什么");
  await setKey(page, "F8");
  await expect(page.getByTestId("custom-save")).toHaveText("保存");
  await page.getByTestId("custom-save").click();
  await expect(form).toHaveCount(0);
  await expect(page.getByTestId("hotkeys-row-custom.qm-1")).toContainText("快捷指令「帮我看看队友说了什么」");
  expect(await entry(page, "qm-1")).toEqual({ key: "F8", command: "kotone.call", say: "帮我看看队友说了什么", id: "qm-1" });
  await expect(page.getByTestId("hotkey-status-custom.qm-1")).toHaveText("当前生效：F8");

  // 运行自动化（按一下）：选一个已保存的、填它的入参
  form = await startAdding(page);
  await page.getByTestId("custom-kind-automation").click();
  await expect(page.getByTestId("custom-press-tap")).toHaveAttribute("aria-checked", "true");
  await pick(page, "custom-automation", "界面示例：连按某键");
  await form.getByLabel("次数").fill("5");
  await form.getByLabel("次数").blur();
  await page.getByTestId("custom-label").fill("连发");
  await setKey(page, "F9");
  await page.getByTestId("custom-save").click();
  await expect(form).toHaveCount(0);
  expect(await entry(page, "qm-2")).toEqual({ key: "F9", automation: "preview-auto-1", args: { times: 5 }, press: "tap", label: "连发", id: "qm-2" });
  await expect(page.getByTestId("hotkeys-row-custom.qm-2")).toContainText("连发");
  await expect(page.getByTestId("hotkeys-detail-custom.qm-2")).toHaveText("运行自动化「界面示例：连按某键」");
  await expect(page.getByTestId("hotkeys-press-custom.qm-2")).toHaveCount(0);

  // 运行自动化（按住）：那一行标“按住”；改名字时按住留着
  form = await startAdding(page);
  await page.getByTestId("custom-kind-automation").click();
  await pick(page, "custom-automation", "界面示例：连按某键");
  await page.getByTestId("custom-press-hold").click();
  await expect(page.getByTestId("custom-press-hint")).toContainText("wait_release()");
  await setKey(page, "F10");
  await page.getByTestId("custom-save").click();
  await expect(form).toHaveCount(0);
  expect(await entry(page, "qm-3")).toMatchObject({ key: "F10", automation: "preview-auto-1", press: "hold" });
  await expect(page.getByTestId("hotkeys-press-custom.qm-3")).toHaveText("按住");
  await page.getByTestId("hotkeys-edit-custom.qm-3").click();
  const edit = page.getByTestId("hotkeys-row-custom.qm-3").getByTestId("custom-hotkey-form");
  await expect(edit.getByTestId("custom-press-hold")).toHaveAttribute("aria-checked", "true");
  await edit.getByTestId("custom-label").fill("按住说话");
  await edit.getByTestId("custom-save").click();
  await expect(edit).toHaveCount(0);
  expect(await entry(page, "qm-3")).toMatchObject({ label: "按住说话", press: "hold" });

  // 运行的自动化删了：那一行说清楚
  await page.evaluate(async () => {
    const [{ saveCustomHotkey }, { settingsStore }] = await Promise.all([import("/src/lib/ipc.ts"), import("/src/lib/stores/ui.ts")]);
    settingsStore.set(await saveCustomHotkey({ key: "", automation: "gone" }));
  });
  await expect(page.getByTestId("hotkeys-detail-custom.qm-4")).toContainText("已经删了（gone）");

  // 删一条
  await page.getByTestId("hotkeys-remove-custom.qm-1").click();
  await expect(page.getByTestId("hotkeys-row-custom.qm-1")).toHaveCount(0);
  expect(await entry(page, "qm-1")).toBeUndefined();
});

test("calling her without a line adds one more call key", async ({ page }) => {
  await open(page);
  await startAdding(page);
  await expect(page.getByTestId("custom-say-hint")).toContainText("不写就是又一个呼叫键");
  await page.getByTestId("custom-key").fill("F7");
  await expect(page.getByTestId("custom-save")).toBeEnabled();
  await page.getByTestId("custom-save").click();
  await expect(page.getByTestId("custom-hotkey-form")).toHaveCount(0);
  const calls = (await table(page)).filter((b) => b.command === "kotone.call" && !("say" in b));
  expect(calls.map((b) => b.key)).toEqual(["Ctrl+Backquote", "F7"]);
  await expect(page.getByTestId("hotkeys-row-kotone.call~2")).toBeVisible();
});

test("an automation hotkey can't run when automation.run is blocked; a key that clashes can't be saved", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await putBinding(page, { key: "F11", automation: "preview-auto-1", id: "auto" }, { "automation.run": "deny" });
  await openSettingsTab(page, "hotkeys");
  await expect(page.getByTestId("hotkeys-blocked-custom.auto")).toContainText("用户设置为禁止");
  await expect(page.getByTestId("hotkey-status-custom.auto")).toContainText("用户设置为禁止");
  // 撞上别的热键：说和谁撞了，不让存
  await startAdding(page);
  await page.getByTestId("custom-say").fill("集合");
  await page.getByTestId("custom-key").fill("Ctrl+Backquote");
  await expect(page.getByTestId("custom-key-conflict")).toContainText("呼叫键");
  await expect(page.getByTestId("custom-save")).toBeDisabled();
  await page.getByTestId("custom-cancel").click();
  await expect(page.getByTestId("custom-hotkey-form")).toHaveCount(0);
});

test("a tool hotkey left from before 0.2.0 can only be removed; one that asks can't run (no confirming on the hotkey any more)", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await putBinding(page, { key: "F11", tool: "settings.update", args: { patch: { language: "en" } }, id: "ext" });
  await openSettingsTab(page, "hotkeys");
  const row = page.getByTestId("hotkeys-row-custom.ext");
  await expect(row).toContainText("调用 settings.update");
  await expect(page.getByTestId("hotkeys-edit-custom.ext")).toHaveCount(0);
  await expect(page.getByTestId("hotkeys-confirm-custom.ext")).toHaveCount(0);
  await expect(page.getByTestId("hotkeys-blocked-custom.ext")).toContainText("热键上没法每次问，去「设置 → 权限」里改成允许");
  await page.getByTestId("hotkeys-remove-custom.ext").click();
  await expect(row).toHaveCount(0);
  // 新加的“调一个工具”“打开一个页面”不收
  const refused = await page.evaluate(async () => {
    const { saveCustomHotkey } = await import("/src/lib/ipc.ts");
    const errors: string[] = [];
    for (const entry of [{ key: "F5", tool: "music" }, { key: "F6", page: "ui://kotone/settings/models" }]) {
      try { await saveCustomHotkey(entry as never); } catch (error) { errors.push(String(error)); }
    }
    return errors;
  });
  expect(refused).toHaveLength(2);
  for (const error of refused) expect(error).toContain("热键只能叫她或者运行一条自动化");
});

// 8d-2b 审查：0.2.0 以前直接绑在英雄联盟一键喊话 lol.shout 上的热键（带 side / channel）：英雄联盟搬上插件桥以后清单不给自动化，
// 以前绑的照旧能按——热键页不写原因（不说“没有 lol.shout 这个工具”），登记在键上；照旧只能删
test("a hotkey bound straight to lol.shout before 0.2.0 still works", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await putBinding(page, {
    key: "Ctrl+F8", tool: "lol.shout", args: { what: "records", side: "ally", channel: "all" }, id: "shout", when: "game:lol",
  });
  await openSettingsTab(page, "hotkeys");
  const row = page.getByTestId("hotkeys-row-custom.shout");
  await expect(row).toContainText("调用 lol.shout");
  await expect(page.getByTestId("hotkeys-blocked-custom.shout")).toHaveCount(0);
  await expect(row).not.toContainText("没有 lol.shout");
  await expect(row).not.toContainText("找不到工具");
  await expect(page.getByTestId("hotkeys-edit-custom.shout")).toHaveCount(0);
  expect((await entry(page, "shout"))?.args).toEqual({ what: "records", side: "ally", channel: "all" });
});

test("the stop hotkey and Esc are marked fixed", async ({ page }) => {
  await open(page);
  await expect(page.getByTestId("hotkeys-fixed-kotone.stop")).toHaveText("固定");
  await expect(page.getByTestId("hotkeys-fixed-escape")).toHaveText("固定");
  await expect(page.getByTestId("hotkeys-row-kotone.stop")).toHaveAttribute("data-fixed", "true");
  await expect(page.getByTestId("hotkeys-row-kotone.call")).toHaveAttribute("data-fixed", "false");
  await expect(page.getByTestId("hotkeys-fixed-kotone.call")).toHaveCount(0);
  // 停下热键能改键（不能删）
  await expect(page.getByTestId("hotkey-input-kotone.stop")).toBeVisible();
  await expect(page.getByTestId("hotkeys-remove-kotone.stop")).toHaveCount(0);
});
