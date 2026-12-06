// 网易云音乐插件（ADR 034 第五节、ADR 038 第 4 步、ADR 068 第 4 步 4b）：第 4 步 4b 起页面是插件自己的 MCP App——音乐页
// plugins/music/app/home.html（「插件」里点开），左侧栏底部的小播放条 app/mini.html（清单 `[sidebar]`，ADR 066 的固定位置，在放的
// 时候才有东西），“登录过期”的卡片 app/cards/login.html（插件自带的自动化“登录过期提醒”放的）。浏览器预览里页面由
// apps/desktop/vite.config.ts 的 mcpAppsDevServer 在 127.0.0.1 的另一个端口上给，工具照插件 crate 回（plugins/music/e2e/mock.ts：
// 网易云和播放器是模拟的）。
// 音乐页从左侧栏「插件」的卡片点开（左侧栏没有单个插件；在放的时候左侧栏底部有小播放条）。登录（网易云官方登录页的窗口，预览里
// 没有窗口；或者插件自己出的二维码）→ 发现（每日推荐、私人 FM、我的歌单）→ 放歌和控制（页面里点的“放”记成玩家开的）；搜索结果里
// 要 VIP 的灰掉；歌单；登录的各个阶段（以前在聊天页输入框上面的登录横条里测，4b 起横条没了，同样的阶段在音乐页的登录卡片上测）；
// 插件页「设置」的“重新登录”；“登录过期”卡片聊天里完整、悬浮窗里只有摘要；旧地址打开新页面；关掉插件：停下，小播放条没了。
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Frame, type Page, type TestInfo } from "@playwright/test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const HOME = "ui://music/home";
const MINI = "ui://music/mini";
const LOGIN_CARD = "ui://music/cards/login";
const OLD_HOME = "ui://kotone/music/home";
const OLD_LOGIN = "ui://kotone/music/login";

/** 插件的 App（ADR 038）：左侧栏「插件」→ 点它的卡片；左侧栏亮的是「插件」。
 * （和 apps/desktop/e2e/nav.ts 的 openPlugin 一样：这个目录的测试按 CommonJS 编译，导入不了那边的 ES 模块。） */
async function openPlugin(page: Page, id: string) {
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId(`plugins-card-${id}-open`).click();
  await expect(page.locator(`[data-testid="plugin-page"][data-plugin-id="${id}"]`)).toBeVisible();
  await expect(page.getByTestId("settings-nav-plugins")).toHaveAttribute("aria-current", "page");
}

/** 截图：带 KOTONE_MUSIC_SHOTS 时放那里，否则放仓库的 target/plugin-shots/step4/（实现记录用；testDir 是 plugins/）。 */
const SHOTS = process.env.KOTONE_MUSIC_SHOTS;
const shot = (testInfo: TestInfo, name: string) =>
  SHOTS ? `${SHOTS}/${name}.png` : join(testInfo.project.testDir, "..", "target", "plugin-shots", "step4", `${name}.png`);
/** 插件页的截图（实现记录用）：仓库的 target/plugin-shots/apps/。 */
const appShot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "apps", `${name}.png`);
/** 第七轮的截图（改名“网易云音乐”，交接第十一节第 7 条）：仓库的 target/plugin-shots/round7/。 */
const round7Shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "round7", `${name}.png`);
const preview = (page: Page, step: string) =>
  page.evaluate((s) => (window as unknown as { __kotoneMusicPreview: (s: string) => unknown }).__kotoneMusicPreview(s), step);
/** 页面里点的“放”有没有记成玩家开的（plugins/music/e2e/mock.ts 照 pageClicksMock 记的）。 */
const started = (page: Page) =>
  page.evaluate(() => (window as unknown as { __kotoneMusicStarted?: { tool: string; playerStarted: boolean }[] }).__kotoneMusicStarted ?? []);
const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls?: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

/** 一页的那一层 iframe（沙盒代理页里面，地址是 /<密钥>/app/music/<页面>）：最新的那个。 */
async function appFrame(page: Page, name: "home" | "mini" | "login"): Promise<Frame> {
  const pattern = new RegExp(`/app/music/${name}$`);
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  return page.frames().filter((f) => pattern.test(f.url())).at(-1)!;
}
/** 这一页的 iframe 还在不在（拿掉的页面先收到 teardown、等一会儿才真的拿掉）。 */
const frameCount = (page: Page, name: string) => page.frames().filter((f) => new RegExp(`/app/music/${name}$`).test(f.url())).length;

async function navOrder(page: Page): Promise<string[]> {
  return page.getByTestId("app-sidebar").locator('nav [data-testid^="settings-nav-"]').evaluateAll(
    (els) => els.map((el) => (el.getAttribute("data-testid") ?? "").replace("settings-nav-", "")));
}

/** 打开音乐页（插件页里放清单的那一页），回它的 iframe。 */
async function openMusic(page: Page, query = ""): Promise<Frame> {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto(`/#/settings?onboarding=never${query}`);
  await openPlugin(page, "music");
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const app = await appFrame(page, "home");
  await expect(app.getByTestId("music-page")).toBeVisible();
  return app;
}

/** 回到聊天：侧栏对话列表里的当前对话（浏览器预览有示例对话）。 */
async function openChat(page: Page) {
  await page.getByTestId("sidebar-conversations").getByTestId("agent-conversation").first().click();
  await expect(page.getByTestId("assistant-tasks")).toBeVisible();
}

test("logged out: log in through NetEase's login window, then play daily picks and control playback", async ({ page }, testInfo) => {
  await page.goto("/#/settings?onboarding=never");
  await page.evaluate(() => localStorage.removeItem("kotone.mock.sidebar"));
  const app = await openMusic(page, "&mockMusicLogin=manual");
  // 音乐是插件（ADR 038）：左侧栏只有一项「插件」，没有单独的音乐
  expect(await navOrder(page)).toEqual(["assistant", "game", "automation", "plugins"]);
  await expect(page.getByTestId("settings-nav-music")).toHaveCount(0);
  // 没在放：左侧栏底部的位置是网易云的（默认占着），但没东西可显示，收起来
  const slot = page.getByTestId("sidebar-plugin-app");
  await expect(slot).toHaveAttribute("data-plugin", "music");
  await expect(slot).toBeHidden();

  const card = app.getByTestId("music-login-card");
  await expect(card).toHaveAttribute("data-stage", "idle");
  await screenshot(page, { path: shot(testInfo, "music-logged-out") });
  await expect(card.getByTestId("music-login-start")).toHaveText("登录网易云音乐");
  await card.getByTestId("music-login-start").click();
  // 登录在弹出的网易云官方登录页里做：卡片上没有二维码，只有提示、重新打开窗口和取消
  await expect(card).toHaveAttribute("data-stage", "waiting");
  await expect(card.getByTestId("music-login-stage")).toHaveText("在弹出的网易云音乐窗口里扫码登录（用网易云音乐 App 扫）");
  await expect(card.locator("svg rect")).toHaveCount(0);
  await expect(card.getByTestId("music-login-qr-code")).toHaveCount(0);
  await expect(card.getByTestId("music-login-cancel")).toBeVisible();
  await card.getByTestId("music-login-reopen").click();
  await expect(card).toHaveAttribute("data-stage", "waiting");
  await preview(page, "confirmed");
  await expect(app.getByTestId("music-account")).toContainText("开黑的猫");

  // 发现：每日推荐、私人 FM、我的歌单（“我喜欢的音乐”排第一）
  await expect(app.getByTestId("music-daily-card")).toBeVisible();
  await expect(app.getByTestId("music-fm-card")).toBeVisible();
  const playlists = app.getByTestId("music-playlist-card");
  await expect(playlists).toHaveCount(5);
  await expect(playlists.first()).toHaveAttribute("data-liked", "true");
  await expect(playlists.first()).toContainText("我喜欢的音乐");

  // 放每日推荐：播放条和左侧栏的小播放条；页面里点的“放”记成玩家开的
  await app.getByTestId("music-daily-play").click();
  const bar = app.getByTestId("music-player-bar");
  await expect(bar).toHaveAttribute("data-status", "playing");
  const title = bar.getByTestId("music-player-title");
  await expect(title).toHaveText("晴天（翻唱）");
  expect(await started(page)).toEqual([{ tool: "music.play", playerStarted: true }]);
  await expect(slot).toBeVisible();
  const mini = await appFrame(page, "mini");
  await expect(mini.getByTestId("sidebar-mini-title")).toHaveText("晴天（翻唱）");
  await screenshot(page, { path: shot(testInfo, "music-page") });

  await bar.getByTestId("music-player-toggle").click();
  await expect(bar).toHaveAttribute("data-status", "paused");
  await bar.getByTestId("music-player-toggle").click();
  await expect(bar).toHaveAttribute("data-status", "playing");
  await bar.getByTestId("music-player-next").click();
  await expect(title).toHaveText("起风了");
  // 下一首是要 VIP 的《孤勇者》：跳过，放能完整放的（D6）
  await bar.getByTestId("music-player-next").click();
  await expect(title).toHaveText("夜空中最亮的星");
  await expect(bar).toHaveAttribute("data-status", "playing");
  await bar.getByTestId("music-player-prev").click();
  await expect(title).toHaveText("起风了");
  await expect(bar).toHaveAttribute("data-status", "playing");

  const like = bar.getByTestId("music-player-like");
  const before = await like.getAttribute("aria-pressed");
  await like.click();
  await expect(like).toHaveAttribute("aria-pressed", before === "true" ? "false" : "true");

  await bar.getByTestId("music-player-queue").click();
  const queue = app.getByTestId("music-queue");
  await expect(queue.getByTestId("music-queue-item")).toHaveCount(10);
  await expect(queue.locator('[data-testid="music-queue-item"][data-current="true"]')).toContainText("起风了");
  await page.keyboard.press("Escape");
  await expect(queue).toBeHidden();

  // 左侧栏的小播放条：暂停、去音乐页（插件的页面）
  await page.getByTestId("settings-nav-automation").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveCount(0);
  await expect.poll(() => frameCount(page, "home")).toBe(0);
  await mini.getByTestId("sidebar-mini-toggle").click();
  await expect(mini.getByTestId("sidebar-mini-player")).toHaveAttribute("data-status", "paused");
  await screenshot(page, { path: shot(testInfo, "sidebar") });
  await mini.getByTestId("sidebar-mini-open").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  await expect(page.getByTestId("settings-nav-plugins")).toHaveAttribute("aria-current", "page");
  const again = await appFrame(page, "home");
  await expect(again.getByTestId("music-player-bar")).toHaveAttribute("data-status", "paused");
  await again.getByTestId("music-player-toggle").click();
  await expect(again.getByTestId("music-player-bar")).toHaveAttribute("data-status", "playing");
});

test("a play the page asks for without the player's click is not marked as started by the player", async ({ page }) => {
  const app = await openMusic(page, "&mockMusic=loggedIn");
  await page.waitForTimeout(3_200);
  // 页面自己发的（没有玩家刚点过）：照样放，但不算玩家开的（宿主只认玩家真点的，沙盒代理页转来的 isTrusted 点击）
  await app.evaluate(() => window.parent.postMessage({ jsonrpc: "2.0", id: 9301, method: "tools/call", params: { name: "music.play", arguments: { from: "daily" } } }, "*"));
  await expect.poll(() => started(page)).toEqual([{ tool: "music.play", playerStarted: false }]);
  // 玩家点的：算
  await app.getByTestId("music-fm-play").click();
  await expect.poll(() => started(page)).toEqual([{ tool: "music.play", playerStarted: false }, { tool: "music.play", playerStarted: true }]);
});

test("search: VIP originals are greyed and labelled; a full version plays", async ({ page }, testInfo) => {
  const app = await openMusic(page, "&mockMusic=loggedIn");
  // 网易云音乐的 App：占满内容区，宿主只有顶上一条“← 插件 / 网易云音乐”（显示名改了，id 还是 music）
  await expect(page.getByTestId("plugin-app-bar")).toContainText("网易云音乐");
  await screenshot(page, { path: appShot(testInfo, "music-app") });
  await app.getByTestId("music-search-input").fill("孤勇者");
  await app.getByTestId("music-search-input").press("Enter");
  await expect(app.getByTestId("music-search-title")).toContainText("孤勇者");
  const results = app.getByTestId("music-search-results");
  const vip = results.locator('[data-testid="music-track"][data-playable="vip"]').first();
  await expect(vip).toContainText("陈奕迅");
  await expect(vip.getByTestId("music-track-badge")).toHaveText("VIP");
  await expect(vip.getByTestId("music-track-play")).toHaveCount(0);
  const piano = results.getByTestId("music-track").filter({ hasText: "钢琴版" });
  await expect(piano).toHaveAttribute("data-playable", "full");
  await piano.hover();
  await piano.getByTestId("music-track-play").click();
  await expect(app.getByTestId("music-player-title")).toHaveText("孤勇者（钢琴版）");
  await expect(piano).toHaveAttribute("data-current", "true");
  if (SHOTS) await screenshot(page, { path: shot(testInfo, "music-search") });
  await app.getByTestId("music-back").click();
  await expect(app.getByTestId("music-daily-card")).toBeVisible();
});

test("playlist: open it, play all, then go back", async ({ page }, testInfo) => {
  const app = await openMusic(page, "&mockMusic=loggedIn");
  await app.getByTestId("music-playlist-card").filter({ hasText: "开黑歌单" }).getByRole("button").first().click();
  await expect(app.getByTestId("music-list-title")).toHaveText("开黑歌单");
  const tracks = app.getByTestId("music-list-tracks").getByTestId("music-track");
  await expect(tracks).toHaveCount(8);
  await expect(tracks.filter({ hasText: "Enemy" })).toHaveAttribute("data-playable", "vip");
  await app.getByTestId("music-list-play").click();
  await expect(app.getByTestId("music-player-title")).toHaveText("Legends Never Die");
  await expect(app.getByTestId("music-player-title").locator("..")).toContainText("开黑歌单");
  if (SHOTS) await screenshot(page, { path: shot(testInfo, "music-playlist") });
  await app.getByTestId("music-back").click();
  await expect(app.getByTestId("music-playlists")).toBeVisible();
});

test("quality and logout from the header; when she wants to play and you're logged out, the music page's login card says so too", async ({ page }, testInfo) => {
  const app = await openMusic(page, "&mockMusic=loggedIn&mockMusicLogin=manual");
  await app.getByTestId("music-quality").click();
  await app.getByTestId("music-quality-lossless").click();
  await expect(app.getByTestId("music-quality")).toContainText("无损");
  await app.getByTestId("music-account").click();
  await app.getByTestId("music-logout").click();
  const card = app.getByTestId("music-login-card");
  await expect(card).toHaveAttribute("data-stage", "idle");

  // 她的 music.player 发现没登录 → needed（她不自己弹窗）。聊天里来一张带“登录网易云音乐”的卡片（以前输入框上面的登录横条，
  // ADR 066 换成自带自动化“要登录提醒”放的卡片）：见下面那条 “the chat gets a 要登录 card”（浏览器预览里推送要模拟后端，在那里测）。
  // 以前横条上测的那些阶段（取消、窗口关了、出错、先不登录）在音乐页的登录卡片上一样有，这里测
  await openChat(page);
  await preview(page, "needed");
  await openPlugin(page, "music");
  const page2 = await appFrame(page, "home");
  const login = page2.getByTestId("music-login-card");
  await expect(login).toHaveAttribute("data-stage", "needed");
  await expect(login.getByTestId("music-login-stage")).toHaveText("她要放歌：先登录一下网易云（只要一次）");
  if (SHOTS) await screenshot(page, { path: shot(testInfo, "music-chat-needed") });
  await login.getByTestId("music-login-start").click();
  await expect(login).toHaveAttribute("data-stage", "waiting");
  await expect(login.getByTestId("music-login-stage")).toHaveText("在弹出的网易云音乐窗口里扫码登录（用网易云音乐 App 扫）");
  await expect(login.getByTestId("music-login-reopen")).toBeVisible();
  // 取消：横条以前是收起来，页面上的登录卡片一直在（没登录时它就是登录入口），回到没开始的样子，说一句已取消
  await login.getByTestId("music-login-cancel").click();
  await expect(login).toHaveAttribute("data-stage", "idle");
  await expect(login.getByTestId("music-login-stage")).toHaveText("已取消登录");

  // 5 分钟没登录（窗口关了）/ 出错：再点一下重新打开
  await preview(page, "needed");
  await expect(login).toHaveAttribute("data-stage", "needed");
  await login.getByTestId("music-login-start").click();
  await expect(login).toHaveAttribute("data-stage", "waiting");
  await preview(page, "expired");
  await expect(login.getByTestId("music-login-stage")).toHaveText("太久没登录，登录窗口关掉了；再点一下重新打开");
  await expect(login.getByTestId("music-login-start")).toBeVisible();
  await preview(page, "failed");
  await expect(login.getByTestId("music-login-stage")).toContainText("网易云没有回应");
  await login.getByTestId("music-login-start").click();
  await expect(login).toHaveAttribute("data-stage", "waiting");
  // 你自己关了登录窗口：回到没开始的样子（横条以前是收起来）
  await preview(page, "closed");
  await expect(login).toHaveAttribute("data-stage", "idle");
  await expect(login.getByTestId("music-login-stage")).toHaveCount(0);
  // 先不登录：一样回到没开始的样子
  await preview(page, "needed");
  await expect(login).toHaveAttribute("data-stage", "needed");
  await login.getByTestId("music-login-dismiss").click();
  await expect(login).toHaveAttribute("data-stage", "idle");
});

test("QR login inside the page (the plugin's own code, only in the dev preview): scan, confirm, a new code when it expires", async ({ page }, testInfo) => {
  // 插件自己出码（第三方扫码）真机上会被风控、没验证过：不给玩家看，只在开发预览里出（预览的假后端带 login.qrOffered）
  const plain = await openMusic(page, "&mockMusicLogin=manual");
  await expect(plain.getByTestId("music-login-start")).toBeVisible();
  await expect(plain.getByTestId("music-login-qr")).toHaveCount(0);
  const app = await openMusic(page, "&mockMusicLogin=manual&mockMusicQr=1");
  const card = app.getByTestId("music-login-card");
  await card.getByTestId("music-login-qr").click();
  await expect(card).toHaveAttribute("data-stage", "waiting");
  await expect(card).toHaveAttribute("data-method", "qr");
  await expect(card.getByTestId("music-login-qr-code").locator("img")).toBeVisible();
  await expect(card.getByTestId("music-login-stage")).toHaveText("用网易云音乐 App 扫这个二维码");
  await expect(card.getByTestId("music-login-cancel")).toBeVisible();
  await screenshot(page, { path: shot(testInfo, "music-login-qr") });
  await preview(page, "scanned");
  await expect(card.getByTestId("music-login-stage")).toHaveText("扫好了，在手机上点确认");
  // 二维码过期了：再点一次登录（还是在这里出码）
  await preview(page, "expired");
  await expect(card).toHaveAttribute("data-stage", "expired");
  await expect(card.getByTestId("music-login-stage")).toHaveText("二维码过期了，再点一次登录");
  await card.getByTestId("music-login-qr").click();
  await expect(card).toHaveAttribute("data-method", "qr");
  await card.getByTestId("music-login-qr-refresh").click();
  await expect(card).toHaveAttribute("data-stage", "waiting");
  // 登好了：账号、提示，首页换成发现
  await preview(page, "confirmed");
  await expect(app.getByTestId("music-account")).toContainText("开黑的猫");
  await expect(app.getByTestId("music-toast")).toHaveText("已登录网易云音乐：开黑的猫");
  await expect(app.getByTestId("music-daily-card")).toBeVisible();
  expect((await calls(page)).filter((c) => c.tool === "music.login_start")).toHaveLength(3);
});

test("the plugin page's 登录 runs the plugin's own login and opens the music page; logged in, there's no 登录 row", async ({ page }) => {
  await openMusic(page, "&mockMusicLogin=manual");
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  // 没登录（状态表里 loggedIn = false）：写明还没登录，按钮是“登录”（以前一直写“重新登录”）
  const row = page.getByTestId("plugin-settings-login");
  await expect(row).toBeVisible();
  await expect(row).toHaveAttribute("data-signed-in", "false");
  await expect(row.getByTestId("plugin-settings-login-note")).toHaveText("还没登录：登录在插件自己的页面里完成（例如用手机扫码）。");
  await expect(row.getByTestId("plugin-settings-login-button")).toHaveText("登录");
  await row.getByTestId("plugin-settings-login-button").click();
  // 回到 App（清单 `[settings.login] page` 就是音乐页），登录卡片在等扫码
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "app");
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const app = await appFrame(page, "home");
  await expect(app.getByTestId("music-login-card")).toHaveAttribute("data-stage", "waiting");
  expect((await calls(page)).filter((c) => c.tool === "music.login_start")).toEqual([{ plugin: "music", tool: "music.login_start" }]);
  // 登好了：设置里不再有“登录”那一条（换账号在音乐页先退出）
  await preview(page, "confirmed");
  await expect(app.getByTestId("music-account")).toContainText("开黑的猫");
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-settings-form")).toBeVisible();
  await expect(page.getByTestId("plugin-settings-login")).toHaveCount(0);
});

// 审查（4b 第 2 条）：放着歌时改任何设置（例如音乐页拖音量 → 设置变了），小播放条不能收起来；（第 3 条）左侧栏收成图标栏时
// 照旧有“正在放”的按钮（以前外壳里画的：声波图标、悬停看歌名、点了去音乐页），现在是同一个小页面按宿主给的宽度画成一个按钮
test("the mini player stays while settings change; in the icon rail it's one button: hover for the song, click for the music page", async ({ page }) => {
  const app = await openMusic(page, "&mockMusic=loggedIn");
  await app.getByTestId("music-daily-play").click();
  const slot = page.getByTestId("sidebar-plugin-app");
  const mini = await appFrame(page, "mini");
  await expect(mini.getByTestId("sidebar-mini-player")).toHaveAttribute("data-status", "playing");
  await expect(slot).toBeVisible();
  const title = (await mini.getByTestId("sidebar-mini-title").textContent()) ?? "";
  expect(title).not.toBe("");

  // 改一次设置（和音乐页上调音量存进设置一样：设置变了，左侧栏重新挑一次放谁）
  await page.evaluate(`(async () => {
    const ui = await import("/src/lib/stores/ui.ts");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    ui.settingsStore.set(await browser.updateSettings({ plugins: { music: { settings: { volume: 40 } } } }));
  })()`);
  await expect(slot).toBeVisible();
  await page.waitForTimeout(1_000);
  await expect(slot).toBeVisible();
  await expect(mini.getByTestId("sidebar-mini-player")).toHaveAttribute("data-status", "playing");

  // 离开音乐页，左侧栏收成图标栏：还是同一个小页面（不重新加载），画成一个按钮
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugin-page")).toHaveCount(0);
  await page.getByTestId("sidebar-toggle").click();
  await expect(page.getByTestId("app-sidebar")).toHaveAttribute("data-rail", "true");
  await expect(slot).toBeVisible();
  await expect(slot).toHaveAttribute("data-rail", "true");
  const rail = mini.getByTestId("sidebar-mini-player");
  await expect(rail).toHaveAttribute("data-compact", "true");
  await expect(rail).toHaveAttribute("data-status", "playing");
  const open = mini.getByTestId("sidebar-mini-open");
  await expect(open).toHaveAttribute("title", `正在放：${title}`);
  await expect(mini.getByTestId("sidebar-mini-toggle")).toHaveCount(0);
  await open.click();
  await expect(page.locator('[data-testid="plugin-page"][data-plugin-id="music"]')).toBeVisible();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  // 展开回来：又是一整条
  await page.getByTestId("sidebar-toggle").click();
  await expect(page.getByTestId("app-sidebar")).toHaveAttribute("data-rail", "false");
  await expect(mini.getByTestId("sidebar-mini-toggle")).toBeVisible();
  await expect(mini.getByTestId("sidebar-mini-player")).not.toHaveAttribute("data-compact", "true");
});

test("turning the music plugin off stops playback and hides the mini player", async ({ page }, testInfo) => {
  const app = await openMusic(page, "&mockMusic=loggedIn");
  await app.getByTestId("music-daily-play").click();
  const mini = await appFrame(page, "mini");
  await expect(mini.getByTestId("sidebar-mini-player")).toHaveAttribute("data-status", "playing");
  await expect(page.getByTestId("sidebar-plugin-app")).toBeVisible();

  // 左侧栏「插件」：网易云音乐的卡片（默认开；以前叫“音乐”），用卡片上的开关关掉
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-music");
  await expect(card).toContainText("网易云音乐");
  await screenshot(card, { path: round7Shot(testInfo, "plugins-card-netease-music") });
  await screenshot(page, { path: round7Shot(testInfo, "plugins-page") });
  await expect(card.getByTestId("plugins-card-music-enabled")).toHaveAttribute("aria-checked", "true");
  await card.getByTestId("plugins-card-music-enabled").click();
  await expect(card.getByTestId("plugins-card-music-enabled")).toHaveAttribute("aria-checked", "false");
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveCount(0);

  // 她要放歌也不出登录卡片（插件关着时她没有 music.player；4b 起聊天页本来也没有登录横条了）
  await openChat(page);
  await preview(page, "needed");
  await expect(page.getByTestId("assistant-chat").getByTestId("music-login-card")).toHaveCount(0);

  // 音乐的 App 还能从「插件」的卡片点开：关着时只有一句说明（指到卡片上的开关，和别的走插件桥的插件一样），打开就回来了
  await openPlugin(page, "music");
  await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveCount(0);
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-music-enabled").click();
  await expect(page.getByTestId("plugins-card-music-enabled")).toHaveAttribute("aria-checked", "true");
  await openPlugin(page, "music");
  const back = await appFrame(page, "home");
  await expect(back.getByTestId("music-page")).toBeVisible();
  // 关掉的时候停下了：小播放条没东西可显示，这一块收着
  await expect(back.getByTestId("music-player-bar")).toHaveAttribute("data-status", "idle");
  await expect(back.getByTestId("music-player-bar")).toBeHidden();
  await expect(page.getByTestId("sidebar-plugin-app")).toBeHidden();
});

test("an old sidebar order or hidden list that says `music` doesn't bring music back into the sidebar", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  // `general` 是原来左侧栏的「语音输入」（也搬进了插件）：一样认不出就跳过
  await page.evaluate(() => localStorage.setItem("kotone.mock.sidebar", JSON.stringify({ order: ["music", "plugin:lol", "general"], hidden: ["music", "general"] })));
  await page.reload();
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  expect(await navOrder(page)).toEqual(["assistant", "game", "automation", "plugins"]);
  await expect(page.getByTestId("sidebar-hidden-count")).toHaveCount(0);
  // 音乐的 App 照样从「插件」的卡片点开
  await openPlugin(page, "music");
  const app = await appFrame(page, "home");
  await expect(app.getByTestId("music-page")).toBeVisible();
  await page.evaluate(() => localStorage.removeItem("kotone.mock.sidebar"));
});

test("her ui.open with the old music page address (and old 去看看 locations) lands on the new music page", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.evaluate("import('/src/lib/stores/navigation.ts').then((n) => n.openLocation('插件 → 网易云音乐'))");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "music");
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  // 她打开以前外壳里的音乐页（旧地址）：玩家正在插件页，不切过去；点提示上的“打开”在右侧栏打开新页面
  expect(await page.evaluate(`window.kotoneUiOpen({ uri: ${JSON.stringify(OLD_HOME)} })`)).toBe("waiting");
  await page.locator("[data-sonner-toast]").filter({ hasText: "网易云音乐" }).getByRole("button", { name: "打开" }).click();
  const sidebar = page.getByTestId("sidebar-plugin-page");
  await expect(sidebar).toHaveAttribute("data-uri", HOME);
  await expect(sidebar.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "music");
  const app = await appFrame(page, "home");
  await expect(app.getByTestId("music-page")).toBeVisible();
});

// 封面图来自网易云的图床：index.html 的 <meta> CSP 和 tauri.conf.json 的 CSP 两份都要放行
// （浏览器两份都执行；2026-11-23 真机只改了 tauri.conf.json，封面全被挡了）。4b 起封面在插件页面里，页面的 CSP 由宿主照资源的
// `_meta.ui.csp` 拼（插件 crate 的测试 the_pages_declare_the_cover_image_domain 查声明）；主窗口这两份照旧放行。
test("both content security policies allow NetEase cover images", async ({}, testInfo) => {
  const app = join(testInfo.project.testDir, "..", "apps", "desktop");
  const meta = readFileSync(join(app, "index.html"), "utf8").match(/img-src[^;"]*/)?.[0] ?? "";
  const conf = JSON.parse(readFileSync(join(app, "src-tauri", "tauri.conf.json"), "utf8")).app.security.csp as string;
  for (const policy of [meta, conf.match(/img-src[^;]*/)?.[0] ?? ""]) {
    expect(policy).toContain("https://*.music.126.net");
  }
});

// ---------------------------------------------------------------- “登录过期”的卡片

const T = 1_800_000_000_000;
const KEY = `login:${T - 60_000}`;
// i18n-ignore-start：示例对话、卡片（自带的自动化“登录过期提醒”放的：summary 和 data 照 automations/login-expired.luau）
const SUMMARY = "网易云音乐登录过期了：点卡片上的“登录网易云音乐”，用 App 扫码";
const expiredNotice = (uri: string) => ({
  role: "notice", text: "网易云音乐：登录过期", atMs: T - 500,
  push: { plugin: "music", pluginName: "网易云音乐", trigger: "login-expired", title: "登录过期", key: KEY, summary: SUMMARY,
    card: { title: "登录过期", ui: { uri }, structuredContent: { stage: "expired" } } },
});
const conversationWith = (uri: string) => ({
  version: 1, id: "c1", title: "放歌", createdAtMs: T - 600_000, updatedAtMs: T,
  messages: [{ role: "user", text: "放首歌", source: "voice", atMs: T - 600_000 }, { role: "assistant", text: "要先登录网易云。", atMs: T - 599_000 },
    expiredNotice(uri)],
});
// 自带的自动化“要登录提醒”放的（summary 和 data 照 automations/login-needed.luau；标题是自动化的名字）
const NEEDED_KEY = `needed:${T - 30_000}`;
const NEEDED_SUMMARY = "她要放歌，网易云还没登录：点卡片上的“登录网易云音乐”，用 App 扫码";
const neededNotice = {
  role: "notice", text: "网易云音乐：要登录提醒", atMs: T - 200,
  push: { plugin: "music", pluginName: "网易云音乐", trigger: "login-needed", title: "要登录提醒", key: NEEDED_KEY, summary: NEEDED_SUMMARY,
    card: { title: "要登录提醒", ui: { uri: LOGIN_CARD }, structuredContent: { stage: "needed" } } },
};
// i18n-ignore-end

/** 聊天页或悬浮窗（`window`）：对话里有一张“登录过期”卡片（`uri`，默认是现在的地址）。字符串形式求值（这个目录的测试按 CommonJS
 * 编译，函数里的 import() 会被改写）。和游戏语音的 e2e 同一个做法。 */
async function openWithCard(page: Page, window: "settings" | "floating", uri = LOGIN_CARD, cardMode?: "full" | "summary") {
  const conversation = conversationWith(uri);
  const path = window === "floating" ? "/__music-floating-test" : "/__music-chat-test";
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
    await browser.updateSettings({ assistant: { connectionId: "test-ai" }${cardMode ? `, output: { bubble: { cardMode: ${JSON.stringify(cardMode)} } }` : ""} });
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
        case "agent_tools": return { tools: [] };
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
    // 后端放了一张“要登录”卡片（她要放歌、没登录：插件发 music.login_needed，自带的“要登录提醒”放的）
    window.pushNeeded = () => emit("kotone://push", { kind: "posted", conversationId: "c1", plugin: "music", trigger: "login-needed",
      key: ${JSON.stringify(NEEDED_KEY)}, held: false, alert: true, message: ${JSON.stringify(neededNotice)} });
    window.showExpired = () => emit("kotone://floating", { shown: true, her: false, lines: [], since: T, ring: null, corner: "bottom-right", maxHeight: 420,
      revision: 2, mini: { conversationId: "c1", focus: "music:" + ${JSON.stringify(KEY)}, key: ${JSON.stringify(KEY)} } });
  })()`);
}

test("in the chat the 登录过期 card is the plugin's own app in full; its button logs in through the plugin's own login tool", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await openWithCard(page, "settings");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"][data-uri="${LOGIN_CARD}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-display", "inline");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "music");
  const inline = await appFrame(page, "login");
  const push = inline.getByTestId("music-login-push");
  await expect(push).toHaveAttribute("data-state", "expired");
  await expect(push.getByTestId("music-login-push-expired")).toHaveText("网易云音乐的登录过期了：重新登录以后才能放整首歌、每日推荐和你的歌单。");
  await expect(push.getByTestId("music-login-push-start")).toHaveText("登录网易云音乐");
  await screenshot(page, { path: shot(testInfo, "music-login-expired-card-app") });
  // 点了：插件自己的登录工具（不调地基的入口），在等扫码，按钮换成“重新打开窗口”
  await push.getByTestId("music-login-push-start").click();
  await expect(push).toHaveAttribute("data-state", "waiting");
  await expect(push.getByTestId("music-login-push-waiting")).toHaveText("在弹出的网易云音乐窗口里扫码登录（用网易云音乐 App 扫）");
  await expect(push.getByTestId("music-login-push-start")).toHaveText("重新打开窗口");
  expect((await calls(page)).filter((c) => c.tool !== "music.state")).toEqual([{ plugin: "music", tool: "music.login_start" }]);
  // 登好了（卡片在等扫码时自己看状态）：原地变成“已登录”
  await preview(page, "confirmed");
  await expect(push).toHaveAttribute("data-state", "done");
  await expect(push.getByTestId("music-login-push-done")).toHaveText("已登录网易云音乐：开黑的猫");
  await expect(push.getByTestId("music-login-push-start")).toHaveCount(0);
});

// ADR 066“chatBanner（网易云“要登录”）→ 一张卡片，带“登录”按钮”：以前聊天页输入框上面的登录横条（她要放歌、你没登录）现在是
// 聊天里的一张卡片（插件自己的登录卡片页面，数据 {stage: "needed"}），按钮照旧调插件自己的登录工具，登好了原地变“已登录”
test("when she wants to play and you're logged out, the chat gets a 要登录 card with the login button; logging in turns it into logged in", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await openWithCard(page, "settings");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  await expect(page.locator(`[data-testid="push-item"][data-key="${NEEDED_KEY}"]`)).toHaveCount(0);
  await page.evaluate("window.pushNeeded()");
  const item = page.locator(`[data-testid="push-item"][data-key="${NEEDED_KEY}"]`);
  await expect(item).toHaveCount(1);
  await item.scrollIntoViewIfNeeded();
  await expect(item.getByTestId("push-title")).toHaveText("要登录提醒");
  const card = item.getByTestId("plugin-card");
  await expect(card).toHaveAttribute("data-uri", LOGIN_CARD);
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-display", "inline");
  const push = item.frameLocator('[data-testid="mcp-app-iframe"]').frameLocator("iframe").getByTestId("music-login-push");
  await expect(push).toHaveAttribute("data-state", "needed");
  await expect(push.getByTestId("music-login-push-needed")).toHaveText("她要放歌：先登录一下网易云（只要一次）");
  await expect(push.getByTestId("music-login-push-expired")).toHaveCount(0);
  const start = push.getByTestId("music-login-push-start");
  await expect(start).toHaveText("登录网易云音乐");
  if (SHOTS) await screenshot(page, { path: shot(testInfo, "music-chat-needed") });
  await start.click();
  await expect(push).toHaveAttribute("data-state", "waiting");
  await expect(push.getByTestId("music-login-push-waiting")).toHaveText("在弹出的网易云音乐窗口里扫码登录（用网易云音乐 App 扫）");
  await expect(start).toHaveText("重新打开窗口");
  expect((await calls(page)).filter((c) => c.tool !== "music.state")).toEqual([{ plugin: "music", tool: "music.login_start" }]);
  await preview(page, "confirmed");
  await expect(push).toHaveAttribute("data-state", "done");
  await expect(push.getByTestId("music-login-push-done")).toHaveText("已登录网易云音乐：开黑的猫");
});

test("in the floating window (and so in game) the 登录过期 card is only its summary: no iframe", async ({ page }) => {
  await page.setViewportSize({ width: 460, height: 640 });
  await openWithCard(page, "floating", LOGIN_CARD, "summary");
  await expect(page.getByTestId("floating")).toBeAttached();
  await page.evaluate("window.showExpired()");
  const turn = page.locator(`[data-testid="floating-turn"][data-push="music:${KEY}"]`);
  await expect(turn).toBeVisible();
  const card = turn.locator(`[data-testid="plugin-card"][data-uri="${LOGIN_CARD}"]`);
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(SUMMARY);
  await expect(card.getByTestId("plugin-card-open")).toContainText("登录过期");
  await expect(card.getByTestId("mcp-app-frame")).toHaveCount(0);
  await expect(page.locator("iframe")).toHaveCount(0);
  expect(page.frames().some((f) => /\/app\/music\//.test(f.url()))).toBe(false);
});

test("an old 登录过期 card (old address from before 4a) shows as the plugin's own card", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await openWithCard(page, "settings", OLD_LOGIN);
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const card = page.locator(`[data-testid="push-item"][data-key="${KEY}"] [data-testid="plugin-card"][data-uri="${LOGIN_CARD}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "music");
  const inline = await appFrame(page, "login");
  await expect(inline.getByTestId("music-login-push")).toHaveAttribute("data-state", "expired");
});

test("the mini page's address is only the sidebar's: it is not one of the plugin's pages", async ({ page }) => {
  await openMusic(page, "&mockMusic=playing");
  await expect(page.getByRole("tab")).toHaveCount(0);
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveAttribute("data-uri", MINI);
  await expect(page.getByTestId("sidebar-plugin-app")).toHaveAttribute("data-builtin", "true");
  // 内置插件不标来源（和以前的小播放条一样）
  await expect(page.getByTestId("sidebar-plugin-app-source")).toHaveCount(0);
});

test("bottom docked player bar, single scrollbar, play modes, seek, queue actions, and synced lyrics view", async ({ page }, testInfo) => {
  const app = await openMusic(page, "&mockMusic=playing");
  const bar = app.getByTestId("music-player-bar");
  await expect(bar).toHaveAttribute("data-status", "playing");

  // 1. 消除双滚动条：宿主外层 main 不出现滚动条，mcp-app-frame 占满视口，播放条固定在页面底部
  await expect(page.getByTestId("bridge-plugin-app").getByTestId("mcp-app-frame")).toHaveAttribute("data-fill", "true");
  const outerScroll = await page.locator("main").evaluate((el) => ({
    overflowY: getComputedStyle(el).overflowY,
    scrollable: el.scrollHeight > el.clientHeight + 1,
  }));
  expect(outerScroll.overflowY).toBe("hidden");
  expect(outerScroll.scrollable).toBe(false);

  const layout = await app.evaluate(() => {
    const doc = document.documentElement;
    const content = document.getElementById("content")!;
    const barEl = document.getElementById("bar")!;
    const contentRect = content.getBoundingClientRect();
    const barRect = barEl.getBoundingClientRect();
    return {
      docOverflows: doc.scrollHeight > window.innerHeight + 1,
      contentOverflowY: getComputedStyle(content).overflowY,
      barBelowContent: barRect.top >= contentRect.bottom - 2,
      barAtBottom: Math.abs(barRect.bottom - window.innerHeight) <= 4,
    };
  });
  expect(layout.docOverflows).toBe(false);
  expect(layout.contentOverflowY).toBe("auto");
  expect(layout.barBelowContent).toBe(true);
  expect(layout.barAtBottom).toBe(true);

  // 2. 切换 4 种播放模式
  const modeBtn = bar.getByTestId("music-player-mode");
  await expect(modeBtn).toHaveAttribute("data-mode", "loop");
  await modeBtn.click();
  await expect(modeBtn).toHaveAttribute("data-mode", "single");
  await modeBtn.click();
  await expect(modeBtn).toHaveAttribute("data-mode", "shuffle");
  await modeBtn.click();
  await expect(modeBtn).toHaveAttribute("data-mode", "order");
  await modeBtn.click();
  await expect(modeBtn).toHaveAttribute("data-mode", "loop");

  // 3. 拖动进度条跳转进度（调用 music.seek）
  const progress = bar.getByTestId("music-player-progress");
  await progress.evaluate((el: HTMLInputElement) => {
    el.value = "32000";
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await expect(bar.getByTestId("music-player-time")).toContainText("0:32");

  // 4. 打开「正在播放 / 歌词详情页」：高亮当前句、点击歌词行跳进度、Esc 收起
  await bar.getByTestId("music-open-lyrics").click();
  const nowPlaying = app.getByTestId("music-now-playing");
  await expect(nowPlaying).toHaveAttribute("aria-hidden", "false");
  await expect(nowPlaying.getByTestId("music-now-playing-title")).toHaveText("晴天（翻唱）");
  const lyricLines = nowPlaying.getByTestId("music-lyric-line");
  await expect(lyricLines).toHaveCount(5);
  // 0:32 应高亮第 3 句（timeMs = 30000）
  await expect(lyricLines.nth(2)).toHaveAttribute("data-active", "true");
  await expect.poll(() => nowPlaying.evaluate((el) => Number(getComputedStyle(el).opacity))).toBeGreaterThan(0.98);
  await screenshot(page, { path: shot(testInfo, "music-now-playing-lyrics") });

  // 点击第 5 句歌词（timeMs = 95000 = 1:35）：自动调用 music.seek 跳转并切换高亮
  await lyricLines.nth(4).click();
  await expect(lyricLines.nth(4)).toHaveAttribute("data-active", "true");
  await expect(bar.getByTestId("music-player-time")).toContainText("1:35");

  await page.keyboard.press("Escape");
  await expect(nowPlaying).toHaveAttribute("aria-hidden", "true");

  // 5. 队列抽屉：移除单曲 + 清空队列
  await bar.getByTestId("music-player-queue").click();
  const queue = app.getByTestId("music-queue");
  await expect(queue.getByTestId("music-queue-item")).toHaveCount(10);
  await queue.getByTestId("music-queue-item").last().getByTestId("music-queue-remove").click({ force: true });
  await expect(queue.getByTestId("music-queue-item")).toHaveCount(9);
  await queue.getByTestId("music-queue-clear").click();
  await expect(bar).toBeHidden();
});
