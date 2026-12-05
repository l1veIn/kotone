// 「游戏库」页（ADR 069 第 4 期）：原来本体的「游戏列表」页（GamePage.svelte）挪进游戏库插件，成了它的 MCP App
// （plugins/game-library/app/main.html）。左侧栏的「游戏库」（2026-12-05 玩家定：从「游戏列表」改名）和「插件」里点开它是同一个页面。浏览器预览里页面由
// apps/desktop/vite.config.ts 的 mcpAppsDevServer 在 127.0.0.1 的另一个端口上给（和桌面端的回环代理一样），工具照插件 crate 回
// （plugins/game-library/e2e/mock.ts）。
// 前四条从 apps/desktop/e2e/game-profile.spec.ts 搬来（那个文件删了）：启动路径、自动检测、本机的游戏、控制台通道；删掉的两条
// （陪玩说明只读、英雄联盟那一节和游戏事件）和去掉的断言写在最后的说明里。后面几条是这一期新的：导出导入、删掉自己加的、战网和更新、
// 英文界面、游戏库关着时侧栏的说明。悬浮窗里走插件桥的内置插件的卡片只显示摘要在 apps/desktop/e2e/plugin-app-host.spec.ts。
import { expect, test, type Frame, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const PAGE = "ui://game-library/main";

/** 游戏库的页面（沙盒代理页里面那一层 iframe，地址是 /<密钥>/app/game-library/main）。 */
async function libraryFrame(page: Page): Promise<Frame> {
  const pattern = /\/app\/game-library\/main$/;
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  const frame = page.frames().find((f) => pattern.test(f.url()))!;
  // 读到游戏库了（“没对上游戏时”那一行在列表最后，读到才有）
  await expect(frame.locator('[data-testid="library-game"][data-game-id="*"]')).toBeVisible();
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

/** 预览里插件工具被调过的记录（pluginsMock 记的）。 */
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

test("a game's page saves the launch path without dropping other fields; the two permission switches stay in Settings → Permissions", async ({ page }, testInfo) => {
  const app = await openLibrary(page);
  await expect(app.locator("#title")).toHaveText("游戏库");

  // 没对上游戏时那一份：只有聊天按键和热词，两个开关不在这里
  await app.locator('[data-testid="library-game"][data-game-id="*"]').getByTestId("library-game-open").click();
  const any = app.getByTestId("game-page");
  await expect(any).toHaveAttribute("data-game-id", "*");
  await expect(any.getByTestId("game-chat")).toBeVisible();
  await expect(any.getByTestId("profile-allow-automation-input")).toHaveCount(0);
  await expect(any.getByTestId("profile-computer-use")).toHaveCount(0);
  await app.getByTestId("back-to-games").click();

  const before = await libraryGame(page, "lol");
  await app.locator('[data-testid="library-game"][data-game-id="lol"]').getByTestId("library-game-open").click();
  const editor = app.getByTestId("game-page");
  await expect(editor).toHaveAttribute("data-game-id", "lol");
  await expect(editor.getByTestId("profile-allow-automation-input")).toHaveCount(0);
  await expect(editor.getByTestId("profile-computer-use")).toHaveCount(0);
  // 两个开关的名字和「设置 → 权限」里一样，写伙伴的名字（宿主信息的 kotoneCompanion），不写死“她”
  await expect(editor.getByTestId("game-permissions-note")).toContainText("“允许自动化输入”“让琴音操作”在「设置 → 权限」里");
  // 聊天键、剪贴板粘贴、发送时序收在“高级输入设置”里（平常只改热词）：默认收着，点开才有
  await expect(editor.getByTestId("game-hotwords")).toBeVisible();
  await expect(editor.getByTestId("game-advanced")).toHaveCount(0);
  await expect(editor.getByTestId("game-open-key")).toHaveCount(0);
  await expect(editor.getByTestId("game-paste")).toHaveCount(0);
  await expect(editor.getByTestId("game-pre-open")).toHaveCount(0);
  const advanced = editor.getByTestId("game-advanced-toggle");
  await expect(advanced).toHaveText("高级输入设置");
  await advanced.click();
  await expect(advanced).toHaveText("收起高级输入设置");
  await expect(editor.getByTestId("game-advanced").getByTestId("game-open-key")).toHaveText("Enter");
  await expect(editor.getByTestId("game-advanced").getByTestId("game-send-key")).toHaveText("Enter");
  await expect(editor.getByTestId("game-advanced").getByTestId("game-paste")).toBeVisible();
  for (const id of ["game-pre-open", "game-pre-paste", "game-pre-send"]) await expect(editor.getByTestId("game-advanced").getByTestId(id)).toBeVisible();
  await expect(editor.getByTestId("game-launch-path")).toHaveValue("C:\\Riot Games\\Riot Client\\RiotClientServices.exe");
  await editor.getByTestId("game-launch-path").fill("steam://rungameid/570");
  await screenshot(page, { path: testInfo.outputPath("game-library-editor.png"), animations: "disabled" });
  await editor.getByTestId("game-save").click();
  await expect(app.getByTestId("library-toast")).toContainText("已保存");

  const saved = await libraryGame(page, "lol");
  expect(saved).toMatchObject({
    launchPath: "steam://rungameid/570",
    chat: { open: "Enter", send: "Enter", pre_send_ms: 100 },
    icon: "lol-kotone.webp",
    hotwords: before?.hotwords,
  });
  expect((saved?.chat as { channels: unknown[] }).channels).toHaveLength(2);
  expect(saved?.hotwords).toContain("闪现");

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
  await expect(lol.getByTestId("installed-game-icon")).toBeVisible();
  await expect(app.getByTestId("game-page")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("local-game-list.png"), animations: "disabled" });
  await lol.getByTestId("installed-game-detail").click();
  await expect(app.getByRole("heading", { name: "英雄联盟（国服）" })).toBeVisible();
  const game = app.getByTestId("game-page");
  await expect(game).toHaveAttribute("data-game-id", "lol");
  await expect(game.getByTestId("game-hotwords")).toHaveValue(/闪现/);
  await expect(app.locator('[data-testid="game-page"][data-game-id="*"]')).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("local-game-detail.png"), animations: "disabled" });
  // 每个游戏一页：直接能改
  await expect(game.getByTestId("game-save")).toBeVisible();
  await app.getByTestId("back-to-games").click();
  await expect(lol.getByTestId("installed-game-detail")).toBeFocused();
  await list.getByTestId("installed-games-detect").click();
  await expect(list.getByTestId("installed-game")).toHaveCount(3);
});

// 控制台通道（ADR 032 决定 3）：只有按键数据里写了 console 的游戏才有开关；游戏库自带的都不带。
test("the console channel switch shows only for games whose key data declares it and reports the game folder", async ({ page }, testInfo) => {
  const app = await openLibrary(page, {
    seed: { games: [{ id: "dota2", chat: {
      open: "Enter", send: "Enter", pre_open_ms: 20, pre_paste_ms: 20, pre_send_ms: 100,
      channels: [{ id: "team", label: "队伍", default: true, console: "say_team" }, { id: "all", label: "所有人", open: "Shift+Enter", console: "say" }],
      console: { cfg_dir: "game/dota/cfg" },
    } }] },
  });

  await app.locator('[data-testid="library-game"][data-game-id="lol"]').getByTestId("library-game-open").click();
  await expect(app.getByTestId("game-page")).toBeVisible();
  await expect(app.getByTestId("game-console")).toHaveCount(0);
  await app.getByTestId("back-to-games").click();

  await app.locator('[data-testid="library-game"][data-game-id="dota2"]').getByTestId("library-game-open").click();
  const section = app.getByTestId("game-console");
  await expect(section).toContainText("autoexec.cfg");
  await expect(section).toContainText("封号风险");
  await expect(section).toContainText("琴音或自动化往这个游戏发消息时");
  const toggle = section.getByTestId("game-console-toggle");
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect(section.getByTestId("game-console-status")).toContainText("game\\dota\\cfg");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await expect(section.getByTestId("game-console-status")).toContainText("已打开");
  await expect(section.getByTestId("game-console-status")).toContainText("F23");
  await screenshot(page, { path: testInfo.outputPath("console-chat.png"), animations: "disabled" });
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  // 开关不改游戏的数据：按键数据里没有多出别的东西
  const saved = await libraryGame(page, "dota2");
  expect((saved?.chat as { console?: unknown }).console).toEqual({ cfg_dir: "game/dota/cfg" });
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
  const file = { kotoneGame: 1, id: "my-game", name: "我的游戏", processNames: ["MyGame.exe"], launchPath: "D:\\Games\\MyGame.exe",
    chat: { open: "T", send: "Enter", pre_open_ms: 20, pre_paste_ms: 20, pre_send_ms: 100 }, hotwords: ["开团"] };
  // i18n-ignore-end
  await app.getByTestId("library-import-file").setInputFiles({ name: "my-game.json", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(file)) });
  await expect(app.getByTestId("library-toast")).toContainText("已导入「我的游戏」");
  const row = app.locator('[data-testid="library-game"][data-game-id="my-game"]');
  await expect(row).toContainText("我的游戏");
  expect(await libraryGame(page, "my-game")).toMatchObject({ launchPath: "D:\\Games\\MyGame.exe", hotwords: ["开团"], builtin: false });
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

/** 游戏库自带的对局复盘（automations/match-recap.luau）在浏览器预览里当作装着的插件带的自动化：后端 `automation_get` 给的样子，
 * 名字、说明、参数照文件开头的说明读（不手抄）。 */
function matchRecapInstance() {
  const file = readFileSync(join(__dirname, "..", "automations", "match-recap.luau"), "utf8").replace(/\r\n/g, "\n");
  const field = (key: string, from = 0) => {
    const hit = new RegExp(`^${key} = "([^"]*)"`, "m").exec(file.slice(from));
    if (!hit) throw new Error(`match-recap.luau 里没有 ${key}`);
    return hit[1];
  };
  const params = file.indexOf("[[params]]");
  const param = { label: field("label", params), description: field("description", params) };
  return {
    id: "game-library.match-recap", name: field("name"), description: field("description"), params: [],
    action: { kind: "program", source: "" }, createdAtMs: 0, updatedAtMs: 0,
    on: { event: ["game-library.stopped"], for: 0, mode: "single", oncePerMatch: false, cooldownSeconds: 0, enabled: true },
    usesWindow: false, asks: true, tools: ["companion.activity"], needsConfirm: false,
    instance: {
      plugin: "game-library", pluginName: "游戏库", automation: "match-recap", pluginVersion: "0.2.0", enabled: true,
      fields: [{ key: "automation.game-library.match-recap.min_minutes", kind: "number", ...param, default: 3, min: 1, max: 600, required: false, common: true }],
      values: { min_minutes: 3 }, changed: [], defaultEnabled: true,
    },
  };
}

test("in English the sidebar entry is Game library; the plugin card, the page and its bundled automation are in English", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("PARAGLIDE_LOCALE", "en"));
  await page.addInitScript((instances) => {
    (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = instances;
  }, [matchRecapInstance()]);
  const app = await openLibrary(page);
  // 侧栏入口叫「游戏库」/ Game library（2026-12-05 玩家定：从「游戏列表」/ Games 改名，和插件同名），打开的是游戏库插件的页面
  await expect(page.getByTestId("settings-nav-game")).toHaveText("Game library");
  await expect(app.locator("#title")).toHaveText("Game library");
  await expect(app.getByTestId("installed-games")).toContainText("Games on this PC");
  await expect(app.locator('[data-testid="library-game"][data-game-id="*"]')).toContainText("When no game matches");
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugins-card-game-library")).toContainText("Game library");
  // 自带的对局复盘：「自动化」页上名字、说明、参数照游戏库自己的英文（messages/en.json，经 bridge.i18n）
  await page.getByTestId("settings-nav-automation").click();
  await page.getByTestId("automation-library").click();
  const recap = page.locator('[data-testid="plugin-automation"][data-automation-id="game-library.match-recap"]');
  await expect(recap.getByTestId("plugin-automation-name")).toHaveText("Recap the match when the game closes");
  await expect(recap.getByTestId("plugin-automation-description")).toContainText("When a match ends");
  await expect(recap.getByTestId("plugin-automation-values")).toContainText("Minimum minutes played before a recap");
  await recap.getByTestId("plugin-automation-params-toggle").click();
  await expect(recap.getByTestId("plugin-automation-params")).toContainText("If the game closes before this many minutes");
  await expect(recap).not.toContainText(/[\u4e00-\u9fff]/);
});

test("with the library off the sidebar page only says so and points to Plugins", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await page.evaluate(`import("/src/lib/plugins.ts").then((plugins) => plugins.setPluginEnabled("game-library", false))`);
  await page.getByTestId("settings-nav-game").click();
  const off = page.getByTestId("game-library-off");
  await expect(off).toContainText("游戏库插件关着");
  // 左侧栏底部网易云的小播放条不算（第 4 步 4b 起它是网易云自己的页面，一放上就加载着，没在放歌时收着）
  await expect(page.locator('iframe:not([data-testid="sidebar-plugin-app"] iframe)')).toHaveCount(0);
  await off.getByTestId("game-library-open-plugins").click();
  await expect(page.getByTestId("plugins-card-game-library")).toHaveAttribute("data-enabled", "false");
  // 打开以后侧栏的「游戏库」就是它的页面
  await page.getByTestId("plugins-card-game-library-enabled").click();
  await page.getByTestId("settings-nav-game").click();
  await libraryFrame(page);
});

// 从 game-profile.spec.ts 搬过来时去掉的（ADR 069 / 066 / 072 去掉的功能）：
// - 整条“陪玩说明搬进她的记忆后在旧页面只读、指到「记忆」”：陪玩说明这一栏不搬进游戏库（ADR 072 把它搬进了她的游戏记忆，
//   游戏库的页面没有这一栏），旧页面删了；
// - 整条“英雄联盟的配置里有英雄联盟插件给的一节（读客户端数据）和游戏事件”：ADR 066 的表“gameSection 挪进英雄联盟自己的设置；
//   游戏库的页面不再嵌别的插件的东西”，ADR 069 的游戏页不列游戏事件（事件在自动化里选）；开关本身在英雄联盟插件的测试里；
// - 第一条里的 companionNotes（同上，陪玩说明）、“通用配置的启动路径是空的”（“通用配置”不是游戏了：没对上游戏时那一份只有聊天
//   按键和热词，ADR 069）、“去改”打开「设置 → 权限」（插件的页面在沙盒里，不能打开宿主的设置页；现在是一句话，待玩家定）；
// - 本机的游戏那一条里的“关联插件”（英雄联盟插件 / 暂无关联插件，同 ADR 066）、点原神是“还没有专属配置”（原神现在是游戏库自带的
//   游戏；游戏库里没有的游戏那一页在“战网”那一条里测）、清掉旧页面的缓存 `kotone.installedGames`（旧页面删了）。
