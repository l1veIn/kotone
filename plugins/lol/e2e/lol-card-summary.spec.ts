// 英雄联盟的卡片退回摘要（第 4 步 8e，ADR 066“卡片页面拿不到时退回 summary”）：插件关着时页面拿不到，聊天里的卡片显示存下的名字和
// 摘要，不留一块“打不开”——自带的自动化放的卡片（现在的地址、旧对话里的旧地址）和她调工具得到的结果卡片（给她的字第一行就是摘要，
// 插件 src/card_summary.rs）都一样。和 CS2（plugins/cs2/e2e/cs2.spec.ts）同一个做法。由 apps/desktop 的 Playwright 一起跑（plugins 项目）。
import { expect, test, type Page } from "@playwright/test";

const T = 1_800_000_000_000;
// i18n-ignore-start：示例对话、卡片（summary 照 automations/*.luau 和插件 card_summary.rs 拼的样子）
const OPENING_KEY = "opening:9100000";
const OPENING_SUMMARY = "单双排：对面上单 5 连败，打野最近没玩过这个英雄";
const TODAY_KEY = "today:2026-12-05";
const TODAY_SUMMARY = "今天 3 胜 1 负，连胜 2 局";
const PLAYER_SUMMARY = "近 20 局 12 胜 8 负（单双排 钻石 II）";
const notice = (key: string, title: string, uri: string, summary: string) => ({
  role: "notice", text: `英雄联盟：${title}`, atMs: T - 500,
  push: { plugin: "lol", pluginName: "英雄联盟", trigger: title, title, key, summary, card: { title, ui: { uri }, structuredContent: { kind: key.split(":")[0], key } } },
});
const conversation = {
  version: 1, id: "c1", title: "英雄联盟", createdAtMs: T - 600_000, updatedAtMs: T,
  messages: [
    { role: "user", text: "打一把", source: "voice", atMs: T - 600_000 },
    // 自带的自动化放的（现在的地址）
    notice(OPENING_KEY, "加载时双方战绩", "ui://lol/cards/opening", OPENING_SUMMARY),
    // 旧对话里的（8d-2b 以前的旧地址，经 bridge.oldPages 落到 ui://lol/cards/today）
    notice(TODAY_KEY, "今天的状态", "ui://kotone/lol/today", TODAY_SUMMARY),
    // 她调 lol.player：结果卡片
    { role: "assistant", text: "", atMs: T - 400, toolCalls: [{ id: "t1", name: "lol.player", arguments: "{}" }] },
    { role: "tool", callId: "t1", name: "lol.player", isError: false, untrusted: true, atMs: T - 300,
      content: `${PLAYER_SUMMARY}\n${JSON.stringify({ status: "ok", text: "「玩家甲#1001」 · 单双排 钻石 II · 近 20 局 12 胜 8 负" })}`,
      display: { structuredContent: { puuid: "p", riotId: "玩家甲#1001", games: [] }, ui: { uri: "ui://lol/cards/player" } } },
  ],
};
// i18n-ignore-end

/** 聊天页：对话里有这几张卡片，英雄联盟关着。字符串形式求值（这个目录的测试按 CommonJS 编译，函数里的 import() 会被改写）。 */
async function openChat(page: Page) {
  await page.route("**/__lol-chat-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__lol-chat-test#/settings?onboarding=never");
  await page.evaluate(`(async () => {
    const conversation = ${JSON.stringify(conversation)};
    const T = ${T};
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    const plugins = await import("/src/lib/ipc/pluginsMock.ts");
    await browser.updateSettings({ assistant: { connectionId: "test-ai" }, plugins: { lol: { enabled: false } } });
    const state = { current: "c1", running: null, notReadyReason: null, permissions: { mode: "default", rules: {} },
      conversations: [{ id: "c1", title: conversation.title, createdAtMs: conversation.createdAtMs, updatedAtMs: T, messageCount: conversation.messages.length }] };
    mockWindows("settings");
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
  })()`);
}

test("with the plugin off its cards fall back to their saved titles and summaries: bundled automations' (new and old addresses) and her tool result's", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await openChat(page);
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  for (const [key, uri, title, summary] of [
    [OPENING_KEY, "ui://lol/cards/opening", "加载时双方战绩", OPENING_SUMMARY],
    [TODAY_KEY, "ui://lol/cards/today", "今天的状态", TODAY_SUMMARY],
  ]) {
    const card = page.locator(`[data-testid="push-item"][data-key="${key}"] [data-testid="plugin-card"][data-uri="${uri}"]`);
    await card.scrollIntoViewIfNeeded();
    await expect(card.getByTestId("plugin-card-open")).toContainText(title);
    await expect(card.getByTestId("plugin-card-summary")).toHaveText(summary);
    await expect(card.getByTestId("plugin-card-summary")).toHaveAttribute("data-fallback", "true");
    await expect(card.getByTestId("plugin-card-body")).toBeHidden();
    await expect(card.getByTestId("mcp-app-failed")).toBeHidden();
  }
  const tool = page.locator('[data-testid="agent-tool-card"][data-tool-name="lol.player"]');
  const card = tool.locator('[data-testid="plugin-card"][data-uri="ui://lol/cards/player"]');
  await card.scrollIntoViewIfNeeded();
  await expect(card.getByTestId("plugin-card-summary")).toHaveText(PLAYER_SUMMARY);
  await expect(card.getByTestId("plugin-card-summary")).toHaveAttribute("data-fallback", "true");
  await expect(card.getByTestId("plugin-card-body")).toBeHidden();
  await expect(card.getByTestId("mcp-app-failed")).toBeHidden();
});
