import { expect, test, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";
import { bundledInstance, readHeader } from "./bundledInstance.cjs";
import { screenshot } from "./screenshot.cjs";

// 同传、游戏语音、网易云音乐的推送（ADR 043 D11，B 轮第 4 条）：
// - 同传“这局的同传”：一局一张卡片，每翻好一句原地加一行（译文、原话一行小字），推送的一行是最新的那句（旧推送 6c 删；6b 起是她的
//   后台的事放的卡片，记成 companion、Kotone 自己画的一行一行的卡片 ui://kotone/companion/lines，同样一行一行累积）；
// - 游戏语音“她对队友说了”：上一句说完后 2 分钟内的几句一张卡片（第 4 步 3b 起是游戏语音自带的自动化放的卡片，3c 起卡片是插件自己的
//   MCP App app/cards/said.html；以前对话里旧地址 ui://kotone/game-voice/said 的卡片照插件给的旧地址表显示成它）；
// - 网易云音乐“登录过期”：卡片上的“登录网易云音乐”调 music.login_start（不打开右侧栏），登好了原地变成“已登录”（第 4 步 4b 起卡片是
//   插件自己的 MCP App app/cards/login.html；以前对话里旧地址 ui://kotone/music/login 的卡片照插件给的旧地址表显示成它）；
// - 同传的推送第 4 步 6c 删了，插件页「设置」里没有它那一行；游戏语音、网易云音乐的那一条成了自带的自动化（第 4 步 3b、4a），列在
//   「设置」的“这个插件带的自动化”里。
// 聊天那一段用 @tauri-apps/api/mocks 模拟 agent_* 命令和 kotone://push 事件（照 push.spec.ts），不接任何 AI；插件的命令交给
// 浏览器预览的 pluginsMock，只有 music.login_start 由这里回答并记下来。合并规则、key、事件由各插件的 Rust 测试管。

interface Bridge {
  calls: { tool: string; args: Record<string, unknown> }[];
  push(event: unknown): Promise<void>;
  notices: Record<string, { role: "notice"; atMs: number; text: string; push: Record<string, unknown> }>;
}
declare global {
  interface Window {
    otherPushTest: Bridge;
  }
}

const shot = (name: string) => fileURLToPath(new URL(`../../../target/plugin-shots/round-b-plugins/${name}.png`, import.meta.url));

// 游戏语音的卡片是插件的 MCP App：页面在 127.0.0.1 的另一个端口上（和 plugin-app-host.spec.ts 一样）
test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });
const SAID_CARD = "ui://game-voice/cards/said";
const LOGIN_CARD = "ui://music/cards/login";

const T = 1_800_000_000_000;
const LINES_KEY = `lines:${T - 300_000}`;
const SAID_KEY = `said:${T - 200_000}`;
const LOGIN_KEY = `login:${T - 100_000}`;

async function openChat(page: Page) {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await page.route("**/__other-push-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__other-push-test#/settings?onboarding=never");
  await page.evaluate(async ({ T, LINES_KEY, SAID_KEY, LOGIN_KEY }) => {
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    // i18n-ignore-start：示例对话
    const notice = (plugin: string, pluginName: string, trigger: string, key: string, title: string, uri: string, atMs: number,
      data: unknown, line?: string) => ({
      role: "notice" as const, text: `${pluginName} 推送：${title}`, atMs,
      push: {
        plugin, pluginName, trigger, title, key,
        card: { title, ui: { uri }, structuredContent: data },
        ...(line ? { line: { cells: [{ text: line }] } } : {}),
      },
    });
    const lines = notice("interpreter", "同传", "lines", LINES_KEY, "这局的同传", "ui://kotone/interpreter/lines", T - 300_000, {
      target: "中文", startedAtMs: T - 300_000, total: 2,
      lines: [
        { text: "敌人在红房子后面", heard: "Enemy behind the red house", app: "TslGame.exe", atMs: T - 300_000 },
        { text: "我需要医疗包", heard: "I need a medkit", atMs: T - 280_000 },
      ],
    }, "我需要医疗包");
    const said = notice("game-voice", "开黑语音", "said", SAID_KEY, "她对队友说了", "ui://kotone/game-voice/said", T - 200_000, {
      lines: [{ text: "我去拿龙", atMs: T - 200_000 }, { text: "等我一下", atMs: T - 150_000 }],
    });
    const login = notice("music", "网易云音乐", "login", LOGIN_KEY, "登录过期", "ui://kotone/music/login", T - 100_000, { stage: "expired" });
    const conversation = {
      version: 1, id: "c1", title: "这局", createdAtMs: T - 600_000, updatedAtMs: T - 100_000,
      messages: [
        { role: "user", text: "帮我盯着队友说的话", source: "chat", atMs: T - 600_000 },
        { role: "assistant", text: "交给我。", atMs: T - 599_000 },
        lines, said, login,
      ],
    };
    // i18n-ignore-end
    const state = {
      current: "c1", running: null, notReadyReason: null,
      conversations: [{ id: "c1", title: conversation.title, createdAtMs: conversation.createdAtMs, updatedAtMs: conversation.updatedAtMs, messageCount: conversation.messages.length }],
    };
    const bridge = {
      calls: [] as { tool: string; args: Record<string, unknown> }[],
      notices: { lines, said, login },
      async push(event: unknown) {
        await emit("kotone://push", event);
      },
    };
    Object.assign(window, { otherPushTest: bridge });
    // 游戏语音开着（卡片是它的页面；插件关着时宿主不给页面）
    await browser.updateSettings({ assistant: { connectionId: "test-ai" }, plugins: { "game-voice": { enabled: true } } });
    mockWindows("settings");
    mockIPC(async (command, args) => {
      const a = (args ?? {}) as Record<string, never>;
      switch (command) {
        case "agent_state": return structuredClone({ ...state, permissions: { mode: "default", rules: {} } });
        case "agent_conversation": return structuredClone(conversation);
        case "agent_held_cards": return [];
        case "automation_runs": return { runs: [] };
        case "usage_conversation": return null;
        case "list_connections": return [{ id: "test-ai", displayName: "测试连接", provider: "test", kind: "remote", baseUrl: "https://example.invalid", model: "test", hasApiKey: true }]; // i18n-ignore
        case "get_startup_options": return { onboarding: "never" };
        case "update_settings": return browser.updateSettings((a as { patch: never }).patch);
        case "plugins_list": return plugins.listPlugins();
        case "plugin_app": return plugins.pluginApp((a as { uri: string }).uri, (a as { plugin?: string }).plugin);
        case "plugin_resource": return plugins.pluginResource((a as { plugin: string }).plugin, (a as { uri: string }).uri);
        case "plugin_call": {
          const { plugin, tool, arguments: toolArgs } = a as { plugin: string; tool: string; arguments: Record<string, unknown> };
          if (tool === "music.login_start") {
            bridge.calls.push({ tool, args: toolArgs });
            return { content: { provider: "netease", account: null, login: { stage: "waiting", qrSvg: null, message: null } } };
          }
          return plugins.pluginCall(plugin, tool, toolArgs);
        }
      }
      if (command.startsWith("plugin:")) return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      const fn = (browser as Record<string, unknown>)[method];
      return typeof fn === "function" ? (fn as () => unknown)() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  }, { T, LINES_KEY, SAID_KEY, LOGIN_KEY });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
}

const pushAt = (page: Page, key: string) => page.locator(`[data-testid="push-item"][data-key="${key}"]`);

// 第 4 步 6c（ADR 071 第 3 期“删掉的”）：同传的推送“这局的同传”和它的卡片（外壳里的 LinesCard，ui://kotone/interpreter/lines）删了，
// 旧对话里存着的那几张照同传插件的旧地址表（oldPages）落到 Kotone 自己画的一行一行的卡片（ui://kotone/companion/lines，CardLines）：
// 来源、标题、推送的一行照存的，每行是译文，照以前的样子：头上“2 句 · 译成中文”，原话一行小字“原话（程序）：…”（没写程序的
// “原话：…”）。以前这里还测“又翻好一句原地更新”——推送删了，旧卡片不会再更新（她现在的卡片原地更新在下一条测，头上照旧是“共 N 条”）。
test("an old interpreter push card in a stored conversation still shows its lines through the rows card", async ({ page }) => {
  await openChat(page);
  const item = pushAt(page, LINES_KEY);
  await expect(item.getByTestId("push-from-name")).toHaveText("同传");
  await expect(item.getByTestId("push-from")).not.toContainText("推送"); // 第 9b 期：不再写“推送”
  await expect(item.getByTestId("push-title")).toHaveText("这局的同传");
  // 推送的一行照存的（当时最新的那句译文）
  await expect(item.getByTestId("push-cell")).toHaveText("我需要医疗包");
  const plugin = item.getByTestId("plugin-card");
  await expect(plugin).toHaveAttribute("data-uri", "ui://kotone/companion/lines");
  await expect(plugin.getByTestId("plugin-card-title")).toHaveText("这局的同传");
  const card = item.getByTestId("card-lines");
  await expect(card.getByTestId("card-lines-count")).toHaveText("2 句 · 译成中文");
  await expect(card.getByTestId("card-lines-count")).toHaveAttribute("data-old", "true");
  const rows = card.getByTestId("card-line");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0).getByTestId("card-line-text")).toHaveText("敌人在红房子后面");
  await expect(rows.nth(0).getByTestId("card-line-detail")).toHaveText("原话（TslGame.exe）：Enemy behind the red house");
  await expect(rows.nth(1).getByTestId("card-line-text")).toHaveText("我需要医疗包");
  await expect(rows.nth(1).getByTestId("card-line-detail")).toHaveText("原话：I need a medkit");
  await expect(item.getByTestId("interpreter-lines-card")).toHaveCount(0);
  await item.scrollIntoViewIfNeeded();
  await screenshot(page, { path: shot("interpreter-old-lines-card") });

  // 卡片本身点了在右侧栏打开（同一个组件）
  await item.getByTestId("plugin-card-open").click();
  const sidebar = page.getByTestId("right-sidebar");
  await expect(sidebar.getByTestId("sidebar-plugin-page")).toHaveAttribute("data-uri", "ui://kotone/companion/lines");
  await expect(sidebar.getByTestId("card-line")).toHaveCount(2);
});

// 第 4 步 6b（ADR 071）：她的后台的事用地基的输出 `card` 放的卡片（当同传时每翻好一句 `card {key: "interpreter.match", summary,
// append: {text: 译文, detail: 原话}}`）记成 plugin = "companion"、pluginName = "伙伴"（后端架构里的叫法）：聊天里来源照界面用语写“她”，
// 标题是派这件事时写的名字。6b 审查起和以前“这局的同传”一样一行一行累积：卡片是 Kotone 自己画的 `ui://kotone/companion/lines`
// （数据 `{total, lines: [{text, detail?, atMs}]}`，后端 cards.rs 的 append_row / card_push），同一个 key 原地更新、多一行，推送的一行
// （悬浮窗气泡里的）是最新那句；只留最近几行时写明一共几条。行里的字是别人的话：只当文字显示。
test("her background task's card says it is from 她 (recorded as companion) and accumulates line by line in place", async ({ page }) => {
  await openChat(page);
  const key = `task-7:interpreter.match@${T + 1_000}`;
  // i18n-ignore-start：示例卡片（后端 cards.rs 的 CardFrom::Companion + append_row）
  type Line = { text: string; detail?: string; atMs: number };
  const record = (total: number, lines: Line[]) => {
    const summary = lines[lines.length - 1].text;
    return {
      role: "notice", text: "伙伴 推送：这局的同传", atMs: T + 1_000,
      push: {
        plugin: "companion", pluginName: "伙伴", trigger: "companion", title: "这局的同传", key, summary,
        card: { title: "这局的同传", ui: { uri: "ui://kotone/companion/lines" }, structuredContent: { total, lines } },
        line: { cells: [{ text: summary }] },
      },
    };
  };
  const first: Line[] = [
    { text: "敌人在红房子后面", detail: "Enemy behind the red house", atMs: T + 1_000 },
    { text: "我需要医疗包", detail: "<b>I need a medkit</b>", atMs: T + 61_000 },
  ];
  await page.evaluate(async (message) => {
    await window.otherPushTest.push({ kind: "posted", conversationId: "c1", plugin: "companion", trigger: "companion", key: message.push.key, held: false, alert: false, message });
  }, record(2, first));
  const item = pushAt(page, key);
  await expect(item).toHaveAttribute("data-plugin", "companion");
  await expect(item.getByTestId("push-from-name")).toHaveText("琴音");
  await expect(item.getByTestId("push-from")).not.toContainText("推送"); // 第 9b 期：不再写“推送”
  await expect(item.getByTestId("push-from")).not.toContainText("伙伴");
  await expect(item.getByTestId("push-title")).toHaveText("这局的同传");
  await expect(item).toHaveAttribute("aria-label", "琴音：这局的同传");
  // 推送的一行就是最新的那句（悬浮窗的气泡里显示的也是它）
  await expect(item.getByTestId("push-cell")).toHaveText("我需要医疗包");
  // 卡片：头上是卡片自己的名字，里面一行一行（正文、下面一行小字、时间），上面写一共几条
  const plugin = item.getByTestId("plugin-card");
  await expect(plugin).toHaveAttribute("data-uri", "ui://kotone/companion/lines");
  await expect(plugin.getByTestId("plugin-card-title")).toHaveText("这局的同传");
  const card = item.getByTestId("card-lines");
  await expect(card.getByTestId("card-lines-count")).toHaveText("共 2 条");
  await expect(card.getByTestId("card-lines-count")).toHaveAttribute("data-old", "false");
  const rows = card.getByTestId("card-line");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0).getByTestId("card-line-text")).toHaveText("敌人在红房子后面");
  await expect(rows.nth(0).getByTestId("card-line-detail")).toHaveText("Enemy behind the red house");
  await expect(rows.nth(0).getByTestId("card-line-time")).toHaveText(/^\d{2}:\d{2}$/);
  // 别人的话只当文字：尖括号原样显示，不变成标签
  await expect(rows.nth(1).getByTestId("card-line-detail")).toHaveText("<b>I need a medkit</b>");
  await expect(rows.nth(1).locator("b")).toHaveCount(0);
  await item.scrollIntoViewIfNeeded();
  await screenshot(page, { path: shot("companion-lines-card") });

  // 又翻好一句：同一个 key 原地更新，还是一张，多了一行（不是换成最新那句），推送的一行换成这一句
  await page.evaluate(async (message) => {
    await window.otherPushTest.push({ kind: "updated", conversationId: "c1", plugin: "companion", trigger: "companion", key: message.push.key, held: false, alert: false, message });
  }, record(3, [...first, { text: "他们从左边绕过来了", detail: "They're flanking left", atMs: T + 121_000 }]));
  await expect(pushAt(page, key)).toHaveCount(1);
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0).getByTestId("card-line-text")).toHaveText("敌人在红房子后面");
  await expect(rows.nth(2).getByTestId("card-line-text")).toHaveText("他们从左边绕过来了");
  await expect(rows.nth(2).getByTestId("card-line-detail")).toHaveText("They're flanking left");
  await expect(card.getByTestId("card-lines-count")).toHaveText("共 3 条");
  await expect(item.getByTestId("push-cell")).toHaveText("他们从左边绕过来了");
  await expect(item.getByTestId("push-from-name")).toHaveText("琴音");
  await expect(item.getByTestId("push-from")).not.toContainText("推送"); // 第 9b 期：不再写“推送”
  await expect(item.getByTestId("push-from")).not.toContainText("伙伴");

  // 卡片本身点了在右侧栏打开（同一个组件，标题是卡片自己的名字）
  await plugin.getByTestId("plugin-card-open").click();
  const sidebar = page.getByTestId("right-sidebar");
  await expect(sidebar.getByTestId("sidebar-plugin-page")).toHaveAttribute("data-uri", "ui://kotone/companion/lines");
  await expect(sidebar.getByTestId("sidebar-plugin-page-title")).toHaveText("这局的同传");
  await expect(sidebar.getByTestId("card-line")).toHaveCount(3);
  await expect(sidebar.getByTestId("card-line-text").nth(2)).toHaveText("他们从左边绕过来了");

  // 只留最近 30 行（后端 CARD_LINES_KEPT）、一共 32 条：写明只显示了最近的
  const many: Line[] = Array.from({ length: 30 }, (_, i) => ({ text: `第 ${i + 3} 句`, atMs: T + 200_000 + i * 1_000 }));
  await page.evaluate(async (message) => {
    await window.otherPushTest.push({ kind: "updated", conversationId: "c1", plugin: "companion", trigger: "companion", key: message.push.key, held: false, alert: false, message });
  }, record(32, many));
  await expect(pushAt(page, key)).toHaveCount(1);
  await expect(rows).toHaveCount(30);
  await expect(card.getByTestId("card-lines-count")).toHaveText("共 32 条（显示最近 30 条）");
  await expect(rows.nth(29).getByTestId("card-line-text")).toHaveText("第 32 句");
  await expect(rows.nth(29).getByTestId("card-line-detail")).toHaveCount(0);
  await expect(item.getByTestId("push-cell")).toHaveText("第 32 句");
  // i18n-ignore-end
});

test("the game voice push shows what she said to teammates, one line per sentence", async ({ page }) => {
  await openChat(page);
  const item = pushAt(page, SAID_KEY);
  await expect(item.getByTestId("push-from-name")).toHaveText("开黑语音");
  await expect(item.getByTestId("push-from")).not.toContainText("推送"); // 第 9b 期：不再写“推送”
  await expect(item.getByTestId("push-title")).toHaveText("她对队友说了");
  // 旧对话里的卡片（旧地址 ui://kotone/game-voice/said）：显示成插件自己的卡片（MCP App，数据一样）
  await item.scrollIntoViewIfNeeded();
  await expect(item.getByTestId("plugin-card")).toHaveAttribute("data-uri", SAID_CARD);
  const card = item.frameLocator('[data-testid="mcp-app-iframe"]').frameLocator("iframe").getByTestId("game-voice-said-card");
  await expect(card.getByTestId("game-voice-said-to")).toHaveText("她在开黑语音里对队友说了：");
  const rows = card.getByTestId("game-voice-said-line");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText("我去拿龙");
  await expect(rows.nth(1)).toContainText("等我一下");
  await item.scrollIntoViewIfNeeded();
  await screenshot(page, { path: shot("game-voice-said-card") });
});

test("the NetEase login-expired card's button starts the official login without opening the sidebar, then turns into logged in, in place", async ({ page }) => {
  await openChat(page);
  const item = pushAt(page, LOGIN_KEY);
  await expect(item.getByTestId("push-from-name")).toHaveText("网易云音乐");
  await expect(item.getByTestId("push-from")).not.toContainText("推送"); // 第 9b 期：不再写“推送”
  await expect(item.getByTestId("push-title")).toHaveText("登录过期");
  // 旧对话里的卡片（旧地址 ui://kotone/music/login）：显示成插件自己的卡片（MCP App，数据一样），按钮和字在 iframe 里
  await item.scrollIntoViewIfNeeded();
  await expect(item.getByTestId("plugin-card")).toHaveAttribute("data-uri", LOGIN_CARD);
  const card = item.frameLocator('[data-testid="mcp-app-iframe"]').frameLocator("iframe").getByTestId("music-login-push");
  await expect(card).toHaveAttribute("data-state", "expired");
  await expect(card.getByTestId("music-login-push-expired")).toContainText("登录过期了");
  const start = card.getByTestId("music-login-push-start");
  await expect(start).toHaveText("登录网易云音乐");
  await item.scrollIntoViewIfNeeded();
  await screenshot(page, { path: shot("music-login-expired-card") });

  await start.click();
  await expect.poll(() => page.evaluate(() => window.otherPushTest.calls.map((c) => c.tool))).toEqual(["music.login_start"]);
  await expect(page.getByTestId("right-sidebar").getByTestId("sidebar-plugin-page")).toHaveCount(0);

  // 登好了：后端原地更新这张卡片
  await page.evaluate(async (LOGIN_KEY) => {
    const t = window.otherPushTest;
    const message = structuredClone(t.notices.login);
    (message.push as { card: { structuredContent: unknown } }).card.structuredContent = { stage: "done", nickname: "小琴" }; // i18n-ignore
    await t.push({ kind: "updated", conversationId: "c1", plugin: "music", trigger: "login", key: LOGIN_KEY, held: false, alert: false, message });
  }, LOGIN_KEY);
  await expect(pushAt(page, LOGIN_KEY)).toHaveCount(1);
  await expect(card).toHaveAttribute("data-state", "done");
  await expect(card.getByTestId("music-login-push-done")).toHaveText("已登录网易云音乐：小琴");
  await expect(card.getByTestId("music-login-push-start")).toHaveCount(0);
  await screenshot(page, { path: shot("music-login-done-card") });
});

// 游戏语音自带的“替你说了一句以后留一张卡片”（后端 `automation_get` 给的样子）：从 plugins/game-voice/automations/said.luau 的说明
// 生成（bundledInstance.cts），不手写；预览里插件带的自动化只有放进 `__kotonePluginAutomationSeed` 的这些
const SAID_LUAU = fileURLToPath(new URL("../../../plugins/game-voice/automations/said.luau", import.meta.url));
const SAID_INSTANCE = bundledInstance(SAID_LUAU, { id: "game-voice", name: "开黑语音", version: "0.2.0" });
const SAID_NAME = readHeader(SAID_LUAU).header.name as string;
// 网易云音乐自带的“登录过期提醒”（第 4 步 4a：以前的推送“登录过期”）
const LOGIN_LUAU = fileURLToPath(new URL("../../../plugins/music/automations/login-expired.luau", import.meta.url));
const LOGIN_INSTANCE = bundledInstance(LOGIN_LUAU, { id: "music", name: "网易云音乐", version: "0.2.0" });
const LOGIN_NAME = readHeader(LOGIN_LUAU).header.name as string;
// 网易云音乐自带的“要登录提醒”（第 4 步 4b：以前聊天页的“要登录”横条，ADR 066 换成卡片）
const NEEDED_LUAU = fileURLToPath(new URL("../../../plugins/music/automations/login-needed.luau", import.meta.url));
const NEEDED_INSTANCE = bundledInstance(NEEDED_LUAU, { id: "music", name: "网易云音乐", version: "0.2.0" });
const NEEDED_NAME = readHeader(NEEDED_LUAU).header.name as string;

test("each plugin page lists its push in its settings, on by default", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 900 });
  await page.addInitScript((seed) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = seed; }, [SAID_INSTANCE, LOGIN_INSTANCE, NEEDED_INSTANCE]);
  await page.goto("/#/settings?onboarding=never");
  // 游戏语音：推送成了自带的自动化（ADR 068 第 4 步 3b），列在「设置」的“这个插件带的自动化”里，默认开
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-game-voice-open").click();
  await page.getByTestId("plugin-settings-button").click();
  const said = page.locator('[data-testid="plugin-automation"][data-automation-id="game-voice.said"]');
  await expect(said).toHaveAttribute("data-plugin", "game-voice");
  await expect(said.getByTestId("plugin-automation-name")).toHaveText(SAID_NAME);
  expect(SAID_NAME).toBe("替你说了一句以后留一张卡片");
  await expect(said).toHaveAttribute("data-enabled", "true");
  await expect(said.getByTestId("plugin-automation-toggle")).toBeChecked();
  // 网易云音乐：推送成了自带的自动化“登录过期提醒”（第 4 步 4a），一样列在「设置」里、默认开；推送那一栏没有它了
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-music-open").click();
  await page.getByTestId("plugin-settings-button").click();
  const login = page.locator('[data-testid="plugin-automation"][data-automation-id="music.login-expired"]');
  await expect(login).toHaveAttribute("data-plugin", "music");
  await expect(login.getByTestId("plugin-automation-name")).toHaveText(LOGIN_NAME);
  expect(LOGIN_NAME).toBe("登录过期提醒");
  await expect(login).toHaveAttribute("data-enabled", "true");
  await expect(page.getByTestId("plugin-music-push-login-row")).toHaveCount(0);
  // “要登录提醒”（4b）：一样列在这里、默认开
  const needed = page.locator('[data-testid="plugin-automation"][data-automation-id="music.login-needed"]');
  await expect(needed).toHaveAttribute("data-plugin", "music");
  await expect(needed.getByTestId("plugin-automation-name")).toHaveText(NEEDED_NAME);
  expect(NEEDED_NAME).toBe("要登录提醒");
  await expect(needed).toHaveAttribute("data-enabled", "true");
  // 同传：推送“这局的同传”第 4 步 6c 删了（ADR 071 第 3 期，译文由她用 card 放进同一个名字的卡片），设置里没有它那一行了（以前这里
  // 查它列着、默认开）
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-interpreter-open").click();
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-settings-button")).toBeVisible();
  await expect(page.getByTestId("plugin-interpreter-push-lines-row")).toHaveCount(0);
  await expect(page.getByTestId("plugin-interpreter-push-lines")).toHaveCount(0);
  await screenshot(page, { path: shot("interpreter-pushes-setting") });
});
