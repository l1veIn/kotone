// ADR 040：冲突只在后端查一次（游戏配置的聊天键、控制台触发键、Esc 也算，第 1 期）；「设置 → 热键」列出全部热键，
// 热键只在这一页改，别的页面只显示现在的键和“去改”（第 2 期第 3 步，D3）。浏览器预览里的后端是 ipc/hotkeysMock.ts
// （照 kotone_core::hotkey_table / hotkey_table_cmd.rs 写）；真正的规矩在 Rust 里有单元测试。
import { expect, test, type Page } from "@playwright/test";
import { openSettingsTab } from "./nav";
import { fileURLToPath } from "node:url";
import { screenshot } from "./screenshot.cjs";
import { bundledInstance } from "./bundledInstance.cjs";

const mockSettings = (page: Page) => page.evaluate(async () => (await import("/src/lib/ipc/browserMock.ts")).getSettings());

/** 一个带控制台通道的游戏配置（内置配置都不带，ADR 032：没实测的不带），触发键是默认的 F23。 */
async function addConsoleProfile(page: Page) {
  await page.evaluate(async () => {
    const mock = await import("/src/lib/ipc/browserMock.ts");
    await mock.saveProfile({
      id: "dota2", displayName: "Dota 2", processNames: ["dota2.exe"],
      openChatKey: "Enter", sendKey: "Enter", preOpenDelayMs: 20, prePasteDelayMs: 20, preSendDelayMs: 100,
      preferClipboardPaste: false, hotwords: [], consoleChat: { cfgDir: "game/dota/cfg", triggerKey: "F23" },
    });
  });
}

/** 加一条自己加的热键（像「设置 → 热键」的“加一个”那样存进预览后端），界面的设置跟着更新；新的一条 id 是 qm-1、qm-2…… */
async function addCustom(page: Page, entry: Record<string, unknown>) {
  await page.evaluate(async (e) => {
    const [{ saveCustomHotkey }, { settingsStore }] = await Promise.all([import("/src/lib/ipc.ts"), import("/src/lib/stores/ui.ts")]);
    settingsStore.set(await saveCustomHotkey(e as never));
  }, entry);
}

/** 像别的地方（她、别的窗口）改了设置一样：存进预览后端，界面的设置跟着更新。 */
async function patchMock(page: Page, patch: Record<string, unknown>) {
  await page.evaluate(async (p) => {
    const [{ updateSettings }, { settingsStore }] = await Promise.all([import("/src/lib/ipc.ts"), import("/src/lib/stores/ui.ts")]);
    settingsStore.set(await updateSettings(p as never));
  }, patch);
}

test("the call key can't take a game's chat key, the console trigger key or Esc", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await addConsoleProfile(page);
  await openSettingsTab(page, "hotkeys");
  const input = page.getByTestId("hotkey-input-kotone.call");
  for (const [key, conflict] of [
    ["Enter", "《League of Legends》的打开聊天框键"],
    ["Shift+Enter", "《League of Legends》的「所有人」频道键"],
    ["F23", "《Dota 2》的控制台触发键"],
    ["Escape", "Esc"],
  ]) {
    await input.fill(key);
    await input.press("Enter");
    await expect(page.getByText(`呼叫键与${conflict}（${key}）冲突，请换一个`, { exact: true })).toBeVisible();
    expect((await mockSettings(page)).assistant.hotkey, key).toBe("Ctrl+Backquote");
  }
  // 修饰键不同就不冲突：Ctrl+Enter 不是游戏的 Enter
  await input.fill("Ctrl+Enter");
  await input.press("Enter");
  await expect(page.getByTestId("hotkey-status-kotone.call")).toContainText("当前生效：Ctrl+Enter");
  // 后端那一道：绕过界面直接存冲突的键也不让存，说清楚和谁撞了
  // （以前拿语音输入热键 CapsLock 试；语音输入随 ADR 056 删掉了，换成呼叫键现在的键）
  const refused = await page.evaluate(async () => (await import("/src/lib/ipc.ts")).setHotkey("kotone.stop", "Ctrl+Enter").then(() => "", (e: Error) => e.message));
  expect(refused).toBe("「Ctrl+Enter」已经是「呼叫键」的热键：先在「设置 → 热键」把它换掉，或者换一个键。");
});

test("设置 → 热键 lists every hotkey with its source and edits them in place", async ({ page }, testInfo) => {
  await page.goto("/#/settings?onboarding=never");
  await addCustom(page, { key: "F8", say: "集合打小龙" });
  await openSettingsTab(page, "hotkeys");
  const list = page.getByTestId("hotkeys-page");
  // 本体 2 + Esc + 自己加的 1（语音输入的 5 个随 ADR 056 删掉了；“启动 / 停止本地语音识别”随 ADR 063 第 2 期删掉了；
  // 英雄联盟的一键喊话 4 行随第 4 步 8b-3 删掉了：成了英雄联盟自带的自动化，绑键是“运行自动化”）
  await expect(list.locator("[data-testid^='hotkeys-row-']")).toHaveCount(4);
  await expect(page.locator("[data-testid^='hotkeys-row-lol.']")).toHaveCount(0);
  const expectRow = async (id: string, name: string, source: string, key: string) => {
    await expect(page.getByTestId(`hotkeys-row-${id}`), id).toContainText(name);
    await expect(page.getByTestId(`hotkeys-source-${id}`), id).toHaveText(source);
    await expect(page.getByTestId(`hotkey-input-${id}`), id).toHaveValue(key);
  };
  await expectRow("kotone.call", "呼叫键", "Kotone", "Ctrl+Backquote");
  await expectRow("kotone.stop", "停下热键", "Kotone", "Ctrl+Shift+F12");
  await expect(page.getByTestId("hotkeys-row-kotone.speech-toggle")).toHaveCount(0);
  await expect(page.locator("[data-testid^='hotkeys-row-voice-input.']")).toHaveCount(0);
  // 快捷指令搬进了热键表（第 3 期），行 id 是 `custom.<它的 id>`；没起名字时名字就是那句话
  await expectRow("custom.qm-1", "快捷指令「集合打小龙」", "自己加的", "F8");
  // Esc 不能改：只列出来，没有输入框、没有“去改”
  await expect(page.getByTestId("hotkeys-row-escape")).toContainText("取消这次录音");
  await expect(page.getByTestId("hotkeys-key-escape")).toHaveText("Escape");
  await expect(page.getByTestId("hotkeys-row-escape")).toContainText("不能改");
  await expect(page.getByTestId("hotkeys-row-escape").locator("input")).toHaveCount(0);
  await expect(page.locator("[data-testid^='hotkeys-row-game.']")).toHaveCount(0);
  await expect(page.getByTestId("hotkeys-row-legacy-reminder")).toHaveCount(0);
  await expect(list.locator("[data-conflict='true']")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("hotkeys-page.png"), fullPage: true, animations: "disabled" });

  // 在表里改：快捷指令的键（预览把快捷指令的旧字段当存放处），唤醒页跟着显示
  const quick = page.getByTestId("hotkey-input-custom.qm-1");
  await quick.fill("F7");
  await quick.press("Enter");
  await expect(page.getByTestId("hotkey-status-custom.qm-1")).toHaveText("当前生效：F7");
  expect((await mockSettings(page)).hotkeys.bindings.find((b: { id?: string }) => b.id === "qm-1")?.key).toBe("F7");

  // 恢复默认：只有 D4 的默认键有（语音输入的说话键随 ADR 056 删掉了，剩呼叫键和停下热键）
  await openSettingsTab(page, "hotkeys");
  await expect(page.getByTestId("hotkeys-reset-kotone.call")).toHaveCount(0);
  const call = page.getByTestId("hotkey-input-kotone.call");
  await call.fill("Alt+F8");
  await call.press("Enter");
  await expect(page.getByTestId("hotkey-status-kotone.call")).toHaveText("当前生效：Alt+F8");
  await page.getByTestId("hotkeys-reset-kotone.call").click();
  await expect(page.getByText("呼叫键恢复成默认的 Ctrl + ~", { exact: true })).toBeVisible();
  await expect(call).toHaveValue("Ctrl+Backquote");
  const saved = await mockSettings(page);
  expect(saved.assistant.hotkey).toBe("Ctrl+Backquote");
  expect(saved.hotkeys?.bindings).toContainEqual({ key: "Ctrl+Backquote", command: "kotone.call" });

  // 搜索：名字、键、来源
  const search = page.getByTestId("hotkeys-search");
  await search.fill("f12");
  await expect(list.locator("[data-testid^='hotkeys-row-']")).toHaveCount(1);
  await expect(page.getByTestId("hotkeys-row-kotone.stop")).toBeVisible();
  await search.fill("自己加的");
  await expect(list.locator("[data-testid^='hotkeys-row-']")).toHaveCount(1);
  await search.fill("没有这个键");
  await expect(list.locator("[data-testid^='hotkeys-row-']")).toHaveCount(0);
  await expect(page.getByTestId("hotkeys-empty")).toContainText("没有和“没有这个键”对得上的热键");

  // 聊天里的“去看看：设置 → 热键”落到这一页
  await page.getByTestId("settings-nav-game").click();
  await page.evaluate(async () => (await import("/src/lib/stores/navigation.ts")).openLocation("设置 → 热键"));
  await expect(page.getByTestId("advanced-nav-hotkeys")).toHaveAttribute("aria-current", "page");
});

// ADR 041 第 3 期的四条一键喊话（以前英雄联盟在 [[commands]] 登记的预设，各占一行）第 4 步 8b-3 成了英雄联盟自带的自动化（ADR 068）：
// 表里没有它们的行了；“加一个热键 → 运行一条自动化”的选择里有这四条，选了照说明里写的“按一下”；以前绑过的键升级时改绑到同名的
// 自动化（后端 `plugins::lol::move_shout_hotkeys`），在表里是“运行自动化「喊对面闪现」”那一行、照旧能按、按名字搜得到；
// “读客户端数据”关着时那一行写要打开它（后端 `automation::hotkeys::automation_state_in`，8b-3 审查）。
const SHOUTS: [string, string][] = [
  ["shout-enemy-flash", "喊对面闪现"],
  ["shout-enemy-records", "喊对面战绩"],
  ["shout-ally-records", "喊我方战绩"],
  ["shout-premade", "喊开黑情况"],
];

test("英雄联盟的一键喊话是自带的自动化：没有单独的行，绑过的键是运行自动化那一行", async ({ page }, testInfo) => {
  const seed = SHOUTS.map(([id]) => bundledInstance(fileURLToPath(new URL(`../../../plugins/lol/automations/${id}.luau`, import.meta.url)),
    { id: "lol", name: "英雄联盟", version: "0.2.0" }));
  await page.addInitScript((items) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = items; }, seed);
  await page.goto("/#/settings?onboarding=never");
  // 升级以后的样子：以前绑在“喊对面闪现”上的 Alt+F1（只在英雄联盟里）成了运行同名自动化、按一下
  await patchMock(page, { hotkeys: { bindings: [
    { key: "Ctrl+Backquote", command: "kotone.call" },
    { key: "Alt+F1", automation: "lol.shout-enemy-flash", press: "tap", when: "game:lol", id: "lol-1" },
  ] } });
  await openSettingsTab(page, "hotkeys");
  await expect(page.locator("[data-testid^='hotkeys-row-lol.']")).toHaveCount(0);
  const moved = page.getByTestId("hotkeys-row-custom.lol-1");
  await expect(moved).toContainText("运行自动化「喊对面闪现」");
  await expect(page.getByTestId("hotkeys-source-custom.lol-1")).toHaveText("自己加的");
  await expect(page.getByTestId("hotkey-input-custom.lol-1")).toHaveValue("Alt+F1");
  await expect(page.getByTestId("hotkeys-blocked-custom.lol-1")).toHaveCount(0);
  await screenshot(moved, { path: testInfo.outputPath("lol-shout-moved-row.png"), animations: "disabled" });
  // 按名字搜得到搬过来的那一行
  const list = page.getByTestId("hotkeys-page");
  await page.getByTestId("hotkeys-search").fill("喊对面闪现");
  await expect(list.locator("[data-testid^='hotkeys-row-']")).toHaveCount(1);
  await expect(moved).toBeVisible();
  await page.getByTestId("hotkeys-search").fill("");

  // “读客户端数据”关着：喊话要它（lol.shout_text），这一行写要打开它、不登记（和以前预设那一行一样）
  await patchMock(page, { plugins: { lol: { sources: { client: false } } } });
  await openSettingsTab(page, "hotkeys");
  await expect(page.getByTestId("hotkeys-blocked-custom.lol-1")).toContainText("“读客户端数据”");
  await expect(page.getByTestId("hotkeys-blocked-custom.lol-1")).toContainText("「喊对面闪现」");
  await expect(page.getByTestId("hotkey-status-custom.lol-1")).not.toContainText("当前生效");
  await screenshot(page.getByTestId("hotkeys-row-custom.lol-1"), { path: testInfo.outputPath("lol-shout-client-off.png"), animations: "disabled" });
  await patchMock(page, { plugins: { lol: { sources: { client: true } } } });
  await openSettingsTab(page, "hotkeys");
  await expect(page.getByTestId("hotkeys-blocked-custom.lol-1")).toHaveCount(0);

  // 加一个：运行一条自动化的选择里有这四条，选了照说明是“按一下”
  await page.getByTestId("hotkeys-add").click();
  const form = page.getByTestId("custom-hotkey-form");
  await page.getByTestId("custom-kind-automation").click();
  await page.getByTestId("custom-press-hold").click();
  await page.getByTestId("custom-automation").click();
  for (const [, name] of SHOUTS) await expect(page.getByRole("option", { name, exact: true })).toBeVisible();
  await page.getByRole("option", { name: "喊我方战绩", exact: true }).click();
  await expect(page.getByTestId("custom-press-tap")).toHaveAttribute("aria-checked", "true");
  await page.getByTestId("custom-key").fill("Alt+F2");
  await page.getByTestId("custom-save").click();
  await expect(form).toHaveCount(0);
  const bindings = (await mockSettings(page)).hotkeys.bindings as Record<string, unknown>[];
  expect(bindings.find((b) => b.automation === "lol.shout-ally-records")).toMatchObject({ key: "Alt+F2", press: "tap" });
});

test("conflicts are marked red, including a game's chat key and Esc", async ({ page }, testInfo) => {
  await page.goto("/#/settings?onboarding=never");
  await addConsoleProfile(page);
  // 已经冲突着的旧配置（以前前端不查游戏的键和 Esc；或者别的地方改的）：表里标出来
  // （以前和呼叫键、控制台触发键撞的是语音输入的重发 / 文字处理开关热键，语音输入随 ADR 056 删掉了，换成两条自己加的快捷指令；
  // 撞 Esc 的以前是“启动 / 停止本地语音识别”的键，ADR 063 第 2 期删了，换成一条运行自动化）
  const bindings = (await mockSettings(page)).hotkeys?.bindings ?? [];
  await patchMock(page, {
    automationStopHotkey: "Enter",
    hotkeys: { bindings: [...bindings, { key: "Ctrl+Backquote", command: "kotone.call", say: "集合", id: "qm-1" },
      { key: "F23", command: "kotone.call", say: "打龙", id: "qm-2" }, { key: "Ctrl+Escape", automation: "preview-auto-1", id: "qm-3" }] },
  });
  await openSettingsTab(page, "hotkeys");
  const red = (id: string) => expect(page.getByTestId(`hotkeys-row-${id}`), id).toHaveAttribute("data-conflict", "true");
  for (const id of ["kotone.stop", "kotone.call", "custom.qm-1", "custom.qm-3", "escape", "custom.qm-2"]) await red(id);
  await expect(page.getByTestId("hotkeys-conflict-kotone.stop")).toHaveText(
    "和《League of Legends》的打开聊天框键、《通用（任意前台窗口）》的打开聊天框键、《Dota 2》的打开聊天框键冲突");
  await expect(page.getByTestId("hotkeys-conflict-kotone.call")).toHaveText("和快捷指令「集合」冲突");
  await expect(page.getByTestId("hotkeys-conflict-custom.qm-1")).toHaveText("和呼叫键冲突");
  await expect(page.getByTestId("hotkeys-conflict-custom.qm-3")).toHaveText("和Esc冲突");
  await expect(page.getByTestId("hotkeys-conflict-escape")).toHaveText("和运行自动化「preview-auto-1」冲突");
  await expect(page.getByTestId("hotkeys-conflict-custom.qm-2")).toHaveText("和《Dota 2》的控制台触发键冲突");
  await screenshot(page, { path: testInfo.outputPath("hotkeys-conflicts.png"), fullPage: true, animations: "disabled" });
  // 在表里改掉：标红跟着消失
  const quick = page.getByTestId("hotkey-input-custom.qm-1");
  await quick.fill("Ctrl+F7");
  await quick.press("Enter");
  await expect(page.getByTestId("hotkey-status-custom.qm-1")).toContainText("Ctrl+F7");
  await expect(page.getByTestId("hotkeys-row-kotone.call")).toHaveAttribute("data-conflict", "false");
});

test("other pages show the current key and 去改 opens its row in 设置 → 热键", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await addCustom(page, { key: "F8", say: "集合" });
  const goTo = async (id: string) => {
    await page.getByTestId(`hotkey-link-goto-${id}`).click();
    await expect(page.getByTestId("advanced-nav-hotkeys")).toHaveAttribute("aria-current", "page");
    await expect(page.getByTestId(`hotkeys-row-${id}`)).toHaveAttribute("data-focused", "true");
    await expect(page.getByTestId(`hotkey-input-${id}`)).toBeVisible();
  };
  // 唤醒：呼叫键、快捷指令的键
  await openSettingsTab(page, "call");
  await expect(page.getByTestId("hotkey-link-key-kotone.call")).toHaveText("Ctrl + ~");
  await expect(page.getByTestId("settings-call").locator("input[aria-label='呼叫键']")).toHaveCount(0);
  await goTo("kotone.call");
  // 快捷指令在「设置 → 热键」里加、改（第 3 期）：唤醒页只有一句话和“去加”，点了打开“加一个”（选好“跟她说一句”）
  await openSettingsTab(page, "call");
  await expect(page.getByTestId("hotkey-link-custom.qm-1")).toHaveCount(0);
  await page.getByTestId("companion-quick-goto").click();
  await expect(page.getByTestId("advanced-nav-hotkeys")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("custom-hotkey-form")).toBeVisible();
  await expect(page.getByTestId("custom-kind-say")).toHaveAttribute("aria-checked", "true");
  await page.getByTestId("custom-cancel").click();
  await expect(page.getByTestId("custom-hotkey-form")).toHaveCount(0);
  // 设置 → 系统 → 停下
  await openSettingsTab(page, "system");
  await expect(page.getByTestId("hotkey-link-key-kotone.stop")).toHaveText("Ctrl + Shift + F12");
  await goTo("kotone.stop");
  // 设置 → 模型 → 语音识别：“启动 / 停止本地语音识别”的热键 ADR 063 第 2 期删了（加载 / 卸下在这里和托盘上点）
  await openSettingsTab(page, "models");
  await expect(page.getByTestId("hotkey-link-goto-kotone.speech-toggle")).toHaveCount(0);
  // （语音输入页的说话、其他热键随 ADR 056 删掉了）
});

test("a 0.1.x user has no old reminder-assistant key; call (not set yet) and stop are there like everyone's (ADR 052, 056)", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never&mockOldConfig=withoutHer&mockLegacyReminder=configured");
  await openSettingsTab(page, "hotkeys");
  await expect(page.getByTestId("hotkeys-row-legacy-reminder")).toHaveCount(0);
  // “只用语音输入”的老用户模式删了（ADR 056 第 3 期）：呼叫键、停下热键和大家一样都列出来；呼叫键是旧提醒键，读取时清空了
  await expect(page.getByTestId("hotkeys-row-kotone.call")).toBeVisible();
  await expect(page.getByTestId("hotkeys-row-kotone.stop")).toBeVisible();
  expect((await mockSettings(page)).assistant.hotkey).toBe("");
  // 说话键随语音输入删掉了（ADR 056）；“启动 / 停止本地语音识别”随 ADR 063 第 2 期删掉了
  await expect(page.getByTestId("hotkeys-row-kotone.speech-toggle")).toHaveCount(0);
  await expect(page.locator("[data-testid^='hotkeys-row-voice-input.']")).toHaveCount(0);
});

// ADR 054：呼叫键旁边有方式；能再加一个键（侧键只在游戏里），每个键自己的方式和“什么时候管用”。（说话键随 ADR 056 删掉了）
test("the call key shows its way; a second key (side button, only in a game) has its own way and can be removed", async ({ page }, testInfo) => {
  await page.goto("/#/settings?onboarding=never");
  await openSettingsTab(page, "hotkeys");
  const mode = page.getByTestId("hotkeys-mode-kotone.call");
  // 预览是老用户：呼叫键说一句就走；别的命令没有方式
  await expect(mode).toHaveAttribute("data-value", "one-shot");
  await expect(page.getByTestId("hotkeys-mode-kotone.stop")).toHaveCount(0);
  // 第一个呼叫键选自动：写进她的「唤醒」页那个字段
  await mode.click();
  await page.getByRole("option", { name: "自动" }).click();
  await expect(mode).toHaveAttribute("data-value", "auto");
  expect((await mockSettings(page)).assistant.callMode).toBe("auto");

  // 再加一个键：录到鼠标侧键 → 只在游戏里管用
  await page.getByTestId("hotkeys-add-key-kotone.call").click();
  await page.evaluate(() => window.dispatchEvent(new MouseEvent("mousedown", { button: 4, bubbles: true, cancelable: true })));
  const second = page.getByTestId("hotkeys-row-kotone.call~2");
  await expect(second).toBeVisible();
  await expect(second).toContainText("第 2 个键");
  await expect(page.getByTestId("hotkeys-when-kotone.call~2")).toHaveAttribute("data-value", "game");
  let calls = (await mockSettings(page)).hotkeys?.bindings.filter((b) => b.command === "kotone.call");
  expect(calls).toEqual([{ key: "Ctrl+Backquote", command: "kotone.call" }, { key: "Mouse5", command: "kotone.call", when: "game" }]);

  // 第二个键单独选按住说话，第一个照旧是自动
  await page.getByTestId("hotkeys-mode-kotone.call~2").click();
  await page.getByRole("option", { name: "按住说话" }).click();
  await expect(page.getByTestId("hotkeys-mode-kotone.call~2")).toHaveAttribute("data-value", "hold");
  await expect(mode).toHaveAttribute("data-value", "auto");
  // 只在英雄联盟里
  await page.getByTestId("hotkeys-when-kotone.call~2").click();
  await page.getByRole("option", { name: /^只在《/ }).first().click();
  await expect(page.getByTestId("hotkeys-when-kotone.call~2")).toHaveAttribute("data-value", /^game:/);
  calls = (await mockSettings(page)).hotkeys?.bindings.filter((b) => b.command === "kotone.call");
  expect(calls?.[1]).toMatchObject({ key: "Mouse5", mode: "hold" });
  expect(String(calls?.[1].when)).toMatch(/^game:/);
  await screenshot(page.getByTestId("hotkeys-page"), { path: testInfo.outputPath("call-two-keys.png") });

  // 删掉第二个
  await page.getByTestId("hotkeys-remove-key-kotone.call~2").click();
  await expect(second).toHaveCount(0);
  expect((await mockSettings(page)).hotkeys?.bindings.filter((b) => b.command === "kotone.call")).toEqual([{ key: "Ctrl+Backquote", command: "kotone.call" }]);
});
