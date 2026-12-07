// 游戏语音插件（ADR 020、038 第 4 步、068）：角色页的「交互」（原「设置 → 她怎么回答」）里不再有游戏语音；左侧栏「插件」里有它的卡片（默认关），
// 从卡片点开它的页面（左侧栏不放插件）。第 4 步 3c 起页面是插件自己的 MCP App（plugins/game-voice/app/home.html，「插件」里点开看到；
// “她对队友说了”的卡片是 app/cards/said.html）。打开插件 → 没装虚拟麦克风 → 自动安装 → 转发在运行 → 测试音 → 说一句（经地基的入口
// game_voice.say）→ 改 / 改回 Windows 默认麦克风 → 混入我的麦克风、我的麦克风在插件的「设置」里改（宿主照清单画的表单，存进 config.json
// `plugins.game-voice.settings`，旧的 `voiceChat` 没有了）。浏览器预览里页面由 apps/desktop/vite.config.ts 的 mcpAppsDevServer 在
// 127.0.0.1 的另一个端口上给，工具照插件 crate 回（plugins/game-voice/e2e/mock.ts：安装与设备是模拟的）。
// 3c 审查：“说一句”跑插件带的自动化“试说一句”（页面调 kotone.automation.run，记为玩家；它经地基的入口 game_voice.say 说），页面不直接调
// 入口；卡片的摘要带最新一句；页面拿不到时卡片退回显示摘要；插件工具在聊天里、「设置 → 权限」里显示清单里的名字。
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Frame, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { bundledInstance } from "../../../apps/desktop/e2e/bundledInstance.cjs";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const HOME = "ui://game-voice/home";
const OLD_HOME = "ui://kotone/game-voice/home";
const SAID = "ui://game-voice/cards/said";

/** 截图放在仓库的 target/plugin-shots/step4/（实现记录用）；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "step4", `${name}.png`);

/** 页面里的设置（字符串形式求值：这个目录的测试按 CommonJS 编译，函数里的 import() 会被改写）。 */
async function settings(page: Page): Promise<Record<string, unknown> & {
  plugins?: Record<string, { enabled?: boolean; settings?: Record<string, unknown> }>;
}> {
  return page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.getSettings())");
}

/** 一页的那一层 iframe（沙盒代理页里面，地址是 /<密钥>/app/game-voice/<页面>）。 */
async function appFrame(page: Page, name: "home" | "said"): Promise<Frame> {
  const pattern = new RegExp(`/app/game-voice/${name}$`);
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  return page.frames().filter((f) => pattern.test(f.url())).at(-1)!;
}

/** 预览里“试说一句”经入口说过的话（plugins/game-voice/e2e/mock.ts）。 */
const saidByTrySay = (page: Page) => page.evaluate(() => (window as unknown as { __kotoneGameVoiceSaid?: string[] }).__kotoneGameVoiceSaid ?? []);

/** “试说一句”（automations/try-say.luau）在预览里的实例；`enabled` 盖掉默认开。 */
const trySay = (testInfo: TestInfo, enabled?: boolean) =>
  bundledInstance(join(testInfo.project.testDir, "game-voice", "automations", "try-say.luau"),
    { id: "game-voice", name: "开黑语音", version: "0.2.0" }, enabled === undefined ? {} : { enabled });

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

test("game voice is a plugin: off by default, turn it on, install the virtual mic, test it, say a line through the entry, route the Windows default mic, change its settings", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();

  // 角色页的「交互」（原「设置 → 她怎么回答」，交接第十一节第 8 条）：没有开黑语音了
  await page.getByTestId("settings-nav-assistant").click();
  await page.getByTestId("assistant-nav-reply").click();
  await expect(page.getByTestId("settings-reply")).toBeVisible();
  await expect(page.getByTestId("settings-reply")).not.toContainText("开黑语音");
  await expect(page.getByTestId("voice-chat-settings")).toHaveCount(0);

  // 左侧栏「插件」：开黑语音的卡片，默认关
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-game-voice");
  await expect(card).toContainText("开黑语音");
  await expect(card.getByTestId("plugins-card-game-voice-off")).toBeVisible();
  await expect(card.getByTestId("plugins-card-game-voice-enabled")).toHaveAttribute("aria-checked", "false");
  await screenshot(page, { path: shot(testInfo, "settings-plugins-game-voice") });

  // 关着时点开：宿主说它关着、指到「插件」里的开关（和别的走插件桥的插件一样），不放页面
  await expect(page.getByTestId("app-sidebar").locator('[data-testid^="settings-nav-plugin:"]')).toHaveCount(0);
  await card.getByTestId("plugins-card-game-voice-open").click();
  await expect(page.getByTestId("settings-nav-plugins")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "game-voice");
  await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
  // 左侧栏底部网易云的小播放条不算（第 4 步 4b 起它是网易云自己的页面，一放上就加载着，没在放歌时收着）
  await expect(page.locator('iframe:not([data-testid="sidebar-plugin-app"] iframe)')).toHaveCount(0);
  await screenshot(page, { path: shot(testInfo, "game-voice-home-first") });

  // 打开插件（卡片上的开关）：还没装虚拟麦克风
  await page.getByTestId("plugin-page-back").click();
  await card.getByTestId("plugins-card-game-voice-enabled").click();
  await expect(card.getByTestId("plugins-card-game-voice-enabled")).toHaveAttribute("aria-checked", "true");
  await card.getByTestId("plugins-card-game-voice-open").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const app = await appFrame(page, "home");
  await expect(app.getByRole("heading", { name: "开黑语音", exact: true })).toBeVisible();
  await expect(app.getByTestId("voice-chat-state")).toContainText("还没有安装");
  await expect(app.getByTestId("game-voice-home")).toContainText("VB-Audio 的捐赠软件");
  await expect(app.getByTestId("voice-chat-test-result")).toHaveText("等待读数");
  await expect(app.getByTestId("voice-chat-test")).toBeDisabled();
  await expect(app.getByTestId("voice-chat-use-cable")).toBeDisabled();

  await app.getByTestId("voice-chat-install").click();
  await expect(app.getByTestId("voice-chat-state")).toContainText("运行中");
  await expect(app.getByTestId("voice-chat-toast")).toHaveText("VB-CABLE 已装好");

  await expect(app.getByTestId("voice-chat-active-mic")).toHaveText("麦克风 (USB Audio)");
  await expect(app.getByTestId("voice-chat-game-mic")).toHaveText("CABLE Output (VB-Audio Virtual Cable)");
  // 「我的麦克风」能填的录音设备（没有 CABLE Output）
  await expect(app.getByTestId("voice-chat-mic-option")).toHaveText(["麦克风 (USB Audio) （Windows 默认）", "耳机麦克风 (Headset)"]);
  await expect(app.getByTestId("voice-chat-say")).toBeEnabled();
  await expect(app.getByTestId("voice-chat-say")).toHaveAttribute("title", /试说一句/);
  await app.getByTestId("voice-chat-test").click();
  await expect(app.getByTestId("voice-chat-test-result")).toContainText("已录到测试音");
  await expect(app.getByTestId("voice-chat-meter")).toContainText("-10.5");

  // 实时变声器：切预设、微调、一键关闭、频道共享唤醒卡片
  await app.getByTestId("voice-changer-preset-loli").click();
  await expect(app.getByTestId("voice-changer-summary")).toHaveText("萝莉（升调）");
  await app.getByTestId("voice-changer-toggle").click();
  await expect(app.getByTestId("voice-changer-summary")).toHaveText("原声（关闭）");
  await expect(app.getByTestId("channel-share-wake-card")).toContainText("频道共享唤醒");
  await screenshot(page, { path: shot(testInfo, "game-voice-page") });

  // 说一句：跑插件带的自动化“试说一句”（kotone.automation.run，记为玩家），它经地基的入口 game_voice.say 说了默认那句；页面不直接调
  // 入口，也不调插件的方法 game-voice.say（3c 审查：页面调入口没有 ADR 依据，碰到玩家的事只经自带的自动化和入口回调）
  await app.getByTestId("voice-chat-say").click();
  await expect(app.getByTestId("voice-chat-toast")).toHaveText("她这就说一句");
  await expect.poll(() => saidByTrySay(page)).toEqual(["这是开黑语音测试。"]);
  await expect(app.getByTestId("voice-chat-say-blocked")).toHaveCount(0);
  const used = await calls(page);
  expect(used).toContainEqual({ plugin: "game-voice", tool: "kotone.automation.run" });
  expect(used.some((c) => c.tool === "game_voice.say" || c.tool === "game-voice.say")).toBe(false);
  expect(used.filter((c) => c.tool.startsWith("game-voice.") || c.tool.startsWith("kotone.")).every((c) => c.plugin === "game-voice")).toBe(true);

  // 只认 Windows 默认麦克风的游戏：设成 CABLE Output、改回原来的
  await app.getByTestId("voice-chat-use-cable").click();
  await expect(app.getByTestId("voice-chat-restore-mic")).toBeVisible();
  await expect(app.getByTestId("voice-chat-toast")).toHaveText("Windows 默认麦克风已改成 CABLE Output (VB-Audio Virtual Cable)");
  await expect(app.getByTestId("voice-chat-default-mic")).toContainText("现在是：CABLE Output (VB-Audio Virtual Cable)");
  // 录音设备重新列了：真麦克风不再是 Windows 默认
  await expect(app.getByTestId("voice-chat-mic-option")).toHaveText(["麦克风 (USB Audio)", "耳机麦克风 (Headset)"]);
  // 即使 Windows 默认设备变成虚拟线，主页的输入也应是真正打开的物理麦克风。
  await expect(app.getByTestId("voice-chat-active-mic")).toHaveText("麦克风 (USB Audio)");
  await app.getByTestId("voice-chat-restore-mic").click();
  await expect(app.getByTestId("voice-chat-use-cable")).toBeVisible();
  await expect(app.getByTestId("voice-chat-toast")).toHaveText("已改回 麦克风 (USB Audio)");
  await expect(app.getByTestId("voice-chat-mic-option")).toHaveText(["麦克风 (USB Audio) （Windows 默认）", "耳机麦克风 (Headset)"]);

  // 设备与混音设置：插件的「设置」（宿主照清单画的表单）。换一个麦克风：存进插件自己的设置，首页的转发跟着换
  await app.getByTestId("voice-chat-open-settings").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  const form = page.getByTestId("plugin-settings-form");
  await expect(form).toContainText("混入我的麦克风");
  await form.getByTestId("plugin-setting-mic_device").fill("耳机麦克风 (Headset)");
  await form.getByTestId("plugin-settings-save").click();
  await expect.poll(async () => (await settings(page)).plugins?.["game-voice"]?.settings?.mic_device).toBe("耳机麦克风 (Headset)");
  await page.getByTestId("plugin-app-name").click();
  await expect(app.getByTestId("voice-chat-active-mic")).toHaveText("耳机麦克风 (Headset)");

  // 只混她的声音：写进插件自己的设置（第 4 步 3b 起是清单 [settings] 的短名 include_mic，以前是 includeMic）
  await app.getByTestId("voice-chat-open-settings").click();
  await form.getByTestId("plugin-setting-include_mic").click();
  await expect(form.getByTestId("plugin-setting-mic_device")).toHaveCount(0);
  await form.getByTestId("plugin-settings-save").click();
  await expect.poll(async () => (await settings(page)).plugins?.["game-voice"]).toMatchObject({
    enabled: true,
    settings: { include_mic: false },
  });
  expect((await settings(page)).voiceChat).toBeUndefined();

  // 返回主页后会报告实际的混音状态（能填的麦克风也不列了）。点「打开唤醒设置」跳到角色页唤醒设置。关掉插件：不再放页面
  await page.getByTestId("plugin-app-name").click();
  await expect(app.getByTestId("voice-chat-active-mic")).toHaveText("未混入");
  await expect(app.getByTestId("voice-chat-mics")).toHaveCount(0);
  await app.getByTestId("voice-chat-open-wake-settings").click();
  await expect(page.getByTestId("settings-call")).toBeVisible();
  await page.getByTestId("settings-nav-plugins").click();
  await card.getByTestId("plugins-card-game-voice-enabled").click();
  await expect(card.getByTestId("plugins-card-game-voice-off")).toBeVisible();
  await card.getByTestId("plugins-card-game-voice-open").click();
  await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
  // 左侧栏底部网易云的小播放条不算（第 4 步 4b 起它是网易云自己的页面，一放上就加载着，没在放歌时收着）
  await expect(page.locator('iframe:not([data-testid="sidebar-plugin-app"] iframe)')).toHaveCount(0);
  expect((await settings(page)).plugins?.["game-voice"]?.enabled).toBe(false);
  // 插件关着：页面跑不了“试说一句”，工具也不让调
  const pageCall = (plugin: string, tool: string, args: Record<string, unknown>) => page.evaluate(`import("/src/lib/ipc/pluginsMock.ts")
    .then((plugins) => plugins.pluginCall(${JSON.stringify(plugin)}, ${JSON.stringify(tool)}, ${JSON.stringify(args)}))
    .then(() => "called", (e) => String(e))`);
  expect(await pageCall("game-voice", "kotone.automation.run", { automation: "try-say" })).toContain("game-voice is off");
  expect(await pageCall("game-voice", "game-voice.status", {})).toContain("game-voice is off");
  // game-voice.say 不给页面直接调（开着关着都一样）；别的插件的页面跑不了开黑语音带的自动化
  expect(await pageCall("game-voice", "game-voice.say", { text: "x" })).not.toBe("called");
  expect(await pageCall("game-library", "kotone.automation.run", { automation: "try-say" })).toContain("has no automation");
  expect(await pageCall("game-library", "kotone.automation.run", { automation: "game-voice.try-say" })).toContain("only run its own");
  expect(await saidByTrySay(page)).toEqual(["这是开黑语音测试。"]);
});

test("说一句 runs the bundled 试说一句: when it is off the page says so and 去允许 opens the plugin settings where it is turned on", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.addInitScript((seed) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = seed; }, [trySay(testInfo, false)]);
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.evaluate(`import("/src/lib/plugins.ts").then((plugins) => plugins.setPluginEnabled("game-voice", true))`);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-game-voice-open").click();
  const app = await appFrame(page, "home");
  await app.getByTestId("voice-chat-install").click();
  await expect(app.getByTestId("voice-chat-state")).toContainText("运行中");
  // “试说一句”关着：说不了，说清楚是哪一条、去哪里打开
  await app.getByTestId("voice-chat-say").click();
  await expect(app.getByTestId("voice-chat-toast")).toContainText("没说成");
  const blocked = app.getByTestId("voice-chat-say-blocked");
  await expect(blocked).toContainText("“说一句”是这个插件带的自动化“试说一句”");
  await expect(blocked).toContainText("game-voice.try-say is off");
  expect(await saidByTrySay(page)).toEqual([]);
  await screenshot(page, { path: shot(testInfo, "game-voice-say-blocked") });
  // 去允许：插件的设置，“这个插件带的自动化”里有它，打开
  await blocked.getByTestId("voice-chat-allow").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  const item = page.locator('[data-testid="plugin-automation"][data-automation-id="game-voice.try-say"]');
  await expect(item.getByTestId("plugin-automation-name")).toHaveText("试说一句");
  await expect(item).toHaveAttribute("data-enabled", "false");
  await item.getByTestId("plugin-automation-toggle").click();
  await expect(item).toHaveAttribute("data-enabled", "true");
  // 回到首页再点：说了，提示收起
  await page.getByTestId("plugin-app-name").click();
  await app.getByTestId("voice-chat-say").click();
  await expect(app.getByTestId("voice-chat-toast")).toHaveText("她这就说一句");
  await expect(app.getByTestId("voice-chat-say-blocked")).toHaveCount(0);
  await expect.poll(() => saidByTrySay(page)).toEqual(["这是开黑语音测试。"]);
});

test("old 游戏语音 locations and her ui.open (old address too) land on the game voice page", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  // 后端的 ui.open 只打开开着的插件的页面（plugins::resolve_page）：先打开插件
  await page.evaluate(`import("/src/lib/plugins.ts").then((plugins) => plugins.setPluginEnabled("game-voice", true))`);
  // 旧对话里的“去看看：设置 → 她怎么回答 → 游戏语音”
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 她怎么回答 → 游戏语音'))");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "game-voice");
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  await expect(page.getByTestId("settings-nav-plugins")).toHaveAttribute("aria-current", "page");
  // 她打开插件的页面（旧地址 ui://kotone/game-voice/home，热键里也记着它）：玩家正在插件页，不切过去（共享资源评估第二节第 6 条）；
  // 点提示上的“打开”在聊天页的右侧栏打开新页面
  expect(await page.evaluate(`window.kotoneUiOpen({ uri: ${JSON.stringify(OLD_HOME)} })`)).toBe("waiting");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "game-voice");
  await page.locator("[data-sonner-toast]").filter({ hasText: "开黑语音" }).getByRole("button", { name: "打开" }).click();
  const sidebar = page.getByTestId("sidebar-plugin-page");
  await expect(sidebar).toHaveAttribute("data-uri", HOME);
  await expect(sidebar.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "game-voice");
  const app = await appFrame(page, "home");
  await expect(app.getByRole("heading", { name: "开黑语音", exact: true })).toBeVisible();
});

// ---------------------------------------------------------------- “她对队友说了”的卡片

const T = 1_800_000_000_000;
const KEY = `said:${T - 60_000}`;
// i18n-ignore-start：示例对话、卡片（自带的自动化“替你说了一句以后留一张卡片”放的：summary 是“她对队友说了：<最新一句>”，data 是 {lines}）
const SUMMARY = "她对队友说了：等我一下";
const said = (uri: string) => ({
  role: "notice", text: "开黑语音：她对队友说了", atMs: T - 500,
  push: { plugin: "game-voice", pluginName: "开黑语音", trigger: "said", title: "她对队友说了", key: KEY, summary: SUMMARY,
    card: { title: "她对队友说了", ui: { uri }, structuredContent: { lines: [{ text: "我去拿龙", atMs: T - 60_000 }, { text: "等我一下", atMs: T - 30_000 }] } } },
});
const conversationWith = (uri: string, extra: unknown[] = []) => ({
  version: 1, id: "c1", title: "开黑语音", createdAtMs: T - 600_000, updatedAtMs: T,
  messages: [{ role: "user", text: "跟队友说我去拿龙", source: "voice", atMs: T - 600_000 }, { role: "assistant", text: "说了。", atMs: T - 599_000 },
    ...extra, said(uri)],
});
/** 她调过的游戏语音工具：现在的名字、0.2.0 以前的旧名字（存下来的对话里还有）、入口。 */
const TOOL_CALLS = [
  { role: "assistant", text: "", atMs: T - 598_000, toolCalls: [
    { id: "t1", name: "game-voice.install", arguments: "{}" },
    { id: "t2", name: "voice_chat.status", arguments: "{}" },
    { id: "t3", name: "game-voice.default_mic", arguments: "{\"use\":\"cable\"}" },
  ] },
  { role: "tool", callId: "t1", name: "game-voice.install", content: "{\"installed\":true}", isError: false, atMs: T - 597_000 },
  { role: "tool", callId: "t2", name: "voice_chat.status", content: "{}", isError: false, atMs: T - 597_000 },
  { role: "tool", callId: "t3", name: "game-voice.default_mic", content: "{}", isError: false, atMs: T - 597_000 },
];
// i18n-ignore-end

/** 聊天页或悬浮窗（`window`）：对话里有一张“她对队友说了”的卡片（`uri`，默认是现在的地址），游戏语音开着（`on: false` 关着）；
 * `extra` 放在卡片前面的消息；`tools` 是 `agent_tools` 回的工具（「设置 → 权限」那一列）。字符串形式求值（见 `settings`）。 */
async function openWithCard(page: Page, window: "settings" | "floating",
  options: { uri?: string; on?: boolean; extra?: unknown[]; tools?: unknown[]; cardMode?: "full" | "summary" } = {}) {
  const conversation = conversationWith(options.uri ?? SAID, options.extra);
  const path = window === "floating" ? "/__game-voice-floating-test" : "/__game-voice-chat-test";
  await page.route(`**${path}`, (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto(window === "floating" ? `${path}#/floating` : `${path}#/settings?onboarding=never`);
  await page.evaluate(`(async () => {
    const conversation = ${JSON.stringify(conversation)};
    const T = ${T};
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    await browser.updateSettings({ assistant: { connectionId: "test-ai" }, plugins: { "game-voice": { enabled: ${options.on !== false} } }${options.cardMode ? `, output: { bubble: { cardMode: ${JSON.stringify(options.cardMode)} } }` : ""} });
    const state = { current: "c1", running: null, notReadyReason: null, permissions: { mode: "default", rules: {} },
      conversations: [{ id: "c1", title: conversation.title, createdAtMs: conversation.createdAtMs, updatedAtMs: T, messageCount: conversation.messages.length }] };
    mockWindows(${JSON.stringify(window)});
    mockIPC(async (command, args) => {
      const a = args ?? {};
      switch (command) {
        case "floating_current": return null;
        case "bubble_snapshot": return null;
        case "agent_state": return structuredClone(state);
        case "agent_conversation": return a.id === "c1" ? structuredClone(conversation) : null;
        case "agent_held_cards": return [];
        case "agent_tools": return { tools: ${JSON.stringify(options.tools ?? [])} };
        case "automation_runs": return { runs: [] };
        case "usage_conversation": return null;
        case "hearing_status": return { ready: true, phase: "unloaded", restartNeeded: false, engineId: "fixture", engineName: "fixture",
          modelId: "fixture", interactionMode: "dictation", stage: null, asrLocal: false, error: null };
        case "list_connections": return [{ id: "test-ai", displayName: "test", provider: "test", kind: "remote", baseUrl: "https://example.invalid", model: "test", hasApiKey: true }];
        case "get_startup_options": return { onboarding: "never" };
        case "update_settings": return browser.updateSettings(a.patch);
        case "plugins_list": return plugins.listPlugins();
        case "plugin_app": return plugins.pluginApp(a.uri, a.plugin);
        case "plugin_resource": return plugins.pluginResource(a.plugin, a.uri);
        case "plugin_call": return plugins.pluginCall(a.plugin, a.tool, a.arguments);
      }
      if (command.startsWith("plugin:") || command.startsWith("floating_") || command === "auto_card_open") return null;
      const method = command.replace(/_([a-z])/g, (_all, letter) => letter.toUpperCase());
      const fn = browser[method];
      return typeof fn === "function" ? fn() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
    window.showSaid = () => emit("kotone://floating", { shown: true, her: false, lines: [], since: T, ring: null, corner: "bottom-right", maxHeight: 420,
      revision: 2, mini: { conversationId: "c1", focus: "game-voice:" + ${JSON.stringify(KEY)}, key: ${JSON.stringify(KEY)} } });
  })()`);
}

test("the 她对队友说了 card is the plugin's own app in the chat, one line per sentence, and opens in the sidebar", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await openWithCard(page, "settings");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"][data-uri="${SAID}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-open")).toContainText("她对队友说了");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-display", "inline");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "game-voice");
  const inline = await appFrame(page, "said");
  await expect(inline.getByTestId("game-voice-said-to")).toHaveText("她在开黑语音里对队友说了：");
  const rows = inline.getByTestId("game-voice-said-line");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText("我去拿龙");
  await expect(rows.nth(1)).toContainText("等我一下");
  await screenshot(page, { path: shot(testInfo, "game-voice-said-card-app") });
  // 点开：右侧栏里同一张卡片，数据一样
  await card.getByTestId("plugin-card-open").click();
  const sidebar = page.getByTestId("sidebar-plugin-page");
  await expect(sidebar).toHaveAttribute("data-uri", SAID);
  await expect(sidebar.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "game-voice");
});

test("in the floating window (and so in game) the 她对队友说了 card is only its summary: no iframe", async ({ page }) => {
  await page.setViewportSize({ width: 460, height: 640 });
  await openWithCard(page, "floating", { cardMode: "summary" });
  await expect(page.getByTestId("floating")).toBeAttached();
  await page.evaluate("window.showSaid()");
  const turn = page.locator(`[data-testid="floating-turn"][data-push="game-voice:${KEY}"]`);
  await expect(turn).toBeVisible();
  const card = turn.locator(`[data-testid="plugin-card"][data-uri="${SAID}"]`);
  await expect(card).toHaveAttribute("data-bridge", "true");
  // 摘要带最新的那一句（3c 审查：悬浮窗、游戏里看到的就是它）
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(SUMMARY);
  await expect(card.getByTestId("plugin-card-open")).toContainText("她对队友说了");
  await expect(card.getByTestId("mcp-app-frame")).toHaveCount(0);
  await expect(page.locator("iframe")).toHaveCount(0);
  expect(page.frames().some((f) => /\/app\/game-voice\//.test(f.url()))).toBe(false);
});

test("when the game voice plugin is off an old 她对队友说了 card in the chat falls back to its saved summary and title", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  // 旧对话里的卡片（旧地址），游戏语音关着：页面拿不到（宿主不给关着的插件的页面），卡片显示存下的名字和摘要，不留一块“打不开”
  await openWithCard(page, "settings", { uri: "ui://kotone/game-voice/said", on: false });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"][data-uri="${SAID}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("plugin-card-open")).toContainText("她对队友说了");
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(SUMMARY);
  await expect(card.getByTestId("plugin-card-summary")).toHaveAttribute("data-fallback", "true");
  await expect(card.getByTestId("plugin-card-body")).toBeHidden();
  await expect(card.getByTestId("mcp-app-failed")).toBeHidden();
});

test("game voice tools show their names from the plugin's manifest in the chat and in 设置 → 权限, old voice_chat.* names too", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  const tool = (name: string, description: string) =>
    ({ name, group: "plugins", description, sideEffects: [], defaultRule: "allow", core: false, rule: null });
  await openWithCard(page, "settings", { extra: TOOL_CALLS, tools: [tool("game-voice.install", "Install VB-CABLE"), tool("game-voice.status", "Status")] });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  // 聊天里工具那一行：清单里的 title（不是英文原名）；旧名字 voice_chat.* 照旧是中文名
  const title = (id: string) => page.locator(`[data-testid="agent-tool-card"][data-tool-id="${id}"] [data-testid="agent-tool-title"]`);
  await expect(title("t1")).toContainText("安装虚拟麦克风");
  await expect(title("t2")).toContainText("查看开黑语音");
  await expect(title("t3")).toContainText("改 Windows 默认麦克风");
  // 「设置 → 权限」那一列
  await page.getByTestId("settings-nav-advanced").click();
  await page.getByTestId("advanced-nav-permissions").click();
  const settingsPage = page.getByTestId("permissions-companion");
  await settingsPage.getByTestId("agent-rules").locator("summary").click();
  await expect(settingsPage.locator('[data-tool="game-voice.install"] span.font-medium')).toHaveText("安装虚拟麦克风");
  await expect(settingsPage.locator('[data-tool="game-voice.status"] span.font-medium')).toHaveText("开黑语音的状态");
  // 换成英文界面时，清单里的名字照插件自己的 messages/en.json 换（读插件列表时换一次）
  const english = await page.evaluate(`Promise.all([import("/src/lib/ipc/pluginsMock.ts"), import("/src/lib/pluginI18n.ts"), import("/src/lib/pluginUi.ts")])
    .then(async ([plugins, i18n, ui]) => ui.pluginToolLabel("game-voice.install", i18n.localizePlugins(await plugins.listPlugins(), "en")))`);
  expect(english).toBe("Install the virtual mic");
});

test("RVC voice changer: 3-state tabs, download & cleanup base assets, import/rename/switch/delete .onnx voices, per-voice params and telemetry", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();

  await page.evaluate(`import("/src/lib/plugins.ts").then((plugins) => plugins.setPluginEnabled("game-voice", true))`);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-game-voice-open").click();
  const app = await appFrame(page, "home");

  // 1. 三态切换：关闭 -> DSP 音效 -> AI 变声（RVC）
  await expect(app.getByTestId("voice-changer-tab-off")).toHaveAttribute("aria-selected", "true");
  await app.getByTestId("voice-changer-tab-dsp").click();
  await expect(app.getByTestId("voice-changer-tab-dsp")).toHaveAttribute("aria-selected", "true");
  await expect(app.getByTestId("voice-changer-summary")).toHaveText("萝莉（升调）");

  await app.getByTestId("voice-changer-tab-rvc").click();
  await expect(app.getByTestId("voice-changer-tab-rvc")).toHaveAttribute("aria-selected", "true");
  await expect(app.getByTestId("rvc-panel")).toBeVisible();
  await expect(app.getByTestId("voice-changer-summary")).toHaveText("AI 变声（未选声线）");
  await expect(app.getByTestId("rvc-badge-runtime")).toContainText("未下载");
  await expect(app.getByTestId("rvc-voice-empty")).toBeVisible();

  // 2. 一键下载底座（DirectML 运行时 + ContentVec + FCPE），观察进度并确认就绪
  await app.getByTestId("rvc-download-all").click();
  await expect(app.getByTestId("rvc-badge-runtime")).toContainText("已就绪", { timeout: 10_000 });
  await expect(app.getByTestId("rvc-badge-contentvec")).toContainText("已就绪");
  await expect(app.getByTestId("rvc-badge-fcpe")).toContainText("已就绪");
  await expect(app.getByTestId("voice-chat-toast")).toHaveText("RVC 底座组件已就绪");

  // 3. 导入两条本地 .onnx 声线，重命名、切换并分别调整独立参数
  await app.getByTestId("rvc-import-path").fill("C:\\models\\kotone_48k.onnx");
  await app.getByTestId("rvc-import-name").fill("琴音初号");
  await app.getByTestId("rvc-import-btn").click();
  await expect(app.getByTestId("rvc-voice-name-kotone-48k")).toHaveText("琴音初号");
  await expect(app.getByTestId("voice-changer-summary")).toHaveText("琴音初号");
  await expect(app.getByTestId("rvc-telemetry-device")).toHaveText("DirectML");
  await expect(app.getByTestId("rvc-telemetry-latency")).toHaveText("推理 14 ms");
  await expect(app.getByTestId("rvc-telemetry-gate")).toContainText("静音跳过 3");

  await app.getByTestId("rvc-import-path").fill("C:\\models\\uncle_32k.onnx");
  await app.getByTestId("rvc-import-name").fill("大叔原声");
  await app.getByTestId("rvc-import-btn").click();
  await expect(app.getByTestId("rvc-voice-name-uncle-32k")).toHaveText("大叔原声");

  // 重命名第二条声线并选中它
  await app.getByTestId("rvc-voice-rename-uncle-32k").click();
  await app.getByTestId("rvc-voice-rename-input-uncle-32k").fill("磁性大叔音");
  await app.getByTestId("rvc-voice-rename-save-uncle-32k").click();
  await expect(app.getByTestId("rvc-voice-name-uncle-32k")).toHaveText("磁性大叔音");

  await app.getByTestId("rvc-voice-select-uncle-32k").click();
  await expect(app.getByTestId("voice-changer-summary")).toHaveText("磁性大叔音");

  // 调整第二条声线参数为 RMVPE + CPU，验证遥测变成 CPU / 28 ms
  await app.getByTestId("rvc-param-f0-rmvpe").click();
  await app.getByTestId("rvc-param-device-cpu").click();
  await expect(app.getByTestId("rvc-telemetry-device")).toHaveText("CPU");
  await expect(app.getByTestId("rvc-telemetry-latency")).toHaveText("推理 28 ms");

  // 切回第一条声线，确认第一条仍保持默认 FCPE + DirectML（独立持久化）
  await app.getByTestId("rvc-voice-select-kotone-48k").click();
  await expect(app.getByTestId("voice-changer-summary")).toHaveText("琴音初号");
  await expect(app.getByTestId("rvc-telemetry-device")).toHaveText("DirectML");
  await expect(app.getByTestId("rvc-telemetry-latency")).toHaveText("推理 14 ms");
  await screenshot(page, { path: shot(testInfo, "game-voice-rvc-panel") });

  // 4. 删除声线、一键关闭、清理运行时与模型
  await app.getByTestId("rvc-voice-delete-uncle-32k").click();
  await expect(app.getByTestId("rvc-voice-item")).toHaveCount(1);

  await app.getByTestId("voice-changer-tab-off").click();
  await expect(app.getByTestId("voice-changer-summary")).toHaveText("原声（关闭）");

  await app.getByTestId("voice-changer-tab-rvc").click();
  await app.getByTestId("rvc-cleanup-all").click();
  await expect(app.getByTestId("voice-changer-tab-off")).toHaveAttribute("aria-selected", "true");
  await app.getByTestId("voice-changer-tab-rvc").click();
  await expect(app.getByTestId("rvc-badge-runtime")).toContainText("未下载");
  await expect(app.getByTestId("rvc-voice-empty")).toBeVisible();
});
