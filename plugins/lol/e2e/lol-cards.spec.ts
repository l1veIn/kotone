// 第 4 步 8b-2（ADR 068“推送怎么拆”）：英雄联盟的四张大卡片（开局战绩、这局总结、今天的状态、选英雄）不是推送了，是插件自带的自动化
// 放的卡片：地址是新的 `ui://lol/cards/<kind>`，卡片上只带 `{kind, key}`。8d-2b 起英雄联盟走插件桥，新地址是清单 `[[cards]]` 的卡片
// （宿主照 `ui://<插件 id>/…` 交给 McpAppFrame；8d 以前由 plugins/lol/ui/index.ts 的 newPages 接住，那个文件 8e 删了、9e-1 删了
// `PLUGIN_UI`），App 拿到 `{kind, key}` 时自己调只给页面的 `lol.card` 取数据（app/src/host.ts 的 viaCard），看起来和以前的推送卡片
// 一样；同一张卡片原地更新时再取一次。老对话里以前推送的卡片（旧地址、带整份数据）照旧显示，不调
// `lol.card`。
// 和 lol-pushes.spec.ts 一样：@tauri-apps/api/mocks 模拟 agent_* 命令和 kotone://push 事件，插件的命令交给浏览器预览的
// pluginsMock（`lol.card` 给示例数据，window.__kotoneLolCards 可以换），卡片里是真的 App（test:e2e 先打包）。
//
// 8b-2 审查后：卡片数据里还有卡片的一行字（`summary`）、选英雄和今日胜负的 `rev`（第几件 / 今天几局）。自动化原地更新卡片时 rev
// 变了，宿主再推给页面，页面马上重取（主路）；定时再取只是兜底：取不到不停，结束了才停，看不见时不取。插件存下的那一刻也没了
// （`lol.card` 说 not_kept）时页面显示卡片上那一行字，不是“还没开始”的占位；页面整个打不开时卡片换成那一行字（旧页面那条路也是）。
import { expect, test, type Frame, type Page, type TestInfo } from "@playwright/test";
import { join } from "node:path";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const T = 1_800_000_000_000;

/** 截图放在仓库的 target/plugin-shots/step4-8b2/（实施记录用）；testDir 是 plugins/。 */
const shot = (testInfo: TestInfo, name: string) => join(testInfo.project.testDir, "..", "target", "plugin-shots", "step4-8b2", `${name}.png`);

/** 一张卡片：kind（lol.card 的）、自动化（文件名）、自动化的名字、卡片的 key、`{kind, key}` 里的 key、一行字、接住它的旧页面、rev。 */
interface NewCard {
  kind: "opening" | "summary" | "today" | "champ_select";
  automation: string;
  name: string;
  cardKey: string;
  key: string | number;
  summary: string;
  page: string;
  rev?: number;
}

// i18n-ignore-start：示例卡片（自带的自动化放的样子，plugins/lol/automations/*.luau）
const NEW_CARDS: NewCard[] = [
  { kind: "opening", automation: "opening", name: "加载时双方战绩", cardKey: "opening:9100001", key: 9100001,
    summary: "对面：寒冰 5 连败。还在查 1 人", page: "match" },
  { kind: "summary", automation: "summary", name: "这局总结", cardKey: "summary:9100002", key: 9100002,
    summary: "赢了，寒冰 12/3/20，伤害全队第一。卡片上写了：“伤害第一，稳稳的”", page: "game" },
  { kind: "today", automation: "today", name: "今日胜负", cardKey: "today:2026-11-26", key: "2026-11-26",
    summary: "今天 2 胜 3 负，现在 2 连败", page: "today", rev: 5 },
  { kind: "champ_select", automation: "champ-select", name: "选英雄时强度和出装", cardKey: "champ-select:9100003",
    key: "champ-select:9100003", summary: "选英雄（海斗）：你用艾瑞莉娅（海斗胜率 52.1%，评级 A）", page: "champ-select", rev: 1 },
];
// i18n-ignore-end

interface Bridge {
  calls: { plugin: string; tool: string; args: Record<string, unknown> }[];
  push(event: unknown): Promise<void>;
  card(index: number, rev?: number): unknown;
}
declare global {
  interface Window {
    lolCardsTest: Bridge;
  }
}

/** 一段对话：“在吗 / 在的”，后面是 `cards` 里的几张自带的自动化放的卡片（下标），`old` 时再加一张以前推送的开局战绩卡片。 */
async function open(page: Page, cards: number[], old = false, setup: { lolCards?: Record<string, unknown>; failApp?: boolean; extra?: unknown[] } = {}) {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.route("**/__lol-cards-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__lol-cards-test#/settings?onboarding=never");
  await page.evaluate(async ({ T, NEW_CARDS, cards, old, setup }) => {
    if (setup.lolCards) Object.assign(window, { __kotoneLolCards: setup.lolCards });
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    const { sampleMatch } = await import("/@id/$plugins/lol/e2e/lolMock.ts");
    // 自带的自动化放的卡片（后端 companion/agent/cards.rs 的 card_push：来源“插件名 · 自动化名”、trigger 是实例 id、名字是自动化的名字、
    // 带一句摘要，页面是新地址，数据只有 {kind, key}、那一行字和 rev）
    const card = (index: number, rev?: number) => {
      const c = NEW_CARDS[index];
      const data: Record<string, unknown> = { kind: c.kind, key: c.key, summary: c.summary };
      if (rev ?? c.rev) data.rev = rev ?? c.rev;
      return {
        role: "notice", text: `英雄联盟 · ${c.name}`, atMs: T - 10_000 + index,
        push: {
          plugin: "lol", pluginName: `英雄联盟 · ${c.name}`, trigger: `lol.${c.automation}`, title: c.name, key: c.cardKey,
          summary: c.summary,
          card: { title: c.name, ui: { uri: `ui://lol/cards/${c.automation}` }, structuredContent: data },
        },
      };
    };
    // i18n-ignore-start：示例对话；以前推送的开局战绩卡片（旧地址、带整份数据）
    const oldOpening = {
      role: "notice", text: "英雄联盟 推送：开局战绩", atMs: T - 60_000,
      push: {
        plugin: "lol", pluginName: "英雄联盟", trigger: "opening", title: "开局战绩", key: "opening:9000000",
        card: { title: "开局战绩", ui: { uri: "ui://kotone/lol/match" }, structuredContent: sampleMatch() },
      },
    };
    const conversation = {
      version: 1, id: "c-1", title: "这局", createdAtMs: T - 86_400_000, updatedAtMs: T - 10_000,
      messages: [
        { role: "user", text: "在吗", source: "chat", atMs: T - 86_400_000 },
        { role: "assistant", text: "在的。", atMs: T - 86_399_000 },
        ...(old ? [oldOpening] : []),
        ...cards.map((i) => card(i)),
        ...(setup.extra ?? []),
      ],
    };
    // i18n-ignore-end
    const state = {
      current: "c-1", running: null, notReadyReason: null,
      conversations: [{ id: "c-1", title: conversation.title, createdAtMs: conversation.createdAtMs, updatedAtMs: conversation.updatedAtMs, messageCount: conversation.messages.length }],
    };
    const bridge = {
      calls: [] as { plugin: string; tool: string; args: Record<string, unknown> }[],
      async push(event: unknown) {
        await emit("kotone://push", event);
      },
      card,
    };
    Object.assign(window, { lolCardsTest: bridge });
    await browser.updateSettings({ assistant: { connectionId: "test-ai" } });
    mockWindows("settings");
    mockIPC(async (command, args) => {
      const a = (args ?? {}) as Record<string, never>;
      if (command === "plugin_call") {
        const call = a as unknown as { plugin: string; tool: string; arguments: Record<string, unknown> };
        bridge.calls.push({ plugin: call.plugin, tool: call.tool, args: structuredClone(call.arguments ?? {}) });
      }
      switch (command) {
        case "agent_state": return structuredClone({ ...state, permissions: { mode: "default", rules: {} } });
        case "agent_conversation": return structuredClone(conversation);
        case "agent_held_cards": return [];
        case "automation_runs": return { runs: [] };
        case "usage_conversation": return null;
        case "list_connections": return [{ id: "test-ai", displayName: "测试连接", provider: "test", kind: "remote", baseUrl: "https://example.invalid", model: "test", hasApiKey: true }];
        case "get_startup_options": return { onboarding: "never" };
        case "update_settings": return browser.updateSettings((a as { patch: never }).patch);
        case "plugins_list": return plugins.listPlugins();
        case "plugin_app":
          if (setup.failApp) throw new Error("页面打不开"); // i18n-ignore
          return plugins.pluginApp((a as { uri: string }).uri);
        case "plugin_resource": return plugins.pluginResource((a as { plugin: string }).plugin, (a as { uri: string }).uri);
        case "plugin_call": return plugins.pluginCall((a as { plugin: string }).plugin, (a as { tool: string }).tool, (a as { arguments: Record<string, unknown> }).arguments);
      }
      if (command.startsWith("plugin:")) return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      const fn = (browser as Record<string, unknown>)[method];
      return typeof fn === "function" ? (fn as () => unknown)() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  }, { T, NEW_CARDS, cards, old, setup });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
}

const pushAt = (page: Page, key: string) => page.locator(`[data-testid="push-item"][data-key="${key}"]`);

async function appFrame(page: Page, which: string): Promise<Frame> {
  const pattern = new RegExp(`/app/lol/${which}$`);
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBe(1);
  return page.frames().find((f) => pattern.test(f.url()))!;
}

const cardCalls = (page: Page) => page.evaluate(() => window.lolCardsTest.calls.filter((c) => c.tool === "lol.card").map((c) => c.args));

for (const [index, c] of NEW_CARDS.entries()) {
  test(`the bundled ${c.automation} automation's card (new address, only {kind, key}) shows the old ${c.page} page with data from lol.card`, async ({ page }, testInfo) => {
    await open(page, [index]);
    const card = pushAt(page, c.cardKey);
    await expect(card.getByTestId("push-title")).toHaveText(c.name);
    await card.scrollIntoViewIfNeeded();
    // 第 4 步 8d-2b 起英雄联盟走插件桥：新地址就是插件自己的卡片（以前由旧页面接住），打包里还是那一页
    await expect(card.getByTestId("plugin-card")).toHaveAttribute("data-uri", `ui://lol/cards/${c.automation}`);
    const app = await appFrame(page, c.page);
    // 页面拿到 {kind, key} 后用 lol.card 取（带着卡片上的 key；选英雄没结束时每 2 秒再取一次）
    await expect.poll(async () => (await cardCalls(page)).length, { timeout: 15_000 }).toBeGreaterThan(0);
    for (const args of await cardCalls(page)) expect(args).toEqual({ kind: c.kind, key: c.key });
    if (c.kind === "opening") {
      await expect(app.getByTestId("lol-app-match")).toHaveAttribute("data-phase", /.+/, { timeout: 10_000 });
      await expect(app.getByTestId("lol-app-status-banner")).toHaveCount(0);
    } else if (c.kind === "summary") {
      await expect(app.getByTestId("lol-app-game").first()).toHaveAttribute("data-just-ended", "true", { timeout: 10_000 });
    } else if (c.kind === "today") {
      await expect(app.getByTestId("lol-app-today")).toHaveAttribute("data-date", "2026-11-26", { timeout: 10_000 });
      await expect(app.getByTestId("lol-app-status")).toHaveCount(0);
    } else {
      const root = app.getByTestId("lol-app-champ-select");
      await expect(root).toHaveAttribute("data-mode", "mayhem", { timeout: 10_000 });
      await expect(app.getByTestId("lol-champ-select-row").first()).toContainText("艾瑞莉娅");
    }
    await screenshot(page, { path: shot(testInfo, `new-card-${c.automation}`) });
  });
}

test("the bundled champ-select card follows a reroll (same key, a new rev: the page asks lol.card again) without reloading the App; once over it stops asking", async ({ page }) => {
  await open(page, [3]);
  const c = NEW_CARDS[3];
  await pushAt(page, c.cardKey).scrollIntoViewIfNeeded();
  const app = await appFrame(page, "champ-select");
  await expect(app.getByTestId("lol-champ-select-row").first()).toContainText("艾瑞莉娅", { timeout: 10_000 });
  await app.evaluate(() => { (window as unknown as { __mark: number }).__mark = 7; });
  // 重随成了斯莫德：插件那边这一次选英雄的数据变了，自动化同一个 key 再放一次（{kind, key}、一行字，rev 是第几件）
  const reroll = async (ended: boolean, rev: number) => page.evaluate(async ({ cardKey, key, ended, rev }) => {
    const { sampleChampSelect } = await import("/@id/$plugins/lol/e2e/lolStatsMock.ts");
    Object.assign(window, { __kotoneLolCards: { [`champ_select:${key}`]: sampleChampSelect("mayhem", "斯莫德", ended) } }); // i18n-ignore
    const t = window.lolCardsTest;
    await t.push({ kind: "updated", conversationId: "c-1", plugin: "lol", trigger: "lol.champ-select", key: cardKey, held: false, alert: false,
      message: t.card(3, rev) });
  }, { cardKey: c.cardKey, key: c.key, ended, rev });
  await reroll(false, 2);
  await expect(app.getByTestId("lol-champ-select-row").first()).toContainText("斯莫德", { timeout: 10_000 });
  expect(await app.evaluate(() => (window as unknown as { __mark?: number }).__mark)).toBe(7);
  await expect(page.getByTestId("push-item")).toHaveCount(1);
  // 选英雄结束了：标上“结束了”，之后不再问
  await reroll(true, 3);
  await expect(app.getByTestId("lol-app-champ-select")).toHaveAttribute("data-ended", "true", { timeout: 10_000 });
  const asked = (await cardCalls(page)).length;
  await page.waitForTimeout(4_500);
  expect((await cardCalls(page)).length).toBe(asked);
  for (const args of await cardCalls(page)) expect(args).toEqual({ kind: c.kind, key: c.key });
});

test("an old pushed opening card in an old conversation still shows its own data, without asking lol.card", async ({ page }) => {
  await open(page, [], true);
  const card = pushAt(page, "opening:9000000");
  await expect(card.getByTestId("push-from-name")).toHaveText("英雄联盟");
  // 第 9b 期（ADR 068 收尾删推送）：来源那一行不再写“推送”
  await expect(card.getByTestId("push-from")).not.toContainText("推送");
  await card.scrollIntoViewIfNeeded();
  // 8d-2b 起旧地址照插件的 OLD_PAGES 改成现在的
  await expect(card.getByTestId("plugin-card")).toHaveAttribute("data-uri", "ui://lol/match");
  const app = await appFrame(page, "match");
  await expect(app.getByTestId("lol-app-match")).toHaveAttribute("data-phase", /.+/, { timeout: 10_000 });
  expect(await cardCalls(page)).toEqual([]);
});

test("the bundled today card updated in place (a new rev) is fetched again right away, not after its one-minute fallback poll", async ({ page }) => {
  await open(page, [2]);
  const c = NEW_CARDS[2];
  await pushAt(page, c.cardKey).scrollIntoViewIfNeeded();
  const app = await appFrame(page, "today");
  await expect(app.getByTestId("lol-today-head")).toContainText("5", { timeout: 10_000 });
  const before = (await cardCalls(page)).length;
  // 又打了一局回到房间：插件那边今天 6 局了，自动化同一个 key 再放一次（rev 6）
  await page.evaluate(async ({ cardKey, key }) => {
    const { sampleToday } = await import("/@id/$plugins/lol/e2e/lolMock.ts");
    Object.assign(window, { __kotoneLolCards: { [`today:${key}`]: sampleToday(6, String(key)) } });
    const t = window.lolCardsTest;
    await t.push({ kind: "updated", conversationId: "c-1", plugin: "lol", trigger: "lol.today", key: cardKey, held: false, alert: false,
      message: t.card(2, 6) });
  }, { cardKey: c.cardKey, key: c.key });
  await expect(app.getByTestId("lol-today-head")).toContainText("6", { timeout: 10_000 });
  expect((await cardCalls(page)).length).toBe(before + 1);
});

for (const [index, c] of NEW_CARDS.entries()) {
  test(`the ${c.automation} card whose snapshot is gone (lol.card: not_kept) shows the card's own line, not a placeholder`, async ({ page }, testInfo) => {
    await open(page, [index], false, { lolCards: { [`${c.kind}:${c.key}`]: null } });
    const card = pushAt(page, c.cardKey);
    await card.scrollIntoViewIfNeeded();
    const app = await appFrame(page, c.page);
    await expect(app.getByTestId("lol-card-fallback")).toHaveText(c.summary, { timeout: 10_000 });
    await expect(app.getByTestId("lol-app-status")).toHaveCount(0);
    await screenshot(page, { path: shot(testInfo, `fallback-${c.automation}`) });
  });
}

test("champ-select: a not_kept answer does not stop the fallback poll; while the page is hidden it does not ask, and asks at once when shown again", async ({ page }) => {
  const c = NEW_CARDS[3];
  await open(page, [3], false, { lolCards: { [`champ_select:${c.key}`]: null } });
  await pushAt(page, c.cardKey).scrollIntoViewIfNeeded();
  const app = await appFrame(page, "champ-select");
  await expect(app.getByTestId("lol-card-fallback")).toHaveText(c.summary, { timeout: 10_000 });
  // 插件那边算出来了（没有新的一件，事实没变）：兜底的再取拿到
  await page.evaluate(async ({ key }) => {
    const { sampleChampSelect } = await import("/@id/$plugins/lol/e2e/lolStatsMock.ts");
    Object.assign(window, { __kotoneLolCards: { [`champ_select:${key}`]: sampleChampSelect("mayhem", "斯莫德") } }); // i18n-ignore
  }, { key: c.key });
  await expect(app.getByTestId("lol-champ-select-row").first()).toContainText("斯莫德", { timeout: 10_000 });
  // 窗口到后面去了：不取
  await app.evaluate(() => {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await page.waitForTimeout(2_500);
  const hidden = (await cardCalls(page)).length;
  await page.waitForTimeout(4_500);
  expect((await cardCalls(page)).length).toBe(hidden);
  // 回到前面：马上补一次
  await app.evaluate(() => {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await expect.poll(async () => (await cardCalls(page)).length, { timeout: 1_500 }).toBeGreaterThan(hidden);
});

test("a card whose page cannot be loaded at all shows the card's own line (the old-page path too)", async ({ page }) => {
  await open(page, [0], false, { failApp: true });
  const card = pushAt(page, NEW_CARDS[0].cardKey);
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(NEW_CARDS[0].summary, { timeout: 15_000 });
  await expect(card.getByTestId("plugin-card-summary")).toHaveAttribute("data-fallback", "true");
});

test("the model-download card asks the plugin for the state now when opened, instead of staying on an old 下载 button", async ({ page }) => {
  // i18n-ignore-start：示例卡片（自带的“海斗三选一”放的，放的那一刻还没下载）
  const ocr = {
    role: "notice", text: "英雄联盟 · 海斗三选一", atMs: T - 5_000,
    push: {
      plugin: "lol", pluginName: "英雄联盟 · 海斗三选一", trigger: "lol.augment-pick", title: "海斗三选一", key: "augment-ocr",
      summary: "海克斯评分要用本地文字识别模型（约 21 MB），要下载吗",
      card: { title: "海斗三选一", ui: { uri: "ui://lol/cards/augment-ocr" }, structuredContent: { state: "ask", model: "PP-OCRv5 mobile", sizeMb: 21 } },
    },
  };
  // i18n-ignore-end
  await page.addInitScript(() => Object.assign(window, { __kotoneLolOcrState: "ready" }));
  await open(page, [], false, { extra: [ocr] });
  const card = pushAt(page, "augment-ocr");
  await card.scrollIntoViewIfNeeded();
  const app = await appFrame(page, "augment-ocr");
  await expect(app.getByTestId("lol-app-augment-ocr")).toHaveAttribute("data-state", "ready", { timeout: 10_000 });
  const asked = await page.evaluate(() => window.lolCardsTest.calls.filter((c) => c.tool === "lol.augment_ocr").map((c) => c.args));
  expect(asked).toEqual([{ action: "status" }]);
});
