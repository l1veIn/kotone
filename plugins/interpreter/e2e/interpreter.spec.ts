// 同传插件（ADR 021、038、071）：左侧栏「插件」里有它的卡片（默认开），点开它的首页（MCP App，plugins/interpreter/app/home.html）。
// Phase 3 升级为事件驱动 + 直控 Dashboard：
// - 进程扫描与快捷芯片切换（interpreter.processes + 点击芯片开关 .exe）
// - 毫秒级直控：开始听队友（interpreter.speaker.start）、翻我说的话（interpreter.mic.start）、停止（interpreter.stop）
// - 内联偏好面板实时保存（8 种目标语言预设 + 自定义语言、bubble/danmaku、我的发言 chat/voice、speakTarget、engineTool）
// - 实时双语字幕流（主译文 + 小字原话 + 待译状态）
// - 插件设置页里自带自动化为「队友外语同传」（默认开）和「我的发言同传」（默认关）
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Frame, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { bundledInstance } from "../../../apps/desktop/e2e/bundledInstance.cjs";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const HOME = "ui://interpreter/home";
const OLD_HOME = "ui://kotone/interpreter/home";

const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "step4", `${name}.png`);

async function settings(page: Page): Promise<Record<string, unknown> & {
  plugins?: Record<string, { enabled?: boolean; settings?: Record<string, unknown> }>;
}> {
  return page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.getSettings())");
}

async function appFrame(page: Page): Promise<Frame> {
  const pattern = /\/app\/interpreter\/home$/;
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  return page.frames().filter((f) => pattern.test(f.url())).at(-1)!;
}

function automations(testInfo: TestInfo, change: { speak?: boolean } = {}) {
  const plugin = { id: "interpreter", name: "同传", version: "0.2.0" };
  const file = (id: string) => join(testInfo.project.testDir, "interpreter", "automations", `${id}.luau`);
  return [bundledInstance(file("listen"), plugin), bundledInstance(file("speak"), plugin, change.speak === undefined ? {} : { enabled: change.speak })];
}

async function open(page: Page, testInfo: TestInfo, change: { speak?: boolean } = {}) {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.addInitScript((seed) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = seed; }, automations(testInfo, change));
  await page.goto("/#/settings?onboarding=never&mockCompanion=ready");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
}

const useDeepSeekAsr = (page: Page) => page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.setActiveModel('deepseek-asr', 'deepseek-asr'))");

const pageCall = (page: Page, plugin: string, tool: string, args: Record<string, unknown> = {}) => page.evaluate(`import("/src/lib/ipc/pluginsMock.ts")
  .then((plugins) => plugins.pluginCall(${JSON.stringify(plugin)}, ${JSON.stringify(tool)}, ${JSON.stringify(args)}))
  .then(() => "called", (e) => String(e))`) as Promise<string>;

const heard = (page: Page, line: Record<string, unknown>) =>
  page.evaluate(`import("/src/lib/ipc/pluginsMock.ts").then((plugins) => plugins.interpreterHeard(${JSON.stringify(line)}))`);

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

test("interpreter dashboard: scan processes, save inline prefs (custom language, display, speakOutput, engineTool), direct start/stop and bilingual subtitles", async ({ page }, testInfo) => {
  await open(page, testInfo);

  // 左侧栏「插件」：同传卡片默认开
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-interpreter");
  await expect(card).toContainText("同传");
  await expect(card.getByTestId("plugins-card-interpreter-enabled")).toHaveAttribute("aria-checked", "true");

  // 打开同传 Dashboard
  await card.getByTestId("plugins-card-interpreter-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "interpreter");
  await expect(page.getByTestId("bridge-plugin-off")).toHaveCount(0);
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const app = await appFrame(page);
  await expect(app.getByRole("heading", { name: "同传", exact: true })).toBeVisible();
  const listening = app.getByTestId("interpreter-listening");
  await expect(listening).toHaveText("没在听");
  await expect(app.getByTestId("interpreter-app")).toHaveAttribute("placeholder", "现在的游戏");
  await expect(app.getByTestId("interpreter-target")).toHaveValue("中文");
  await expect(app.getByTestId("interpreter-display")).toHaveAttribute("data-value", "bubble");
  await expect(app.getByTestId("interpreter-speak-output")).toHaveAttribute("data-value", "chat");
  await expect(app.getByTestId("interpreter-engine-tool")).toHaveValue("llm.complete");
  await expect(app.getByTestId("interpreter-model")).toHaveCount(0);
  await expect(app.getByTestId("interpreter-stop")).toBeDisabled();
  await expect(app.getByTestId("interpreter-recent")).toContainText("听到的原话与译文会实时显示在这里");
  await expect(app.getByTestId("interpreter-note")).toContainText("记在「用量」的“同传”名下");
  await useDeepSeekAsr(page);

  // 扫描进程并点击进程芯片切换
  await app.getByTestId("interpreter-scan").click();
  await expect(app.getByTestId("interpreter-toast")).toContainText("已扫描进程");
  const discordChip = app.locator('[data-testid="interpreter-process-chip"][data-exe="Discord.exe"]');
  await expect(discordChip).toHaveAttribute("aria-pressed", "false");
  await discordChip.click();
  await expect(discordChip).toHaveAttribute("aria-pressed", "true");
  await expect(app.getByTestId("interpreter-app")).toHaveValue("Discord.exe");
  await expect.poll(async () => (await settings(page)).plugins?.interpreter?.settings?.app).toBe("Discord.exe");

  // 听哪个程序校验：写非 .exe 报错标红，点“开始听队友”不启动
  await app.getByTestId("interpreter-app").fill("Discord");
  await app.getByTestId("interpreter-app").press("Enter");
  await expect(app.getByTestId("interpreter-toast")).toContainText("进程名");
  await expect(app.getByTestId("interpreter-app")).toHaveAttribute("aria-invalid", "true");
  await app.getByTestId("interpreter-start").click();
  await expect(app.getByTestId("interpreter-toast")).toContainText("进程名");
  await expect(listening).toHaveText("没在听");

  // 恢复合法进程名，测试内联偏好保存（自定义目标语言、弹幕、发言输出语音再切回聊天、engineTool）
  await app.getByTestId("interpreter-app").fill("Discord.exe");
  await app.getByTestId("interpreter-app").press("Enter");
  await expect(app.getByTestId("interpreter-app")).not.toHaveAttribute("aria-invalid", "true");

  await app.getByTestId("interpreter-target").selectOption("__custom__");
  const customInput = app.getByTestId("interpreter-target-custom");
  await expect(customInput).toBeVisible();
  await customInput.fill("粤语");
  await customInput.press("Enter");

  await app.getByTestId("interpreter-display-danmaku").click();
  await expect(app.getByTestId("interpreter-display")).toHaveAttribute("data-value", "danmaku");

  await app.getByTestId("interpreter-speak-output-voice").click();
  await expect(app.getByTestId("interpreter-speak-output")).toHaveAttribute("data-value", "voice");
  await expect(app.getByTestId("interpreter-voice-hint")).toBeVisible();
  await app.getByTestId("interpreter-speak-output-chat").click();
  await expect(app.getByTestId("interpreter-voice-hint")).toHaveCount(0);

  await app.getByTestId("interpreter-speak-target").fill("英语");
  await app.getByTestId("interpreter-speak-target").press("Enter");

  // 非法 engineTool 被拒并标红
  await app.getByTestId("interpreter-engine-tool").fill("1bad..tool");
  await app.getByTestId("interpreter-engine-tool").press("Enter");
  await expect(app.getByTestId("interpreter-engine-tool")).toHaveAttribute("aria-invalid", "true");
  await app.getByTestId("interpreter-engine-tool").fill("my_mt.translate");
  await app.getByTestId("interpreter-engine-tool").press("Enter");
  await expect(app.getByTestId("interpreter-engine-tool")).not.toHaveAttribute("aria-invalid", "true");

  await expect.poll(async () => (await settings(page)).plugins?.interpreter?.settings).toMatchObject({
    app: "Discord.exe",
    target: "粤语",
    display: "danmaku",
    speak_output: "chat",
    speak_target: "英语",
    engine_tool: "my_mt.translate",
  });

  // 进插件设置页也能看到相同设置与最新两条自带自动化
  await app.getByTestId("interpreter-options").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  const form = page.getByTestId("plugin-settings-form");
  await expect(form.getByTestId("plugin-setting-app")).toHaveValue("Discord.exe");
  await expect(page.locator('[data-testid="plugin-automation"][data-automation-id="interpreter.listen"]')).toHaveAttribute("data-enabled", "true");
  await expect(page.locator('[data-testid="plugin-automation"][data-automation-id="interpreter.listen"]')).toContainText("队友外语同传");
  await expect(page.locator('[data-testid="plugin-automation"][data-automation-id="interpreter.speak"]')).toHaveAttribute("data-enabled", "false");
  await expect(page.locator('[data-testid="plugin-automation"][data-automation-id="interpreter.speak"]')).toContainText("我的发言同传");
  await page.getByTestId("plugin-app-name").click();

  // 直接开始听队友（直调 interpreter.speaker.start，不走 kotone.automation.run）
  await app.getByTestId("interpreter-start").click();
  await expect(app.getByTestId("interpreter-toast")).toHaveText("已开始听：Discord.exe");
  await expect(listening).toHaveText("正在听：Discord.exe");
  await expect(app.getByTestId("interpreter-recognizer")).toHaveText("识别：deepseek-asr · 在线 · 每句上传计费");
  await expect(app.getByTestId("interpreter-stop")).toBeEnabled();
  await expect(app.getByTestId("interpreter-start")).toBeDisabled();
  await expect(app.getByTestId("interpreter-app")).toBeDisabled();

  // 实时双语字幕流：已译（译文主字 + 原文小字）与待译
  await heard(page, { orig: "They're coming from the left.", trans: "佢哋从左边过嚟紧。", app: "Discord.exe", language: "en" });
  await expect(app.getByTestId("interpreter-translation")).toHaveText("佢哋从左边过嚟紧。");
  await expect(app.getByTestId("interpreter-original")).toHaveText("They're coming from the left.");
  await expect(app.getByTestId("interpreter-line").first()).toContainText("Discord.exe");

  await heard(page, { orig: "Watch mid!", app: "Discord.exe", language: "en" });
  await expect(app.getByTestId("interpreter-pending")).toHaveText("翻译中…");
  await screenshot(page, { path: shot(testInfo, "interpreter-page") });

  const used = await calls(page);
  expect(used).toContainEqual({ plugin: "interpreter", tool: "interpreter.speaker.start" });
  expect(used.some((c) => c.tool === "kotone.automation.run")).toBe(false);

  // 直接停止
  await app.getByTestId("interpreter-stop").click();
  await expect(app.getByTestId("interpreter-toast")).toHaveText("停了 1 路");
  await expect(listening).toHaveText("没在听");
  expect(await calls(page)).toContainEqual({ plugin: "interpreter", tool: "interpreter.stop" });

  // 关掉插件：首页收起、工具拒绝、设置保留
  await page.getByTestId("plugin-page-back").click();
  await card.getByTestId("plugins-card-interpreter-enabled").click();
  await expect(card.getByTestId("plugins-card-interpreter-off")).toBeVisible();
  await card.getByTestId("plugins-card-interpreter-open").click();
  await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveCount(0);
  expect(await pageCall(page, "interpreter", "interpreter.home")).toContain("interpreter is off");
});

test("old click-gated and polling tools are gone, and direct start uses current game when app is empty", async ({ page }, testInfo) => {
  await open(page, testInfo);
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const app = await appFrame(page);
  await useDeepSeekAsr(page);
  const listening = app.getByTestId("interpreter-listening");
  await expect(listening).toHaveText("没在听");

  for (const gone of ["interpreter.page.start", "interpreter.page.stop", "interpreter.speaker.read", "interpreter.mic.read"]) {
    expect(await pageCall(page, "interpreter", gone)).not.toBe("called");
  }
  expect(await pageCall(page, "interpreter", "kotone.automation.run", { automation: "game-voice.try-say" })).toContain("only run its own");

  await app.getByTestId("interpreter-start").click();
  await expect(listening).toHaveText("正在听：TslGame.exe");
  expect(await pageCall(page, "interpreter", "interpreter.stop")).toBe("called");
  await expect(listening).toHaveText("没在听");
});

test("empty program means the current game, and her ui.open (old address too) lands on the interpreter page in the right sidebar", async ({ page }, testInfo) => {
  await open(page, testInfo);
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "interpreter");
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const app = await appFrame(page);
  await useDeepSeekAsr(page);
  await app.getByTestId("interpreter-start").click();
  await expect(app.getByTestId("interpreter-listening")).toHaveText("正在听：TslGame.exe");

  expect(await page.evaluate(`window.kotoneUiOpen({ uri: ${JSON.stringify(OLD_HOME)} })`)).toBe("waiting");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "interpreter");
  await page.locator("[data-sonner-toast]").filter({ hasText: "同传" }).getByRole("button", { name: "打开" }).click();
  const sidebar = page.getByTestId("sidebar-plugin-page");
  await expect(sidebar).toHaveAttribute("data-uri", HOME);
  await expect(sidebar.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "interpreter");
  const view = await appFrame(page);
  await expect(view.getByTestId("interpreter-stop")).toBeEnabled();
  await expect(view.getByTestId("interpreter-listening")).toHaveText("正在听：TslGame.exe");
});

test("the page says which recognition interpreting uses and refuses direct start when recognition is not ready", async ({ page }, testInfo) => {
  await open(page, testInfo);
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  const app = await appFrame(page);
  const listening = app.getByTestId("interpreter-listening");
  await expect(app.getByTestId("interpreter-sessions-box")).toContainText("SenseVoice");

  const recognition = app.getByTestId("interpreter-recognition");
  await expect(recognition).toHaveAttribute("data-ready", "false");
  await expect(recognition).toContainText("识别现在用不了");
  await expect(app.getByTestId("interpreter-recognition-reason")).toContainText("SenseVoice");
  await expect(app.getByTestId("interpreter-recognition-models")).toBeVisible();
  await screenshot(page, { path: shot(testInfo, "interpreter-recognition-not-ready") });

  // 直接调 speaker.start 立即报错，不会挂起等待
  await app.getByTestId("interpreter-start").click();
  await expect(app.getByTestId("interpreter-toast")).toContainText("开不了：");
  await expect(listening).toHaveText("没在听");

  // 换成 DeepSeek 在线识别后即可立即启动
  await useDeepSeekAsr(page);
  await expect(recognition).toHaveAttribute("data-ready", "true", { timeout: 10_000 });
  await expect(recognition).toHaveAttribute("data-online", "true");
  await expect(recognition).toContainText("deepseek-asr");
  await expect(recognition).toContainText("每句上传计费");
  await app.getByTestId("interpreter-start").click();
  await expect(listening).toHaveText("正在听：TslGame.exe");
  const recognizer = app.getByTestId("interpreter-recognizer");
  await expect(recognizer).toHaveAttribute("data-online", "true");
  await expect(recognizer).toContainText("deepseek-asr");
  await expect(app.getByTestId("interpreter-session")).toContainText("听到的每一句都会发给它识别，每句计费");
  await expect(app.getByTestId("interpreter-note")).toContainText("在线识别另外按句计费");
  await screenshot(page, { path: shot(testInfo, "interpreter-recognizer-online") });

  await app.getByTestId("interpreter-open-models").click();
  await expect(page.getByTestId("advanced-nav-models")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
});

test("翻我说的话 directly opens microphone listening and shows mic bilingual subtitles", async ({ page }, testInfo) => {
  await open(page, testInfo);
  await useDeepSeekAsr(page);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-interpreter-open").click();
  const app = await appFrame(page);

  await app.getByTestId("interpreter-speak").click();
  await expect(app.getByTestId("interpreter-toast")).toHaveText("已开始听你的麦克风");
  await expect(app.getByTestId("interpreter-listening")).toHaveText("正在听你的麦克风");
  await expect(app.getByTestId("interpreter-speak")).toBeDisabled();

  await heard(page, { orig: "我去拿龙", trans: "I'm taking dragon", source: "mic", language: "zh" });
  await expect(app.getByTestId("interpreter-line")).toContainText("你的麦克风");
  await expect(app.getByTestId("interpreter-translation")).toHaveText("I'm taking dragon");
  await expect(app.getByTestId("interpreter-original")).toHaveText("我去拿龙");
});

test("before her model has a key the page says so and points to 设置 → API 连接; 开始 can't be pressed", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  const app = await appFrame(page);
  const model = app.getByTestId("interpreter-model");
  await expect(model).toContainText("同传要先填 Key");
  await expect(app.getByTestId("interpreter-model-reason")).toContainText("还没有选 API 连接");
  await expect(app.getByTestId("interpreter-start")).toBeDisabled();
  await expect(app.getByTestId("interpreter-speak")).toBeDisabled();
  await app.getByTestId("interpreter-setup").click();
  await expect(page.getByTestId("advanced-nav-connections")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
});
