import { expect, test, type Page } from "@playwright/test";

// 配置改动的回执（ADR 073 第 2 期）：她经 config.set 改了设置以后，后端在当前会话落一条（插件 id `config`，和推送同一条路）。
// 聊天里画成“设置改动 · 谁改的 · 时间”、那句摘要和「撤销」；点「撤销」调 `config_undo`（后端 = 玩家调 config.revert{change_id}），
// 后端把这一条原地更新成“已撤销”（`kotone://push` 的 updated）。撤不了的原因写在回执下面。
// 用 @tauri-apps/api/mocks 模拟命令和事件，不接 AI；后端怎么撤、怎么记历史、回执的记录长什么样由 Rust 测试管
// （kotone-core config::ops、tests/config_tools.rs，桌面端 cards.rs 的 a_config_receipt_is_a_line_with_an_undo…）。

interface Bridge {
  calls: { command: string; args?: Record<string, unknown> }[];
  /** 下一次 config_undo 失败时回的原因（空 = 成功）。 */
  failWith: string;
}
declare global {
  interface Window {
    receiptTest: Bridge;
  }
}

const T = 1_800_000_000_000;
const CHANGE = "cfg-1800000000000-1";
const SUMMARY = "把低紧急度提醒合并等待 300 → 800 毫秒；把一次最多合并几条 3 → 5";

/** 谁改的（后端的 `Caller`，自动化、插件带 `byName`）。 */
interface Who {
  by: Record<string, unknown>;
  byName?: string;
}

async function open(page: Page, who: Who = { by: { kind: "companion", background: false } }) {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.route("**/__receipt-test", (route) => route.fulfill({
    contentType: "text/html", body: '<!doctype html><html><body><div id="app"></div></body></html>',
  }));
  await page.goto("/__receipt-test#/settings?onboarding=never");
  await page.evaluate(async ({ T, CHANGE, SUMMARY, who }) => {
    const { mockIPC, mockWindows } = await import("/node_modules/@tauri-apps/api/mocks.js");
    const { emit } = await import("/node_modules/@tauri-apps/api/event.js");
    const browser = await import("/src/lib/ipc/browserMock.ts");
    // i18n-ignore-start：示例对话
    const receipt = (state: "applied" | "reverted") => ({
      changeId: CHANGE,
      ...who,
      items: [
        { key: "kotone.output.speech.merge_window_ms", label: "低紧急度提醒合并等待", before: 300, after: 800 },
        { key: "kotone.output.speech.merge_max_items", label: "一次最多合并几条", before: 3, after: 5 },
      ],
      summary: SUMMARY,
      reason: "玩家说推送太频繁了",
      reverts: null,
      state,
      undoneBy: state === "reverted" ? { kind: "player" } : null,
      undoneChangeId: state === "reverted" ? "cfg-1800000005000-2" : null,
    });
    const notice = (state: "applied" | "reverted") => ({
      role: "notice" as const, text: "设置改动 推送：设置改动", atMs: T - 30_000,
      push: {
        plugin: "config", pluginName: "设置改动", trigger: "config", title: "设置改动", key: CHANGE,
        line: { cells: [{ text: state === "reverted" ? `已撤销：${SUMMARY}` : SUMMARY }] },
        receipt: receipt(state),
        ...(state === "reverted" ? { updatedAtMs: T } : {}),
      },
    });
    const conversation = {
      version: 1, id: "c-1", title: "推送太频繁", createdAtMs: T - 60_000, updatedAtMs: T - 30_000,
      messages: [
        { role: "user", text: "现在推送有点频繁了", source: "chat", atMs: T - 60_000 },
        { role: "assistant", text: "我把低紧急度提醒的合并调大了一点。", atMs: T - 40_000 },
        notice("applied"),
      ],
    };
    // i18n-ignore-end
    const state = {
      current: "c-1", running: null, notReadyReason: null,
      conversations: [{ id: "c-1", title: conversation.title, createdAtMs: conversation.createdAtMs, updatedAtMs: conversation.updatedAtMs, messageCount: conversation.messages.length }],
    };
    const bridge = { calls: [] as { command: string; args?: Record<string, unknown> }[], failWith: "" };
    Object.assign(window, { receiptTest: bridge });
    await browser.updateSettings({ assistant: { connectionId: "test-ai" } });
    mockWindows("settings");
    mockIPC(async (command, args) => {
      const a = (args ?? {}) as Record<string, never>;
      if (command === "config_undo" || command.startsWith("agent_")) bridge.calls.push({ command, args: a });
      switch (command) {
        case "config_undo": {
          if (bridge.failWith) throw bridge.failWith;
          // 后端撤好以后把这一条原地更新成“已撤销”
          setTimeout(() => void emit("kotone://push", {
            kind: "updated", conversationId: "c-1", plugin: "config", trigger: "config", key: CHANGE, held: false, alert: false,
            message: notice("reverted"),
          }), 50);
          return { changeId: "cfg-1800000005000-2", reverts: CHANGE, changed: [], summary: "", receipt: "posted" };
        }
        case "agent_state": return structuredClone({ ...state, permissions: { mode: "default", rules: {} } });
        case "agent_conversation": return structuredClone(conversation);
        case "agent_held_cards": return [];
        case "automation_runs": return { runs: [] };
        case "usage_conversation": return null;
        case "list_connections": return [{ id: "test-ai", displayName: "Test", provider: "test", kind: "remote", baseUrl: "https://example.invalid", model: "test", hasApiKey: true }];
        case "get_startup_options": return { onboarding: "never" };
        case "update_settings": return browser.updateSettings((a as { patch: never }).patch);
        case "plugins_list": return [];
      }
      if (command.startsWith("plugin:")) return null;
      const method = command.replace(/_([a-z])/g, (_all, letter: string) => letter.toUpperCase());
      const fn = (browser as Record<string, unknown>)[method];
      return typeof fn === "function" ? (fn as () => unknown)() : null;
    }, { shouldMockEvents: true });
    await import("/src/main.ts");
  }, { T, CHANGE, SUMMARY, who });
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
}

test("a config change leaves a receipt with the summary and an Undo that turns it into 已撤销 in place", async ({ page }) => {
  await open(page);
  const receipt = page.getByTestId("config-receipt");
  await expect(receipt).toHaveCount(1);
  await expect(receipt).toHaveAttribute("data-change-id", CHANGE);
  await expect(receipt).toHaveAttribute("data-state", "applied");
  await expect(receipt).toContainText("设置改动");
  await expect(receipt.getByTestId("config-receipt-summary")).toHaveText(SUMMARY);
  // 谁改的写她的名字（界面用语：她 / {名字}，不写“伙伴”）
  await expect(receipt.getByTestId("config-receipt-by")).toHaveText(/改的$/);
  await expect(receipt.getByTestId("config-receipt-by")).not.toContainText("伙伴");
  // 回执不画成插件推送（没有“… 推送”那一行、没有插件卡片）
  await expect(page.getByTestId("push-from")).toHaveCount(0);
  const before = await page.getByTestId("agent-turn").evaluateAll((turns) =>
    turns.findIndex((t) => t.querySelector('[data-testid="config-receipt"]')));

  await receipt.getByTestId("config-receipt-undo").click();
  await expect.poll(() => page.evaluate(() => window.receiptTest.calls.filter((c) => c.command === "config_undo")))
    .toEqual([{ command: "config_undo", args: { changeId: CHANGE } }]);
  // 原地更新：同一条、位置不变，变成“已撤销”，「撤销」没了
  await expect(receipt).toHaveAttribute("data-state", "reverted");
  await expect(page.getByTestId("config-receipt")).toHaveCount(1);
  await expect(receipt.getByTestId("config-receipt-undone")).toHaveText("已撤销");
  await expect(receipt.getByTestId("config-receipt-undo")).toHaveCount(0);
  const after = await page.getByTestId("agent-turn").evaluateAll((turns) =>
    turns.findIndex((t) => t.querySelector('[data-testid="config-receipt"]')));
  expect(after).toBe(before);
});

test("an undo that cannot be done says why on the receipt and keeps the Undo button", async ({ page }) => {
  await open(page);
  // i18n-ignore：后端的原因原样显示
  await page.evaluate(() => { window.receiptTest.failWith = "没有撤销：kotone.output.speech.merge_window_ms 那次改成 800 毫秒以后又改过（现在是 1200 毫秒），不撤，免得盖掉后来的改动"; });
  const receipt = page.getByTestId("config-receipt");
  await receipt.getByTestId("config-receipt-undo").click();
  await expect(receipt.getByTestId("config-receipt-error")).toContainText("没能撤销");
  await expect(receipt.getByTestId("config-receipt-error")).toContainText("又改过");
  await expect(receipt).toHaveAttribute("data-state", "applied");
  await expect(receipt.getByTestId("config-receipt-undo")).toBeEnabled();
});

// 每种调用方都写明是谁：自动化、插件带名字（后端放在 byName），不会落成“你改的”
test("the receipt names who made the change for every kind of caller", async ({ context }) => {
  // i18n-ignore-start：示例名字
  const cases: [Who, string][] = [
    [{ by: { kind: "automation", id: "a-1", author: { kind: "player" } }, byName: "推送太多就调大合并" }, "自动化「推送太多就调大合并」改的"],
    [{ by: { kind: "automation", id: "lol.enemy-item", author: { kind: "plugin", id: "lol" } } }, "自动化「lol.enemy-item」改的"],
    [{ by: { kind: "plugin", id: "lol" }, byName: "英雄联盟" }, "插件「英雄联盟」改的"],
    [{ by: { kind: "externalAgent", name: "Claude" } }, "外部 Agent「Claude」改的"],
    [{ by: { kind: "kotone" } }, "Kotone 自己改的"],
    [{ by: { kind: "player" } }, "你改的"],
  ];
  // i18n-ignore-end
  // 每种一个新页面（同一页再 goto 只换 hash，不重新加载）
  for (const [who, shown] of cases) {
    const page = await context.newPage();
    await open(page, who);
    await expect(page.getByTestId("config-receipt-by")).toHaveText(shown);
    await page.close();
  }
});
