// 同传插件（ADR 021、038、071）：左侧栏「插件」里有它的卡片（默认开），点开它的首页。第 4 步 6b 起首页是插件自己的 MCP App
// （plugins/interpreter/app/home.html）：设好听哪个程序、译成什么（写进 config.json `plugins.interpreter.settings`，和插件「设置」里
// 宿主照清单画的表单是同一份；怎么显示在那张表单里改），点“开始”跑插件带的自动化“开始听队友”（页面调 kotone.automation.run，记为
// 玩家），它叫她（ask“帮我跑同传：……”），她派一件后台的事去听、去翻；“翻我说的话”跑默认关的“开始翻我说的话”；“停止”调 interpreter.stop。
// 页面不直接调听的工具，旧的“替你对她说一句”的 interpreter.page.* 没有了。今天叫她的次数用完了时“开始”单独说（LIMIT_REACHED）；听哪个程序
// 只能写进程名。浏览器预览里页面由 apps/desktop/vite.config.ts 的
// mcpAppsDevServer 在 127.0.0.1 的另一个端口上给，工具和她的后台照 plugins/interpreter/e2e/mock.ts 模拟。
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Frame, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { bundledInstance } from "../../../apps/desktop/e2e/bundledInstance.cjs";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const HOME = "ui://interpreter/home";
const OLD_HOME = "ui://kotone/interpreter/home";

/** 截图放在仓库的 target/plugin-shots/step4/（实现记录用）；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "step4", `${name}.png`);

/** 页面里的设置（字符串形式求值：这个目录的测试按 CommonJS 编译，函数里的 import() 会被改写）。 */
async function settings(page: Page): Promise<Record<string, unknown> & {
  plugins?: Record<string, { enabled?: boolean; settings?: Record<string, unknown> }>;
}> {
  return page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.getSettings())");
}

/** 首页那一层 iframe（沙盒代理页里面，地址是 /<密钥>/app/interpreter/home）；有几个时是最新的那个。 */
async function appFrame(page: Page): Promise<Frame> {
  const pattern = /\/app\/interpreter\/home$/;
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  return page.frames().filter((f) => pattern.test(f.url())).at(-1)!;
}

/** 插件带的两条自动化（automations/listen.luau、speak.luau）在预览里的实例；`speak` 盖掉默认关。 */
function automations(testInfo: TestInfo, change: { speak?: boolean } = {}) {
  const plugin = { id: "interpreter", name: "同传", version: "0.2.0" };
  const file = (id: string) => join(testInfo.project.testDir, "interpreter", "automations", `${id}.luau`);
  return [bundledInstance(file("listen"), plugin), bundledInstance(file("speak"), plugin, change.speak === undefined ? {} : { enabled: change.speak })];
}

/** 打开预览：她的模型配好了（`mockCompanion=ready`，翻译要用），插件带的自动化放进预览。 */
async function open(page: Page, testInfo: TestInfo, change: { speak?: boolean } = {}) {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.addInitScript((seed) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = seed; }, automations(testInfo, change));
  await page.goto("/#/settings?onboarding=never&mockCompanion=ready");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
}

/** 识别换成 DeepSeek 在线识别（听得懂外语，同传用它；预览里默认选的本地 X-ASR 只认中英文、SenseVoice 没下载）。 */
const useDeepSeekAsr = (page: Page) => page.evaluate("import('/src/lib/ipc.ts').then((ipc) => ipc.setActiveModel('deepseek-asr', 'deepseek-asr'))");

/** 页面调工具（和 McpAppFrame 的 tools/call 走同一个 pluginsMock.pluginCall）：成功回 "called"，失败回错误。 */
const pageCall = (page: Page, plugin: string, tool: string, args: Record<string, unknown> = {}) => page.evaluate(`import("/src/lib/ipc/pluginsMock.ts")
  .then((plugins) => plugins.pluginCall(${JSON.stringify(plugin)}, ${JSON.stringify(tool)}, ${JSON.stringify(args)}))
  .then(() => "called", (e) => String(e))`) as Promise<string>;

/** 地基的“听”交给插件一句（预览：放进首页“最近听到的”）。 */
const heard = (page: Page, line: Record<string, unknown>) =>
  page.evaluate(`import("/src/lib/ipc/pluginsMock.ts").then((plugins) => plugins.interpreterHeard(${JSON.stringify(line)}))`);

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

/** 存进对话里交给她的那几条（自动化 ask() 的系统消息，source = automation：说明一行，下面就是那句话）：`[说明, 那句话]`。 */
const askedMessages = (page: Page) => page.evaluate(`import("/src/lib/agent.ts").then(async (agent) => {
  const state = await agent.agentState();
  const conversations = await Promise.all(state.conversations.map((c) => agent.agentConversation(c.id)));
  return conversations.flatMap((c) => (c ? c.messages : []))
    .filter((m) => m.role === "user" && m.source === "automation")
    .map((m) => { const lines = m.text.split("\\n"); return [lines[0], lines.slice(1).join("\\n")]; });
})`) as Promise<[string, string][]>;

/** “开始”替你交给她的那句：聊天里有那条系统消息（写着是哪条自动化），存进对话、交给她的那条消息说明之后正好是这句话（一字不差）。
 * 6b 审查起聊天里不另外显示这句话（ChatTurn 的系统消息只写“自动化「…」”那一行，点开看附件），所以照对话里存的那条查。 */
async function expectAsked(page: Page, automation: string, sentence: string) {
  await page.getByTestId("sidebar-conversations").getByTestId("agent-conversation").first().click();
  const system = page.getByTestId("agent-system-message").filter({ hasText: `自动化「${automation}」` });
  await expect(system.last()).toBeVisible();
  await expect.poll(async () => (await askedMessages(page)).filter(([head]) => head.includes(`自动化「${automation}」`)).map(([, text]) => text))
    .toContain(sentence);
}

test("interpreter is a plugin: on by default, set the program and language on its page and the display in its settings, start (runs 开始听队友) and stop", async ({ page }, testInfo) => {
  await open(page, testInfo);

  // 左侧栏「插件」：同传的卡片，默认开
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-interpreter");
  await expect(card).toContainText("同传");
  await expect(card.getByTestId("plugins-card-interpreter-enabled")).toHaveAttribute("aria-checked", "true");

  // 点卡片进插件的首页（插件自己的 MCP App）：还没在听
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
  // 2026-11-26 起默认气泡（悬浮窗里一行，ADR 043 D11）
  await expect(app.getByTestId("interpreter-display")).toHaveText("气泡");
  // 她的模型配好了：不提“先填 Key”；停止在没在听时点不了
  await expect(app.getByTestId("interpreter-model")).toHaveCount(0);
  await expect(app.getByTestId("interpreter-stop")).toBeDisabled();
  await expect(app.getByTestId("interpreter-recent")).toContainText("听到的原话会一句一句列在这里");
  await expect(app.getByTestId("interpreter-recent")).toContainText("“这局的同传”卡片");
  await expect(app.getByTestId("interpreter-note")).toContainText("记在「用量」的“同传”名下");
  await useDeepSeekAsr(page);

  // 听哪个程序只能写进程名（第 4 步 6b 审查，interpreter.home.save 照 src/prefs.rs 的 parse_apps 拒）：写成“Discord”没存上，页面说原因、
  // 输入框标红，不悄悄丢；这时点“开始”也不跑（不然她会照旧的设置去听）
  await app.getByTestId("interpreter-app").fill("Discord");
  await app.getByTestId("interpreter-app").press("Enter");
  await expect(app.getByTestId("interpreter-toast")).toContainText("没存上：");
  await expect(app.getByTestId("interpreter-toast")).toContainText("进程名");
  await expect(app.getByTestId("interpreter-app")).toHaveAttribute("aria-invalid", "true");
  await expect(app.getByTestId("interpreter-app")).toHaveValue("Discord");
  expect((await settings(page)).plugins?.interpreter?.settings?.app ?? "").toBe("");
  await app.getByTestId("interpreter-start").click();
  await expect(app.getByTestId("interpreter-toast")).toContainText("进程名");
  await expect(listening).toHaveText("没在听");
  expect(await calls(page)).not.toContainEqual({ plugin: "interpreter", tool: "kotone.automation.run" });

  // 听 Discord、译成日语：写进插件自己的设置
  await app.getByTestId("interpreter-app").fill("Discord.exe");
  await app.getByTestId("interpreter-app").press("Enter");
  await app.getByTestId("interpreter-target").selectOption("日语");
  await expect.poll(async () => (await settings(page)).plugins?.interpreter?.settings).toMatchObject({ app: "Discord.exe", target: "日语" });
  await expect(app.getByTestId("interpreter-app")).not.toHaveAttribute("aria-invalid", "true");
  // 怎么显示：插件的「设置」（宿主照清单画的表单）；表单里是刚存的程序和语言
  await app.getByTestId("interpreter-options").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  const form = page.getByTestId("plugin-settings-form");
  await expect(form.getByTestId("plugin-setting-app")).toHaveValue("Discord.exe");
  await form.getByTestId("plugin-setting-display").click();
  await page.getByRole("option", { name: "弹幕" }).click();
  await form.getByTestId("plugin-settings-save").click();
  await expect.poll(async () => (await settings(page)).plugins?.interpreter?.settings).toEqual({
    app: "Discord.exe",
    target: "日语",
    display: "danmaku",
  });
  await page.getByTestId("plugin-app-name").click();
  await expect(app.getByTestId("interpreter-display")).toHaveText("弹幕");
  await expect(app.getByTestId("interpreter-target")).toHaveValue("日语");

  // 开始：跑插件带的自动化“开始听队友”（记为玩家），她的后台在听 Discord，用 DeepSeek 在线识别
  await app.getByTestId("interpreter-start").click();
  await expect(app.getByTestId("interpreter-toast")).toHaveText("已经叫她开始听了");
  await expect(listening).toHaveText("正在听：Discord.exe");
  await expect(app.getByTestId("interpreter-recognizer")).toHaveText("识别：deepseek-asr · 在线 · 每句上传计费");
  await expect(app.getByTestId("interpreter-stop")).toBeEnabled();
  await expect(app.getByTestId("interpreter-start")).toBeDisabled();
  await expect(app.getByTestId("interpreter-app")).toBeDisabled();
  await heard(page, { text: "They’re coming from the left.", app: "Discord.exe", language: "en" });
  await expect(app.getByTestId("interpreter-original")).toHaveText("They’re coming from the left.");
  await expect(app.getByTestId("interpreter-line")).toContainText("Discord.exe");
  // 页面只列原话，不放译文（译文在悬浮窗和聊天里“这局的同传”卡片）
  await expect(app.getByTestId("interpreter-translation")).toHaveCount(0);
  await screenshot(page, { path: shot(testInfo, "interpreter-page") });
  const used = await calls(page);
  expect(used).toContainEqual({ plugin: "interpreter", tool: "kotone.automation.run" });
  expect(used.some((c) => /^interpreter\.(speaker|mic)\./.test(c.tool))).toBe(false);

  // 停止：停掉这个插件开着的几路，不听了
  await app.getByTestId("interpreter-stop").click();
  await expect(app.getByTestId("interpreter-toast")).toHaveText("停了 1 路");
  await expect(listening).toHaveText("没在听");
  expect(await calls(page)).toContainEqual({ plugin: "interpreter", tool: "interpreter.stop" });

  // 关掉插件（卡片上的开关）：宿主只说它关着、指到开关，不放首页；设置还在
  await page.getByTestId("plugin-page-back").click();
  await card.getByTestId("plugins-card-interpreter-enabled").click();
  await expect(card.getByTestId("plugins-card-interpreter-off")).toBeVisible();
  await card.getByTestId("plugins-card-interpreter-open").click();
  await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveCount(0);
  await expect.poll(async () => (await settings(page)).plugins?.interpreter).toMatchObject({
    enabled: false,
    settings: { app: "Discord.exe", target: "日语", display: "danmaku" },
  });
  // 插件关着：页面跑不了它带的自动化，工具也不让调
  expect(await pageCall(page, "interpreter", "kotone.automation.run", { automation: "listen" })).toContain("interpreter is off");
  expect(await pageCall(page, "interpreter", "interpreter.home")).toContain("interpreter is off");

  // 聊天里是“开始听队友”替你说的那句（她照它派后台的事）
  await expectAsked(page, "开始听队友", "帮我跑同传：听队友说的话（听哪个程序照同传设置），每句外语翻成日语，用弹幕显示。");
});

// ADR 061 第 3 期的“开始 / 停止替你对她说一句，只在你刚点了的那一次里能用”（interpreter.page.start / stop）第 4 步 6b 删了：页面碰到玩家
// 的事只经插件自带的自动化（锚点原则 5），能不能跑只看权限表和那一条开没开。脚本直接调旧工具都没有这个工具、她的耳朵不开；
// 页面只能跑同传自己带的自动化，别的插件的、写错的都被拒；你真的点“开始”照常。
test("the page touches her only through its own automations: the old click-gated tools are gone and kotone.automation.run runs only interpreter's own", async ({ page }, testInfo) => {
  await open(page, testInfo);
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const app = await appFrame(page);
  await useDeepSeekAsr(page);
  const listening = app.getByTestId("interpreter-listening");
  await expect(listening).toHaveText("没在听");

  // 旧的“替你说一句”的工具没有了：直接调、脚本点了再调都被拒，她的耳朵不开
  expect(await pageCall(page, "interpreter", "interpreter.page.start")).not.toBe("called");
  expect(await pageCall(page, "interpreter", "interpreter.page.stop")).not.toBe("called");
  await app.evaluate(() => (document.querySelector('[data-testid="interpreter-home"]') as HTMLElement).click());
  expect(await pageCall(page, "interpreter", "interpreter.page.start")).not.toBe("called");
  // 页面也调不了她的听的工具（只给她）
  expect(await pageCall(page, "interpreter", "interpreter.speaker.start", { apps: ["Discord.exe"] })).not.toBe("called");
  // 只能跑同传自己带的自动化：别的插件的、没有的、带插件名的都被拒；别的插件的页面跑不了同传的
  expect(await pageCall(page, "interpreter", "kotone.automation.run", { automation: "try-say" })).toContain("has no automation");
  expect(await pageCall(page, "interpreter", "kotone.automation.run", { automation: "game-voice.try-say" })).toContain("only run its own");
  expect(await pageCall(page, "interpreter", "kotone.automation.run", { automation: "interpreter.listen" })).toContain("only run its own");
  expect(await pageCall(page, "game-voice", "kotone.automation.run", { automation: "listen" })).toContain("has no automation");
  // 插件里一路都没开（直接问插件，不等页面下一次刷新），页面上也没在听
  expect(await page.evaluate(`import("/src/lib/ipc/pluginsMock.ts")
    .then((plugins) => plugins.pluginCall("interpreter", "interpreter.home", {})).then((r) => r.structuredContent.sessions.length)`)).toBe(0);
  await expect(listening).toHaveText("没在听");

  // 你真的点了“开始”：照常跑“开始听队友”，空着的程序是现在的游戏
  await app.getByTestId("interpreter-start").click();
  await expect(listening).toHaveText("正在听：TslGame.exe");
  // 停止不碰玩家（只是不听了）：页面直接调 interpreter.stop，不用先点
  expect(await pageCall(page, "interpreter", "interpreter.stop")).toBe("called");
  await expect(listening).toHaveText("没在听");
  await expectAsked(page, "开始听队友", "帮我跑同传：听队友说的话（听哪个程序照同传设置），每句外语翻成中文，用气泡显示。");
});

test("empty program means the current game, and her ui.open (old address too) lands on the interpreter page in the right sidebar", async ({ page }, testInfo) => {
  await open(page, testInfo);
  // 旧对话里的“去看看：设置 → 插件 → 同传”
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "interpreter");
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  await expect(page.getByTestId("settings-nav-plugins")).toHaveAttribute("aria-current", "page");
  const app = await appFrame(page);
  await useDeepSeekAsr(page);
  await app.getByTestId("interpreter-start").click();
  await expect(app.getByTestId("interpreter-listening")).toHaveText("正在听：TslGame.exe");

  // 她打开插件的页面（旧地址 ui://kotone/interpreter/home，以前的对话、热键里记着它）：玩家正在插件页，不切过去（共享资源评估第二节
  // 第 6 条）；点提示上的“打开”在聊天页的右侧栏打开新首页
  expect(await page.evaluate(`window.kotoneUiOpen({ uri: ${JSON.stringify(OLD_HOME)} })`)).toBe("waiting");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "interpreter");
  await page.locator("[data-sonner-toast]").filter({ hasText: "同传" }).getByRole("button", { name: "打开" }).click();
  const sidebar = page.getByTestId("sidebar-plugin-page");
  await expect(sidebar).toHaveAttribute("data-uri", HOME);
  await expect(sidebar.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "interpreter");
  const view = await appFrame(page);
  await expect(view.getByTestId("interpreter-stop")).toBeEnabled();
  await expect(view.getByTestId("interpreter-listening")).toHaveText("正在听：TslGame.exe");
  await expectAsked(page, "开始听队友", "帮我跑同传：听队友说的话（听哪个程序照同传设置），每句外语翻成中文，用气泡显示。");
});

test("the page says which recognition interpreting uses: with SenseVoice not downloaded her ears don't open; online DeepSeek with its cost; models are changed in one place", async ({ page }, testInfo) => {
  await open(page, testInfo);
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('设置 → 插件 → 同传'))");
  const app = await appFrame(page);
  const listening = app.getByTestId("interpreter-listening");
  await expect(app.getByTestId("interpreter-sessions-box")).toContainText("SenseVoice");
  // 第 4 步 6c：开始以前就写明识别现在用不了（地基照开始听时同一条规则挑：X-ASR 听不懂外语、SenseVoice 没下载），给去处；
  // “开始”照旧能点（待玩家定要不要拦）
  const recognition = app.getByTestId("interpreter-recognition");
  await expect(recognition).toHaveAttribute("data-ready", "false");
  await expect(recognition).toContainText("识别现在用不了");
  await expect(app.getByTestId("interpreter-recognition-reason")).toContainText("SenseVoice");
  await expect(app.getByTestId("interpreter-recognition-models")).toBeVisible();
  await expect(app.getByTestId("interpreter-start")).toBeEnabled();
  await screenshot(page, { path: shot(testInfo, "interpreter-recognition-not-ready") });

  // 预览里选的是本地 X-ASR（只认中英文）、SenseVoice 没下载：点“开始”叫了她，可她的后台开不起来，页面上没有在听的一路
  await app.getByTestId("interpreter-start").click();
  await expect(listening).toHaveText("已经叫她开始听了，等她开起来…");
  await expect(app.getByTestId("interpreter-idle")).toBeVisible();
  await expect(app.getByTestId("interpreter-recognizer")).toHaveCount(0);

  // 换成 DeepSeek 在线识别：开始以前就写明开始以后用它、在线、每句计费（首页过几秒重新读一次）；再点开始，同传用它，不用下载；
  // 写明队友的声音会发出去、每句计费
  await useDeepSeekAsr(page);
  await expect(recognition).toHaveAttribute("data-ready", "true", { timeout: 10_000 });
  await expect(recognition).toHaveAttribute("data-online", "true");
  await expect(recognition).toContainText("deepseek-asr");
  await expect(recognition).toContainText("每句上传计费");
  await expect(app.getByTestId("interpreter-recognition-reason")).toHaveCount(0);
  await app.getByTestId("interpreter-start").click();
  await expect(listening).toHaveText("正在听：TslGame.exe");
  const recognizer = app.getByTestId("interpreter-recognizer");
  await expect(recognizer).toHaveAttribute("data-online", "true");
  await expect(recognizer).toContainText("deepseek-asr");
  await expect(recognizer).toContainText("在线");
  await expect(app.getByTestId("interpreter-session")).toContainText("听到的每一句都会发给它识别，每句计费");
  await expect(app.getByTestId("interpreter-note")).toContainText("在线识别另外按句计费");
  await screenshot(page, { path: shot(testInfo, "interpreter-recognizer-online") });

  // “去「设置 → 模型」换识别”：换模型只有一个地方
  await app.getByTestId("interpreter-open-models").click();
  await expect(page.getByTestId("advanced-nav-models")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
});

test("翻我说的话 runs the bundled 开始翻我说的话, off by default: the page says so and 去允许 opens the plugin settings where it is turned on", async ({ page }, testInfo) => {
  await open(page, testInfo);
  await useDeepSeekAsr(page);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-interpreter-open").click();
  const app = await appFrame(page);
  // 默认关：点了跑不成，说清楚是哪一条、给“去允许”；她的耳朵不开，聊天里没有替你说的话；不弹前端确认框
  await app.getByTestId("interpreter-speak").click();
  const blocked = app.getByTestId("interpreter-blocked");
  await expect(blocked).toHaveAttribute("data-automation", "speak");
  await expect(blocked).toHaveAttribute("data-reason", "off");
  await expect(blocked).toContainText("“翻我说的话”是这个插件带的自动化“开始翻我说的话”");
  await expect(blocked).toContainText("interpreter.speak is off");
  await expect(app.getByTestId("interpreter-toast")).toContainText("没叫上她");
  await expect(app.getByTestId("interpreter-listening")).toHaveText("没在听");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await screenshot(page, { path: shot(testInfo, "interpreter-speak-blocked") });
  // 去允许：插件的设置，“这个插件带的自动化”里有它（关着），打开
  await blocked.getByTestId("interpreter-allow").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  const item = page.locator('[data-testid="plugin-automation"][data-automation-id="interpreter.speak"]');
  await expect(item.getByTestId("plugin-automation-name")).toHaveText("开始翻我说的话");
  await expect(item).toHaveAttribute("data-enabled", "false");
  // “开始听队友”默认开
  await expect(page.locator('[data-testid="plugin-automation"][data-automation-id="interpreter.listen"]')).toHaveAttribute("data-enabled", "true");
  await item.getByTestId("plugin-automation-toggle").click();
  await expect(item).toHaveAttribute("data-enabled", "true");
  // 回到首页再点：跑了，提示收起，她在听你的麦克风
  await page.getByTestId("plugin-app-name").click();
  await app.getByTestId("interpreter-speak").click();
  await expect(app.getByTestId("interpreter-toast")).toHaveText("已经叫她翻你说的话了");
  await expect(app.getByTestId("interpreter-blocked")).toHaveCount(0);
  await expect(app.getByTestId("interpreter-listening")).toHaveText("正在听你的麦克风");
  await expect(app.getByTestId("interpreter-speak")).toBeDisabled();
  await heard(page, { text: "我去拿龙", source: "mic", language: "zh" });
  await expect(app.getByTestId("interpreter-line")).toContainText("你的麦克风");
  await expectAsked(page, "开始翻我说的话", "帮我跑同传：翻我说的话——听我的麦克风，把我说的每一句翻成队友的语言（听不出来就用英语），发到游戏聊天。");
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

/** 同传带的自动化能做什么（后端 `plugin_automation_grants` 的样子，照 crates/kotone-plugin/examples/hello/automation-grants.json）：内置、
 * 点过“好”、两条都叫她（第二档“叫她”开着），叫她每天最多 `limit` 次、今天已经叫了 `today` 次。 */
function interpreterGrants(limit: number, today: number) {
  return {
    plugin: "interpreter", name: "同传", builtin: true, accepted: true,
    automations: [
      { id: "interpreter.listen", name: "开始听队友", enabled: true, defaultEnabled: true },
      { id: "interpreter.speak", name: "开始翻我说的话", enabled: false, defaultEnabled: false },
    ],
    firstTier: [],
    secondTier: [
      { output: "game_chat.send", on: true, default: true, automations: ["开始翻我说的话"] },
      { output: "ask", on: true, default: true, automations: ["开始听队友", "开始翻我说的话"] },
    ],
    asks: { used: true, limit, default: 20, max: 500, today, broken: false },
    methods: null, tools: [], skills: [], network: [],
  };
}

// 第 4 步 6b 审查：页面上点“开始”跑的自动化会叫她，这个插件的自动化今天叫她的次数用完了（每天 N 次，默认 20，插件的设置里能调）时宿主回
// `LIMIT_REACHED：…`（后端 automation::grants::page_asks_left）。页面单独说“今天叫她的次数用完了”，不说成“关着或者还没允许”；按钮去插件的
// 设置，调高上限以后再点就跑了。
test("when today's asks are used up, 开始 says so (not 'off or not allowed') and points to the plugin settings where the limit is raised", async ({ page }, testInfo) => {
  await page.addInitScript((grants) => { (window as unknown as Record<string, unknown>).__kotonePluginGrantsSeed = grants; }, [interpreterGrants(20, 20)]);
  await open(page, testInfo);
  await useDeepSeekAsr(page);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-interpreter-open").click();
  const app = await appFrame(page);
  await app.getByTestId("interpreter-start").click();
  const blocked = app.getByTestId("interpreter-blocked");
  await expect(blocked).toHaveAttribute("data-automation", "listen");
  await expect(blocked).toHaveAttribute("data-reason", "limit");
  await expect(blocked).toHaveText(/今天叫她的次数用完了（每天最多 20 次）：明天再开，或者在插件的设置里调高。/);
  await expect(blocked).not.toContainText("关着或者还没允许");
  await expect(blocked).not.toContainText("LIMIT_REACHED");
  await expect(app.getByTestId("interpreter-toast")).toHaveText("没叫上她：今天叫她的次数用完了（每天最多 20 次）：明天再开，或者在插件的设置里调高。");
  await expect(app.getByTestId("interpreter-listening")).toHaveText("没在听");
  await screenshot(page, { path: shot(testInfo, "interpreter-asks-used-up") });

  // 去插件的设置：“调用 琴音”每天的上限在这里调（已确认默认折叠，展开后调成 25）
  await blocked.getByTestId("interpreter-allow").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  const grants = page.getByTestId("plugin-automations-grants");
  await grants.getByTestId("plugin-grants-collapse-toggle").click();
  await expect(grants.getByTestId("plugin-grants-asks-today")).toHaveText("今日已调用 20 次");
  const limit = grants.getByTestId("plugin-grants-asks-limit");
  await limit.fill("25");
  await limit.press("Enter");
  await limit.blur();
  await expect(grants.locator('[data-testid="plugin-grants-second"][data-output="ask"]')).toContainText("每日上限 25 次");

  // 回到首页再点：跑了，提示收起
  await page.getByTestId("plugin-app-name").click();
  await app.getByTestId("interpreter-start").click();
  await expect(app.getByTestId("interpreter-toast")).toHaveText("已经叫她开始听了");
  await expect(app.getByTestId("interpreter-blocked")).toHaveCount(0);
  await expect(app.getByTestId("interpreter-listening")).toHaveText("正在听：TslGame.exe");
});
