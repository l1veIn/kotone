import { expect, test, type Frame, type Page } from "@playwright/test";

// ADR 066 第 1 期：插件的界面，宿主这一边（MCP Apps）。拿插件桥的例子 `hello`（crates/kotone-plugin/examples/hello，0.2 清单，
// 照第三方从 mcp.json 进来的样子：预览里是 mcpServersMock 的一个服务器，页面和卡片是同一份 app/greeting.html，由
// vite.config.ts 的 mcpAppsDevServer 在 127.0.0.1 的另一个端口上给，和桌面端的回环代理一样）。
// - 一张卡片：聊天里是 inline，点开在右侧栏是 fullscreen；悬浮窗（游戏里看到的就是它）里只显示摘要、不放 iframe；
// - 切到深色主题：页面收到 host-context-changed（主题和标准 CSS 变量都跟着变）；
// - 页面调一个 `visible_to` 不含“页面”的工具：被拒绝（后端同一条规矩的测试在 plugins.rs 的
//   a_page_calls_only_its_own_page_tools_and_counts_as_the_player）；
// - 关掉前先发 ui/resource-teardown，App 收得到；换界面语言（整个窗口重新加载）前也尽力发一次；
// - 第一版不支持的 ui/update-model-context 回错误；
// - ui/open-link：打开系统浏览器前先在 Kotone 窗口里问玩家（ADR 066“页面拿到的宿主信息”；英雄联盟的 App 那一条在 mcp-app-links.spec.ts）；
// - 两个服务器给了同一个 `ui://` 地址：卡片一路带着是哪个插件的，聊天里、右侧栏都打得开。
// 卡片从哪来（插件自带自动化的 `card{summary, ui}`）是 ADR 067 的事；这里直接放一条带卡片的记录，只看宿主怎么显示。

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const T = 1_800_000_000_000;
const CARD = "ui://hello/cards/greeting";
const KEY = "greet:1";
// i18n-ignore-start：hello 插件的话、示例数据
const SUMMARY = "跟琴音打了第 1 次招呼";
const HELLO = {
  id: "hello", entry: { command: "hello.exe" }, trusted: true, status: "connected",
  kotoneManifest: { source: "server" },
  pages: [{ uri: "ui://hello/main", title: "你好" }, { uri: CARD, title: "招呼" }],
  tools: [
    { name: "greet", readOnly: true, title: "打个招呼", visibility: ["model", "app"] },
    // 只给自动化（后端换算成给“模型”那一路、她的清单里没有）、只给入口方法：页面都调不了
    { name: "quit", readOnly: false, visibility: ["model"] },
    { name: "send_chat", readOnly: false, visibility: [] },
  ],
};
const PUSH = {
  role: "notice", text: "hello 推送：招呼", atMs: T - 500,
  push: { plugin: "hello", pluginName: "你好", trigger: "greeted", title: "招呼", key: KEY, summary: SUMMARY,
    card: { title: "招呼", ui: { uri: CARD }, structuredContent: { text: "你好，琴音！", name: "琴音", count: 1 } } },
};
// i18n-ignore-end

/** 设置窗口（聊天页）：hello 装好了，对话里有一张它的卡片。`light`：先用浅色主题（默认是深色）；`servers`：装了哪些第三方插件；
 * `push`：换成哪一条推送（默认 hello 的卡片）。 */
async function openChat(page: Page, { light = false, servers = [HELLO] as unknown[], push = PUSH as typeof PUSH | typeof LIBRARY_PUSH } = {}) {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.route("**/__plugin-app-host-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__plugin-app-host-test#/settings?onboarding=never");
  await page.evaluate(async ({ T, servers, PUSH, light }) => {
    if (light) localStorage.setItem("kotone.appearance.v1", JSON.stringify({ mode: "light" }));
    (window as unknown as { __kotoneMcpSeed: unknown }).__kotoneMcpSeed = servers;
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    // i18n-ignore-start：示例对话
    const conversation = {
      version: 1, id: "c1", title: "打招呼", createdAtMs: T - 600_000, updatedAtMs: T,
      messages: [{ role: "user", text: "在吗", source: "chat", atMs: T - 600_000 }, { role: "assistant", text: "在的。", atMs: T - 599_000 }, PUSH],
    };
    // i18n-ignore-end
    const state = { current: "c1", running: null, notReadyReason: null,
      conversations: [{ id: "c1", title: conversation.title, createdAtMs: conversation.createdAtMs, updatedAtMs: T, messageCount: conversation.messages.length }] };
    await browser.updateSettings({ assistant: { connectionId: "test-ai" } });
    mockWindows("settings");
    mockIPC(async (command, args) => {
      const a = (args ?? {}) as Record<string, never>;
      switch (command) {
        case "agent_state": return structuredClone({ ...state, permissions: { mode: "default", rules: {} } });
        case "agent_conversation": return (a as { id: string }).id === "c1" ? structuredClone(conversation) : null;
        case "agent_held_cards": return [];
        case "automation_runs": return { runs: [] };
        case "usage_conversation": return null;
        case "list_connections": return [{ id: "test-ai", displayName: "test", provider: "test", kind: "remote", baseUrl: "https://example.invalid", model: "test", hasApiKey: true }];
        case "get_startup_options": return { onboarding: "never" };
        case "update_settings": return browser.updateSettings((a as { patch: never }).patch);
        case "plugins_list": return plugins.listPlugins();
        case "plugin_app": return plugins.pluginApp((a as { uri: string }).uri, (a as { plugin?: string }).plugin);
        case "plugin_resource": return plugins.pluginResource((a as { plugin: string }).plugin, (a as { uri: string }).uri);
        case "plugin_call": return plugins.pluginCall((a as { plugin: string }).plugin, (a as { tool: string }).tool, (a as { arguments: Record<string, unknown> }).arguments);
      }
      if (command.startsWith("plugin:")) return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      const fn = (browser as Record<string, unknown>)[method];
      return typeof fn === "function" ? (fn as () => unknown)() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  }, { T, servers, PUSH: push, light });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
}

/** hello 的 App 那一层（沙盒代理页里面，地址 /<密钥>/app/hello/<slug>），按它报的显示尺寸挑。 */
async function helloApp(page: Page, display: "inline" | "fullscreen"): Promise<Frame> {
  const pick = async () => {
    for (const frame of page.frames().filter((f) => /\/app\/hello\/r\d+$/.test(f.url()))) {
      const shown = await frame.evaluate(() => document.documentElement.getAttribute("data-display")).catch(() => null);
      if (shown === display) return frame;
    }
    return null;
  };
  await expect.poll(async () => (await pick()) !== null, { timeout: 15_000 }).toBe(true);
  return (await pick())!;
}

/** 在 App 那一层发一条 JSON-RPC 请求给宿主（经沙盒代理页转），等回来的那一条。 */
function rpc(frame: Frame, id: number, method: string, params: unknown): Promise<{ result?: Record<string, unknown>; error?: { message: string } }> {
  return frame.evaluate(([id, method, params]) => new Promise((resolve) => {
    const listener = (event: MessageEvent) => {
      if (event.data?.id === id && event.data?.method === undefined) {
        window.removeEventListener("message", listener);
        resolve(event.data);
      }
    };
    window.addEventListener("message", listener);
    window.parent.postMessage({ jsonrpc: "2.0", id, method, params }, "*");
  }), [id, method, params] as const);
}

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

test("old built-in links and saved cards resolve to the market plugin without adding cards to page tabs", async ({ page }) => {
  // 用 hello 的沙盒页面验证宿主能把旧卡片交给外部插件，不需要检出外部仓库。
  await page.route("**/app/cs2/*", (route) => route.continue({ url: route.request().url().replace("/app/cs2/", "/app/hello/") }));
  const server = {
    id: "cs2", entry: { command: "cs2.exe" }, trusted: true, status: "connected",
    kotoneManifest: { source: "server" },
    pages: [{ uri: "ui://cs2/home", title: "Home" }],
    cards: [{ uri: "ui://cs2/cards/match", title: "match.title" }],
    i18n: { messages: { "zh-cn": { "match.title": "Match" } } },
  };
  const push = { ...PUSH, push: { ...PUSH.push, plugin: "cs2", title: "",
    card: { ...PUSH.push.card, title: "", ui: { uri: "ui://kotone/cs2/match" } } } };
  await openChat(page, { push, servers: [server] });
  const card = page.locator('[data-testid="plugin-card"][data-uri="ui://cs2/cards/match"]');
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await card.getByTestId("plugin-card-open").click();
  await expect(page.getByTestId("sidebar-plugin-page-title")).toHaveText("Match");
  await expect(page.getByTestId("sidebar-plugin-page").getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "cs2");
  const links = await page.evaluate(async () => {
    const { movedPage } = await import("/src/lib/pluginUi.ts");
    const { parseLocation } = await import("/src/lib/stores/navigation.ts");
    return {
      names: ["插件 → CS2", "插件 → 原神"].map(parseLocation),
      pages: ["cs2/home", "cs2/bomb", "genshin/home", "genshin/run", "genshin/unknown"]
        .map((path) => movedPage(`ui://kotone/${path}`, [])),
    };
  });
  expect(links.names).toEqual([{ page: "plugin", id: "cs2" }, { page: "plugin", id: "genshin" }]);
  expect(links.pages).toEqual([
    { plugin: "cs2", uri: "ui://cs2/home" }, { plugin: "cs2", uri: "ui://cs2/cards/bomb" },
    { plugin: "genshin", uri: "ui://genshin/home" }, { plugin: "genshin", uri: "ui://genshin/cards/run" }, null,
  ]);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-cs2-open").click();
  await expect(page.getByTestId("remote-plugin-app")).toHaveAttribute("data-uri", "ui://cs2/home");
  await expect(page.getByTestId("remote-plugin-page").getByRole("tab")).toHaveCount(0);
});

test("a saved card keeps its summary before the replacement is installed and links to Plugins", async ({ page }) => {
  const push = { ...PUSH, push: { ...PUSH.push, plugin: "genshin",
    card: { ...PUSH.push.card, ui: { uri: "ui://kotone/genshin/run" } } } };
  await openChat(page, { push, servers: [] });
  const card = page.locator('[data-testid="plugin-card"][data-uri="ui://genshin/cards/run"]');
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(SUMMARY);
  await card.getByTestId("plugin-card-open").click();
  await expect(page.getByTestId("plugins-page")).toBeVisible();
  await page.evaluate(async () => (await import("/src/lib/stores/navigation.ts")).openLocation("插件 → 原神"));
  await expect(page.getByTestId("plugin-page-missing")).toContainText("原神");
  await page.getByTestId("plugin-page-back").click();
  await expect(page.getByTestId("plugins-page")).toBeVisible();
});

test("a hello card is inline in the chat and fullscreen when opened; a page tool call goes to hello's own tool", async ({ page }) => {
  await openChat(page);
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"][data-uri="${CARD}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-open")).toContainText("招呼");
  const inline = card.getByTestId("mcp-app-frame");
  await expect(inline).toHaveAttribute("data-display", "inline");
  await expect(inline).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await expect(inline).toHaveAttribute("data-plugin", "hello");
  // 沙盒代理页在另一个源上，路径照回环代理（第三方插件的页面放 slug）
  await expect(inline.getByTestId("mcp-app-iframe")).toHaveAttribute("src", /^http:\/\/127\.0\.0\.1:\d+\/[0-9a-f]+\/sandbox\/hello\/r1$/);
  const small = await helloApp(page, "inline");
  // 宿主推过去的是卡片的数据；卡片里没有“再打个招呼”
  await expect(small.locator("#text")).toHaveText("你好，琴音！");
  await expect(small.locator("#count")).toHaveText("第 1 次");
  await expect(small.locator("#again")).toBeHidden();

  // 点开：右侧栏里同一个页面，fullscreen
  await card.getByTestId("plugin-card-open").click();
  const stack = page.getByTestId("sidebar-plugin-page");
  await expect(stack).toHaveAttribute("data-uri", CARD);
  await expect(page.getByTestId("sidebar-plugin-page-title")).toHaveText("招呼");
  const full = stack.getByTestId("mcp-app-frame");
  await expect(full).toHaveAttribute("data-display", "fullscreen");
  await expect(full).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const big = await helloApp(page, "fullscreen");
  await expect(big.locator("#text")).toHaveText("你好，琴音！");
  // 整页上能再打个招呼：页面调 hello 自己的、给页面的工具
  await big.locator("#again").click();
  await expect.poll(async () => (await calls(page)).filter((c) => c.tool === "hello.greet")).toEqual([{ plugin: "hello", tool: "hello.greet" }]);
  await expect(big.locator("#count")).toHaveText("第 1 次");
  await expect(big.locator("#error")).toHaveText("");
});

test("a page can't call a hello tool whose visible_to has no page, nor another plugin's tool", async ({ page }) => {
  await openChat(page);
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await helloApp(page, "inline");
  // 只给自动化的、谁都不给（只给入口方法）的：拒绝，插件没被调到
  const quit = await rpc(app, 9001, "tools/call", { name: "hello.quit", arguments: {} });
  expect(quit.error?.message ?? "").toContain("cannot call hello.quit");
  const method = await rpc(app, 9002, "tools/call", { name: "hello.send_chat", arguments: { text: "gg" } });
  expect(method.error?.message ?? "").toContain("cannot call hello.send_chat");
  // 别的插件的工具：也不行（宿主按 iframe 绑定的是 hello）
  const other = await rpc(app, 9003, "tools/call", { name: "lol.tier", arguments: {} });
  expect(other.error?.message ?? "").toContain("cannot call lol.tier");
  // 给页面的：能调
  const ok = await rpc(app, 9004, "tools/call", { name: "hello.greet", arguments: { name: "玩家" } }); // i18n-ignore：示例
  expect(ok.error).toBeUndefined();
  expect((ok.result?.structuredContent as { text?: string } | undefined)?.text).toBe("你好，玩家！"); // i18n-ignore：hello 插件的话
  expect((await calls(page)).filter((c) => c.plugin === "hello")).toEqual([{ plugin: "hello", tool: "hello.greet" }]);
});

test("switching to the dark theme reaches the page as host-context-changed, with the standard CSS variables", async ({ page }) => {
  await openChat(page, { light: true });
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await helloApp(page, "inline");
  const root = app.locator("html");
  // 握手时拿到的：浅色、标准 CSS 变量（值是 Kotone 浅色的前景色）
  await expect(root).toHaveAttribute("data-theme", "light");
  const hostInk = () => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--foreground").trim());
  const appInk = () => app.evaluate(() => document.documentElement.style.getPropertyValue("--color-text-primary").trim());
  expect(await appInk()).toBe(await hostInk());
  expect(await root.getAttribute("data-context-changes")).toBeNull();

  await page.evaluate(async () => {
    const { updateAppearance } = await import("/src/lib/appearance/appearancePreferences.ts");
    updateAppearance({ mode: "dark" });
  });
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(root).toHaveAttribute("data-theme", "dark");
  await expect(root).toHaveAttribute("data-context-changes", /^[1-9]\d*$/);
  await expect.poll(appInk).toBe(await hostInk());
  expect(await hostInk()).toBe("#f2f4ff");
});

test("closing a page sends ui/resource-teardown before the iframe goes", async ({ page }) => {
  await openChat(page);
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  await card.getByTestId("plugin-card-open").click();
  const full = page.getByTestId("sidebar-plugin-page").getByTestId("mcp-app-frame");
  await expect(full).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await helloApp(page, "fullscreen");
  const logged: string[] = [];
  page.on("console", (message) => logged.push(message.text()));
  await app.evaluate(() => window.addEventListener("message", (event) => {
    if (event.data?.method === "ui/resource-teardown") console.log("hello got ui/resource-teardown");
  }));
  await page.getByTestId("sidebar-plugin-page-close").click();
  await expect(page.getByTestId("sidebar-plugin-page")).toHaveCount(0);
  await expect.poll(() => logged).toContain("hello got ui/resource-teardown");
  // 回了以后才拿掉：暂放处空了，页面里只剩聊天里那张卡片的 App
  await expect.poll(() => page.locator("[data-mcp-app-teardown-dock] iframe").count()).toBe(0);
});

test("ui/update-model-context is not supported in the first version: the page gets an error", async ({ page }) => {
  await openChat(page);
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await helloApp(page, "inline");
  const reply = await rpc(app, 9101, "ui/update-model-context", { content: [{ type: "text", text: "hi" }] });
  expect(reply.result).toBeUndefined();
  expect(reply.error?.message ?? "").toContain("not supported");
});

// 存文件（ui/download-file）先只开给走插件桥的内置插件的完整页面（第 1e 期审查）：第三方 App 的卡片和完整页面、内置插件的卡片
// 一律回 isError，什么都不存。内置插件完整页面上同一时间只认一个在 plugins/game-library/e2e/game-library.spec.ts。
const DOWNLOAD = { contents: [{ type: "resource", resource: { uri: "file:///hello.txt", mimeType: "text/plain", text: "hi" } }] };
const downloaded = (page: Page) => page.evaluate(() => (window as unknown as { __kotoneAppDownloads?: unknown[] }).__kotoneAppDownloads ?? []);

test("ui/download-file from a third-party App gets isError, on its card and on its full page", async ({ page }) => {
  await openChat(page);
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const small = await helloApp(page, "inline");
  expect((await rpc(small, 9401, "ui/download-file", DOWNLOAD)).result?.isError).toBe(true);
  await card.getByTestId("plugin-card-open").click();
  await expect(page.getByTestId("sidebar-plugin-page").getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const big = await helloApp(page, "fullscreen");
  expect((await rpc(big, 9402, "ui/download-file", DOWNLOAD)).result?.isError).toBe(true);
  expect(await downloaded(page)).toEqual([]);
});

test("ui/download-file from a built-in bridge plugin's card (the game library, inline) gets isError too", async ({ page }) => {
  await openChat(page, { push: LIBRARY_PUSH });
  const card = page.locator(`[data-testid="plugin-card"][data-uri="${LIBRARY_PAGE}"]`);
  await card.scrollIntoViewIfNeeded();
  const frame = card.getByTestId("mcp-app-frame");
  await expect(frame).toHaveAttribute("data-display", "inline");
  await expect(frame).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const pattern = /\/app\/game-library\/main$/;
  await expect.poll(() => page.frames().some((f) => pattern.test(f.url())), { timeout: 15_000 }).toBe(true);
  const app = page.frames().find((f) => pattern.test(f.url()))!;
  expect((await rpc(app, 9403, "ui/download-file", DOWNLOAD)).result?.isError).toBe(true);
  expect(await downloaded(page)).toEqual([]);
});

test("ui/open-link from hello's page asks the player in Kotone first: nothing opens until they say open", async ({ page }) => {
  // 预览里打开外部网址是 window.open：记下来，不真的开
  await page.addInitScript(() => {
    const opened: string[] = [];
    (window as unknown as { __kotoneOpened: string[] }).__kotoneOpened = opened;
    window.open = ((url?: string | URL) => {
      opened.push(String(url));
      return null;
    }) as typeof window.open;
  });
  await openChat(page);
  const opened = () => page.evaluate(() => (window as unknown as { __kotoneOpened: string[] }).__kotoneOpened);
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await helloApp(page, "inline");
  const link = "https://example.com/hello";
  const cancelled = rpc(app, 9301, "ui/open-link", { url: link });
  const dialog = page.getByTestId("mcp-app-link-dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("mcp-app-link-url")).toHaveText(link);
  await expect(dialog).toContainText("hello");
  expect(await opened()).toEqual([]);
  await dialog.getByTestId("mcp-app-link-cancel").click();
  expect((await cancelled).result?.isError).toBe(true);
  expect(await opened()).toEqual([]);
  const accepted = rpc(app, 9302, "ui/open-link", { url: link });
  await expect(dialog).toBeVisible();
  await dialog.getByTestId("mcp-app-link-open").click();
  expect((await accepted).result?.isError).toBeFalsy();
  // 这个测试的 mockIPC 把 open_external 转给预览的 openExternal 时不带参数（只数打开了几次）；网址原样交出去由
  // mcp-app-links.spec.ts 管（同一个 McpAppFrame）
  expect(await opened()).toHaveLength(1);
});

// 第 4 步 6b 审查：App 能开的 Kotone 设置页分两层（$lib/mcpApps 的 APP_SETTINGS_LINKS / OWN_APP_SETTINGS_LINKS）。hello 是第三方插件：
// 「设置 → API 连接」「设置 → 模型」只给 Kotone 自己带的插件，它开回错误、不切页面；「设置 → 权限」谁都能开。Kotone 自己带的插件开这两页
// 由同传的 e2e 管（plugins/interpreter/e2e：“去「设置 → API 连接」”“去「设置 → 模型」换识别”）。
test("a third-party App can open 设置 → 权限 but not 设置 → API 连接 / 模型 (those are for Kotone's own plugins)", async ({ page }) => {
  await openChat(page);
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await helloApp(page, "inline");
  for (const [id, url] of [[9501, "ui://kotone/settings/connections"], [9502, "ui://kotone/settings/models"], [9504, "ui://kotone/settings/call"]] as const) {
    const answer = await rpc(app, id, "ui/open-link", { url });
    expect(answer.error === undefined && answer.result?.isError === true, url).toBe(true);
  }
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  await expect(page.getByTestId("advanced-nav-connections")).toHaveCount(0);
  await expect(page.getByTestId("advanced-nav-models")).toHaveCount(0);
  const allowed = await rpc(app, 9503, "ui/open-link", { url: "ui://kotone/settings/permissions" });
  expect(allowed.error).toBeUndefined();
  expect(allowed.result?.isError).toBeFalsy();
  await expect(page.getByTestId("advanced-nav-permissions")).toHaveAttribute("aria-current", "page");
});

test("switching the interface language sends ui/resource-teardown before the window reloads", async ({ page }) => {
  await openChat(page);
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await helloApp(page, "inline");
  const logged: string[] = [];
  page.on("console", (message) => logged.push(message.text()));
  // 页面晚 200 毫秒才回话（hello 回 teardown 经 window.parent.postMessage 发出去，这里从现在起把页面的回话都压后 200 毫秒；
  // 接下来页面只会回 teardown 这一句）：宿主等它回了才重新加载，所以这句打得出来；不等就重新加载的话页面已经没了
  await app.evaluate(() => {
    const parent = window.parent as Window & { postMessage: (message: unknown, target: string) => void };
    const send = parent.postMessage.bind(parent);
    parent.postMessage = (message: unknown, target: string) => {
      const reply = message as { id?: unknown; method?: unknown };
      if (reply && reply.method === undefined && reply.id !== undefined) {
        setTimeout(() => {
          console.log("hello got ui/resource-teardown before reload");
          send(message, target);
        }, 200);
        return;
      }
      send(message, target);
    };
  });
  const reloaded = page.waitForEvent("framenavigated", { predicate: (frame) => frame === page.mainFrame() });
  // 换语言：整个窗口重新加载（不发 host-context-changed）；页面在重新加载之前收到 teardown
  void page.evaluate(async () => {
    const { changeLocale } = await import("/src/lib/locale.ts");
    await changeLocale("en");
  }).catch(() => {});
  await reloaded;
  expect(logged).toContain("hello got ui/resource-teardown before reload");
});

test("two servers giving the same ui:// address: the card carries which plugin it is, inline and opened", async ({ page }) => {
  // 另一个第三方插件也给了 ui://hello/cards/greeting（后端不写明是哪个插件时不猜）
  const twin = { ...HELLO, id: "hello-twin", tools: [{ name: "greet", readOnly: true, visibility: ["model", "app"] }] };
  await openChat(page, { servers: [HELLO, twin] });
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"]`);
  await card.scrollIntoViewIfNeeded();
  const inline = card.getByTestId("mcp-app-frame");
  await expect(inline).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await expect(inline).toHaveAttribute("data-plugin", "hello");
  await card.getByTestId("plugin-card-open").click();
  const full = page.getByTestId("sidebar-plugin-page").getByTestId("mcp-app-frame");
  await expect(full).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await expect(full).toHaveAttribute("data-plugin", "hello");
  // 没写插件时照样不猜（预览照后端 remote_owner）
  const refused = await page.evaluate(async (uri) => {
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    return plugins.pluginApp(uri).then(() => "", (e: Error) => e.message);
  }, CARD);
  expect(refused).toContain("hello-twin");
});

/** 悬浮窗（游戏里看到的就是它）：同一段对话，后端让小窗弹出来、定位到 hello 的那张卡片（`push` 给了就换成那一条推送）。 */
async function openFloating(page: Page, push: typeof PUSH | typeof LIBRARY_PUSH = PUSH, cardMode: "full" | "summary" = "full") {
  await page.setViewportSize({ width: 460, height: 640 });
  await page.route("**/__plugin-app-floating-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__plugin-app-floating-test#/floating");
  await page.evaluate(async ({ T, HELLO, PUSH, cardMode }) => {
    (window as unknown as { __kotoneMcpSeed: unknown }).__kotoneMcpSeed = [HELLO];
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    await browser.updateSettings({ output: { bubble: { cardMode } } });
    // i18n-ignore-start：示例对话
    const conversation = {
      version: 1, id: "c1", title: "打招呼", createdAtMs: T - 600_000, updatedAtMs: T,
      messages: [{ role: "user", text: "在吗", source: "voice", atMs: T - 600_000 }, { role: "assistant", text: "在的。", atMs: T - 599_000 }, PUSH],
    };
    // i18n-ignore-end
    mockWindows("floating");
    mockIPC(async (command, args) => {
      const a = (args ?? {}) as Record<string, never>;
      switch (command) {
        case "floating_current": return null;
        case "bubble_snapshot": return null;
        case "agent_state": return { current: "c1", running: null, conversations: [], notReadyReason: null, permissions: { mode: "default", rules: {} } };
        case "agent_conversation": return (a as { id: string }).id === "c1" ? structuredClone(conversation) : null;
        case "agent_held_cards": return [];
        case "hearing_status": return { ready: true, phase: "unloaded", restartNeeded: false, engineId: "fixture", engineName: "fixture",
          modelId: "fixture", interactionMode: "dictation", stage: null, asrLocal: false, error: null };
        case "plugins_list": return plugins.listPlugins();
        case "plugin_app": return plugins.pluginApp((a as { uri: string }).uri, (a as { plugin?: string }).plugin);
        case "plugin_resource": return plugins.pluginResource((a as { plugin: string }).plugin, (a as { uri: string }).uri);
        case "plugin_call": return plugins.pluginCall((a as { plugin: string }).plugin, (a as { tool: string }).tool, (a as { arguments: Record<string, unknown> }).arguments);
      }
      if (command.startsWith("plugin:") || command.startsWith("floating_") || command === "auto_card_open") return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      const fn = (browser as Record<string, unknown>)[method];
      return typeof fn === "function" ? (fn as () => unknown)() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
    // 后端：弹出小窗、定位到这张卡片
    const show = () => emit("kotone://floating", { shown: true, her: false, lines: [], since: T, ring: null, corner: "bottom-right", maxHeight: 420,
      revision: 2, mini: { conversationId: "c1", focus: `${PUSH.push.plugin}:${PUSH.push.key}`, key: PUSH.push.key } });
    const hide = () => emit("kotone://floating", { shown: false, her: false, lines: [], since: T, ring: null, corner: "bottom-right", maxHeight: 420,
      revision: 3, mini: null });
    const setCardMode = async (mode: "full" | "summary") => {
      const next = await browser.updateSettings({ output: { bubble: { cardMode: mode } } });
      await emit("kotone://settings-changed", structuredClone(next));
    };
    Object.assign(window, { showHello: show, hideHello: hide, setFloatingCardMode: setCardMode });
  }, { T, HELLO, PUSH: push, cardMode });
  await expect(page.getByTestId("floating")).toBeAttached();
  await page.evaluate(() => (window as unknown as { showHello: () => Promise<void> }).showHello());
}

test("in the floating window a hello card renders full compact view by default, unmounts on hide, and shows only summary in summary mode", async ({ page }) => {
  await openFloating(page);
  const mini = page.getByTestId("floating-mini");
  await expect(mini).toBeVisible();
  const turn = page.locator(`[data-testid="floating-turn"][data-push="hello:${KEY}"]`);
  await expect(turn).toBeVisible();
  const card = turn.locator(`[data-testid="plugin-card"][data-uri="${CARD}"]`);
  await expect(card).toBeVisible();
  await expect(card.getByTestId("plugin-card-open")).toContainText("招呼");
  // 默认 full 模式：小窗展开时直接挂载紧凑 MCP App
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await expect(card.getByTestId("plugin-card-summary")).toHaveCount(0);
  // 切到 summary 模式：卸载 iframe，仅显示摘要
  await page.evaluate(() => (window as unknown as { setFloatingCardMode: (m: "full" | "summary") => Promise<void> }).setFloatingCardMode("summary"));
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(SUMMARY);
  await expect(card.getByTestId("mcp-app-frame")).toHaveCount(0);
  await expect(page.locator("iframe")).toHaveCount(0);
  // 切回 full 模式后收起小窗：卸载 iframe 不常驻后台
  await page.evaluate(() => (window as unknown as { setFloatingCardMode: (m: "full" | "summary") => Promise<void> }).setFloatingCardMode("full"));
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await page.evaluate(() => (window as unknown as { hideHello: () => Promise<void> }).hideHello());
  await expect(page.getByTestId("floating-mini")).toHaveCount(0);
  await expect(page.locator("iframe")).toHaveCount(0);
});

// 走插件桥的内置插件（游戏库，`ui://game-library/main`）：默认 full 模式挂载紧凑卡片（加载不到则优雅退回摘要），切到 summary 模式不放 iframe 只显示摘要。
const LIBRARY_PAGE = "ui://game-library/main";
// i18n-ignore-start：示例卡片
const LIBRARY_SUMMARY = "刚装好了一个游戏";
const LIBRARY_PUSH = {
  role: "notice", text: "游戏库推送", atMs: T - 500,
  push: { plugin: "game-library", pluginName: "游戏库", trigger: "installed", title: "游戏库", key: "library:1", summary: LIBRARY_SUMMARY,
    card: { title: "游戏库", ui: { uri: LIBRARY_PAGE }, structuredContent: {} } },
};
// i18n-ignore-end

test("in the floating window a built-in bridge plugin's card (the game library) supports full mode and summary mode", async ({ page }) => {
  await openFloating(page, LIBRARY_PUSH);
  const turn = page.locator('[data-testid="floating-turn"][data-push="game-library:library:1"]');
  await expect(turn).toBeVisible();
  const card = turn.locator(`[data-testid="plugin-card"][data-uri="${LIBRARY_PAGE}"]`);
  await expect(card).toBeVisible();
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-open")).toContainText("游戏库");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  // 切到 summary 模式：卸载 iframe，仅显示摘要
  await page.evaluate(() => (window as unknown as { setFloatingCardMode: (m: "full" | "summary") => Promise<void> }).setFloatingCardMode("summary"));
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(LIBRARY_SUMMARY);
  await expect(card.getByTestId("mcp-app-frame")).toHaveCount(0);
  await expect(page.locator("iframe")).toHaveCount(0);
  expect(page.frames().some((f) => /\/app\/game-library\//.test(f.url()))).toBe(false);
});
