import { expect, test, type Frame, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const helloFile = (...path: string[]) => JSON.parse(readFileSync(join(repo, "crates", "kotone-plugin", "examples", "hello", ...path), "utf8"));

// ADR 066 第 3 期“侧栏的固定位置”和“国际化”：拿插件桥的例子 `hello`（crates/kotone-plugin/examples/hello，清单 `[sidebar]
// uri = "ui://hello/mini"`，页面 app/mini.html；照第三方从 mcp.json 进来的样子，预览里是 mcpServersMock 的一个服务器，页面由
// vite.config.ts 的 mcpAppsDevServer 在 127.0.0.1 的另一个端口上给，和桌面端的回环代理一样）。
// - 左侧栏底部用很小的 inline 尺寸显示它（宿主信息里写明最高多高），标出是哪个插件、第三方的；
// - 和别处的页面同一套规矩：页面调工具只调 hello 自己的、给页面的（别的被拒绝），换主题收到 host-context-changed，
//   拿掉前收到 ui/resource-teardown；
// - 同一时间只给一个插件：默认先开的那个；玩家在另一个插件的设置里换，记进设置 `ui.sidebarApp`；
// - 只有开着、信任了的 0.2 插件才放得上去；内置插件的老样子（网易云在放歌时的小播放条）照旧在上面，新的不抢它的位置；
// - 第三方插件给玩家看的字按界面语言换（它自己的 messages/en.json）：名字、设置表单（含 enum 选项显示的字，存的值不变）、
//   卡片上“观察项停下了”那句里的事件名；挑语言的顺序和 Rust 的参考实现 `kotone_plugin::i18n::resolve` 对拍；
// - 插件信息里的页面不含侧栏小页面；插件连不上时设置里另说一句。
// 后端的那一半（清单的 `[sidebar]` 交给界面、侧栏小页面读得到、messages 读进来）在 crates/kotone-plugin/tests/third_party.rs 的
// the_sidebar_page_and_the_messages_reach_the_ui。

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const MINI = "ui://hello/mini";
// i18n-ignore-start：hello 插件清单里的字（插件自己写的）、它的英文（插件自己的 messages/en.json 里的）
const HELLO = {
  id: "hello", name: "你好", entry: { command: "hello.exe" }, trusted: true, status: "connected",
  kotoneManifest: { source: "server" },
  pages: [{ uri: "ui://hello/main", title: "你好" }, { uri: "ui://hello/cards/greeting", title: "招呼" }, { uri: MINI, title: "你好", slug: "mini" }],
  sidebar: MINI,
  tools: [
    { name: "greet", readOnly: true, title: "打个招呼", visibility: ["model", "app"] },
    { name: "quit", readOnly: false, visibility: ["model"] },
  ],
  // 后端读进来的样子（`Server::messages`，语言标签小写）：hello 自己的 messages/en.json
  i18n: { default: null, messages: { en: helloFile("messages", "en.json") } },
};
// i18n-ignore-end
/** 另一个也有侧栏小页面的插件。 */
const TWIN = {
  ...HELLO, id: "hello-twin", name: "hello twin",
  pages: [{ uri: "ui://hello-twin/mini", title: "twin", slug: "mini" }], sidebar: "ui://hello-twin/mini",
  tools: [{ name: "greet", readOnly: true, visibility: ["model", "app"] }],
};

async function open(page: Page, servers: unknown[], { light = false, locale = "", query = "", forms = {} as Record<string, unknown> } = {}) {
  await page.addInitScript(({ servers, light, locale, forms }) => {
    (window as unknown as Record<string, unknown>).__kotoneMcpSeed = servers;
    (window as unknown as Record<string, unknown>).__kotonePluginSettingsSeed = forms;
    // 只在第一次打开时放（测试里重新加载时不再改回去）
    if (sessionStorage.getItem("kotone.test.seeded")) return;
    sessionStorage.setItem("kotone.test.seeded", "1");
    if (light) localStorage.setItem("kotone.appearance.v1", JSON.stringify({ mode: "light" }));
    if (locale) localStorage.setItem("PARAGLIDE_LOCALE", locale);
  }, { servers, light, locale, forms });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(`/#/settings?onboarding=never${query}`);
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
}

/** 侧栏小页面的那一层（沙盒代理页里面，地址 /<密钥>/app/<插件>/mini）。 */
async function miniApp(page: Page, plugin = "hello"): Promise<Frame> {
  const pattern = new RegExp(`/app/${plugin}/mini$`);
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  return page.frames().find((f) => pattern.test(f.url()))!;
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

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls?: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

test("hello's small page sits at the bottom of the sidebar: inline, small, marked as a third-party plugin's; it calls only hello's page tools", async ({ page }) => {
  await open(page, [HELLO]);
  const slot = page.getByTestId("sidebar-plugin-app");
  await expect(slot).toHaveAttribute("data-plugin", "hello");
  await expect(slot).toHaveAttribute("data-uri", MINI);
  // 在左侧栏底部（插件、设置那一块里）
  await expect(page.getByTestId("app-sidebar").getByTestId("sidebar-plugin-app")).toHaveCount(1);
  const frame = slot.getByTestId("mcp-app-frame");
  await expect(frame).toHaveAttribute("data-display", "inline");
  await expect(frame).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await expect(frame).toHaveAttribute("data-plugin", "hello");
  // 很小：最高 96 px，宿主信息里也这么说
  const app = await miniApp(page);
  await expect(app.locator("html")).toHaveAttribute("data-display", "inline");
  await expect(app.locator("html")).toHaveAttribute("data-max-height", "96");
  expect((await frame.boundingBox())!.height).toBeLessThanOrEqual(96);
  // 标出是谁的：插件的名字、第三方
  const source = slot.getByTestId("sidebar-plugin-app-source");
  await expect(source).toContainText("你好"); // i18n-ignore：hello 插件的名字
  await expect(source).toContainText("第三方");

  // 页面上的按钮：调 hello 自己的、给页面的工具
  await expect(app.locator("#hi")).toHaveText("打招呼"); // i18n-ignore：hello 页面自己的字
  await app.locator("#hi").click();
  await expect.poll(async () => (await calls(page)).filter((c) => c.tool === "hello.greet")).toEqual([{ plugin: "hello", tool: "hello.greet" }]);
  await expect(app.locator("#text")).toHaveText(/打了 \d+ 次招呼/); // i18n-ignore：hello 页面自己的字
  // visible_to 里没有“页面”的、别的插件的：拒绝
  expect((await rpc(app, 9201, "tools/call", { name: "hello.quit", arguments: {} })).error?.message ?? "").toContain("cannot call hello.quit");
  expect((await rpc(app, 9202, "tools/call", { name: "lol.tier", arguments: {} })).error?.message ?? "").toContain("cannot call lol.tier");
  // hello 只被调到那一次（别的插件的页面自己的调用不算：网易云的小播放条会查放歌状态）
  expect((await calls(page)).filter((c) => c.plugin === "hello" || c.tool.startsWith("lol."))).toEqual([{ plugin: "hello", tool: "hello.greet" }]);

  // 点名字：去它的插件页；插件页的切换里没有侧栏小页面
  await source.click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "hello");
  await expect(page.getByTestId("remote-plugin-app")).toHaveAttribute("data-uri", "ui://hello/main");
  await expect(page.getByRole("tab")).toHaveCount(2);
  await expect(page.getByRole("tab", { name: "你好" })).toHaveCount(1); // i18n-ignore：hello 的页面标题
});

test("switching to the dark theme reaches the sidebar page as host-context-changed", async ({ page }) => {
  await open(page, [HELLO], { light: true });
  await expect(page.getByTestId("sidebar-plugin-app").getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await miniApp(page);
  const root = app.locator("html");
  await expect(root).toHaveAttribute("data-theme", "light");
  expect(await root.getAttribute("data-context-changes")).toBeNull();
  await page.evaluate(async () => {
    const { updateAppearance } = await import("/src/lib/appearance/appearancePreferences.ts");
    updateAppearance({ mode: "dark" });
  });
  await expect(root).toHaveAttribute("data-theme", "dark");
  await expect(root).toHaveAttribute("data-context-changes", /^[1-9]\d*$/);
});

test("one plugin at a time: the first one by default; picking another in its settings moves it (the old page gets teardown) and is remembered", async ({ page }) => {
  await open(page, [HELLO, TWIN]);
  const slot = page.getByTestId("sidebar-plugin-app");
  await expect(slot).toHaveCount(1);
  await expect(slot).toHaveAttribute("data-plugin", "hello");
  await expect(slot.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const hello = await miniApp(page);
  const logged: string[] = [];
  page.on("console", (message) => logged.push(message.text()));
  await hello.evaluate(() => window.addEventListener("message", (event) => {
    if (event.data?.method === "ui/resource-teardown") console.log("hello mini got ui/resource-teardown");
  }));

  // hello-twin 的设置：说现在放的是 hello，给“放到左侧栏底部”
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-twin-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "hello-twin");
  await page.getByTestId("plugin-settings-button").click();
  const section = page.getByTestId("remote-plugin-sidebar");
  await expect(section).toHaveAttribute("data-here", "false");
  await expect(section.getByTestId("remote-plugin-sidebar-note")).toContainText("你好"); // i18n-ignore：hello 插件的名字
  await section.getByTestId("remote-plugin-sidebar-choose").click();
  await expect(section).toHaveAttribute("data-here", "true");
  await expect(section.getByTestId("remote-plugin-sidebar-choose")).toHaveCount(0);

  // 换过去了：还是只有一个；hello 的小页面拿掉前收到 teardown
  await expect(slot).toHaveAttribute("data-plugin", "hello-twin");
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveCount(1);
  await expect(slot.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await expect.poll(() => logged).toContain("hello mini got ui/resource-teardown");
  // 记进设置
  const saved = await page.evaluate(async () => (await import("/src/lib/ipc/browserMock.ts")).getSettings().then((s) => s.ui?.sidebarApp));
  expect(saved).toBe("hello-twin");
  // 它关了：回到 hello；再打开：还是选的它
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-twin-enabled").click();
  await expect(slot).toHaveAttribute("data-plugin", "hello");
  await page.getByTestId("plugins-card-hello-twin-enabled").click();
  await expect(slot).toHaveAttribute("data-plugin", "hello-twin");
});

test("only a turned-on, trusted 0.2 plugin with [sidebar] gets the place; turning it off takes it away", async ({ page }) => {
  // 没信任的、没有侧栏小页面的：放不上去
  const untrusted = { ...HELLO, trusted: false };
  const plain = { ...TWIN, id: "farm", sidebar: undefined, pages: [] };
  await open(page, [untrusted, plain]);
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveCount(0);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-open").click();
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("remote-plugin-sidebar-note")).toContainText("信任");
  await expect(page.getByTestId("remote-plugin-sidebar-choose")).toHaveCount(0);
  // 信任它：放上去了
  await page.getByTestId("remote-plugin-trust-button").click();
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveAttribute("data-plugin", "hello");
  await expect(page.getByTestId("remote-plugin-sidebar")).toHaveAttribute("data-here", "true");
  // 关掉插件：没了
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-enabled").click();
  await expect(page.getByTestId("plugins-card-hello-enabled")).toHaveAttribute("aria-checked", "false");
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveCount(0);
});

test("the music mini player keeps its place above the plugin's small page", async ({ page }) => {
  await open(page, [HELLO], { query: "&mockMusic=loggedIn" });
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-music-open").click();
  await page.getByTestId("music-daily-play").click();
  const mini = page.getByTestId("sidebar-mini-player");
  await expect(mini).toHaveAttribute("data-status", "playing");
  const slot = page.getByTestId("sidebar-plugin-app");
  await expect(slot).toHaveAttribute("data-plugin", "hello");
  // 老的在上面，新的在下面，两个都在
  const above = await mini.evaluate((player) => {
    const app = document.querySelector('[data-testid="sidebar-plugin-app"]')!;
    return !!(player.compareDocumentPosition(app) & Node.DOCUMENT_POSITION_FOLLOWING);
  });
  expect(above).toBe(true);
  expect((await mini.boundingBox())!.y).toBeLessThan((await slot.boundingBox())!.y);
});

test("a third-party plugin's own text follows the interface language (its messages/en.json); without a translation it stays as written", async ({ page }) => {
  // 设置表单：后端 `settings_form("hello")` 的样子（和 Rust 测试比对的同一份样本）
  await open(page, [HELLO], { locale: "en", forms: { hello: { form: helloFile("settings-form.json") } } });
  const slot = page.getByTestId("sidebar-plugin-app");
  await expect(slot.getByTestId("sidebar-plugin-app-source")).toContainText("Hello");
  await expect(slot.getByTestId("sidebar-plugin-app-source")).toContainText("Third-party");
  // 页面拿到的语言是英文：它自己换
  await expect(slot.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  const app = await miniApp(page);
  await expect(app.locator("#hi")).toHaveText("Hi");
  // 插件卡片上的名字
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugins-card-hello")).toContainText("Hello");
  // 设置表单：字段的名字、说明、分组换成英文；选项是存进设置的值，不换；上面标出这些字是它写的
  await page.getByTestId("plugins-card-hello-open").click();
  await page.getByTestId("plugin-settings-button").click();
  const form = page.getByTestId("plugin-settings-form");
  await expect(form.locator('[data-field="greeting"]')).toContainText("Greeting word");
  await expect(form.locator('[data-field="tone"]')).toContainText("Tone");
  // 选项：存的值不变，显示的字换成英文（messages/en.json 里拿原话当键）
  await expect(form.getByTestId("plugin-setting-tone")).toHaveAttribute("data-value", "随意"); // i18n-ignore：hello 的选项值
  await expect(form.getByTestId("plugin-setting-tone")).toContainText("Casual");
  await expect(form.locator('[data-testid="plugin-settings-group"][data-group="account"]')).toContainText("Account");
  await expect(form.getByTestId("plugin-settings-form-source")).toContainText("Hello");
  // 换回中文：清单里原样写的字
  await page.evaluate(() => localStorage.setItem("PARAGLIDE_LOCALE", "zh-CN"));
  await page.reload();
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugins-card-hello")).toContainText("你好"); // i18n-ignore：hello 插件的名字
});

test("the plugin card's 'a watch stopped' line uses the plugin's own English for the event name", async ({ page }) => {
  // i18n-ignore-start：hello 清单里的事件说明（插件自己写的）
  const watching = {
    ...HELLO,
    kotoneManifest: { source: "server", manifest: { events: [{ name: "greeted", label: "打了个招呼" }],
      watches: [{ event: "greeted", tool: "hello.greet", compare: "changed" }] } },
    stoppedWatches: { greeted: "timeout" },
  };
  // i18n-ignore-end
  await open(page, [watching], { locale: "en" });
  await page.getByTestId("settings-nav-plugins").click();
  const status = page.getByTestId("plugins-card-hello-status");
  await expect(status).toContainText("Said hi");
  await expect(status).not.toContainText("打了个招呼"); // i18n-ignore：中文原话不该出现
});

test("the plugin info lists hello's pages without the sidebar's small page", async ({ page }) => {
  await open(page, [HELLO]);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-menu").click();
  await page.getByTestId("plugins-card-hello-info").click();
  const dialog = page.getByTestId("plugin-info-dialog-hello");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("plugin-info-pages")).toHaveAttribute("data-count", "2");
  await expect(dialog.getByTestId("plugin-info-pages-item")).toHaveText(["你好", "招呼"]); // i18n-ignore：hello 的页面标题
});

test("a trusted plugin that can't connect says so instead of offering the bottom of the sidebar", async ({ page }) => {
  await open(page, [{ ...HELLO, status: "failed", error: "boom" }]);
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveCount(0);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-hello-open").click();
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("remote-plugin-sidebar-note")).toContainText("连不上");
  await expect(page.getByTestId("remote-plugin-sidebar-choose")).toHaveCount(0);
  // 连上了：放上去
  await page.getByTestId("remote-plugin-settings-reconnect").click();
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveAttribute("data-plugin", "hello");
});

test("picking the language for a plugin's text matches the Rust reference (kotone_plugin::i18n::resolve, same examples)", async ({ page }) => {
  await open(page, []);
  const out = await page.evaluate(async () => {
    const { messageChain, thirdPartyText } = await import("/src/lib/pluginI18n.ts");
    // i18n-ignore-start：和 crates/kotone-plugin/src/i18n.rs 的 falls_back_zh_cn_then_zh_then_the_manifest_default 同一组例子
    const i18n = (fallback: string | null) => ({ default: fallback, messages: {
      "zh-cn": { "settings.region": "大区" },
      zh: { "settings.region": "大区（zh）", "only.zh": "只有 zh" },
      en: { "settings.region": "Region", "你好": "Hello" },
    } });
    return {
      chain: messageChain("zh-CN", "en"),
      chainEn: messageChain("en", "en"),
      region: thirdPartyText(i18n("en"), "settings.region", "zh-CN"),
      onlyZh: thirdPartyText(i18n("en"), "only.zh", "zh-CN"),
      viaDefault: thirdPartyText(i18n("en"), "你好", "zh-CN"),
      asWritten: thirdPartyText(i18n(null), "你好", "zh-CN"),
      english: thirdPartyText(i18n(null), "你好", "en"),
      upper: thirdPartyText(i18n(null), "settings.region", "EN"),
      none: thirdPartyText(i18n(null), "settings.region", "ja"),
    };
    // i18n-ignore-end
  });
  // i18n-ignore-start：同上
  expect(out).toEqual({
    chain: ["zh-cn", "zh", "en"], chainEn: ["en"], region: "大区", onlyZh: "只有 zh", viaDefault: "Hello",
    asWritten: "你好", english: "Hello", upper: "Region", none: "settings.region",
  });
  // i18n-ignore-end
});
