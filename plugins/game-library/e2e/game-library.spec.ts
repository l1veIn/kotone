// 「游戏库」页（ADR 069 第 4 期）：原来本体的「游戏列表」页（GamePage.svelte）挪进游戏库插件，成了它的 MCP App
// （plugins/game-library/app/main.html）。左侧栏的「游戏库」（2026-12-05 玩家定：从「游戏列表」改名）和「插件」里点开它是同一个页面。浏览器预览里页面由
// apps/desktop/vite.config.ts 的 mcpAppsDevServer 在 127.0.0.1 的另一个端口上给（和桌面端的回环代理一样），工具照插件 crate 回
// （plugins/game-library/e2e/mock.ts）。
// 阶段 3C：游戏库彻底瘦身，只保留游戏扫描、列表、启动/切前台、进程/图标/兼容标记编辑、导入导出与聊天框区域重置；
// 聊天键、频道、热词、控制台通道、通用行（*）与对局复盘已移出游戏库。
import { expect, test, type Frame, type Page } from "@playwright/test";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const PAGE = "ui://game-library/main";

/** 游戏库的页面（沙盒代理页里面那一层 iframe，地址是 /<密钥>/app/game-library/main）。 */
async function libraryFrame(page: Page): Promise<Frame> {
  const pattern = /\/app\/game-library\/main$/;
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  const frame = page.frames().find((f) => pattern.test(f.url()))!;
  // 读到游戏库了（内置游戏 lol 在列表里，读到才有）
  await expect(frame.locator('[data-testid="library-game"][data-game-id="lol"]')).toBeVisible();
  return frame;
}

/** 左侧栏点「游戏库」（打开的是游戏库的页面）。`seed`：游戏库预览数据（e2e/mock.ts 的 `__kotoneGameLibrarySeed`），页面加载前放。 */
async function openLibrary(page: Page, { width = 1280, height = 820, seed }: { width?: number; height?: number; seed?: unknown } = {}) {
  await page.setViewportSize({ width, height });
  if (seed) await page.addInitScript((s) => { (window as unknown as { __kotoneGameLibrarySeed: unknown }).__kotoneGameLibrarySeed = s; }, seed);
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-game").click();
  await expect(page.locator('[data-testid="bridge-plugin-app"]')).toHaveAttribute("data-uri", PAGE);
  return libraryFrame(page);
}

/** 游戏库里一个游戏的数据（和页面读的是同一份：game-library.games）。 */
async function libraryGame(page: Page, id: string): Promise<Record<string, unknown> | null> {
  // 字符串形式求值：这个目录的测试按 CommonJS 编译，函数里的 import() 会被改写
  return page.evaluate(`import("/src/lib/ipc/pluginsMock.ts")
    .then((plugins) => plugins.pluginCall("game-library", "game-library.games", {}))
    .then((result) => result.structuredContent.games.find((g) => g.id === ${JSON.stringify(id)}) ?? null)`);
}

/** 在游戏库的页面那一层发一条 JSON-RPC 请求给宿主（经沙盒代理页转），等回来的那一条（和 apps/desktop/e2e/plugin-app-host.spec.ts 的一样）。 */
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

const downloaded = (page: Page) => page.evaluate(() => ((window as unknown as { __kotoneAppDownloads?: { name: string }[] }).__kotoneAppDownloads ?? []).map((d) => d.name));

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

test("a game's page saves the launch path without dropping other fields; chat/hotwords/console and * row are gone", async ({ page }, testInfo) => {
  const app = await openLibrary(page);
  await expect(app.locator("#title")).toHaveText("游戏库");
  await expect(app.locator('[data-testid="library-game"][data-game-id="*"]')).toHaveCount(0);

  await app.locator('[data-testid="library-game"][data-game-id="lol"]').getByTestId("library-game-open").click();
  const editor = app.getByTestId("game-page");
  await expect(editor).toHaveAttribute("data-game-id", "lol");
  await expect(editor.getByTestId("profile-allow-automation-input")).toHaveCount(0);
  await expect(editor.getByTestId("profile-computer-use")).toHaveCount(0);
  await expect(editor.getByTestId("game-chat")).toHaveCount(0);
  await expect(editor.getByTestId("game-hotwords")).toHaveCount(0);
  await expect(editor.getByTestId("game-console")).toHaveCount(0);
  // 两个开关的名字和「设置 → 权限」里一样，写伙伴的名字（宿主信息的 kotoneCompanion），不写死“她”
  await expect(editor.getByTestId("game-permissions-note")).toContainText("“允许自动化输入”“让琴音操作”在「设置 → 权限」里");
  await expect(editor.getByTestId("game-launch-path")).toHaveValue("C:\\Riot Games\\Riot Client\\RiotClientServices.exe");
  await editor.getByTestId("game-launch-path").fill("steam://rungameid/570");
  await screenshot(page, { path: testInfo.outputPath("game-library-editor.png"), animations: "disabled" });
  await editor.getByTestId("game-save").click();
  await expect(app.getByTestId("library-toast")).toContainText("已保存");

  const saved = await libraryGame(page, "lol");
  expect(saved).toMatchObject({
    launchPath: "steam://rungameid/570",
    icon: "lol-kotone.webp",
  });

  // 回到游戏库再打开：读回的是刚保存的值
  await app.getByTestId("back-to-games").click();
  await app.locator('[data-testid="library-game"][data-game-id="lol"]').getByTestId("library-game-open").click();
  await expect(app.getByTestId("game-launch-path")).toHaveValue("steam://rungameid/570");
  // 页面调工具时宿主绑定的是游戏库
  expect((await calls(page)).filter((c) => c.tool === "game-library.save").every((c) => c.plugin === "game-library")).toBe(true);
});

test("a game's remembered chat region shows on its page and 重置 forgets it when saved; games without one show nothing", async ({ page }) => {
  // 伙伴设置里清聊天区的那一行删了（ADR 069 第 4 期），玩家在游戏库的页面上清
  const app = await openLibrary(page, { seed: { games: [{ id: "cs2", chatRegion: { x: 0, y: 0.5, width: 0.4, height: 0.3 } }] } });
  await app.locator('[data-testid="library-game"][data-game-id="lol"]').getByTestId("library-game-open").click();
  await expect(app.getByTestId("game-page")).toHaveAttribute("data-game-id", "lol");
  await expect(app.getByTestId("game-chat-region")).toHaveCount(0);
  await app.getByTestId("back-to-games").click();
  await app.locator('[data-testid="library-game"][data-game-id="cs2"]').getByTestId("library-game-open").click();
  const editor = app.getByTestId("game-page");
  await expect(editor.getByTestId("game-chat-region-text")).toHaveText("读聊天时只识别窗口里记着的那一块（左 0%、上 50%、宽 40%、高 30%）");
  await editor.getByTestId("game-chat-region-reset").click();
  await expect(editor.getByTestId("game-chat-region-text")).toHaveText("保存后忘掉记着的聊天区：读聊天时又识别整个窗口");
  await expect(editor.getByTestId("game-chat-region-reset")).toHaveCount(0);
  // 还没保存：游戏库里还记着
  expect((await libraryGame(page, "cs2"))?.chatRegion).toEqual({ x: 0, y: 0.5, width: 0.4, height: 0.3 });
  await editor.getByTestId("game-save").click();
  await expect(app.getByTestId("library-toast")).toContainText("已保存");
  expect((await libraryGame(page, "cs2"))?.chatRegion).toBeUndefined();
  await expect(app.getByTestId("game-chat-region")).toHaveCount(0);
});

test("auto-detect lists installed games, matching ones first, and fills the launch path", async ({ page }, testInfo) => {
  const app = await openLibrary(page);
  await app.locator('[data-testid="library-game"][data-game-id="lol"]').getByTestId("library-game-open").click();
  const editor = app.getByTestId("game-page");
  await editor.getByTestId("game-detect").click();
  const list = editor.getByTestId("game-detected");
  // 英雄联盟：进程名对得上的国服排第一
  await expect(list.locator("button").first()).toContainText("英雄联盟（国服）");
  await expect(list).toContainText("原神");
  await screenshot(page, { path: testInfo.outputPath("game-library-detect.png"), animations: "disabled" });
  await editor.getByTestId("game-detected-tencent:lol").click();
  await expect(editor.getByTestId("game-launch-path")).toHaveValue('"C:\\WeGameApps\\英雄联盟\\WeGameLauncher\\launcher.exe"');
  await expect(list).toHaveCount(0);
});

test("the library lists the games on this PC, opens the matching game's page, then returns to its row", async ({ page }, testInfo) => {
  const app = await openLibrary(page, { width: 1040, height: 800 });
  const list = app.getByTestId("installed-games");
  await expect(list.getByTestId("installed-game")).toHaveCount(3);
  const lol = list.locator('[data-game-id="tencent:lol"]');
  await expect(lol).toContainText("腾讯");
  await expect(lol).toContainText("已收录");
  await expect(lol.getByTestId("installed-game-icon")).toBeVisible();
  await expect(app.getByTestId("game-page")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("local-game-list.png"), animations: "disabled" });
  await lol.getByTestId("installed-game-detail").click();
  await expect(app.getByRole("heading", { name: "英雄联盟（国服）" })).toBeVisible();
  const game = app.getByTestId("game-page");
  await expect(game).toHaveAttribute("data-game-id", "lol");
  await expect(game.getByTestId("game-process-names")).toHaveValue(/League of Legends\.exe/);
  await screenshot(page, { path: testInfo.outputPath("local-game-detail.png"), animations: "disabled" });
  // 每个游戏一页：直接能改
  await expect(game.getByTestId("game-save")).toBeVisible();
  await app.getByTestId("back-to-games").click();
  await expect(lol.getByTestId("installed-game-detail")).toBeFocused();
  await list.getByTestId("installed-games-detect").click();
  await expect(list.getByTestId("installed-game")).toHaveCount(3);
});

test("a game exports to a small JSON and imports back keeping its id; a game the player added can be deleted", async ({ page }, testInfo) => {
  const app = await openLibrary(page);
  await app.locator('[data-testid="library-game"][data-game-id="lol"]').getByTestId("library-game-open").click();
  await app.getByTestId("game-export").click();
  await expect(app.getByTestId("library-toast")).toContainText("已导出");
  const downloads = await page.evaluate(() => (window as unknown as { __kotoneAppDownloads: { plugin: string; name: string; text: string }[] }).__kotoneAppDownloads);
  expect(downloads).toHaveLength(1);
  expect(downloads[0]).toMatchObject({ plugin: "game-library", name: "League of Legends.json" });
  expect(JSON.parse(downloads[0].text)).toMatchObject({ kotoneGame: 1, id: "lol", name: "League of Legends", processNames: ["League of Legends.exe"] });
  await app.getByTestId("back-to-games").click();

  // 导入一个别的电脑上导出的游戏：id 照文件里的
  // i18n-ignore-start：示例游戏
  const file = { kotoneGame: 1, id: "my-game", name: "我的游戏", processNames: ["MyGame.exe"], launchPath: "D:\\Games\\MyGame.exe" };
  // i18n-ignore-end
  await app.getByTestId("library-import-file").setInputFiles({ name: "my-game.json", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(file)) });
  await expect(app.getByTestId("library-toast")).toContainText("已导入「我的游戏」");
  const row = app.locator('[data-testid="library-game"][data-game-id="my-game"]');
  await expect(row).toContainText("我的游戏");
  expect(await libraryGame(page, "my-game")).toMatchObject({ launchPath: "D:\\Games\\MyGame.exe", builtin: false });
  await screenshot(page, { path: testInfo.outputPath("game-library-imported.png"), animations: "disabled" });

  // 自己加的游戏能删（点两下）；自带的是“恢复默认”
  await row.getByTestId("library-game-open").click();
  await expect(app.getByTestId("game-remove")).toHaveText("删除");
  await app.getByTestId("game-remove").click();
  await expect(app.getByTestId("game-remove")).toHaveText("再点确认删除");
  await app.getByTestId("game-remove").click();
  await expect(app.getByTestId("library-toast")).toContainText("已删除「我的游戏」");
  await expect(row).toHaveCount(0);
  await app.locator('[data-testid="library-game"][data-game-id="lol"]').getByTestId("library-game-open").click();
  await expect(app.getByTestId("game-remove")).toHaveText("恢复默认");
});

// 存文件（ui/download-file）先只开给走插件桥的内置插件的完整页面，同一时间只认一个（第 1e 期审查）：保存对话框还开着时再来的回
// isError，前一个照样存下来；第三方 App 和卡片回 isError 在 apps/desktop/e2e/plugin-app-host.spec.ts。
test("the library's full page saves one file at a time: a second ui/download-file while one is open gets isError", async ({ page }) => {
  await openLibrary(page);
  const app = await libraryFrame(page);
  // 当作第一个的保存对话框还开着
  await page.evaluate(() => {
    const w = window as unknown as { __kotoneAppDownloadHold: Promise<void>; __releaseDownload: () => void };
    w.__kotoneAppDownloadHold = new Promise<void>((resolve) => { w.__releaseDownload = resolve; });
  });
  const file = (name: string) => ({ contents: [{ type: "resource", resource: { uri: `file:///${name}`, mimeType: "application/json", text: "{}" } }] });
  const first = rpc(app, 9501, "ui/download-file", file("first.json"));
  // 两条按顺序到宿主：第一条已经在等对话框了
  expect((await rpc(app, 9502, "ui/download-file", file("second.json"))).result?.isError).toBe(true);
  expect(await downloaded(page)).toEqual([]);
  await page.evaluate(() => (window as unknown as { __releaseDownload: () => void }).__releaseDownload());
  expect((await first).result?.isError).toBeFalsy();
  expect(await downloaded(page)).toEqual(["first.json"]);
  // 前一个存完了，下一个照常
  await page.evaluate(() => { delete (window as unknown as { __kotoneAppDownloadHold?: unknown }).__kotoneAppDownloadHold; });
  expect((await rpc(app, 9503, "ui/download-file", file("third.json"))).result?.isError).toBeFalsy();
  expect(await downloaded(page)).toEqual(["first.json", "third.json"]);
});

test("Battle.net games are listed; 更新 opens the launcher; a game the library doesn't know gets its own page", async ({ page }) => {
  // i18n-ignore-start：示例数据（本机的游戏）
  const installed = [
    { id: "battlenet:pro", name: "守望先锋", source: "battlenet", installDir: "D:\\Battle.net\\Overwatch", launch: "battlenet://Pro", processNames: ["Overwatch.exe"], needsAdmin: false },
    { id: "steam:570", name: "Dota 2", source: "steam", installDir: "D:\\SteamLibrary\\steamapps\\common\\dota 2 beta", launch: "steam://rungameid/570", processNames: [], needsAdmin: false },
  ];
  // i18n-ignore-end
  const app = await openLibrary(page, { seed: { installed } });
  const list = app.getByTestId("installed-games");
  const bnet = list.locator('[data-game-id="battlenet:pro"]');
  await expect(bnet).toContainText("战网");
  await bnet.getByTestId("installed-game-update").click();
  await expect(app.getByTestId("library-toast")).toContainText("打开了「守望先锋」的启动器");
  // Steam 的先看要不要更新
  await list.locator('[data-game-id="steam:570"]').getByTestId("installed-game-update").click();
  await expect(app.getByTestId("library-toast")).toContainText("「Dota 2」已经是最新的");
  // 游戏库里没有的：一页说明，能打开、能更新
  await bnet.getByTestId("installed-game-detail").click();
  const own = app.getByTestId("installed-game-page");
  await expect(own).toHaveAttribute("data-game-id", "battlenet:pro");
  await expect(own.getByTestId("installed-game-unmatched")).toContainText("游戏库里还没有这个游戏");
  await own.getByTestId("installed-game-launch").click();
  await expect(app.getByTestId("library-toast")).toContainText("正在打开 守望先锋");
  expect((await calls(page)).filter((c) => c.tool === "game-library.launch").map((c) => c.plugin)).toEqual(["game-library"]);
});

test("in English the sidebar entry is Game library; the plugin card and page are in English", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("PARAGLIDE_LOCALE", "en"));
  const app = await openLibrary(page);
  // 侧栏入口叫「游戏库」/ Game library（2026-12-05 玩家定：从「游戏列表」/ Games 改名，和插件同名），打开的是游戏库插件的页面
  await expect(page.getByTestId("settings-nav-game")).toHaveText("Game library");
  await expect(app.locator("#title")).toHaveText("Game library");
  await expect(app.getByTestId("installed-games")).toContainText("Games on this PC");
  await expect(app.getByTestId("library-games")).toContainText("Games in the library");
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugins-card-game-library")).toContainText("Game library");
});

test("with the library off the sidebar page only says so and points to Plugins", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await page.evaluate(`import("/src/lib/plugins.ts").then((plugins) => plugins.setPluginEnabled("game-library", false))`);
  await page.getByTestId("settings-nav-game").click();
  const off = page.getByTestId("game-library-off");
  await expect(off).toContainText("游戏库插件已关闭");
  // 左侧栏底部网易云的小播放条不算（第 4 步 4b 起它是网易云自己的页面，一放上就加载着，没在放歌时收着）
  await expect(page.locator('iframe:not([data-testid="sidebar-plugin-app"] iframe)')).toHaveCount(0);
  await off.getByTestId("game-library-open-plugins").click();
  await expect(page.getByTestId("plugins-card-game-library")).toHaveAttribute("data-enabled", "false");
  // 打开以后侧栏的「游戏库」就是它的页面
  await page.getByTestId("plugins-card-game-library-enabled").click();
  await page.getByTestId("settings-nav-game").click();
  await libraryFrame(page);
});
