// CS2 插件（ADR 036 D9、ADR 047 第 3 期）：左侧栏「插件」里有它的卡片（默认开），点开是它的页面——这一局（比分、回合、你的数据、
// 炸弹倒数）和游戏的配置文件（写在哪、有没有写上、开关）。没有“风险和许可”（官方接口）。
// 浏览器预览的后端是 plugins/cs2/e2e/mock.ts（假的 cfg 路径，`window.__kotoneCs2Match` 切在打 / 没开 / 在主菜单）。
// 第 4 步 7a（ADR 068）CS2 走插件桥：以前的五条推送成了自带的四条自动化“下包倒数”（“还剩 10 秒”成了它的参数“还剩几秒时提醒”）
// “赛点”“半场”“比赛结束”，列在「设置」的“这个插件带的自动化”里、默认开；“写入游戏的配置文件”成了清单声明的设置（宿主照清单画的
// 表单，和首页上的开关是同一个）；多了数据开关“收 CS2 的数据”（宿主画的“数据开关”一节）。
// 第 4 步 7b：首页是插件自己的 MCP App（plugins/cs2/app/home.html，「插件」里点开看到；页面由 apps/desktop/vite.config.ts 的
// mcpAppsDevServer 在 127.0.0.1 的另一个端口上给）；插件开关在「插件」的卡片上（和别的走插件桥的插件一样，设置里没有自己的那一块）；
// 数据开关用不了的原因写在插件页上面；“下包倒数”“这一局”两种卡片（app/cards/）聊天里完整、悬浮窗里只有摘要、插件关着时旧卡片退回
// 摘要；她调 cs2.state 在打的时候结果是“这一局”卡片；以前的地址（ui://kotone/cs2/*）落到新页面、新卡片。
// 7a 的三条用例照旧在：插件页那条、在打那条换到新页面上查同样的东西（下面每处改动写了依据），7a 过渡那条（外壳的 Svelte 卡片显示
// 自动化放的卡片）拆成下面“卡片”那几条，查的东西一样、换成插件的卡片。
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Frame, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { bundledInstance } from "../../../apps/desktop/e2e/bundledInstance.cjs";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const HOME = "ui://cs2/home";
const BOMB_CARD = "ui://cs2/cards/bomb";
const MATCH_CARD = "ui://cs2/cards/match";
const OLD_HOME = "ui://kotone/cs2/home";
const OLD_BOMB = "ui://kotone/cs2/bomb";
const OLD_MATCH = "ui://kotone/cs2/match";

/** 截图放在仓库的 target/plugin-shots/cs2/；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "cs2", `${name}.png`);

/** 自带的四条自动化（automations/*.luau）在预览里的实例（后端 `automation_get` 给的样子，从脚本的说明生成）。 */
const BUNDLED = ["bomb-countdown", "match-point", "halftime", "match-end"];
const bundled = (testInfo: TestInfo) =>
  BUNDLED.map((id) => bundledInstance(join(testInfo.project.testDir, "cs2", "automations", `${id}.luau`), { id: "cs2", name: "CS2", version: "0.2.0" }));

/** 一页的那一层 iframe（沙盒代理页里面，地址是 /<密钥>/app/cs2/<页面>）。 */
async function appFrame(page: Page, name: "home" | "bomb" | "match"): Promise<Frame> {
  const pattern = new RegExp(`/app/cs2/${name}$`);
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  return page.frames().filter((f) => pattern.test(f.url())).at(-1)!;
}

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls?: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

/** 新宿主报的 CS2（插件页上面那一行“用不了”照它）：`reason` 给了就是“收 CS2 的数据”用不了。 */
const hostStatus = (reason?: string) => [{
  id: "cs2", name: "CS2", status: "running", transport: "in_process", activation: "always", crashes: 0,
  sources: [{ source: "gsi", available: !reason, ...(reason ? { reason } : {}) }],
}];

/** 打开插件页（CS2 默认开），回首页那一层 iframe。`host`：新宿主报的状态（数据开关用不了的原因）。 */
async function openPage(page: Page, testInfo: TestInfo, options: { host?: unknown } = {}) {
  await page.addInitScript((seed) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = seed; }, bundled(testInfo));
  if (options.host) await page.addInitScript((seed) => { (globalThis as Record<string, unknown>).__kotonePluginHostSeed = seed; }, options.host);
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-cs2");
  await expect(card).toContainText("CS2");
  await expect(card.getByTestId("plugins-card-cs2-enabled")).toHaveAttribute("aria-checked", "true");
  await card.getByTestId("plugins-card-cs2-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "cs2");
  // 7a 查的是外壳页面的标题“CS2”；7b 首页是插件的 App：插件页放的是它，App 里的标题照旧是“CS2”
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const app = await appFrame(page, "home");
  await expect(app.getByRole("heading", { name: "CS2", exact: true })).toBeVisible();
  return app;
}

test("cs2 is a plugin: on by default, says where the game config file is, the switch removes it, four bundled automations and no risk dialog", async ({ page }, testInfo) => {
  const app = await openPage(page, testInfo);
  // 没在打：没收到数据、怎么开始
  await expect(app.getByTestId("cs2-connection")).toHaveText("没收到数据");
  await expect(app.getByTestId("cs2-idle")).toContainText("打开 CS2 进一局");
  // 配置文件：默认写上、写在哪、只发到本机的端口
  const cfg = app.getByTestId("cs2-cfg");
  await expect(cfg.getByTestId("cs2-cfg-state")).toHaveText("已写上");
  await expect(cfg.getByTestId("cs2-cfg-path")).toContainText("gamestate_integration_kotone.cfg");
  await expect(cfg).toContainText("23730");
  // 7a 审查：关掉会删掉 Kotone 写的、放回原来的同名文件（页面上照实说）
  await expect(cfg).toContainText("原来有同名文件的放回去");
  const toggle = cfg.getByTestId("cs2-write-cfg");
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  // 数据开关好好的：插件页上面没有“用不了”那一行
  await expect(page.getByTestId("bridge-plugin-source-unavailable")).toHaveCount(0);
  await screenshot(page, { path: shot(testInfo, "cs2-page-idle") });
  // 关掉：删掉（只删 Kotone 写的那个）
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect(cfg.getByTestId("cs2-cfg-state")).toHaveText("没写");
  await toggle.click();
  await expect(cfg.getByTestId("cs2-cfg-state")).toHaveText("已写上");
  // 页面只调这个插件给页面的工具（cs2.status 读、cs2.cfg 改）
  const used = await calls(page);
  expect(used).toContainEqual({ plugin: "cs2", tool: "cs2.status" });
  expect(used).toContainEqual({ plugin: "cs2", tool: "cs2.cfg" });
  expect(used.filter((c) => c.tool.startsWith("cs2.")).every((c) => c.plugin === "cs2")).toBe(true);
  // 没有风险说明（官方接口）
  await expect(page.getByTestId("plugin-risk-link")).toHaveCount(0);

  // 设置：以前宿主画的五条推送成了自带的四条自动化（第 4 步 7a，ADR 068“推送怎么拆”），默认开，推送那一栏没有了。
  // 7a 查的“插件自己的设置块 cs2-settings 在”：7b 删了那一块（插件开关交给「插件」的卡片，ADR 066），改查打开的是宿主的插件设置
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  await expect(page.getByTestId("cs2-settings")).toHaveCount(0);
  for (const id of ["bomb", "bomb-ten", "match-point", "halftime", "match-end"]) {
    await expect(page.getByTestId(`plugin-cs2-push-${id}-row`)).toHaveCount(0);
  }
  const names: Record<string, string> = { "bomb-countdown": "下包倒数", "match-point": "赛点", halftime: "半场", "match-end": "比赛结束" };
  for (const [id, name] of Object.entries(names)) {
    const row = page.locator(`[data-testid="plugin-automation"][data-automation-id="cs2.${id}"]`);
    await expect(row).toHaveAttribute("data-plugin", "cs2");
    await expect(row.getByTestId("plugin-automation-name")).toHaveText(name);
    await expect(row).toHaveAttribute("data-enabled", "true");
  }
  // “写入游戏的配置文件”：清单声明的设置（宿主照清单画的表单），和首页上的开关是同一个（上面关了又开，现在开着）
  const writeCfg = page.locator('[data-testid="plugin-setting-row"][data-field="write_cfg"]');
  await expect(writeCfg).toHaveAttribute("data-kind", "boolean");
  await expect(writeCfg).toContainText("写入游戏的配置文件");
  // 数据开关“收 CS2 的数据”（新的，默认开）：宿主画的那一节，只有一个（7a 的 PluginSwitches showSources 删了，照旧一个）
  await expect(page.getByTestId("plugin-sources").getByTestId("plugin-cs2-source-gsi")).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("plugin-cs2-source-gsi")).toHaveCount(1);
  // 插件本身的开关在「插件」的卡片上（7b，和原神 5b 一样）：设置里没有
  await expect(page.getByTestId("plugin-sources").getByTestId("plugin-cs2-enabled")).toHaveCount(0);
  await expect(page.getByTestId("plugin-risk-link")).toHaveCount(0);
  await screenshot(page, { path: shot(testInfo, "cs2-settings") });

  // 切到「设置」时首页看不见（iframe 藏着，`document.hidden` 还是 false）：不再读状态（7b 审查：照 IntersectionObserver）
  const reads = async () => (await calls(page)).filter((c) => c.tool === "cs2.status").length;
  const before = await reads();
  await page.waitForTimeout(3_500);
  expect(await reads(), "藏着的首页隔 3 秒也不读").toBe(before);

  // 关掉“收 CS2 的数据”：首页说它关着、指到设置（配置文件照旧能管）；切回首页时马上读一次（7b 审查前要等它隔 3 秒读到，等 10 秒）
  await page.getByTestId("plugin-cs2-source-gsi").click();
  await expect(page.getByTestId("plugin-cs2-source-gsi")).toHaveAttribute("aria-checked", "false");
  await page.getByTestId("plugin-app-name").click();
  const off = app.getByTestId("cs2-data-off");
  await expect(off).toContainText("“收 CS2 的数据”关着");
  await expect(app.getByTestId("cs2-cfg").getByTestId("cs2-cfg-state")).toHaveText("已写上");
  await off.getByTestId("cs2-open-settings").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  await page.getByTestId("plugin-cs2-source-gsi").click();
  await expect(page.getByTestId("plugin-cs2-source-gsi")).toHaveAttribute("aria-checked", "true");
  await page.getByTestId("plugin-app-name").click();
  await expect(app.getByTestId("cs2-idle")).toBeVisible();

  // 关掉插件（7a 在插件自己的设置块里关；7b 起开关在「插件」的卡片上）：插件页只说它关着、指到开关，不放页面；打开又有
  await page.getByTestId("plugin-page-back").click();
  const card = page.getByTestId("plugins-card-cs2");
  await card.getByTestId("plugins-card-cs2-enabled").click();
  await expect(card.getByTestId("plugins-card-cs2-enabled")).toHaveAttribute("aria-checked", "false");
  await card.getByTestId("plugins-card-cs2-open").click();
  await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
  await expect(page.locator('iframe:not([data-testid="sidebar-plugin-app"] iframe)')).toHaveCount(0);
  await page.getByTestId("plugin-page-back").click();
  await card.getByTestId("plugins-card-cs2-enabled").click();
  await card.getByTestId("plugins-card-cs2-open").click();
  const again = await appFrame(page, "home");
  await expect(again.getByTestId("cs2-cfg")).toBeVisible();
});

test("in a match the page shows the score from my side, my stats, the rounds and the bomb counting down", async ({ page }, testInfo) => {
  await page.addInitScript(() => { (globalThis as { __kotoneCs2Match?: string }).__kotoneCs2Match = "live"; });
  const app = await openPage(page, testInfo);
  await expect(app.getByTestId("cs2-connection")).toHaveText("收到数据");
  const match = app.getByTestId("cs2-this-match");
  await expect(match.getByTestId("cs2-match-map")).toHaveText("荒漠迷城 · 竞技");
  await expect(match.getByTestId("cs2-match-phase")).toHaveText("对局中 · 第 8 回合");
  // 我在 T：我们 4 : 3 对面
  await expect(match.getByTestId("cs2-match-score")).toHaveText(/我们\s*4\s*:\s*3\s*对面/);
  await expect(match.getByTestId("cs2-match-side")).toHaveText("你在 T");
  await expect(match.getByTestId("cs2-match-kda")).toHaveText("9 / 5 / 2");
  await expect(match.getByTestId("cs2-round")).toHaveCount(7);
  await expect(match.getByTestId("cs2-round").nth(1)).toHaveAttribute("data-won", "true");
  // 炸弹：下了，倒数在走
  const bomb = match.getByTestId("cs2-bomb-card");
  await expect(bomb).toHaveAttribute("data-state", "planted");
  await expect(bomb.getByTestId("cs2-bomb-state")).toHaveText("炸弹下了");
  await expect(bomb.getByTestId("cs2-bomb-left")).toBeVisible();
  const first = Number((await bomb.getByTestId("cs2-bomb-left").textContent())?.replace(/\D/g, ""));
  expect(first).toBeGreaterThan(20);
  expect(first).toBeLessThanOrEqual(28);
  await screenshot(page, { path: shot(testInfo, "cs2-page-live") });
  // 窄的时候（右侧栏、小窗）也排得下
  await page.setViewportSize({ width: 420, height: 820 });
  await expect(match.getByTestId("cs2-match-score")).toBeVisible();
  await screenshot(page, { path: shot(testInfo, "cs2-page-live-narrow") });
});

test("CS2 open in the main menu: receiving data, the page says so", async ({ page }, testInfo) => {
  await page.addInitScript(() => { (globalThis as { __kotoneCs2Match?: string }).__kotoneCs2Match = "menu"; });
  const app = await openPage(page, testInfo);
  await expect(app.getByTestId("cs2-connection")).toHaveText("收到数据");
  await expect(app.getByTestId("cs2-connection")).toHaveAttribute("data-connected", "true");
  await expect(app.getByTestId("cs2-menu")).toHaveText("CS2 开着，在主菜单。");
  await expect(app.getByTestId("cs2-idle")).toHaveCount(0);
  // 7b 审查：收着数据时每秒读一次；没变（只差时间戳）就不重画，选中的配置文件路径、焦点、点到一半的点击都在（以前每次整页重建）
  const reads = async () => (await calls(page)).filter((c) => c.tool === "cs2.status").length;
  const path = app.getByTestId("cs2-cfg-path");
  await path.evaluate((node) => { (node as unknown as { kept?: boolean }).kept = true; });
  const before = await reads();
  await expect.poll(reads, { timeout: 5_000 }).toBeGreaterThanOrEqual(before + 2);
  expect(await path.evaluate((node) => (node as unknown as { kept?: boolean }).kept), "还是同一个节点").toBe(true);
});

test("收 CS2 的数据 off while CS2 is open: the page says it's off and doesn't ask to restart CS2", async ({ page }, testInfo) => {
  // 7b 审查：数据开关关着时开着 CS2 也不收，重启 CS2 也没有数据——首页不该说“重启 CS2 才会收到数据”
  await page.addInitScript(() => { (globalThis as { __kotoneCs2Match?: string }).__kotoneCs2Match = "menu"; });
  const app = await openPage(page, testInfo);
  await expect(app.getByTestId("cs2-menu")).toBeVisible();
  await page.getByTestId("plugin-settings-button").click();
  await page.getByTestId("plugin-cs2-source-gsi").click();
  await expect(page.getByTestId("plugin-cs2-source-gsi")).toHaveAttribute("aria-checked", "false");
  await page.getByTestId("plugin-app-name").click();
  await expect(app.getByTestId("cs2-data-off")).toBeVisible();
  await expect(app.getByTestId("cs2-connection")).toHaveText("没收到数据");
  await expect(app.getByTestId("cs2-cfg").getByTestId("cs2-cfg-state")).toHaveText("已写上");
  await expect(app.getByTestId("cs2-cfg-restart")).toHaveCount(0);
});

test("the port can't be opened: the plugin page says why 收 CS2 的数据 isn't available", async ({ page }, testInfo) => {
  // i18n-ignore-start：插件经桥报的原因（插件 crate 里的字，plugin.rs 的 PORT_REASON + 括号里的系统错误）
  const reason = "开不了收 CS2 数据的本机端口（address in use）";
  // i18n-ignore-end
  const app = await openPage(page, testInfo, { host: hostStatus(reason) });
  const unavailable = page.getByTestId("bridge-plugin-source-unavailable");
  await expect(unavailable).toHaveAttribute("data-source", "gsi");
  await expect(unavailable).toHaveText(`「收 CS2 的数据」现在用不了：${reason}`);
  // 页面照旧在下面（配置文件能管）
  await expect(app.getByTestId("cs2-cfg")).toBeVisible();
  await screenshot(page, { path: shot(testInfo, "cs2-source-unavailable") });
});

test("the reasons 收 CS2 的数据 isn't available are translated with the plugin's own messages; a system error in brackets stays as is", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  // i18n-ignore-start：插件经桥报的原因（插件 crate 里的字：plugin.rs 的 PORT_REASON、NOT_INSTALLED_REASON、CFG_REASON）
  const port = "开不了收 CS2 数据的本机端口（address in use）";
  const missing = "这台电脑上没找到 Steam 里的 CS2，写不了它的配置文件";
  const cfg = "CS2 的配置文件没写上（access denied）";
  // i18n-ignore-end
  const english = await page.evaluate(`Promise.all([import("/src/lib/ipc/pluginsMock.ts"), import("/src/lib/pluginI18n.ts")])
    .then(async ([plugins, i18n]) => {
      const cs2 = (await plugins.listPlugins()).find((p) => p.manifest.id === "cs2");
      const messages = i18n.pluginMessagesOf(cs2);
      return [${JSON.stringify(port)}, ${JSON.stringify(missing)}, ${JSON.stringify(cfg)}].map((r) => i18n.sourceReasonText(messages, r, "en"));
    })`);
  expect(english).toEqual([
    // 固定的一句换成英文，括号里的系统错误照原样
    "Couldn't open the local port for CS2 data (address in use)",
    "No CS2 from Steam found on this computer, so its config file can't be written",
    "The CS2 config file wasn't written (access denied)",
  ]);
});

test("her ui.open with the old CS2 page address lands on the new page", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  // 玩家在 CS2 的插件页
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-cs2").getByTestId("plugins-card-cs2-open").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  // 她打开以前的首页地址（ui://kotone/cs2/home，热键里也记着它）：玩家正在插件页，不切过去；点提示上的“打开”在右侧栏打开新页面
  expect(await page.evaluate(`window.kotoneUiOpen({ uri: ${JSON.stringify(OLD_HOME)} })`)).toBe("waiting");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "cs2");
  await page.locator("[data-sonner-toast]").filter({ hasText: "CS2" }).getByRole("button", { name: "打开" }).click();
  const sidebar = page.getByTestId("sidebar-plugin-page");
  await expect(sidebar).toHaveAttribute("data-uri", HOME);
  await expect(sidebar.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "cs2");
  const app = await appFrame(page, "home");
  await expect(app.getByTestId("cs2-cfg")).toBeVisible();
});

// ---------------------------------------------------------------- 卡片（自带的自动化放的、她调 cs2.state 的结果）

const T = 1_800_000_000_000;
const BOMB_KEY = "bomb:de_mirage-1:8";
const END_KEY = "match-end:de_mirage-1";
// i18n-ignore-start：示例对话、卡片（自带的自动化“下包倒数”“比赛结束”放的：summary 照 automations/*.luau 拼的，data 是这颗包、这一张图）
/** 这颗包：下包倒数照真的时间算（预览里不换时钟，免得宿主、页面的计时器跟着停），打开聊天前 5 秒下的。 */
const bombAt = (now: number) => ({ matchId: "de_mirage-1", round: 8, state: "planted", plantedAtMs: now - 5_000, explodesAtMs: now + 35_000, map: "de_mirage", mapName: "荒漠迷城" });
const BOMB_SUMMARY = "第 8 回合下了包，约 35 秒后爆炸";
const MATCH = {
  playing: true, over: true, matchId: "de_mirage-1", map: "de_mirage", mapName: "荒漠迷城", mode: "competitive", modeName: "竞技", phase: "gameover",
  round: 23, ctScore: 10, tScore: 13, myTeam: "T", myScore: 13, enemyScore: 10, result: "win",
  stats: { kills: 16, deaths: 9, assists: 3, mvps: 4, score: 40 },
  rounds: [{ round: 1, winner: "T", won: true, reason: "bomb", ctScore: 0, tScore: 1 }, { round: 2, winner: "CT", won: false, reason: "defuse", ctScore: 1, tScore: 1 }],
};
const END_SUMMARY = "荒漠迷城（竞技）13:10 赢了，16 杀 9 死 3 助攻，MVP 4 次";
const LIVE = { ...MATCH, over: false, phase: "live", round: 3, result: "", ctScore: 1, tScore: 1, myScore: 1, enemyScore: 1,
  me: { health: 76, armor: 100, money: 2400 }, bomb: null };
const notice = (key: string, title: string, uri: string, data: unknown, summary: string) => ({
  role: "notice", text: `CS2：${title}`, atMs: T - 500,
  push: { plugin: "cs2", pluginName: "CS2", trigger: title, title, key, summary, card: { title, ui: { uri }, structuredContent: data } },
});
/** 她调 cs2.state（在打）给她的字：插件真回的样子（7b 审查）——第一行是“这一局”卡片的一句摘要（plugin.rs 的 `state_tool`、
 *  engine.rs 的 `card_summary`），下一行是给她的那份 JSON。 */
const STATE_SUMMARY = "荒漠迷城 我们 1 : 1 对面 · 第 3 回合";
const STATE_TEXT = `${STATE_SUMMARY}\n${JSON.stringify({ status: "ok", map: "荒漠迷城", mode: "竞技", phase: "对局中", score: "我们 1 : 1 对面",
  secondsSinceUpdate: 0, round: 3, myTeam: "T", myStats: { kills: 16, deaths: 9, assists: 3, mvps: 4, score: 40 },
  me: { health: 76, armor: 100, helmet: true, money: 2400, roundKills: 0 } })}`;
/** 她调 cs2.state（在打）：结果带“这一局”的卡片（清单 `result_card`，以前的 ui://kotone/cs2/match）。 */
const stateCall = (uri: string) => [
  { role: "assistant", text: "", atMs: T - 400, toolCalls: [{ id: "t1", name: "cs2.state", arguments: "{}" }] },
  { role: "tool", callId: "t1", name: "cs2.state", content: STATE_TEXT, isError: false, untrusted: false, atMs: T - 300,
    display: { structuredContent: LIVE, ui: { uri } } },
];
/** `bombState`：这颗包现在怎样（默认下了）；`bombSummary`：推送存下的摘要（7b 以前有的是空的）。 */
type Opening = { bomb?: string | null; end?: string | null; state?: string | null; bombState?: string; bombSummary?: string };
const conversationWith = (o: Opening, now: number) => ({
  version: 1, id: "c1", title: "CS2", createdAtMs: T - 600_000, updatedAtMs: T,
  messages: [
    { role: "user", text: "打一把", source: "voice", atMs: T - 600_000 },
    ...(o.bomb ? [notice(BOMB_KEY, "下包倒数", o.bomb, { ...bombAt(now), state: o.bombState ?? "planted" }, o.bombSummary ?? BOMB_SUMMARY)] : []),
    ...(o.end ? [notice(END_KEY, "比赛结束", o.end, MATCH, END_SUMMARY)] : []),
    ...(o.state ? stateCall(o.state) : []),
  ],
});
// i18n-ignore-end

/** 聊天页或悬浮窗（`window`）：对话里有这几张卡片，CS2 开着（`on: false` 关着）。
 * 字符串形式求值（这个目录的测试按 CommonJS 编译，函数里的 import() 会被改写）。和原神、游戏语音、网易云的 e2e 同一个做法。 */
async function openWithCards(page: Page, window: "settings" | "floating", cards: Opening, options: { on?: boolean } = {}) {
  const conversation = conversationWith(cards, Date.now());
  const path = window === "floating" ? "/__cs2-floating-test" : "/__cs2-chat-test";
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
    await browser.updateSettings({ assistant: { connectionId: "test-ai" }, plugins: { cs2: { enabled: ${options.on !== false} } } });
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
    window.showProgress = (key) => emit("kotone://floating", { shown: true, her: false, lines: [], since: T, ring: null, corner: "bottom-right", maxHeight: 420,
      revision: 2, mini: { conversationId: "c1", focus: "cs2:" + key, key } });
    window.setFloatingCardMode = async (mode) => {
      const next = await browser.updateSettings({ output: { bubble: { cardMode: mode } } });
      await emit("kotone://settings-changed", structuredClone(next));
    };
  })()`);
}

/** 聊天里某一条推送的卡片。 */
const pushCard = (page: Page, key: string, uri: string) =>
  page.locator(`[data-testid="push-item"][data-key="${key}"] [data-testid="plugin-card"][data-uri="${uri}"]`);

test("in the chat the bomb countdown card is the plugin's own app in full and counts down", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await openWithCards(page, "settings", { bomb: BOMB_CARD });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  // 7a 查的是外壳的 Svelte 炸弹卡片（data-bridge 不是 true）；7b 起是插件自己的卡片（MCP App，inline），查的内容一样
  const card = pushCard(page, BOMB_KEY, BOMB_CARD);
  await card.scrollIntoViewIfNeeded();
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-open")).toContainText("下包倒数");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-display", "inline");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "cs2");
  const inline = await appFrame(page, "bomb");
  const bomb = inline.getByTestId("cs2-bomb-card");
  await expect(bomb).toHaveAttribute("data-state", "planted");
  await expect(inline.getByTestId("cs2-bomb-state")).toHaveText("炸弹下了");
  await expect(bomb).toContainText("第 8 回合 · 荒漠迷城");
  // 倒数在走（和 7a 一样查秒数在范围里）：下包 5 秒以后放的卡片，还剩不到 35 秒；过一会儿少了
  const left = inline.getByTestId("cs2-bomb-left");
  await expect(left).toHaveText(/^\d+ 秒$/);
  const first = Number((await left.textContent())?.replace(/\D/g, ""));
  expect(first).toBeGreaterThan(20);
  expect(first).toBeLessThanOrEqual(35);
  await expect.poll(async () => Number((await left.textContent())?.replace(/\D/g, "")), { timeout: 5_000 }).toBeLessThan(first);
  await screenshot(page, { path: shot(testInfo, "cs2-bomb-card") });

  // 点开：右侧栏里是同一张卡片的完整页面（7a 查的是外壳的炸弹卡片）
  await card.getByTestId("plugin-card-open").click();
  const sidebar = page.getByTestId("right-sidebar");
  await expect(sidebar.getByTestId("sidebar-plugin-page")).toHaveAttribute("data-uri", BOMB_CARD);
  await expect(sidebar.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "cs2");
  const full = await appFrame(page, "bomb");
  await expect(full.getByTestId("cs2-bomb-card")).toHaveAttribute("data-state", "planted");
});

test("in the chat the match-over card is the plugin's own app in full: map, score from my side, won, my stats and the rounds", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await openWithCards(page, "settings", { end: MATCH_CARD });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const card = pushCard(page, END_KEY, MATCH_CARD);
  await card.scrollIntoViewIfNeeded();
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-open")).toContainText("比赛结束");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-display", "inline");
  const inline = await appFrame(page, "match");
  // 和以前的“这一局”卡片一样：地图 · 模式、比分（我这边在前）、赢了、我在哪边、击杀 / 死亡 / 助攻、MVP、每回合（赢的、输的）
  await expect(inline.getByTestId("cs2-match-map")).toHaveText("荒漠迷城 · 竞技");
  await expect(inline.getByTestId("cs2-match-phase")).toHaveText("结束");
  await expect(inline.getByTestId("cs2-match-score")).toHaveText(/我们\s*13\s*:\s*10\s*对面/);
  await expect(inline.getByTestId("cs2-match-result")).toHaveText("赢了");
  await expect(inline.getByTestId("cs2-match-result")).toHaveAttribute("data-result", "win");
  await expect(inline.getByTestId("cs2-match-side")).toHaveText("你在 T");
  await expect(inline.getByTestId("cs2-match-kda")).toHaveText("16 / 9 / 3");
  await expect(inline.getByTestId("cs2-match-mvps")).toHaveText("4");
  await expect(inline.getByTestId("cs2-round")).toHaveCount(2);
  await expect(inline.getByTestId("cs2-round").first()).toHaveAttribute("data-won", "true");
  await expect(inline.getByTestId("cs2-round").nth(1)).toHaveAttribute("data-won", "false");
  // 打完了：没有血量、钱
  await expect(inline.getByTestId("cs2-match-card")).not.toContainText("血量");
  await screenshot(page, { path: shot(testInfo, "cs2-match-card") });
});

test("in the floating window (and so in game) the bomb and match-over cards support full mode and summary-only mode", async ({ page }) => {
  await page.setViewportSize({ width: 460, height: 640 });
  await openWithCards(page, "floating", { bomb: BOMB_CARD, end: MATCH_CARD });
  await expect(page.getByTestId("floating")).toBeAttached();
  for (const [key, uri, title] of [
    [BOMB_KEY, BOMB_CARD, "下包倒数"],
    [END_KEY, MATCH_CARD, "比赛结束"],
  ]) {
    await page.evaluate(`window.showProgress(${JSON.stringify(key)})`);
    const turn = page.locator(`[data-testid="floating-turn"][data-push="cs2:${key}"]`);
    await expect(turn).toBeVisible();
    const card = turn.locator(`[data-testid="plugin-card"][data-uri="${uri}"]`);
    await expect(card).toHaveAttribute("data-bridge", "true");
    await expect(card.getByTestId("plugin-card-open")).toContainText(title);
    await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  }
  await page.evaluate('window.setFloatingCardMode("summary")');
  for (const [key, uri, summary] of [
    [BOMB_KEY, BOMB_CARD, BOMB_SUMMARY],
    [END_KEY, MATCH_CARD, END_SUMMARY],
  ]) {
    await page.evaluate(`window.showProgress(${JSON.stringify(key)})`);
    const turn = page.locator(`[data-testid="floating-turn"][data-push="cs2:${key}"]`);
    await expect(turn).toBeVisible();
    const card = turn.locator(`[data-testid="plugin-card"][data-uri="${uri}"]`);
    await expect(card.getByTestId("plugin-card-summary")).toHaveText(summary);
    await expect(card.getByTestId("mcp-app-frame")).toHaveCount(0);
  }
  await expect(page.locator("iframe")).toHaveCount(0);
  expect(page.frames().some((f) => /\/app\/cs2\//.test(f.url()))).toBe(false);
});

test("in the floating window her cs2.state card supports full mode and shows match summary in summary mode", async ({ page }) => {
  // 7b 审查：插件给的一句（结果的字的第一行）；以前给她的整段是 JSON，悬浮窗里只有卡片名
  await page.setViewportSize({ width: 460, height: 640 });
  await openWithCards(page, "floating", { bomb: BOMB_CARD, state: MATCH_CARD });
  await expect(page.getByTestId("floating")).toBeAttached();
  await page.evaluate(`window.showProgress(${JSON.stringify(BOMB_KEY)})`);
  const tool = page.locator('[data-testid="agent-tool-card"][data-tool-name="cs2.state"]');
  const card = tool.locator(`[data-testid="plugin-card"][data-uri="${MATCH_CARD}"]`);
  await expect(card).toHaveAttribute("data-bridge", "true");
  await expect(card.getByTestId("plugin-card-open")).toContainText("这一局");
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await page.evaluate('window.setFloatingCardMode("summary")');
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(STATE_SUMMARY);
  await expect(card.getByTestId("mcp-app-frame")).toHaveCount(0);
  await expect(page.locator("iframe")).toHaveCount(0);
});

test("the bomb card after the bomb is defused, exploded or the round is over: says so, no countdown", async ({ context }) => {
  // 7a 的 e2e 查过“拆了”（那时外壳的卡片）；7b 的卡片只查了“下了”。自带的自动化“下包倒数”原地更新同一张卡片，数据是这颗包。
  // 每种开一页（同一页再 goto 同一个地址只换了 hash，不重新加载）
  for (const [state, text] of [["defused", "拆了"], ["exploded", "炸了"], ["over", "回合结束了"]]) {
    const page = await context.newPage();
    await page.setViewportSize({ width: 1280, height: 1000 });
    await openWithCards(page, "settings", { bomb: BOMB_CARD, bombState: state });
    await expect(page.getByTestId("assistant-chat")).toBeVisible();
    const card = pushCard(page, BOMB_KEY, BOMB_CARD);
    await card.scrollIntoViewIfNeeded();
    const inline = await appFrame(page, "bomb");
    await expect(inline.getByTestId("cs2-bomb-card"), state).toHaveAttribute("data-state", state);
    await expect(inline.getByTestId("cs2-bomb-state"), state).toHaveText(text);
    await expect(inline.getByTestId("cs2-bomb-card"), state).toContainText("第 8 回合 · 荒漠迷城");
    // 还没到爆炸的时间也不倒数
    await expect(inline.getByTestId("cs2-bomb-left"), state).toBeHidden();
    await expect(inline.getByTestId("cs2-bomb-left"), state).toHaveText("");
    await page.close();
  }
});

test("when the CS2 plugin is off an old card with an empty summary says the plugin is off; her cs2.state card falls back to its summary", async ({ page }) => {
  // 7b 审查：7a 以前的推送卡片有的没存摘要；插件关着拿不到页面时写“「CS2」插件关着”，不出“打不开”
  await page.setViewportSize({ width: 1280, height: 1000 });
  await openWithCards(page, "settings", { bomb: OLD_BOMB, bombSummary: "", state: MATCH_CARD }, { on: false });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const bomb = pushCard(page, BOMB_KEY, BOMB_CARD);
  await bomb.scrollIntoViewIfNeeded();
  await expect(bomb.getByTestId("plugin-card-open")).toContainText("下包倒数");
  await expect(bomb.getByTestId("plugin-card-summary")).toHaveText("「CS2」插件关着");
  await expect(bomb.getByTestId("plugin-card-summary")).toHaveAttribute("data-off", "true");
  await expect(bomb.getByTestId("plugin-card-body")).toBeHidden();
  await expect(bomb.getByTestId("mcp-app-failed")).toBeHidden();
  const tool = page.locator('[data-testid="agent-tool-card"][data-tool-name="cs2.state"]');
  const card = tool.locator(`[data-testid="plugin-card"][data-uri="${MATCH_CARD}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(STATE_SUMMARY);
  await expect(card.getByTestId("plugin-card-summary")).toHaveAttribute("data-fallback", "true");
  await expect(card.getByTestId("plugin-card-summary")).not.toHaveAttribute("data-off", "true");
  await expect(card.getByTestId("mcp-app-failed")).toBeHidden();
});

test("when the CS2 plugin is off old bomb and match cards in the chat fall back to their saved summaries and titles", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  // 旧对话里的卡片（7b 以前的旧地址：以前推送的、7a 自动化放的），CS2 关着：页面拿不到（宿主不给关着的插件的页面），卡片显示存下的
  // 名字和摘要，不留一块“打不开”
  await openWithCards(page, "settings", { bomb: OLD_BOMB, end: MATCH_CARD }, { on: false });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  for (const [key, uri, title, summary] of [
    [BOMB_KEY, BOMB_CARD, "下包倒数", BOMB_SUMMARY],
    [END_KEY, MATCH_CARD, "比赛结束", END_SUMMARY],
  ]) {
    const card = pushCard(page, key, uri);
    await card.scrollIntoViewIfNeeded();
    await expect(card.getByTestId("plugin-card-open")).toContainText(title);
    await expect(card.getByTestId("plugin-card-summary")).toHaveText(summary);
    await expect(card.getByTestId("plugin-card-summary")).toHaveAttribute("data-fallback", "true");
    await expect(card.getByTestId("plugin-card-body")).toBeHidden();
    await expect(card.getByTestId("mcp-app-failed")).toBeHidden();
  }
});

test("old bomb and match cards (old addresses from before 7b) show as the plugin's own cards when the plugin is on", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  // 7a 查的是“以前对话里的旧炸弹卡片照旧”（外壳的 Svelte 卡片）；7b 起旧地址照 bridge.oldPages 换成插件的卡片，数据一样
  await openWithCards(page, "settings", { bomb: OLD_BOMB });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const bomb = pushCard(page, BOMB_KEY, BOMB_CARD);
  await bomb.scrollIntoViewIfNeeded();
  await expect(bomb.getByTestId("mcp-app-frame")).toHaveAttribute("data-plugin", "cs2");
  await expect((await appFrame(page, "bomb")).getByTestId("cs2-bomb-card")).toHaveAttribute("data-state", "planted");
});

test("her cs2.state while playing shows the match card under the call; an old result card (ui://kotone/cs2/match) lands on it too", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await openWithCards(page, "settings", { state: OLD_MATCH });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const tool = page.locator('[data-testid="agent-tool-card"][data-tool-name="cs2.state"]');
  const card = tool.locator(`[data-testid="plugin-card"][data-uri="${MATCH_CARD}"]`);
  await card.scrollIntoViewIfNeeded();
  await expect(card).toHaveAttribute("data-bridge", "true");
  // 卡片头上一行：卡片的名字（以前“这一局”页面的名字，插件清单 [[cards]] 的 title）
  await expect(card.getByTestId("plugin-card-open")).toContainText("这一局");
  const inline = await appFrame(page, "match");
  await expect(inline.getByTestId("cs2-match-phase")).toHaveText("对局中 · 第 3 回合");
  await expect(inline.getByTestId("cs2-match-score")).toHaveText(/我们\s*1\s*:\s*1\s*对面/);
  // 还在打：有血量 / 护甲、钱，没有输赢
  await expect(inline.getByTestId("cs2-match-card")).toContainText("76 / 100");
  await expect(inline.getByTestId("cs2-match-card")).toContainText("$2400");
  await expect(inline.getByTestId("cs2-match-result")).toHaveCount(0);
  await screenshot(page, { path: shot(testInfo, "cs2-state-card") });
});
