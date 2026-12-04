// CS2 插件（ADR 036 D9、ADR 047 第 3 期）：左侧栏「插件」里有它的卡片（默认开），点开是它的页面——这一局（比分、回合、你的数据、
// 炸弹倒数）和游戏的配置文件（写在哪、有没有写上、开关）；设置里是插件开关和宿主画的五条推送。没有“风险和许可”（官方接口）。
// 浏览器预览的后端是 plugins/cs2/ui/mock.ts（假的 cfg 路径，`window.__kotoneCs2Match` 切有没有在打）。
// 第 4 步 7a（ADR 068）CS2 走插件桥：以前的五条推送成了自带的四条自动化“下包倒数”（“还剩 10 秒”成了它的参数“还剩几秒时提醒”）
// “赛点”“半场”“比赛结束”，列在「设置」的“这个插件带的自动化”里、默认开；“写入游戏的配置文件”成了清单声明的设置（宿主照清单画的
// 表单，和插件页上的开关是同一个）；多了数据开关“收 CS2 的数据”（宿主画的“数据开关”一节）。首页还是外壳里的 Svelte（7b 搬进插件）。
// 由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { bundledInstance } from "../../../apps/desktop/e2e/bundledInstance.cjs";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

/** 截图放在仓库的 target/plugin-shots/cs2/；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "cs2", `${name}.png`);

/** 自带的四条自动化（automations/*.luau）在预览里的实例（后端 `automation_get` 给的样子，从脚本的说明生成）。 */
const BUNDLED = ["bomb-countdown", "match-point", "halftime", "match-end"];
const bundled = (testInfo: TestInfo) =>
  BUNDLED.map((id) => bundledInstance(join(testInfo.project.testDir, "cs2", "automations", `${id}.luau`), { id: "cs2", name: "CS2", version: "0.2.0" }));

async function openPage(page: Page, testInfo: TestInfo) {
  await page.addInitScript((seed) => { (window as unknown as Record<string, unknown>).__kotonePluginAutomationSeed = seed; }, bundled(testInfo));
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("app-sidebar")).toBeVisible();
  await page.getByTestId("settings-nav-plugins").click();
  const card = page.getByTestId("plugins-card-cs2");
  await expect(card).toContainText("CS2");
  await expect(card.getByTestId("plugins-card-cs2-enabled")).toHaveAttribute("aria-checked", "true");
  await card.getByTestId("plugins-card-cs2-open").click();
  const pluginPage = page.getByTestId("plugin-page-cs2");
  await expect(pluginPage.getByRole("heading", { name: "CS2", exact: true })).toBeVisible();
  return pluginPage;
}

test("cs2 is a plugin: on by default, says where the game config file is, the switch removes it, four bundled automations and no risk dialog", async ({ page }, testInfo) => {
  const pluginPage = await openPage(page, testInfo);
  // 没在打：没收到数据、怎么开始
  await expect(pluginPage.getByTestId("cs2-connection")).toHaveText("没收到数据");
  await expect(pluginPage.getByTestId("cs2-idle")).toContainText("打开 CS2 进一局");
  // 配置文件：默认写上、写在哪、只发到本机的端口
  const cfg = pluginPage.getByTestId("cs2-cfg");
  await expect(cfg.getByTestId("cs2-cfg-state")).toHaveText("已写上");
  await expect(cfg.getByTestId("cs2-cfg-path")).toContainText("gamestate_integration_kotone.cfg");
  await expect(cfg).toContainText("23730");
  const toggle = cfg.getByTestId("cs2-write-cfg");
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await screenshot(page, { path: shot(testInfo, "cs2-page-idle") });
  // 关掉：删掉（只删 Kotone 写的那个）
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect(cfg.getByTestId("cs2-cfg-state")).toHaveText("没写");
  await toggle.click();
  await expect(cfg.getByTestId("cs2-cfg-state")).toHaveText("已写上");
  // 没有风险说明（官方接口）
  await expect(page.getByTestId("plugin-risk-link")).toHaveCount(0);

  // 设置：插件开关；以前宿主画的五条推送成了自带的四条自动化（第 4 步 7a，ADR 068“推送怎么拆”），默认开，推送那一栏没有了
  await page.getByTestId("plugin-settings-button").click();
  await expect(page.getByTestId("cs2-settings")).toBeVisible();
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
  // “写入游戏的配置文件”：清单声明的设置（宿主照清单画的表单），和页面上的开关是同一个（上面关了又开，现在开着）
  const writeCfg = page.locator('[data-testid="plugin-setting-row"][data-field="write_cfg"]');
  await expect(writeCfg).toHaveAttribute("data-kind", "boolean");
  await expect(writeCfg).toContainText("写入游戏的配置文件");
  // 数据开关“收 CS2 的数据”（新的，默认开）：宿主画的那一节，插件自己的设置块里不再画一遍
  await expect(page.getByTestId("plugin-sources").getByTestId("plugin-cs2-source-gsi")).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("plugin-cs2-source-gsi")).toHaveCount(1);
  await expect(page.getByTestId("plugin-risk-link")).toHaveCount(0);
  await screenshot(page, { path: shot(testInfo, "cs2-settings") });

  // 关掉插件：页面只剩打开的按钮
  await page.getByTestId("plugin-cs2-enabled").click();
  await page.getByTestId("plugin-settings-button").click();
  await expect(pluginPage.getByTestId("plugin-cs2-off")).toBeVisible();
  await pluginPage.getByTestId("plugin-cs2-enabled").click();
  await expect(pluginPage.getByTestId("cs2-cfg")).toBeVisible();
});

test("in a match the page shows the score from my side, my stats, the rounds and the bomb counting down", async ({ page }, testInfo) => {
  await page.addInitScript(() => { (globalThis as { __kotoneCs2Match?: string }).__kotoneCs2Match = "live"; });
  const pluginPage = await openPage(page, testInfo);
  await expect(pluginPage.getByTestId("cs2-connection")).toHaveText("收到数据");
  const match = pluginPage.getByTestId("cs2-this-match");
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
  const first = Number((await bomb.getByTestId("cs2-bomb-left").textContent())?.replace(/\D/g, ""));
  expect(first).toBeGreaterThan(20);
  expect(first).toBeLessThanOrEqual(28);
  await screenshot(page, { path: shot(testInfo, "cs2-page-live") });
  // 窄的时候（右侧栏、小窗）也排得下
  await page.setViewportSize({ width: 420, height: 820 });
  await expect(match.getByTestId("cs2-match-score")).toBeVisible();
  await screenshot(page, { path: shot(testInfo, "cs2-page-live-narrow") });
});

// 第 4 步 7a 的过渡（7b 删）：自带的自动化“下包倒数”“比赛结束”放的卡片是插件自己的地址 `ui://cs2/cards/bomb|match`（数据和以前推送的
// 一样），7b 做成插件的 MCP App 以前用外壳里以前推送的那两种 Svelte 卡片显示（pluginUi.ts `viewOf`）；以前对话里旧地址
// `ui://kotone/cs2/bomb` 的卡片照旧。聊天那一段照 apps/desktop/e2e/other-plugin-pushes.spec.ts 用 @tauri-apps/api/mocks 模拟，不接 AI。
test("the bundled automations' cards (ui://cs2/cards/…) show as the bomb and match cards; an old bomb card still shows", async ({ page }, testInfo) => {
  const T = Date.now();
  await page.setViewportSize({ width: 1280, height: 1000 });
  await page.route("**/__cs2-card-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__cs2-card-test#/settings?onboarding=never");
  await page.evaluate(async ({ T }) => {
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    // i18n-ignore-start：示例对话
    const bomb = { matchId: "de_mirage-1", round: 8, state: "planted", plantedAtMs: T - 5_000, explodesAtMs: T + 35_000, map: "de_mirage", mapName: "荒漠迷城" };
    const card = (key: string, title: string, uri: string, data: unknown, summary: string) => ({
      role: "notice" as const, text: `CS2 · ${title}`, atMs: T - 1_000,
      push: { plugin: "cs2", pluginName: "CS2", trigger: title, title, key, summary, card: { title, ui: { uri }, structuredContent: data } },
    });
    const match = {
      playing: true, over: true, map: "de_mirage", mapName: "荒漠迷城", mode: "competitive", modeName: "竞技", phase: "gameover",
      ctScore: 10, tScore: 13, myTeam: "T", myScore: 13, enemyScore: 10, result: "win",
      stats: { kills: 16, deaths: 9, assists: 3, mvps: 4, score: 40 }, rounds: [],
    };
    const conversation = {
      version: 1, id: "c1", title: "CS2", createdAtMs: T - 600_000, updatedAtMs: T,
      messages: [
        { role: "user", text: "打一把", source: "chat", atMs: T - 600_000 },
        card("bomb:de_mirage-1:8", "下包倒数", "ui://cs2/cards/bomb", bomb, "第 8 回合下了包，约 40 秒后爆炸"),
        card("match-end:de_mirage-1", "比赛结束", "ui://cs2/cards/match", match, "CS2 这张图打完了：荒漠迷城（竞技）我们 13 : 10 …"),
        card("bomb:old", "下包倒数", "ui://kotone/cs2/bomb", { ...bomb, state: "defused" }, ""),
      ],
    };
    // i18n-ignore-end
    const state = {
      current: "c1", running: null, notReadyReason: null,
      conversations: [{ id: "c1", title: conversation.title, createdAtMs: conversation.createdAtMs, updatedAtMs: conversation.updatedAtMs, messageCount: conversation.messages.length }],
    };
    await browser.updateSettings({ assistant: { connectionId: "test-ai" } });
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
        case "plugin_call": {
          const { plugin, tool, arguments: toolArgs } = a as { plugin: string; tool: string; arguments: Record<string, unknown> };
          return plugins.pluginCall(plugin, tool, toolArgs);
        }
      }
      if (command.startsWith("plugin:")) return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      const fn = (browser as Record<string, unknown>)[method];
      return typeof fn === "function" ? (fn as () => unknown)() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  }, { T });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const item = (key: string) => page.locator(`[data-testid="push-item"][data-key="${key}"]`);

  // 下包倒数：外壳的炸弹卡片（不是一块打不开的 MCP App），在倒数
  const bomb = item("bomb:de_mirage-1:8").getByTestId("plugin-card");
  await expect(bomb).toHaveAttribute("data-uri", "ui://cs2/cards/bomb");
  await expect(bomb).not.toHaveAttribute("data-bridge", "true");
  await expect(bomb.getByTestId("plugin-card-title")).toHaveText("下包倒数");
  await expect(bomb.getByTestId("cs2-bomb-card")).toHaveAttribute("data-state", "planted");
  await expect(bomb.getByTestId("cs2-bomb-left")).toBeVisible();
  // 比赛结束：这一局的卡片
  const end = item("match-end:de_mirage-1").getByTestId("plugin-card");
  await expect(end).toHaveAttribute("data-uri", "ui://cs2/cards/match");
  await expect(end.getByTestId("cs2-match-card")).toBeVisible();
  await expect(end.getByTestId("cs2-match-map")).toContainText("荒漠迷城");
  // 以前对话里的旧卡片照旧
  const old = item("bomb:old").getByTestId("plugin-card");
  await expect(old).toHaveAttribute("data-uri", "ui://kotone/cs2/bomb");
  await expect(old.getByTestId("cs2-bomb-card")).toHaveAttribute("data-state", "defused");
  await screenshot(page, { path: shot(testInfo, "cs2-automation-cards") });

  // 点开：右侧栏里是同一个卡片的完整页面
  await item("bomb:de_mirage-1:8").getByTestId("plugin-card-open").click();
  const sidebar = page.getByTestId("right-sidebar");
  await expect(sidebar.getByTestId("sidebar-plugin-page")).toHaveAttribute("data-uri", "ui://cs2/cards/bomb");
  await expect(sidebar.getByTestId("cs2-bomb-card")).toBeVisible();
});
