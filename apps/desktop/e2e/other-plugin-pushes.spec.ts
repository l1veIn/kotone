import { expect, test, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";
import { bundledInstance, readHeader } from "./bundledInstance.cjs";
import { screenshot } from "./screenshot.cjs";

// 同传、游戏语音、网易云音乐的推送（ADR 043 D11，B 轮第 4 条）：
// - 同传“这局的同传”：一局一张卡片，每翻好一句原地加一行（译文、原话一行小字），推送的一行是最新的那句；
// - 游戏语音“她对队友说了”：上一句说完后 2 分钟内的几句一张卡片（第 4 步 3b 起是游戏语音自带的自动化放的卡片，3c 起卡片是插件自己的
//   MCP App app/cards/said.html；以前对话里旧地址 ui://kotone/game-voice/said 的卡片照插件给的旧地址表显示成它）；
// - 网易云音乐“登录过期”：卡片上的“登录网易云音乐”调 music.login_start（不打开右侧栏），登好了原地变成“已登录”（第 4 步 4b 起卡片是
//   插件自己的 MCP App app/cards/login.html；以前对话里旧地址 ui://kotone/music/login 的卡片照插件给的旧地址表显示成它）；
// - 同传的插件页「设置 → 推送」列出自己的那一条；游戏语音、网易云音乐的那一条成了自带的自动化（第 4 步 3b、4a），列在「设置」的
//   “这个插件带的自动化”里。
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
    const said = notice("game-voice", "游戏语音", "said", SAID_KEY, "她对队友说了", "ui://kotone/game-voice/said", T - 200_000, {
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

test("the interpreter push is one card per game with the translation and what was heard, updated in place line by line", async ({ page }) => {
  await openChat(page);
  const item = pushAt(page, LINES_KEY);
  await expect(item.getByTestId("push-from")).toContainText("同传 推送");
  await expect(item.getByTestId("push-title")).toHaveText("这局的同传");
  // 推送的一行就是最新的那句译文（悬浮窗的气泡里显示的也是它）
  await expect(item.getByTestId("push-cell")).toHaveText("我需要医疗包");
  const card = item.getByTestId("interpreter-lines-card");
  await expect(card.getByTestId("interpreter-lines-summary")).toHaveText("2 句 · 译成中文");
  const rows = card.getByTestId("interpreter-line");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0).getByTestId("interpreter-line-text")).toHaveText("敌人在红房子后面");
  await expect(rows.nth(0).getByTestId("interpreter-line-heard")).toHaveText("原话（TslGame.exe）：Enemy behind the red house");
  await expect(rows.nth(1).getByTestId("interpreter-line-heard")).toHaveText("原话：I need a medkit");
  await item.scrollIntoViewIfNeeded();
  await screenshot(page, { path: shot("interpreter-lines-card") });

  // 又翻好一句：同一个 key 原地更新，还是一张，多了一行，推送的一行换成这一句
  await page.evaluate(async (LINES_KEY) => {
    const t = window.otherPushTest;
    const message = structuredClone(t.notices.lines);
    const push = message.push as { card: { structuredContent: { total: number; lines: unknown[] } }; line: { cells: { text: string }[] } };
    push.card.structuredContent.total = 3;
    push.card.structuredContent.lines.push({ text: "他们从左边绕过来了", heard: "They're flanking left", atMs: message.atMs + 60_000 }); // i18n-ignore
    push.line = { cells: [{ text: "他们从左边绕过来了" }] }; // i18n-ignore
    await t.push({ kind: "updated", conversationId: "c1", plugin: "interpreter", trigger: "lines", key: LINES_KEY, held: false, alert: false, message });
  }, LINES_KEY);
  await expect(pushAt(page, LINES_KEY)).toHaveCount(1);
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(2).getByTestId("interpreter-line-text")).toHaveText("他们从左边绕过来了");
  await expect(card.getByTestId("interpreter-lines-summary")).toHaveText("3 句 · 译成中文");
  await expect(item.getByTestId("push-cell")).toHaveText("他们从左边绕过来了");

  // 卡片本身点了在右侧栏打开（同一个组件）
  await item.getByTestId("plugin-card-open").click();
  const sidebar = page.getByTestId("right-sidebar");
  await expect(sidebar.getByTestId("sidebar-plugin-page")).toHaveAttribute("data-uri", "ui://kotone/interpreter/lines");
  await expect(sidebar.getByTestId("interpreter-line")).toHaveCount(3);
});

test("the game voice push shows what she said to teammates, one line per sentence", async ({ page }) => {
  await openChat(page);
  const item = pushAt(page, SAID_KEY);
  await expect(item.getByTestId("push-from")).toContainText("游戏语音 推送");
  await expect(item.getByTestId("push-title")).toHaveText("她对队友说了");
  // 旧对话里的卡片（旧地址 ui://kotone/game-voice/said）：显示成插件自己的卡片（MCP App，数据一样）
  await item.scrollIntoViewIfNeeded();
  await expect(item.getByTestId("plugin-card")).toHaveAttribute("data-uri", SAID_CARD);
  const card = item.frameLocator('[data-testid="mcp-app-iframe"]').frameLocator("iframe").getByTestId("game-voice-said-card");
  await expect(card.getByTestId("game-voice-said-to")).toHaveText("她在游戏语音里对队友说了：");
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
  await expect(item.getByTestId("push-from")).toContainText("网易云音乐 推送");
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
const SAID_INSTANCE = bundledInstance(SAID_LUAU, { id: "game-voice", name: "游戏语音", version: "0.2.0" });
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
  for (const [plugin, id, title, forms] of [
    ["interpreter", "lines", "这局的同传", ["卡片", "一行"]],
  ] as [string, string, string, string[]][]) {
    await page.getByTestId("settings-nav-plugins").click();
    await page.getByTestId(`plugins-card-${plugin}-open`).click();
    await page.getByTestId("plugin-settings-button").click();
    const row = page.getByTestId(`plugin-${plugin}-push-${id}-row`);
    await expect(row).toContainText(title);
    await expect(row.getByTestId("plugin-push-form")).toHaveText(forms);
    await expect(page.getByTestId(`plugin-${plugin}-push-${id}`)).toBeChecked();
    if (plugin === "interpreter") await screenshot(page, { path: shot("interpreter-pushes-setting") });
  }
});
