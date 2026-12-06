import { expect, test, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";
import { openSettingsTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

// 悬浮窗（ADR 043 D6，2026-11-26 晚修订）：角上是她的头像 + 一圈进度条，旁边是气泡（简单的）或聊天小窗（复杂的；就是聊天页：
// 同一个 AgentChat、buildTurns、ChatTurn）。用 @tauri-apps/api/mocks 模拟 floating_* / agent_* 命令和 kotone://floating、
// kotone://bubble、kotone://push、kotone://agent-event 事件：后端怎么决定显示不显示、进度条怎么走、摆在哪由 Rust 单元测试
// （foundation::overlay::floating 的 model、place，kotone_core::overlay::layout，bubble）管；这里看页面照着画、按 shape.ts 的规则选气泡还是小窗、
// 量好大小（和选的样子）报上去、点和拖交给后端。小窗里的卡片是真的英雄联盟 MCP App（vite.config.ts 的 mcpAppsDevServer 给，
// test:e2e 先打包）。

interface Bridge {
  calls: { command: string; args?: Record<string, unknown> }[];
  view(view: Record<string, unknown>): Promise<void>;
  her(snapshot: Record<string, unknown>): Promise<void>;
  push(event: unknown): Promise<void>;
  agent(event: unknown): Promise<void>;
  setCardMode(mode: "full" | "summary"): Promise<void>;
  /** 对话里那张开局战绩，`opening(name)` 是同一个 key、我那一行改了名字的版本。 */
  opening(name?: string): unknown;
  line(key: string, cells: { text: string; tone?: string }[]): unknown;
  /** 示例对话（量 buildTurns 用）。 */
  conversation: { messages: unknown[] };
}
declare global {
  interface Window { floatingTest: Bridge }
}

// 测试页是 Playwright 现给的（route.fulfill），Chrome 按“本地网络访问”的规矩挡掉它去连回环地址上的 MCP App 代理；
// 这个文件里关掉这项检查（真的 Kotone 窗口里页面本来就在本机）。
test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

/** 示例对话的时间（在过去：“这一次来的”按后端给的 `since` 分）。 */
const T = 1_700_000_000_000;
const OPENING = "opening:9100000";
const shot = (name: string) => fileURLToPath(new URL(`../../../target/plugin-shots/roundB/${name}.png`, import.meta.url));

/** 空白页（不加载应用）：测纯函数。 */
async function blank(page: Page) {
  await page.route("**/__floating-blank", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body></body></html>',
  }));
  await page.goto("/__floating-blank");
}

/**
 * 打开悬浮窗的页面（窗口大小照后端第一次摆的大小，后面页面按内容报大小）。`history`：示例对话前面再加这么多轮更早的
 * （玩家一句、她一句），其中 `cards` 轮换成开局战绩那样的卡片推送（长对话、分页、量耗时用）。
 */
async function open(page: Page, size = { width: 460, height: 640 }, history = { turns: 0, cards: 0 }, cardMode: "full" | "summary" = "full") {
  await page.setViewportSize(size);
  await page.route("**/__floating-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__floating-test#/floating");
  await page.evaluate(async ({ T, OPENING, history, cardMode }) => {
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    const { sampleMatch } = await import("/@id/$plugins/lol/e2e/lolMock.ts");
    await browser.updateSettings({ output: { bubble: { cardMode } } });
    // i18n-ignore-start：示例对话
    const opening = (name?: string) => {
      const data = sampleMatch();
      if (name) data.allies[0] = { ...data.allies[0], name, riotId: `${name}#1001` };
      return {
        role: "notice", text: "英雄联盟 推送：开局战绩", atMs: T - 500,
        push: { plugin: "lol", pluginName: "英雄联盟", trigger: "opening", title: "开局战绩", key: OPENING,
          // 一句摘要（自带的自动化 opening.luau 的 `card{ summary = … }`）：悬浮窗里只显示它（ADR 066）
          summary: name ? `我方：${name} 3 连胜` : "对面：寒冰 5 连败。还在查 1 人",
          card: { title: "开局战绩", ui: { uri: "ui://kotone/lol/match" }, structuredContent: data }, ...(name ? { updatedAtMs: T + 5_000 } : {}) },
      };
    };
    const line = (key: string, cells: { text: string; tone?: string }[]) => ({
      role: "notice", text: "英雄联盟 推送：海克斯三选一", atMs: T - 60_000,
      push: { plugin: "lol", pluginName: "英雄联盟", trigger: "augment-pick", title: "海克斯三选一", key, line: { cells }, said: "中间那个" },
    });
    // 更早的几轮：每轮 2 秒，卡片均匀插在里面
    const older: unknown[] = [];
    const every = history.cards ? Math.floor(history.turns / history.cards) : 0;
    for (let i = 0; i < history.turns; i += 1) {
      const at = T - 3_000_000 + i * 2_000;
      if (every && i % every === every - 1 && older.filter((m) => (m as { push?: unknown }).push).length < history.cards) {
        older.push({ role: "notice", text: "英雄联盟 推送：开局战绩", atMs: at,
          push: { plugin: "lol", pluginName: "英雄联盟", trigger: "opening", title: "开局战绩", key: `opening:h${i}`,
            card: { title: "开局战绩", ui: { uri: "ui://kotone/lol/match" }, structuredContent: sampleMatch() } } });
      } else {
        older.push({ role: "user", text: `第 ${i} 句`, source: "voice", atMs: at }, { role: "assistant", text: `好的，第 ${i} 句。`, atMs: at + 1_000 });
      }
    }
    const conversation = {
      version: 1, id: "c1", title: "这局", createdAtMs: T - 3_000_000, updatedAtMs: T,
      messages: [
        ...older,
        { role: "user", text: "在吗", source: "voice", atMs: T - 600_000 },
        { role: "assistant", text: "在的。", atMs: T - 599_000 },
        line("augment:1", [{ text: "可选", tone: "ok" }, { text: "首选", tone: "good" }, { text: "可刷新", tone: "bad" }]),
        line("augment:2", [{ text: "首选", tone: "good" }, { text: "可选", tone: "ok" }, { text: "可选", tone: "ok" }]),
        opening(),
      ],
    };
    // i18n-ignore-end
    const bridge = {
      calls: [] as { command: string; args?: Record<string, unknown> }[],
      opening, line, conversation,
      async view(view: Record<string, unknown>) {
        await emit("kotone://floating", { shown: true, her: false, lines: [], mini: null, since: T, ring: null, corner: "bottom-right", maxHeight: 420, ...view });
      },
      async her(snapshot: Record<string, unknown>) {
        await emit("kotone://bubble", { heard: "", askSeconds: null, askStartedMs: null, corner: "bottom-right", label: "", text: "", ...snapshot });
      },
      async push(event: unknown) { await emit("kotone://push", event); },
      async agent(event: unknown) { await emit("kotone://agent-event", { conversationId: "c1", event }); },
      async setCardMode(mode: "full" | "summary") {
        const next = await browser.updateSettings({ output: { bubble: { cardMode: mode } } });
        await emit("kotone://settings-changed", structuredClone(next));
      },
    };
    Object.assign(window, { floatingTest: bridge });
    mockWindows("floating");
    mockIPC(async (command, args) => {
      const a = (args ?? {}) as Record<string, never>;
      if (command.startsWith("floating_") || ["auto_card_open", "agent_send", "assistant_call"].includes(command)) bridge.calls.push({ command, args: a });
      switch (command) {
        case "floating_current": return null;
        case "bubble_snapshot": return null;
        case "agent_state": return { current: "c1", running: null, conversations: [], notReadyReason: null, permissions: { mode: "default", rules: {} } };
        case "agent_conversation": return (a as { id: string }).id === "c1" ? structuredClone(conversation) : null;
        case "agent_held_cards": return [];
        case "agent_send": return { status: "started", conversationId: "c1" };
        case "assistant_call": return null;
        case "hearing_status": return { ready: true, phase: "unloaded", restartNeeded: false, engineId: "fixture", engineName: "fixture",
          modelId: "fixture", interactionMode: "dictation", stage: null, asrLocal: false, error: null };
        case "plugins_list": return plugins.listPlugins();
        case "plugin_app": return plugins.pluginApp((a as { uri: string }).uri);
        case "plugin_resource": return plugins.pluginResource((a as { plugin: string }).plugin, (a as { uri: string }).uri);
        case "plugin_call": return plugins.pluginCall((a as { plugin: string }).plugin, (a as { tool: string }).tool, (a as { arguments: Record<string, unknown> }).arguments);
      }
      if (command.startsWith("plugin:") || command.startsWith("floating_") || command === "auto_card_open") return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      const fn = (browser as Record<string, unknown>)[method];
      return typeof fn === "function" ? (fn as () => unknown)() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  }, { T, OPENING, history, cardMode });
  await expect(page.getByTestId("floating")).toBeAttached();
}

const calls = (page: Page, command: string) =>
  page.evaluate((command) => window.floatingTest.calls.filter((c) => c.command === command).map((c) => c.args ?? {}), command);
/** 最后一次报上去的大小（版本、宽、高、是不是小窗）。 */
const lastLayout = async (page: Page) =>
  (await calls(page, "floating_layout")).at(-1) as
    { revision: number; width: number; height: number; mini: boolean; boxes: [number, number, number, number][] } | undefined;
/** 点 (x, y)（相对整块内容的左上角）落在报上去的哪一块挡鼠标的地方里（-1 = 都不在：透明，点得到下面的游戏）。 */
const hitAt = (boxes: [number, number, number, number][], x: number, y: number) =>
  boxes.findIndex(([bx, by, w, h]) => bx <= x && x < bx + w && by <= y && y < by + h);
const ringLeft = async (page: Page) => Number(await page.getByTestId("floating-ring").getAttribute("data-left"));

test("the rule: bubble for simple things (push lines and her line together), the mini chat for popped cards, tool calls, long answers and more than one reply; fresh turns; the ring", async ({ page }) => {
  await blank(page);
  const results = await page.evaluate(async () => {
    const { floatingShape, freshTurns, complexTurn, ringFraction, bubbleLines, LONG_TEXT, BUBBLE_LINES } = await import("/src/routes/floating/shape.ts");
    const { buildTurns } = await import("/src/lib/agentChat/timeline.ts");
    type Msg = Parameters<typeof buildTurns>[0][number];
    const since = 1_000_000;
    // i18n-ignore-start：示例对话
    const her = (phase: string, text = "") => ({ revision: 1, phase, label: "", text, heard: "", askSeconds: null, askStartedMs: null, corner: "bottom-right" }) as never;
    const ask = (at: number): Msg => ({ role: "user", text: "放首歌", source: "voice", atMs: at });
    const say = (at: number, text: string, written = ""): Msg => ({ role: "assistant", text: "", atMs: at,
      toolCalls: [{ id: `s${at}`, name: "say", arguments: JSON.stringify({ text, written }) }] });
    const tool = (at: number, name: string): Msg => ({ role: "assistant", text: "", atMs: at, toolCalls: [{ id: `t${at}`, name, arguments: "{}" }] });
    const answer = (at: number, text: string): Msg => ({ role: "assistant", text, atMs: at });
    const card = (at: number): Msg[] => [tool(at, "lol.scout"), { role: "tool", callId: `t${at}`, name: "lol.scout", content: "{}", isError: false, untrusted: true, atMs: at + 1,
      display: { ui: { uri: "ui://kotone/lol/match" } } }];
    const push = (at: number, key: string, updatedAtMs?: number): Msg => ({ role: "notice", text: "推送", atMs: at,
      push: { plugin: "lol", pluginName: "英雄联盟", trigger: "t", title: "t", key, line: { cells: [{ text: "x" }] }, ...(updatedAtMs ? { updatedAtMs } : {}) } });
    const long = "队友说中路的人消失了，让你注意下路，对面打野刚刚在上路露过头，大概二十秒以后会到下路，先往塔下退一点，等你们中单过来再打。";
    // i18n-ignore-end
    const old = [ask(since - 600_000), answer(since - 599_000, "在的。")];
    // 推送的一行不管来了几条都不算（rc.14：信息类的给个气泡就行），只有弹出的卡片（popped）算
    const shape = (messages: Msg[], herSnap: unknown = null, popped = false, running = false) => {
      const turns = buildTurns(messages, null, running);
      return floatingShape({ popped, her: herSnap as never, fresh: freshTurns(turns, since, null) });
    };
    const lineOf = (id: string) => ({ id, plugin: "lol", pluginName: "英雄联盟", key: id, conversationId: "c1", cells: [{ text: id }], untilDone: false }); // i18n-ignore
    const turnsOf = (messages: Msg[]) => buildTurns(messages, null, false);
    return {
      longIsLong: [...long].length > LONG_TEXT,
      listening: shape(old, her("listening")),
      short: shape([...old, ask(since + 1_000), say(since + 2_000, "好的。")], her("speaking", "好的。")),
      longSpoken: shape([...old, ask(since + 1_000)], her("speaking", long)),
      longInTurn: shape([...old, ask(since + 1_000), say(since + 2_000, long)]),
      written: shape([...old, ask(since + 1_000), say(since + 2_000, "好了。", "1. 无尽之刃\n2. 疾射火炮")]),
      toolCall: shape([...old, ask(since + 1_000), tool(since + 2_000, "music.play"), say(since + 3_000, "放了。")]),
      narration: shape([...old, ask(since + 1_000), tool(since + 2_000, "danmaku"), tool(since + 2_500, "reply.ask")]),
      shortText: shape([...old, ask(since + 1_000), answer(since + 2_000, "好的，马上。")]),
      longText: shape([...old, ask(since + 1_000), answer(since + 2_000, long)]),
      multiLine: shape([...old, ask(since + 1_000), answer(since + 2_000, "一\n二")]),
      toolCard: shape([...old, ask(since + 1_000), ...card(since + 2_000)]),
      oldToolCallIgnored: shape([...old, tool(since - 500_000, "music.play"), ask(since + 1_000)], her("thinking")),
      popped: shape(old, null, true),
      poppedWithLines: shape([...old, push(since - 100, "a"), push(since + 100, "b")], her("speaking", "好的。"), true),
      oneLine: shape([...old, push(since - 100, "lv6")]),
      herAndLine: shape([...old, push(since - 100, "lv6")], her("speaking", "好的。")),
      twoLines: shape([...old, push(since - 100, "a"), push(since + 100, "b")]),
      threeLinesAndHer: shape([...old, push(since + 100, "a"), push(since + 200, "b"), push(since + 300, "c"), ask(since + 1_000),
        say(since + 2_000, "好的。")], her("speaking", "好的。")),
      twoTalks: shape([...old, ask(since + 1_000), say(since + 2_000, "好的。"), ask(since + 9_000)], her("listening")),
      bubbleLines: [BUBBLE_LINES, bubbleLines(["a", "b", "c", "d"].map(lineOf)).map((l) => l.id), bubbleLines([lineOf("a")]).length],
      fresh: freshTurns(turnsOf([...old, push(since - 1_500, "slack"), push(since - 5_000, "stale"), push(since - 900_000, "updated", since + 3_000),
        push(since - 900_000, "focus")]), since, "lol:focus").map((t) => t.push?.key),
      activeFresh: freshTurns(buildTurns(old, null, true), since, null).length,
      notShown: freshTurns(turnsOf(old), 0, null).length,
      complexOld: complexTurn(turnsOf([ask(1), tool(2, "game.look")])[0]),
      ring: [
        ringFraction({ totalMs: 6_000, leftMs: 6_000, running: true, atMs: 0 }, 3_000),
        ringFraction({ totalMs: 6_000, leftMs: 3_000, running: false, atMs: 0 }, 99_000),
        ringFraction({ totalMs: 6_000, leftMs: 1_000, running: true, atMs: 0 }, 5_000),
        ringFraction(null, 0),
      ],
    };
  });
  expect(results).toEqual({
    longIsLong: true,
    listening: "bubble", short: "bubble", longSpoken: "mini", longInTurn: "mini", written: "mini", toolCall: "mini",
    narration: "bubble", shortText: "bubble", longText: "mini", multiLine: "mini", toolCard: "mini", oldToolCallIgnored: "bubble",
    popped: "mini", poppedWithLines: "mini", oneLine: "bubble", herAndLine: "bubble", twoLines: "bubble", threeLinesAndHer: "bubble",
    twoTalks: "mini", bubbleLines: [3, ["b", "c", "d"], 1],
    fresh: ["slack", "updated", "focus"], activeFresh: 1, notShown: 0, complexOld: true,
    ring: [0.5, 0.5, 0, 1],
  });
});

test("bubble: her avatar in the corner and her line listening → thinking → speaking → asking → error; a stale snapshot is ignored; size and shape are reported", async ({ page }) => {
  await open(page, { width: 400, height: 160 });
  const floating = page.getByTestId("floating");
  await expect(floating).toHaveAttribute("data-mode", "hidden");
  await expect(page.getByTestId("floating-avatar")).toHaveCount(0);
  await page.evaluate(() => window.floatingTest.view({ revision: 1, her: true, since: Date.now(),
    ring: { totalMs: 6_000, leftMs: 6_000, running: false, atMs: Date.now() } }));
  // i18n-ignore-start：示例
  const steps: [string, Record<string, unknown>, string | null][] = [
    ["listening", { revision: 1, phase: "listening", label: "在听…", heard: "帮我看看队友说了" }, "“帮我看看队友说了”"],
    ["thinking", { revision: 2, phase: "thinking", label: "正在看屏幕", text: "帮我看看队友说了什么" }, "“帮我看看队友说了什么”"],
    ["speaking", { revision: 3, phase: "speaking", label: "琴音", text: "队友说中路的人消失了，注意下路。" }, "队友说中路的人消失了，注意下路。"],
    ["asking", { revision: 4, phase: "asking", label: "等你回答", text: "要我帮你回一句“马上来”吗？", askSeconds: 8, askStartedMs: Date.now() }, "要我帮你回一句“马上来”吗？"],
    ["error", { revision: 5, phase: "error", label: "出错了", text: "AI 连接没响应，检查一下网络或 API Key。" }, "AI 连接没响应，检查一下网络或 API Key。"],
  ];
  // i18n-ignore-end
  for (const [phase, snap, text] of steps) {
    await page.evaluate((s) => window.floatingTest.her(s), snap);
    await expect(page.getByRole("status")).toHaveAttribute("data-phase", phase);
    await expect(page.getByTestId("floating-avatar")).toHaveAttribute("data-phase", phase);
    await expect(page.getByTestId("companion-label")).toHaveText(String(snap.label));
    if (text) await expect(page.getByTestId("companion-text")).toHaveText(text);
  }
  await expect(floating).toHaveAttribute("data-mode", "bubble");
  // 迟到的旧序号不覆盖新内容
  await page.evaluate(() => window.floatingTest.her({ revision: 2, phase: "thinking", label: "在想…" })); // i18n-ignore
  await expect(page.getByRole("status")).toHaveAttribute("data-phase", "error");
  // 量好的大小报给后端：版本对得上、说的是气泡，大小就是那一块（窗口跟着内容走）
  await expect.poll(async () => (await lastLayout(page))?.revision).toBe(1);
  expect((await lastLayout(page))?.mini).toBe(false);
  const box = await floating.boundingBox();
  const layout = await lastLayout(page);
  expect(Math.abs((layout?.width ?? 0) - (box?.width ?? 0))).toBeLessThanOrEqual(1);
  expect(Math.abs((layout?.height ?? 0) - (box?.height ?? 0))).toBeLessThanOrEqual(1);
  expect(layout?.width).toBeLessThanOrEqual(400);
  // 右下角：头像在右边、贴着窗口的右下（等出场动画放大完）
  await expect.poll(async () => {
    const avatar = await page.getByTestId("floating-avatar").boundingBox();
    return avatar ? Math.round(Math.max(400 - (avatar.x + avatar.width), 160 - (avatar.y + avatar.height))) : 999;
  }).toBeLessThanOrEqual(8);
  // 她说完了，那边收起（快照变成 hidden）：后端还留着她那一行时接着画最后那句
  await page.evaluate(() => window.floatingTest.her({ revision: 6, phase: "hidden" }));
  await expect(page.getByRole("status")).toHaveAttribute("data-phase", "error");
  // 后端说收起：什么都不画
  await page.evaluate(() => window.floatingTest.view({ revision: 2, shown: false, her: false }));
  await expect(page.getByRole("status")).toHaveCount(0);
  await expect(page.getByTestId("floating-avatar")).toHaveCount(0);
  await expect(floating).toHaveAttribute("data-mode", "hidden");
});

test("bubble: an automation listening (ADR 056 phase 4) says who is listening, shows what is heard, and its bars follow the volume; her listening keeps the animation", async ({ page }) => {
  await open(page, { width: 400, height: 160 });
  await page.evaluate(() => window.floatingTest.view({ revision: 1, her: true, since: Date.now(), ring: null }));
  // i18n-ignore-start：示例
  await page.evaluate(() => window.floatingTest.her({ revision: 1, phase: "listening", label: "自动化：语音输入 · 在听…",
    heard: "对面打野", listener: "自动化：语音输入" }));
  await expect(page.getByTestId("companion-label")).toHaveText("自动化：语音输入 · 在听…");
  await expect(page.getByTestId("companion-text")).toHaveText("“对面打野”");
  // i18n-ignore-end
  const bars = page.getByTestId("listen-level");
  await expect(bars).toHaveAttribute("data-level", "0");
  // 音量（地基直接发的 kotone://hearing/level）：竖条跟着变
  await expect.poll(async () => {
    await page.evaluate(async () => {
      const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
      await emit("kotone://hearing/level", { rms: 0.1 });
    });
    return bars.getAttribute("data-level");
  }).toBe("0.1");
  // 她在听：照旧是动画的竖条，不画音量
  await page.evaluate(() => window.floatingTest.her({ revision: 2, phase: "listening", label: "在听…" })); // i18n-ignore
  await expect(page.getByRole("status")).toHaveAttribute("data-phase", "listening");
  await expect(page.getByTestId("listen-level")).toHaveCount(0);
});

test("bubble: voice input (ADR 070 phase 2) goes 语音输入 · 在听 → 润色中 → 发送中 → 发出去了 in one place; a failed send says why", async ({ page }) => {
  await open(page, { width: 400, height: 160 });
  await page.evaluate(() => window.floatingTest.view({ revision: 1, her: true, since: Date.now(), ring: null }));
  // i18n-ignore-start：后端 bubble.rs 给的状态行（插件带的自动化写它自己的名字），测试里照它的样子
  const steps: [Record<string, unknown>, string, string | null][] = [
    [{ revision: 1, phase: "listening", label: "语音输入 · 在听…", heard: "傻逼别送了", listener: "语音输入" },
      "语音输入 · 在听…", "“傻逼别送了”"],
    [{ revision: 2, phase: "thinking", label: "语音输入 · 润色中…", text: "", listener: "语音输入" }, "语音输入 · 润色中…", null],
    [{ revision: 3, phase: "thinking", label: "语音输入 · 发送中…", text: "**别送了", listener: "语音输入" },
      "语音输入 · 发送中…", "“**别送了”"],
    [{ revision: 4, phase: "note", label: "语音输入 · 发出去了", text: "**别送了", listener: "语音输入" },
      "语音输入 · 发出去了", "**别送了"],
    [{ revision: 5, phase: "error", label: "语音输入 · 没发出去", text: "游戏不在前台", listener: "语音输入" },
      "语音输入 · 没发出去", "游戏不在前台"],
  ];
  // i18n-ignore-end
  for (const [snap, label, text] of steps) {
    await page.evaluate((s) => window.floatingTest.her(s as never), snap);
    await expect(page.getByRole("status")).toHaveAttribute("data-phase", snap.phase as string);
    await expect(page.getByTestId("companion-label")).toHaveText(label);
    if (text === null) await expect(page.getByTestId("companion-text")).toHaveCount(0);
    else await expect(page.getByTestId("companion-text")).toHaveText(text);
  }
});

test("bubble: one push line; the ring runs, hovering stops it and tells the backend, the backend hides it when the ring completes; click opens Kotone, × and drag go to the backend", async ({ page }) => {
  await open(page, { width: 440, height: 160 });
  await page.evaluate(() => window.floatingTest.view({
    revision: 3, since: Date.now(), ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [{ id: "lol:augment:1", plugin: "lol", pluginName: "英雄联盟", key: "augment:1", conversationId: "c1", untilDone: false, // i18n-ignore
      cells: [{ text: "可选", tone: "ok" }, { text: "首选", tone: "good" }, { text: "可刷新", tone: "bad" }] }], // i18n-ignore
  }));
  const line = page.getByTestId("floating-line");
  await expect(line).toHaveAttribute("data-id", "lol:augment:1");
  await expect(line.getByTestId("floating-cell")).toHaveText(["可选", "首选", "可刷新"]);
  expect(await line.getByTestId("floating-cell").evaluateAll((cells) => cells.map((c) => c.getAttribute("data-tone")))).toEqual(["ok", "good", "bad"]);
  await expect(page.getByTestId("floating")).toHaveAttribute("data-mode", "bubble");
  await expect(page.getByTestId("floating-avatar")).toBeVisible();
  // 进度条在走
  const ring = page.getByTestId("floating-ring");
  await expect(ring).toHaveAttribute("data-running", "true");
  await expect.poll(() => ringLeft(page)).toBeLessThan(0.95);
  await screenshot(page.getByTestId("floating"), { path: shot("floating-bubble"), omitBackground: true });

  // 鼠标停上去：这里先停住，告诉后端
  await line.hover();
  await expect.poll(async () => (await calls(page, "floating_hover")).at(-1)).toEqual({ inside: true });
  await expect(ring).toHaveAttribute("data-running", "false");
  const held = await ringLeft(page);
  await page.waitForTimeout(400);
  expect(await ringLeft(page)).toBe(held);
  // 点这一行：打开 Kotone、定位到这一条；按下就交给后端拖（只是点一下后端不动它）
  await line.click();
  await expect.poll(() => calls(page, "auto_card_open")).toEqual([{ conversationId: "c1", key: "augment:1" }]);
  expect((await calls(page, "floating_drag")).length).toBeGreaterThanOrEqual(1);
  // ×：交给后端收起
  await page.getByTestId("floating-close").click();
  await expect.poll(() => calls(page, "floating_close")).toHaveLength(1);
  expect(await calls(page, "auto_card_open")).toHaveLength(1);
  // 鼠标移开：告诉后端，接着走（后端那一版：至少还剩 2 秒）
  await page.mouse.move(-10, -10);
  await expect.poll(async () => (await calls(page, "floating_hover")).at(-1)).toEqual({ inside: false });
  await page.evaluate(() => window.floatingTest.view({ revision: 4, since: Date.now() - 5_000,
    ring: { totalMs: 6_000, leftMs: 900, running: true, atMs: Date.now() },
    lines: [{ id: "lol:augment:1", plugin: "lol", pluginName: "英雄联盟", key: "augment:1", conversationId: "c1", untilDone: false, cells: [{ text: "首选", tone: "good" }] }] })); // i18n-ignore
  await expect(ring).toHaveAttribute("data-running", "true");
  await expect.poll(() => ringLeft(page)).toBe(0);
  // 走完了：后端整个收起
  await page.evaluate(() => window.floatingTest.view({ revision: 5, shown: false, ring: null }));
  await expect(page.getByTestId("floating-avatar")).toHaveCount(0);
  await expect(page.getByTestId("floating-line")).toHaveCount(0);
});

// 在 summary 模式下：带 `tone` 的卡片摘要按语义色上色；在默认 full 模式下卡片左边一道同样按语义色上色。
test("mini chat: a toned card's summary is colored in summary mode; an untoned one is not", async ({ page }) => {
  await open(page, undefined, undefined, "summary");
  await page.evaluate(() => window.floatingTest.view({
    revision: 10, maxHeight: 360, ring: { totalMs: 10_000, leftMs: 10_000, running: true, atMs: Date.now() },
    mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" },
  }));
  const card = page.locator('[data-testid="floating-turn"][data-push="lol:opening:9100000"] [data-testid="plugin-card"]');
  const summary = card.getByTestId("plugin-card-summary");
  await expect(summary).toHaveText("对面：寒冰 5 连败。还在查 1 人");
  await expect(summary).toHaveAttribute("data-tone", "");
  await expect(summary).not.toHaveClass(/text-(success|warning|info)/);
  await page.evaluate(async (OPENING) => {
    const t = window.floatingTest;
    const message = t.opening("改过的名字") as { push: Record<string, unknown> }; // i18n-ignore
    message.push.tone = "good";
    await t.push({ kind: "updated", conversationId: "c1", plugin: "lol", trigger: "opening", key: OPENING, held: false, alert: false, message });
  }, OPENING);
  await expect(summary).toHaveText("我方：改过的名字 3 连胜");
  await expect(summary).toHaveAttribute("data-tone", "good");
  await expect(summary).toHaveClass(/text-success/);
  await expect(card).toHaveClass(/border-l-success/);
});

// 默认 full 模式：小窗展开时直接渲染完整紧凑卡片（iframe），原地更新推送到 App 不重载，切到 summary 模式或小窗收起时卸载 iframe；点卡头打开完整「这局」。
test("mini chat: a popped card shows recent turns, renders full card by default, updates in place, switches to summary, unmounts on hide, and opens the full match", async ({ page }) => {
  await open(page);
  await page.evaluate(() => window.floatingTest.view({
    revision: 10, maxHeight: 360, ring: { totalMs: 10_000, leftMs: 10_000, running: true, atMs: Date.now() },
    mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" },
  }));
  const mini = page.getByTestId("floating-mini");
  await expect(mini).toBeVisible();
  await expect(page.getByTestId("floating")).toHaveAttribute("data-mode", "mini");
  await expect(page.getByTestId("floating")).toHaveAttribute("data-unfolded", "true");
  await expect(page.getByTestId("floating-avatar")).toBeVisible();
  const turns = page.getByTestId("floating-turn");
  await expect(turns).toHaveCount(4);
  expect(await turns.evaluateAll((els) => els.map((e) => e.getAttribute("data-push")))).toEqual(["", "lol:augment:1", "lol:augment:2", `lol:${OPENING}`]);
  // 聊天页的组件：玩家的话、她的回答、推送的一行（三格带颜色）、卡片
  await expect(mini.getByTestId("agent-user-message")).toHaveText("在吗");
  await expect(mini.getByTestId("agent-answer")).toHaveText("在的。");
  await expect(turns.nth(1).getByTestId("push-cell")).toHaveText(["可选", "首选", "可刷新"]);
  const card = turns.nth(3);
  await expect(card.getByTestId("push-title")).toHaveText("开局战绩");
  // 以前对话里记着的旧地址：第 4 步 8d-2b 起英雄联盟走插件桥，照插件的 OLD_PAGES 改成现在的
  const matchCard = card.locator('[data-testid="plugin-card"][data-uri="ui://lol/match"]');
  await expect(matchCard).toBeVisible();
  // 默认 full 模式：小窗展开时渲染插件卡片的紧凑视图（MCP App iframe）
  await expect(matchCard.getByTestId("plugin-card-open")).toContainText("开局战绩");
  await expect(matchCard.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await expect.poll(() => page.frames().some((f) => /\/app\/lol\/match$/.test(f.url())), { timeout: 15_000 }).toBe(true);
  const app = page.frames().find((f) => /\/app\/lol\/match$/.test(f.url()))!;
  await expect(matchCard.getByTestId("plugin-card-summary")).toHaveCount(0);
  // 紧凑样子：没有每一轮上面的小头像和名字、没有页脚
  await expect(mini.getByTestId("kotone-avatar")).toHaveCount(0);
  await expect(mini.getByTestId("agent-turn-footer")).toHaveCount(0);
  // 报上去的是小窗
  await expect.poll(async () => (await lastLayout(page))?.mini).toBe(true);

  // 高度跟着这一次来的那张卡片走，最高 360 - 上面那一行和边框；它从上面开始看（更早的往回翻）
  const list = page.getByTestId("floating-list");
  await expect.poll(async () => (await list.boundingBox())?.height ?? 0).toBeGreaterThan(72);
  expect((await list.boundingBox())!.height).toBeLessThanOrEqual(360 - 34 + 1);
  // 往回翻：滚轮（往前 / 往后翻的按钮去掉了：滚轮在不可聚焦的小窗里收得到，rc.10 真机、rc.14 试玩）
  await list.hover();
  await page.mouse.wheel(0, -2_000);
  await expect.poll(() => list.evaluate((el) => el.scrollTop)).toBe(0);
  await expect(turns.nth(0)).toBeInViewport();
  await expect(page.getByTestId("floating-older")).toHaveCount(0);
  await expect(page.getByTestId("floating-newer")).toHaveCount(0);

  // 同一个 key 再推一次：原地更新，iframe 收到新数据不重载，位置不动、不多一张
  await app.evaluate(() => { (window as unknown as { __mark: number }).__mark = 77; });
  await page.evaluate(async (OPENING) => {
    const t = window.floatingTest;
    await t.push({ kind: "updated", conversationId: "c1", plugin: "lol", trigger: "opening", key: OPENING, held: false, alert: false, message: t.opening("改过的名字") }); // i18n-ignore
  }, OPENING);
  await expect(app.locator("body")).toContainText("改过的名字", { timeout: 10_000 });
  expect(await app.evaluate(() => (window as unknown as { __mark?: number }).__mark)).toBe(77);
  await expect(turns).toHaveCount(4);
  expect(await turns.evaluateAll((els) => els.map((e) => e.getAttribute("data-push")))).toEqual(["", "lol:augment:1", "lol:augment:2", `lol:${OPENING}`]);
  // 切到 summary 模式：卸载 iframe，改为仅显示摘要
  await page.evaluate(() => window.floatingTest.setCardMode("summary"));
  await expect(matchCard.getByTestId("mcp-app-frame")).toHaveCount(0);
  await expect(matchCard.getByTestId("plugin-card-summary")).toHaveText("我方：改过的名字 3 连胜");
  // 切回 full 模式后滚回卡片位置，重新挂载并加载紧凑视图
  await page.evaluate(() => window.floatingTest.setCardMode("full"));
  await card.scrollIntoViewIfNeeded();
  await expect(matchCard.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  // 新的一条推送：放在最后面
  await page.evaluate(async () => {
    const t = window.floatingTest;
    await t.push({ kind: "posted", conversationId: "c1", plugin: "lol", trigger: "augment-pick", key: "augment:3", held: true, alert: false,
      message: t.line("augment:3", [{ text: "首选", tone: "good" }]) }); // i18n-ignore
  });
  await expect(turns).toHaveCount(5);
  await expect(turns.nth(4)).toHaveAttribute("data-push", "lol:augment:3");
  await card.scrollIntoViewIfNeeded();
  await screenshot(page.getByTestId("floating"), { path: shot("floating-mini-card"), omitBackground: true });

  // 开局战绩的卡头和小窗展开按钮都直接打开完整的「这局」
  await card.getByTestId("plugin-card-open").click();
  const openMatch = { conversationId: "c1", key: OPENING, card: "ui://kotone/lol/match" };
  await expect.poll(() => calls(page, "auto_card_open")).toEqual([openMatch]);
  await page.getByTestId("floating-open").click();
  await expect.poll(() => calls(page, "auto_card_open")).toEqual([openMatch, openMatch]);
  await page.getByTestId("floating-close").click();
  await expect.poll(() => calls(page, "floating_close")).toHaveLength(1);
  // 小窗 360 + 头像 56 - 重叠的 18 + 两边 8。
  await expect.poll(async () => (await lastLayout(page))?.width).toBe(414);
  // 挡鼠标的只有两块：小窗、右下角的头像（各带着阴影那 8）；头像上面那一条透明的不挡（窗口只留这两块，点得到下面的游戏）
  const layout = (await lastLayout(page))!;
  expect(layout.boxes).toHaveLength(2);
  const [rootBox, miniBox, avatarBox] = await Promise.all([
    page.getByTestId("floating").boundingBox(), mini.boundingBox(), page.getByTestId("floating-avatar").boundingBox()]);
  const rel = (b: { x: number; y: number; width: number; height: number }, fx: number, fy: number) =>
    [b.x - rootBox!.x + b.width * fx, b.y - rootBox!.y + b.height * fy] as const;
  expect(hitAt(layout.boxes, ...rel(miniBox!, 0.5, 0.5))).toBeGreaterThanOrEqual(0);
  expect(hitAt(layout.boxes, ...rel(avatarBox!, 0.5, 0.5))).toBeGreaterThanOrEqual(0);
  expect(hitAt(layout.boxes, ...rel(miniBox!, 0.02, 0.02))).toBeGreaterThanOrEqual(0);
  expect(layout.height - avatarBox!.height).toBeGreaterThan(100);
  const strip = rel(avatarBox!, 0.5, 0);
  expect(hitAt(layout.boxes, strip[0], strip[1] - 40)).toBe(-1);
  expect(hitAt(layout.boxes, strip[0], 4)).toBe(-1);
  // 隐藏小窗：卸载卡片 iframe，避免后台常驻内存
  await page.evaluate(() => window.floatingTest.view({ revision: 11, shown: false, ring: null }));
  await expect(page.getByTestId("floating-mini")).toHaveCount(0);
  await expect(page.locator("iframe")).toHaveCount(0);
});

test("the bubble folds into the avatar before the mini unfolds; the composer sends to that chat and takes focus only on request", async ({ page }) => {
  await open(page);
  const floating = page.getByTestId("floating");
  await page.evaluate(() => window.floatingTest.view({
    revision: 1,
    lines: [{ id: "lol:enemy-6", plugin: "lol", pluginName: "英雄联盟", key: "enemy-6", conversationId: "c1", untilDone: false,
      cells: [{ text: "对面艾希" }, { text: "6 级了，有大招" }] }], // i18n-ignore
  }));
  await expect(floating).toHaveAttribute("data-surface", "bubble");
  await expect(floating).toHaveAttribute("data-unfolded", "true");
  await floating.evaluate((el) => {
    const stages: string[] = [];
    const capture = () => {
      const stage = `${el.dataset.surface}:${el.dataset.unfolded}`;
      if (stages.at(-1) !== stage) stages.push(stage);
    };
    capture();
    new MutationObserver(capture).observe(el, { attributes: true, attributeFilter: ["data-surface", "data-unfolded"] });
    Object.assign(window.floatingTest, { stages });
  });
  await page.evaluate(() => window.floatingTest.view({ revision: 2, mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" } }));
  const input = page.getByTestId("floating-composer-input");
  const mic = page.getByTestId("floating-composer-mic");
  const send = page.getByTestId("floating-composer-send");
  await expect(floating).toHaveAttribute("data-surface", "mini");
  await expect(floating).toHaveAttribute("data-unfolded", "true");
  const stages = await page.evaluate(() => (window.floatingTest as Bridge & { stages: string[] }).stages);
  expect(stages).toEqual(["bubble:true", "bubble:false", "mini:false", "mini:true"]);
  await expect(input).toBeVisible();
  await expect(input).not.toBeFocused();
  await expect(mic).toBeEnabled();
  await expect(send).toHaveCount(0);
  expect(await calls(page, "floating_input_focus")).toEqual([]);

  await mic.click();
  await expect.poll(() => calls(page, "assistant_call")).toHaveLength(1);
  expect(await calls(page, "floating_input_focus")).toEqual([]);
  await input.click();
  await expect.poll(() => calls(page, "floating_input_focus")).toEqual([{ active: true }]);
  await input.fill("看看我的战绩"); // i18n-ignore
  await expect(send).toBeVisible();
  await input.dispatchEvent("keydown", { key: "Enter", isComposing: true, bubbles: true, cancelable: true });
  expect(await calls(page, "agent_send")).toEqual([]);
  await input.press("Enter");
  await expect.poll(() => calls(page, "agent_send")).toEqual([{ text: "看看我的战绩", conversationId: "c1" }]); // i18n-ignore
  await expect(input).toHaveValue("");
  await input.press("Escape");
  await expect.poll(async () => (await calls(page, "floating_input_focus")).at(-1)).toEqual({ active: false });

  await page.evaluate(() => window.floatingTest.view({ revision: 3, shown: false }));
  await expect(floating).toHaveAttribute("data-unfolded", "false");
  await expect(page.getByTestId("floating-avatar")).toHaveCount(0);
  await expect.poll(() => lastLayout(page)).toMatchObject({ revision: 3, boxes: [] });

  await page.evaluate(() => window.floatingTest.view({
    revision: 4, corner: "bottom-left", mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" },
  }));
  await expect.poll(async () => {
    const [avatar, button] = await Promise.all([page.getByTestId("floating-avatar").boundingBox(), mic.boundingBox()]);
    return avatar && button ? button.x - (avatar.x + avatar.width) : -1;
  }).toBeGreaterThanOrEqual(6);
  await page.evaluate(() => window.floatingTest.view({
    revision: 5, corner: "top-right", mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" },
  }));
  await input.fill("draft for c1");
  await page.evaluate(() => window.floatingTest.view({
    revision: 6, mini: { conversationId: "c1", focus: "lol:augment:1", key: "augment:1" },
  }));
  await expect(page.getByTestId("floating-mini")).toHaveAttribute("data-focus", "lol:augment:1");
  await expect(input).toHaveValue("draft for c1");
  await page.evaluate(() => window.floatingTest.view({
    revision: 7, mini: { conversationId: "c2", focus: "lol:augment:2", key: "augment:2" },
  }));
  await expect(page.getByTestId("floating-mini")).toHaveAttribute("data-focus", "lol:augment:2");
  await expect(input).toHaveValue("");
  await expect(input).not.toBeFocused();
  await expect(send).toHaveCount(0);
  await expect.poll(async () => (await calls(page, "floating_input_focus")).at(-1)).toEqual({ active: false });
  await page.getByTestId("floating-close").click();
  await expect.poll(() => calls(page, "floating_close")).toHaveLength(1);
});

test("bubble: a one-cell push line (an interpreter translation, up to 40 characters) wraps inside 360 px; a line of several cells stays on one row; the hit boxes are the avatar and the bubble", async ({ page }) => {
  await open(page, { width: 460, height: 200 });
  // i18n-ignore-start：示例
  const long = "队友说他们的打野刚刚从上路的河道绕到了我们的蓝区，小心中路那边的视野，先别压线。";
  // i18n-ignore-end
  await page.evaluate((text) => window.floatingTest.view({
    revision: 21, since: Date.now(), ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [{ id: "interpreter:lines:1", plugin: "interpreter", pluginName: "同传", key: "lines:1", conversationId: "c1", untilDone: false, // i18n-ignore
      cells: [{ text }] }],
  }), long);
  const line = page.getByTestId("floating-line");
  const cell = line.getByTestId("floating-cell");
  await expect(cell).toHaveText(long);
  await expect.poll(() => line.evaluate((el) => getComputedStyle(el.parentElement!).transform)).toBe("none");
  const one = await line.boundingBox();
  expect(one!.width).toBeLessThanOrEqual(360);
  // 折成了几行：比一行高（一行 18 + 上下 2 = 22）、整句都在框里（没有横着溢出）
  expect((await cell.boundingBox())!.height).toBeGreaterThanOrEqual(2 * 18 + 4);
  expect(await line.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  await expect.poll(async () => (await lastLayout(page))?.revision).toBe(21);
  const layout = (await lastLayout(page))!;
  expect(layout.mini).toBe(false);
  expect(layout.width).toBeLessThanOrEqual(360 + 56 - 18 + 16);
  expect(layout.boxes).toHaveLength(2);
  await screenshot(page.getByTestId("floating"), { path: shot("floating-bubble-wrapped"), omitBackground: true });

  // 分了几格的一行：照旧一行，格子不折
  await page.evaluate(() => window.floatingTest.view({
    revision: 22, since: Date.now(), ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [{ id: "lol:lv6:1", plugin: "lol", pluginName: "英雄联盟", key: "lv6:1", conversationId: "c1", untilDone: false, // i18n-ignore
      cells: [{ text: "对面寒冰" }, { text: "6 级了，有大招" }] }], // i18n-ignore
  }));
  await expect(line.getByTestId("floating-cell")).toHaveText(["对面寒冰", "6 级了，有大招"]); // i18n-ignore
  const heights = await line.getByTestId("floating-cell").evaluateAll((cells) => cells.map((c) => c.getBoundingClientRect().height));
  for (const h of heights) expect(h).toBeLessThanOrEqual(24);
  const tops = await line.getByTestId("floating-cell").evaluateAll((cells) => cells.map((c) => Math.round(c.getBoundingClientRect().top)));
  expect(new Set(tops).size).toBe(1);
});

// ADR 061：卡片上写哪条自动化 / 哪个外部 Agent 发的（悬浮窗那一行只有它的名字写来源）；旧记录只写“自动化”。
test("bubble: a card line from an automation or an external Agent names it (自动化 · 名字), an old record just 自动化", async ({ page }) => {
  await open(page, { width: 460, height: 200 });
  // i18n-ignore-start：示例
  await page.evaluate(() => window.floatingTest.view({
    revision: 31, since: Date.now(), ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [
      { id: "automation:a-1:jungle", plugin: "automation", pluginName: "自动化 · 打野提醒", key: "a-1:jungle", conversationId: "c1", untilDone: false, cells: [{ text: "对面打野 6 级了" }] },
      { id: "external-agent:Claude:k", plugin: "external-agent", pluginName: "外部 Agent · Claude", key: "Claude:k", conversationId: "c1", untilDone: false, cells: [{ text: "查好了" }] },
      { id: "automation:run-1-1", plugin: "automation", pluginName: "自动化", key: "run-1-1", conversationId: "c1", untilDone: false, cells: [{ text: "买眼" }] },
    ],
  }));
  const lines = page.getByTestId("floating-line");
  await expect(lines).toHaveCount(3);
  // 问玩家（ask_player）在悬浮窗里也是一行，来源照问的那条自动化
  await page.evaluate(() => window.floatingTest.view({
    revision: 32, since: Date.now(), ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [{ id: "ask-player:ask-player-1", plugin: "ask-player", pluginName: "自动化 · 连败安慰", key: "ask-player-1", conversationId: "", untilDone: true, cells: [{ text: "问你：要不要放首歌？" }] }],
  }));
  await expect(lines).toHaveCount(1);
  await expect(lines.first()).toHaveAttribute("aria-label", "自动化 · 连败安慰的一行字");
  await expect(lines.first().getByTestId("floating-cell")).toHaveText("问你：要不要放首歌？");
  await page.evaluate(() => window.floatingTest.view({
    revision: 33, since: Date.now(), ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [
      { id: "automation:a-1:jungle", plugin: "automation", pluginName: "自动化 · 打野提醒", key: "a-1:jungle", conversationId: "c1", untilDone: false, cells: [{ text: "对面打野 6 级了" }] },
      { id: "external-agent:Claude:k", plugin: "external-agent", pluginName: "外部 Agent · Claude", key: "Claude:k", conversationId: "c1", untilDone: false, cells: [{ text: "查好了" }] },
      { id: "automation:run-1-1", plugin: "automation", pluginName: "自动化", key: "run-1-1", conversationId: "c1", untilDone: false, cells: [{ text: "买眼" }] },
    ],
  }));
  await expect(lines).toHaveCount(3);
  await expect(lines.nth(0)).toHaveAttribute("aria-label", "自动化 · 打野提醒的一行字");
  await expect(lines.nth(1)).toHaveAttribute("aria-label", "外部 Agent · Claude的一行字");
  await expect(lines.nth(2)).toHaveAttribute("aria-label", "自动化的一行字");
  // 她的后台的事放的卡片（第 4 步 6b：同传的“这局的同传”）：后端记成 companion / “伙伴”，悬浮窗里照界面用语写“她”
  await page.evaluate(() => window.floatingTest.view({
    revision: 34, since: Date.now(), ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [{ id: "companion:task-7:interpreter.match", plugin: "companion", pluginName: "伙伴", key: "task-7:interpreter.match", conversationId: "c1", untilDone: false, cells: [{ text: "左から来る。 · 他们从左边来" }] }],
  }));
  await expect(lines).toHaveCount(1);
  await expect(lines.first()).toHaveAttribute("aria-label", "她的一行字");
  await expect(lines.first().getByTestId("floating-cell")).toHaveText("左から来る。 · 他们从左边来");
  // i18n-ignore-end
});

test("mini chat: her voice turn starts as a bubble and switches to the mini chat when she uses a tool; it shows her turn like the chat page and stays a mini chat after she is done", async ({ page }) => {
  await open(page);
  const now = await page.evaluate(() => Date.now());
  await page.evaluate((now) => window.floatingTest.view({ revision: 20, her: true, since: now,
    ring: { totalMs: 6_000, leftMs: 6_000, running: false, atMs: now } }), now);
  await page.evaluate(() => window.floatingTest.her({ revision: 30, phase: "listening", label: "在听…", heard: "放首晴天" })); // i18n-ignore
  const floating = page.getByTestId("floating");
  await expect(floating).toHaveAttribute("data-mode", "bubble");
  await expect(page.getByTestId("floating-ring")).toHaveAttribute("data-running", "false");
  // 她这一轮：玩家的话记进对话，她开始想（还是气泡）
  await page.evaluate(async (now) => {
    const t = window.floatingTest;
    await t.agent({ kind: "appended", message: { role: "user", text: "放首晴天", source: "voice", atMs: now + 1_000 } }); // i18n-ignore
    await t.agent({ kind: "step", step: 1 });
    await t.her({ revision: 31, phase: "thinking", label: "在想…", text: "放首晴天" }); // i18n-ignore
  }, now);
  await expect(page.getByRole("status")).toHaveAttribute("data-phase", "thinking");
  await expect(floating).toHaveAttribute("data-mode", "bubble");
  // 用了工具：换成聊天小窗
  await page.evaluate(async (now) => {
    const t = window.floatingTest;
    await t.agent({ kind: "appended", message: { role: "assistant", text: "", atMs: now + 2_000,
      toolCalls: [{ id: "t1", name: "music.play", arguments: '{"query":"晴天"}' }] } }); // i18n-ignore
    await t.agent({ kind: "toolCall", call: { id: "t1", name: "music.play", arguments: '{"query":"晴天"}' } }); // i18n-ignore
  }, now);
  await expect(floating).toHaveAttribute("data-mode", "mini");
  const mini = page.getByTestId("floating-mini");
  const tool = mini.locator('[data-testid="agent-tool-card"][data-tool-name="music.play"]');
  await expect(tool).toBeVisible();
  await expect(mini.getByTestId("agent-user-message").last()).toHaveText("放首晴天");
  await expect.poll(async () => (await lastLayout(page))?.mini).toBe(true);
  // 工具做完、她说了一句（和聊天页一样：带喇叭的一句话）
  await page.evaluate(async (now) => {
    const t = window.floatingTest;
    await t.agent({ kind: "appended", message: { role: "tool", callId: "t1", name: "music.play", content: '{"status":"ok"}', isError: false, untrusted: false, atMs: now + 3_000 } });
    await t.agent({ kind: "appended", message: { role: "assistant", text: "", atMs: now + 3_500,
      toolCalls: [{ id: "t2", name: "say", arguments: '{"text":"放了，晴天。"}' }] } }); // i18n-ignore
    await t.her({ revision: 32, phase: "speaking", label: "琴音", text: "放了，晴天。" }); // i18n-ignore
  }, now);
  await expect(tool).toHaveAttribute("data-tool-status", "completed");
  await expect(mini.getByTestId("agent-spoken")).toContainText("放了，晴天。");
  // 这一次来的从玩家那句开始：最下面是她说的那句，上面能翻回更早的
  const last = page.getByTestId("floating-turn").last();
  await expect(last).toBeInViewport();
  await screenshot(page.getByTestId("floating"), { path: shot("floating-mini-tool"), omitBackground: true });
  // 她这一轮结束、那边收起：还是小窗（这一次出现里不来回跳），进度条接着走
  await page.evaluate(async (now) => {
    const t = window.floatingTest;
    await t.agent({ kind: "idle" });
    await t.her({ revision: 33, phase: "hidden" });
    await t.view({ revision: 21, her: false, since: now, ring: { totalMs: 10_000, leftMs: 10_000, running: true, atMs: Date.now() } });
  }, now);
  await expect(floating).toHaveAttribute("data-mode", "mini");
  await expect(page.getByTestId("floating-ring")).toHaveAttribute("data-running", "true");
  // 收起以后再出来：从头算（一句提醒是气泡）
  await page.evaluate(() => window.floatingTest.view({ revision: 22, shown: false, ring: null }));
  await expect(floating).toHaveAttribute("data-mode", "hidden");
  await page.evaluate((now) => window.floatingTest.view({ revision: 23, since: now + 100_000, ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [{ id: "lol:lv6:1", plugin: "lol", pluginName: "英雄联盟", key: "lv6:1", conversationId: "c1", untilDone: false, cells: [{ text: "对面中单 6 级了" }] }] }), now); // i18n-ignore
  await expect(floating).toHaveAttribute("data-mode", "bubble");
  await expect(page.getByTestId("floating-line")).toBeVisible();
});

test("bubble: her line and the newest three push lines share one bubble (no mini chat for news); a click on a line opens that push", async ({ page }) => {
  await open(page, { width: 460, height: 320 });
  const now = await page.evaluate(() => Date.now());
  // i18n-ignore-start：示例
  const line = (key: string, text: string) => ({ id: `lol:${key}`, plugin: "lol", pluginName: "英雄联盟", key, conversationId: "c1", untilDone: false, cells: [{ text }] });
  const lines = [line("lv6:1", "对面寒冰 6 级了"), line("item:1", "对面出了中娅"), line("dragon:1", "小龙 30 秒后刷新"), line("down:1", "对面阵亡 3 个")];
  await page.evaluate(({ now, lines }) => window.floatingTest.view({ revision: 40, her: true, since: now, lines,
    ring: { totalMs: 3_000, leftMs: 3_000, running: true, atMs: now } }), { now, lines });
  await page.evaluate(() => window.floatingTest.her({ revision: 50, phase: "speaking", label: "琴音", text: "好的。" }));
  // i18n-ignore-end
  const floating = page.getByTestId("floating");
  await expect(floating).toHaveAttribute("data-mode", "bubble");
  await expect(page.getByTestId("floating-her")).toBeVisible();
  // 最新的三行（旧的在上），第一行从气泡里拿掉了（聊天里照样有）
  await expect(page.getByTestId("floating-line")).toHaveCount(3);
  expect(await page.getByTestId("floating-line").evaluateAll((els) => els.map((e) => e.getAttribute("data-id"))))
    .toEqual(["lol:item:1", "lol:dragon:1", "lol:down:1"]);
  await expect(page.getByTestId("floating-mini")).toHaveCount(0);
  // 她那一句在上面，推送的几行在下面，一个气泡（挡鼠标的还是头像和气泡两块）
  const [herBox, firstLine] = await Promise.all([page.getByTestId("floating-her").boundingBox(), page.getByTestId("floating-line").first().boundingBox()]);
  expect(firstLine!.y).toBeGreaterThan(herBox!.y + herBox!.height - 1);
  await expect.poll(async () => (await lastLayout(page))?.revision).toBe(40);
  const layout = (await lastLayout(page))!;
  expect(layout.mini).toBe(false);
  expect(layout.boxes).toHaveLength(2);
  await screenshot(floating, { path: shot("floating-bubble-lines"), omitBackground: true });
  await page.getByTestId("floating-line").nth(1).click();
  await expect.poll(() => calls(page, "auto_card_open")).toEqual([{ conversationId: "c1", key: "dragon:1" }]);
  // 弹出了卡片：换成聊天小窗
  await page.evaluate(() => window.floatingTest.view({ revision: 41, her: true, since: Date.now() - 1_000,
    mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" } }));
  await expect(floating).toHaveAttribute("data-mode", "mini");
});

// full 模式：小窗内直接渲染卡片紧凑视图，高度随内容自适应并封顶在 maxHeight；切到 summary 模式则只显示摘要、不放 iframe，点卡头打开完整「这局」。
test("mini chat: full mode adapts height within maxHeight and summary mode shows only summary; header opens the full match", async ({ page }) => {
  await open(page, { width: 460, height: 820 });
  const mini = page.getByTestId("floating-mini");
  const card = page.locator('[data-testid="floating-turn"][data-push="lol:opening:9100000"]');
  for (const [revision, maxHeight] of [[10, 360], [11, 750]]) {
    await page.evaluate(({ revision, maxHeight }) => window.floatingTest.view({
      revision, maxHeight, ring: { totalMs: 5_000, leftMs: 5_000, running: true, atMs: Date.now() },
      mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" },
    }), { revision, maxHeight });
    await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
    await expect.poll(async () => (await mini.boundingBox())?.height ?? 0).toBeLessThanOrEqual(maxHeight + 1);
  }
  expect(page.frames().some((f) => /\/app\/lol\//.test(f.url()))).toBe(true);
  // 切到 summary 模式：只显示摘要，无 iframe
  await page.evaluate(() => window.floatingTest.setCardMode("summary"));
  await expect(card.getByTestId("plugin-card-summary")).toHaveText("对面：寒冰 5 连败。还在查 1 人");
  await expect(card.getByTestId("mcp-app-frame")).toHaveCount(0);
  await expect(card.getByTestId("mcp-app-more")).toHaveCount(0);
  await expect(card).toBeInViewport({ ratio: 0.99 });
  await screenshot(page.getByTestId("floating"), { path: shot("floating-mini-card-clipped"), omitBackground: true });
  // 点卡头：打开 Kotone 看完整的「这局」（打开哪一页由后端照清单 `[[cards]] page` 定）
  await card.getByTestId("plugin-card-open").click();
  await expect.poll(() => calls(page, "auto_card_open")).toEqual([{ conversationId: "c1", key: OPENING, card: "ui://kotone/lol/match" }]);
});

test("mini chat: its width and max height come from the backend (the settings, clamped to the screen) in both full and summary card modes", async ({ page }) => {
  await open(page, { width: 700, height: 820 });
  const mini = page.getByTestId("floating-mini");
  const list = page.getByTestId("floating-list");
  const card = page.locator('[data-testid="floating-turn"][data-push="lol:opening:9100000"] [data-testid="plugin-card"]');
  // 旧后端不给宽度：360；默认 full 模式下小窗高度仍受 maxHeight 限制
  await page.evaluate(() => window.floatingTest.view({ revision: 1, maxHeight: 420,
    mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" } }));
  await expect(card.getByTestId("mcp-app-frame")).toHaveAttribute("data-phase", "ready", { timeout: 15_000 });
  await expect.poll(async () => (await mini.boundingBox())?.width).toBe(360);
  await expect.poll(async () => (await mini.boundingBox())?.height ?? 0).toBeLessThanOrEqual(420 + 1);
  // 设置里改成更宽、更高：后端发新的样子，小窗跟着变，报上去的大小也跟着变
  await page.evaluate(() => window.floatingTest.view({ revision: 2, maxHeight: 600, miniWidth: 480,
    mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" } }));
  await expect.poll(async () => (await mini.boundingBox())?.width).toBe(480);
  await expect.poll(async () => (await lastLayout(page))?.width ?? 0).toBeGreaterThan(480);
  const layout = (await lastLayout(page))!;
  // 小窗连同头像、四周的 8 就是报上去的大小；挡鼠标的那一块是小窗四周多 8
  expect(layout.height).toBeLessThanOrEqual(600 + 16);
  const box = await mini.boundingBox();
  expect(layout.boxes.some(([, , w]) => w === Math.round(box!.width) + 16)).toBe(true);
  expect((await mini.boundingBox())!.height).toBeLessThanOrEqual(600 + 1);
  // 切到 summary 模式：卡片紧凑不高于列表
  await page.evaluate(() => window.floatingTest.setCardMode("summary"));
  await expect(card.getByTestId("plugin-card-summary")).toBeVisible();
  await expect.poll(async () => {
    const [boxHeight, listHeight] = await Promise.all([
      card.evaluate((el) => el.getBoundingClientRect().height), list.evaluate((el) => el.clientHeight)]);
    return boxHeight <= listHeight;
  }).toBe(true);
  await screenshot(page.getByTestId("floating"), { path: shot("floating-mini-wide"), omitBackground: true });
});

test("mini chat: draws at most the latest 20 turns (this time's + up to 10 before) and loads 20 more when scrolled to the top", async ({ page }) => {
  await open(page, undefined, { turns: 60, cards: 0 });
  const list = page.getByTestId("floating-list");
  const turns = page.getByTestId("floating-turn");
  // 这一次来的是开局战绩（最后一轮）：它和前面 10 轮
  await page.evaluate(() => window.floatingTest.view({ revision: 1, maxHeight: 420,
    mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" } }));
  await expect(list).toHaveAttribute("data-total", "64");
  await expect(turns).toHaveCount(11);
  await expect(list).toHaveAttribute("data-start", "53");
  await page.evaluate(() => window.floatingTest.view({ revision: 2, shown: false }));
  await expect(page.getByTestId("floating-mini")).toHaveCount(0);
  // 这一次来的有一大段（since 在整段对话之前）：只画最后 20 轮
  await page.evaluate(() => window.floatingTest.view({ revision: 3, maxHeight: 420, since: 1_700_000_000_000 - 3_100_000,
    mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" } }));
  await expect(turns).toHaveCount(20);
  await expect(list).toHaveAttribute("data-start", "44");
  // 滚到顶：再往前加载 20 轮，原来最上面那一轮留在原处
  const scrollToTop = async () => {
    await list.hover();
    await page.mouse.wheel(0, -50_000);
  };
  await scrollToTop();
  await expect(list).toHaveAttribute("data-start", "24");
  await expect(turns).toHaveCount(40);
  const keptId = await turns.nth(20).evaluate((el) => el.dataset.floatingTurn);
  const kept = page.locator(`[data-floating-turn="${keptId}"]`);
  const [listBox, keptBox] = await Promise.all([list.boundingBox(), kept.boundingBox()]);
  expect(Math.abs(keptBox!.y - listBox!.y)).toBeLessThanOrEqual(24);
  expect(await list.evaluate((el) => el.scrollTop)).toBeGreaterThan(200);
  await scrollToTop();
  await expect(list).toHaveAttribute("data-start", "4");
  await scrollToTop();
  await expect(list).toHaveAttribute("data-start", "0");
  await expect(turns).toHaveCount(64);
  await expect(page.getByTestId("floating-older")).toHaveCount(0);
});

test("long conversation (500 turns, 50 cards): timings for the mini chat appearing and a push arriving", async ({ page }) => {
  await open(page, undefined, { turns: 500, cards: 50 });
  await expect.poll(() => page.evaluate(() => document.querySelector("[data-testid=floating]") !== null)).toBe(true);
  const timings = await page.evaluate(async () => {
    const t = window.floatingTest;
    const until = (ok: () => boolean) => new Promise<void>((resolve) => {
      const check = () => (ok() ? resolve() : setTimeout(check, 0));
      check();
    });
    const { buildTurns } = await import("/src/lib/agentChat/timeline.ts");
    const messages = t.conversation.messages as Parameters<typeof buildTurns>[0];
    // 先等对话载入（chat.init 取 agent_conversation）
    await t.view({ revision: 1, maxHeight: 420, mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" } });
    await until(() => document.querySelectorAll("[data-testid=floating-turn]").length >= 11);
    await t.view({ revision: 2, shown: false });
    await until(() => !document.querySelector("[data-testid=floating-mini]"));
    await new Promise((r) => setTimeout(r, 400));
    let at = performance.now();
    for (let i = 0; i < 20; i += 1) buildTurns(messages, null, false);
    const build = (performance.now() - at) / 20;
    const turnCount = buildTurns(messages, null, false).length;
    at = performance.now();
    await t.view({ revision: 3, maxHeight: 420, mini: { conversationId: "c1", focus: "lol:opening:9100000", key: "opening:9100000" } });
    await until(() => document.querySelectorAll("[data-testid=floating-turn]").length >= 11);
    const show = performance.now() - at;
    const drawn = document.querySelectorAll("[data-testid=floating-turn]").length;
    const pushes: number[] = [];
    for (let i = 0; i < 5; i += 1) {
      at = performance.now();
      // i18n-ignore-start：示例
      await t.push({ kind: "posted", conversationId: "c1", plugin: "lol", trigger: "augment-pick", key: `augment:p${i}`, held: true, alert: false,
        message: t.line(`augment:p${i}`, [{ text: "首选", tone: "good" }]) });
      // i18n-ignore-end
      await until(() => !!document.querySelector(`[data-testid=floating-turn][data-push="lol:augment:p${i}"]`));
      pushes.push(performance.now() - at);
    }
    return { turnCount, build, show, drawn, pushes };
  });
  console.log(`[floating timings] ${JSON.stringify(timings)}`);
  test.info().annotations.push({ type: "timings", description: JSON.stringify(timings) });
  expect(timings.turnCount).toBe(504);
  expect(timings.drawn).toBeLessThanOrEqual(20);
  expect(timings.show).toBeLessThan(2_000);
  for (const ms of timings.pushes) expect(ms).toBeLessThan(1_000);
});

test("settings 设置 → 聊天: chat stream fold + floating window (cardMode, stay, size, corner, reset, danmaku)", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.route("**/__floating-settings-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__floating-settings-test#/settings?onboarding=never");
  // 设置走模拟的命令（和真的一样经 get_settings / update_settings；拖完后端写位置、发 kotone://settings-changed）
  await page.evaluate(async () => {
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const settings = structuredClone(await browser.getSettings()) as unknown as Record<string, unknown>;
    const merge = (base: Record<string, unknown>, patch: Record<string, unknown>) => {
      for (const [k, v] of Object.entries(patch)) {
        const cur = base[k];
        if (cur && v && typeof cur === "object" && typeof v === "object" && !Array.isArray(v)) merge(cur as Record<string, unknown>, v as Record<string, unknown>);
        else base[k] = v;
      }
    };
    const calls: string[] = [];
    Object.assign(window, {
      floatingSettings: {
        settings, calls,
        async dragged(position: unknown) {
          merge(settings, { output: { bubble: { position } } });
          await emit("kotone://settings-changed", structuredClone(settings));
        },
      },
    });
    mockWindows("settings");
    mockIPC(async (command, args) => {
      calls.push(command);
      if (command === "get_settings") return structuredClone(settings);
      if (command === "update_settings") { merge(settings, (args as { patch: Record<string, unknown> }).patch); return structuredClone(settings); }
      if (command === "get_startup_options") return { onboarding: "never" };
      if (command.startsWith("plugin:") || command.startsWith("floating_")) return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      const fn = (browser as Record<string, unknown>)[method];
      return typeof fn === "function" ? (fn as () => unknown)() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  });
  type Stored = { output: { chatStreamFold?: string; bubble: Record<string, unknown> }; agent: { autoCards: Record<string, unknown> } };
  const stored = () => page.evaluate(() => structuredClone((window as unknown as { floatingSettings: { settings: unknown } }).floatingSettings.settings) as Stored);
  await openSettingsTab(page, "chat");
  // 主聊天流：局内轻流水收纳四选一（默认 live）
  await expect(page.getByTestId("chat-stream-fold")).toHaveAttribute("data-value", "live");
  await expect(page.getByTestId("chat-stream-fold")).toHaveText("实时收纳（默认）");
  await expect(page.getByTestId("chat-stream-fold-hint")).toContainText("最新 2 条");
  await page.getByTestId("chat-stream-fold").click();
  await expect(page.getByRole("option")).toHaveText(["实时收纳（默认）", "稍后收纳", "全部展开", "隐藏轻流水"]);
  await page.getByRole("option", { name: "稍后收纳" }).click();
  await expect.poll(async () => (await stored()).output.chatStreamFold).toBe("after_turn");
  await expect(page.getByTestId("chat-stream-fold-hint")).toContainText("保持展开");
  await page.getByTestId("chat-stream-fold").click();
  await page.getByRole("option", { name: "实时收纳（默认）" }).click();
  await expect.poll(async () => (await stored()).output.chatStreamFold).toBe("live");

  const section = page.locator("#bubble-settings");
  await expect(section).toContainText("悬浮窗");
  // 说明收进分组标题旁的 ⓘ 气泡：默认不平铺占用页面，hover 展开后显示完整说明，按 Esc 关闭
  await expect(page.getByText(/角上是她的头像.*聊天小窗/)).toHaveCount(0);
  const bubbleHelp = page.getByTestId("bubble-settings-help");
  const bubbleTip = page.getByTestId("bubble-settings-help-content");
  await expect(bubbleHelp).toBeVisible();
  await expect(bubbleHelp).toHaveAttribute("aria-expanded", "false");
  await bubbleHelp.hover();
  await expect(bubbleTip).toBeVisible();
  await expect(bubbleTip).toContainText(/角上是她的头像.*聊天小窗/);
  await page.keyboard.press("Escape");
  await expect(bubbleTip).toHaveCount(0);
  await expect(section).not.toContainText("对话气泡");
  await expect(section).not.toContainText("消息提示");
  await expect(page.getByTestId("push-settings")).toHaveCount(0);
  await expect(page.getByTestId("bubble-enabled")).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("push-popup")).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("bubble-card-mode")).toHaveAttribute("data-value", "full");
  await expect(page.getByTestId("bubble-card-mode")).toHaveText("完整内容（默认）");
  await page.getByTestId("bubble-card-mode").click();
  await expect(page.getByRole("option")).toHaveText(["完整内容（默认）", "仅显示摘要"]);
  await page.getByRole("option", { name: "仅显示摘要" }).click();
  await expect.poll(async () => (await stored()).output.bubble.cardMode).toBe("summary");
  await page.getByTestId("bubble-card-mode").click();
  await page.getByRole("option", { name: "完整内容（默认）" }).click();
  await expect.poll(async () => (await stored()).output.bubble.cardMode).toBe("full");
  await expect(page.getByTestId("bubble-danmaku")).toHaveAttribute("aria-checked", "false");
  // 没拖过：位置还原是灰的
  await expect(page.getByTestId("bubble-reset")).toBeDisabled();
  await page.getByLabel("悬浮窗放在哪个角").click();
  await page.getByRole("option", { name: "左下角" }).click();
  await expect.poll(async () => (await stored()).output.bubble.corner).toBe("bottom-left");
  expect((await stored()).output.bubble).toMatchObject({ enabled: true, corner: "bottom-left", offsetY: 0, alsoDanmaku: false, cardMode: "full" });
  // 来卡片时弹出小窗：只写 agent.autoCards.popup（旧的总开关 `enabled` 第 9b 期删了，不再写）
  await page.getByTestId("push-popup").click();
  await expect.poll(async () => (await stored()).agent.autoCards).toEqual({ popup: false });
  // 关掉悬浮窗：来卡片时弹出小窗、小窗卡片显示与停留时间灰掉
  await page.getByTestId("bubble-enabled").click();
  await expect(page.getByTestId("push-popup")).toBeDisabled();
  await expect(page.getByTestId("bubble-card-mode")).toBeDisabled();
  await expect(page.getByTestId("bubble-stay")).toBeDisabled();
  await expect(page.getByTestId("mini-stay")).toBeDisabled();
  await page.getByTestId("bubble-enabled").click();
  await expect(page.getByTestId("push-popup")).toBeEnabled();
  await expect(page.getByTestId("bubble-card-mode")).toBeEnabled();

  // 停留时间（rc.14 试玩：默认小窗 5 秒、气泡 3 秒）：和两个开关放在一起；旧设置没有这两项时显示默认
  await expect(page.getByTestId("bubble-stay")).toHaveAttribute("data-value", "3");
  await expect(page.getByTestId("bubble-stay")).toHaveText("3 秒（默认）");
  await expect(page.getByTestId("mini-stay")).toHaveAttribute("data-value", "5");
  await page.getByTestId("bubble-stay").click();
  await expect(page.getByRole("option")).toHaveText(["2 秒", "3 秒（默认）", "5 秒", "8 秒", "10 秒", "15 秒"]);
  await page.getByRole("option", { name: "8 秒", exact: true }).click();
  await expect.poll(async () => (await stored()).output.bubble.bubbleSeconds).toBe(8);
  await page.getByTestId("mini-stay").click();
  await expect(page.getByRole("option")).toHaveText(["3 秒", "5 秒（默认）", "8 秒", "10 秒", "15 秒", "30 秒"]);
  await page.getByRole("option", { name: "3 秒", exact: true }).click();
  await expect.poll(async () => (await stored()).output.bubble.miniSeconds).toBe(3);
  await expect(page.getByTestId("mini-stay")).toHaveText("3 秒");
  expect((await stored()).output.bubble).toMatchObject({ enabled: true, bubbleSeconds: 8, miniSeconds: 3 });

  // 小窗大小（2026-11-28 玩家：“可以允许用户设置小窗口的尺寸”）：宽度几档、最高占屏幕的百分比几档，旧设置没有时是默认
  // （360、75%），“恢复默认”默认时是灰的；改了以后能点，两项一起改回去
  await expect(page.getByTestId("mini-width")).toHaveAttribute("data-value", "360");
  await expect(page.getByTestId("mini-width")).toHaveText("默认（360）");
  await expect(page.getByTestId("mini-height")).toHaveText("屏幕的 75%（默认）");
  await expect(page.getByTestId("mini-size-reset")).toBeDisabled();
  await page.getByTestId("mini-width").click();
  await expect(page.getByRole("option")).toHaveText(["窄（320）", "默认（360）", "宽（420）", "更宽（480）", "最宽（540）"]);
  await page.getByRole("option", { name: "更宽（480）" }).click();
  await expect.poll(async () => (await stored()).output.bubble.miniWidth).toBe(480);
  await page.getByTestId("mini-height").click();
  await expect(page.getByRole("option")).toHaveText(["屏幕的 40%", "屏幕的 55%", "屏幕的 75%（默认）", "屏幕的 90%"]);
  await page.getByRole("option", { name: "屏幕的 90%" }).click();
  await expect.poll(async () => (await stored()).output.bubble.miniMaxHeightPercent).toBe(90);
  await expect(page.getByTestId("mini-size-reset")).toBeEnabled();
  await page.getByTestId("mini-size-reset").click();
  await expect.poll(async () => (await stored()).output.bubble).toMatchObject({ miniWidth: 360, miniMaxHeightPercent: 75 });
  await expect(page.getByTestId("mini-size-reset")).toBeDisabled();
  // 她照玩家的话设成了别的值：也列出来
  await page.evaluate(() => (window as unknown as { floatingSettings: { dragged(p: unknown): Promise<void>; settings: { output: { bubble: Record<string, unknown> } } } })
    .floatingSettings.settings.output.bubble.miniWidth = 400);
  await page.evaluate(() => (window as unknown as { floatingSettings: { dragged(p: unknown): Promise<void> } }).floatingSettings.dragged(null));
  await expect(page.getByTestId("mini-width")).toHaveText("自定义（400）");
  await page.getByTestId("bubble-enabled").click();
  await expect(page.getByTestId("mini-width")).toBeDisabled();
  await expect(page.getByTestId("mini-height")).toBeDisabled();
  await page.getByTestId("bubble-enabled").click();

  // 拖过（后端写的位置，发 settings-changed）：位置还原能点，点了清掉、再请后端照角摆一次
  await page.evaluate(() => (window as unknown as { floatingSettings: { dragged(p: unknown): Promise<void> } }).floatingSettings
    .dragged({ corner: "bottom-right", x: 9000, y: 8000 }));
  await expect(page.getByTestId("bubble-reset")).toBeEnabled();
  await page.getByTestId("bubble-enabled").scrollIntoViewIfNeeded();
  await screenshot(page, { path: shot("floating-settings") });
  await page.getByTestId("bubble-reset").click();
  await expect.poll(async () => (await stored()).output.bubble.position ?? null).toBeNull();
  await expect(page.getByTestId("bubble-reset")).toBeDisabled();
  expect(await page.evaluate(() => (window as unknown as { floatingSettings: { calls: string[] } }).floatingSettings.calls)).toContain("floating_reposition");
});

test("bubble: a card from a plugin's own automation keeps the automation name (插件名 · 自动化名)", async ({ page }) => {
  await open(page, { width: 460, height: 200 });
  // i18n-ignore-start：示例（hello 插件带的自动化的卡片，ADR 067 第 3 期）
  await page.evaluate(() => window.floatingTest.view({
    revision: 41, since: Date.now(), ring: { totalMs: 6_000, leftMs: 6_000, running: true, atMs: Date.now() },
    lines: [{ id: "hello:run-1-1", plugin: "hello", pluginName: "你好 · 打完招呼放一张卡片", key: "run-1-1", conversationId: "c1", untilDone: false, cells: [{ text: "hello 打了个招呼" }] }],
  }));
  const lines = page.getByTestId("floating-line");
  await expect(lines).toHaveCount(1);
  await expect(lines.first()).toHaveAttribute("aria-label", "你好 · 打完招呼放一张卡片的一行字");
  // i18n-ignore-end
});
