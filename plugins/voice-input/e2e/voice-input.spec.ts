// 语音输入插件（ADR 070 第 1 期）的两页：「识别记录」「文字处理」是它的 MCP App（plugins/voice-input/app/records.html、
// processing.html），在「插件」里点开「语音输入」看到，上面一排切换。怎么处理在插件页的「设置」里改（宿主照清单画的表单，
// 页面里的“改设置”“改”打开它）。浏览器预览里页面由 apps/desktop/vite.config.ts 的 mcpAppsDevServer 在 127.0.0.1 的另一个端口上给
// （和桌面端的回环代理一样），工具照插件 crate 回（plugins/voice-input/e2e/mock.ts：她没有 Key，自带的屏蔽词表、两条示例记录）。
// 以前的“语音输入”位置（以前的对话里引用着）落到这里；里面的“语音识别”还归本体。
import { expect, test, type Frame, type Page } from "@playwright/test";
import { screenshot } from "../../../apps/desktop/e2e/screenshot.cjs";

test.use({ launchOptions: { args: ["--disable-features=LocalNetworkAccessChecks"] } });

const HOME = "ui://voice-input/home";
const RECORDS = "ui://voice-input/records";
const PROCESSING = "ui://voice-input/processing";
const PROFILES = "ui://voice-input/profiles";

/** 一页的那一层 iframe（沙盒代理页里面，地址是 /<密钥>/app/voice-input/<页面>）。 */
async function appFrame(page: Page, name: "home" | "records" | "processing" | "profiles"): Promise<Frame> {
  const pattern = new RegExp(`/app/voice-input/${name}$`);
  await expect.poll(() => page.frames().filter((f) => pattern.test(f.url())).length, { timeout: 15_000 }).toBeGreaterThan(0);
  return page.frames().find((f) => pattern.test(f.url()))!;
}

/** 「插件」里点开「语音输入」。`seed`：预览数据（e2e/mock.ts 的 `__kotoneVoiceInputSeed`），页面加载前放。 */
async function openVoiceInput(page: Page, seed?: unknown) {
  await page.setViewportSize({ width: 1280, height: 860 });
  if (seed) await page.addInitScript((s) => { (window as unknown as { __kotoneVoiceInputSeed: unknown }).__kotoneVoiceInputSeed = s; }, seed);
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-plugins").click();
  await page.getByTestId("plugins-card-voice-input-open").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "voice-input");
}

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __kotonePluginCalls: { plugin: string; tool: string }[] }).__kotonePluginCalls ?? []);

test("the overview dashboard shows metrics, 3-step guide, channel switching, card navigation and recent records", async ({ page }, testInfo) => {
  await openVoiceInput(page, {
    activeProfile: "lol",
    prefs: { polish: true },
    records: [
      {
        sessionId: "rec-fail", ts: "2026-07-25T10:20:00Z", engineId: "mock-stream", profileId: "lol",
        finalText: "大龙刷新了快集合", sourceText: "那个大龙刷新了快集合", audioMs: 1800,
        firstPartialMs: 220, finalizeLatencyMs: 50, outcome: "error", error: "游戏不在前台",
        audioFile: null, game: { id: "lol", name: "英雄联盟" }, channel: { id: "team", name: "队伍" },
      },
      {
        sessionId: "rec-ok-1", ts: "2026-07-25T10:15:00Z", engineId: "mock-stream", profileId: "lol",
        finalText: "对面打野在下路", audioMs: 2465, firstPartialMs: 312, finalizeLatencyMs: 60,
        outcome: "sent", error: null, audioFile: null, game: { id: "lol", name: "英雄联盟" }, channel: { id: "team", name: "队伍" },
      },
      {
        sessionId: "rec-ok-2", ts: "2026-07-25T10:10:00Z", engineId: "mock-stream", profileId: "lol",
        finalText: "中路没闪", audioMs: 1100, firstPartialMs: 200, finalizeLatencyMs: 45,
        outcome: "sent", error: null, audioFile: null, game: { id: "lol", name: "英雄联盟" }, channel: { id: "team", name: "队伍" },
      },
      {
        sessionId: "rec-older", ts: "2026-07-25T10:01:00Z", engineId: "mock-stream", profileId: "lol",
        finalText: "第四条不该在预览里显示", audioMs: 900, firstPartialMs: 180, finalizeLatencyMs: 40,
        outcome: "sent", error: null, audioFile: null, game: { id: "lol", name: "英雄联盟" }, channel: { id: "team", name: "队伍" },
      },
    ],
  });

  // 四页，默认落到「概览」
  await expect(page.getByTestId("bridge-plugin-tab")).toHaveText(["概览", "识别记录", "文字处理", "游戏方案"]);
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const home = await appFrame(page, "home");

  // 顶部 3 张核心状态卡
  await expect(home.getByTestId("home-profile-name")).toHaveText("League of Legends");
  await expect(home.getByTestId("home-channel-label")).toHaveText("队伍");
  await expect(home.getByTestId("home-profile-count")).toHaveText("已配置 7 个方案");
  await expect(home.getByTestId("home-pipeline-steps")).toContainText("屏蔽词");
  await expect(home.getByTestId("home-pipeline-steps")).toContainText("没有 Key，跳过");
  await expect(home.getByTestId("home-blocklist-count")).toHaveText("屏蔽词表 26 条");
  await expect(home.getByTestId("home-records-total")).toHaveText("4 条");
  await expect(home.getByTestId("home-records-sent")).toHaveText("已发送 3");
  await expect(home.getByTestId("home-records-failed")).toHaveText("未发送 1");

  // 3 步能力引导区
  await expect(home.getByTestId("home-guide-step")).toHaveCount(3);
  await expect(home.getByTestId("home-guide")).toContainText("按键说话");
  await expect(home.getByTestId("home-guide")).toContainText("文字处理");
  await expect(home.getByTestId("home-guide")).toContainText("安全输入");

  // 最近记录预览仅展示最新 3 条，且失败记录可直接一键重发
  await expect(home.getByTestId("home-recent-item")).toHaveCount(3);
  await expect(home.getByTestId("home-recent-item").first()).toContainText("大龙刷新了快集合");
  await expect(home.getByTestId("home-recent-item").first()).toContainText("游戏不在前台");
  await expect(home.getByTestId("home-recent")).not.toContainText("第四条不该在预览里显示");
  await screenshot(page, { path: testInfo.outputPath("voice-input-home.png"), animations: "disabled" });

  // 快捷切换频道
  await home.getByTestId("home-channel-next").click();
  await expect(home.getByTestId("home-channel-label")).toHaveText("所有人");
  await expect(home.getByTestId("home-toast")).toHaveText("已切换到「所有人」频道");

  // 一键重发失败记录
  await home.getByTestId("home-recent-resend").click();
  await expect(home.getByTestId("home-toast")).toHaveText("发出去了");
  await expect(home.getByTestId("home-records-sent")).toHaveText("已发送 4");
  await expect(home.getByTestId("home-records-failed")).toHaveText("未发送 0");

  // 点击快捷入口卡片直接切换同插件子页
  await home.getByTestId("home-nav-processing").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", PROCESSING);

  await page.getByTestId("bridge-plugin-tab").filter({ hasText: "概览" }).click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const home2 = await appFrame(page, "home");
  await home2.getByTestId("home-nav-profiles").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", PROFILES);

  await page.getByTestId("bridge-plugin-tab").filter({ hasText: "概览" }).click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const home3 = await appFrame(page, "home");
  await home3.getByTestId("home-nav-records").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", RECORDS);

  await page.getByTestId("bridge-plugin-tab").filter({ hasText: "概览" }).click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  const home4 = await appFrame(page, "home");
  await home4.getByTestId("home-view-all-records").click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", RECORDS);
});

test("the records page lists, deletes and clears recognition records; 改 opens the plugin's settings", async ({ page }, testInfo) => {
  await openVoiceInput(page);
  // 四页，打开默认在「概览」，切换到「识别记录」
  await expect(page.getByTestId("bridge-plugin-tab")).toHaveText(["概览", "识别记录", "文字处理", "游戏方案"]);
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", HOME);
  await page.getByTestId("bridge-plugin-tab").filter({ hasText: "识别记录" }).click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", RECORDS);
  const app = await appFrame(page, "records");
  await expect(app.locator("#title")).toHaveText("识别记录");
  await expect(app.getByTestId("record")).toHaveCount(2);
  await expect(app.getByTestId("record").first()).toContainText("对面打野在下路");
  await expect(app.getByTestId("record").first()).toContainText("英雄联盟");
  await expect(app.getByTestId("records-mode")).toHaveText("现在：保留最近 1000 条");
  await screenshot(page, { path: testInfo.outputPath("voice-input-records.png"), animations: "disabled" });

  // 删一条
  await app.getByTestId("record").nth(1).getByTestId("record-delete").click();
  await expect(app.getByTestId("record")).toHaveCount(1);
  // 清空要点两下
  await app.getByTestId("records-clear").click();
  await expect(app.getByTestId("records-clear")).toHaveText("确定清空？");
  await expect(app.getByTestId("record")).toHaveCount(1);
  await app.getByTestId("records-clear").click();
  await expect(app.getByTestId("records-empty")).toBeVisible();
  // 页面调工具时宿主绑定的是语音输入
  const used = (await calls(page)).filter((c) => c.tool.startsWith("voice-input."));
  expect(used.map((c) => c.tool)).toEqual(expect.arrayContaining(["voice-input.records", "voice-input.records.delete", "voice-input.records.clear"]));
  expect(used.every((c) => c.plugin === "voice-input")).toBe(true);

  // “改”：插件页的设置（宿主照清单画的表单）
  await app.getByTestId("records-open-settings").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  const form = page.getByTestId("plugin-settings-form");
  await expect(form).toBeVisible();
  await expect(form).toContainText("识别记录");
  await expect(form).toContainText("保留几条");
  // 0.1 识别记录页上的“保存录音”开关（ADR 070 第 1 期补回，默认关，和 0.1 一样）
  await expect(form).toContainText("连录音一起存");
});

test("the processing page shows the steps, skips polish and translate without a key, tries a sentence and exports the blocklist", async ({ page }, testInfo) => {
  await openVoiceInput(page, { prefs: { polish: true } });
  await page.getByTestId("bridge-plugin-tab").filter({ hasText: "文字处理" }).click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", PROCESSING);
  const app = await appFrame(page, "processing");
  await expect(app.locator("#title")).toHaveText("文字处理");
  const steps = app.getByTestId("processing-step");
  await expect(steps).toHaveCount(3);
  await expect(steps.nth(0)).toHaveAttribute("data-step", "filter");
  await expect(app.getByTestId("processing-blocklist")).toHaveText("用自带的英雄联盟词表（26 条）");
  // 没有 Key：说清楚润色、翻译跳过；开着的润色标“没有 Key，跳过”
  await expect(app.getByTestId("processing-no-key")).toBeVisible();
  await expect(steps.nth(1)).toContainText("没有 Key，跳过");

  // 试一试：屏蔽词照常，润色跳过（写出原因）
  await app.getByTestId("processing-try-text").fill("卧槽，傻逼打野");
  await app.getByTestId("processing-try").click();
  const result = app.getByTestId("processing-try-result");
  await expect(result).toContainText("结果：哇，**打野");
  await expect(result).toContainText("润色要 Key");
  await screenshot(page, { path: testInfo.outputPath("voice-input-processing.png"), animations: "disabled" });

  // 导出默认屏蔽词表（ui/download-file）
  await app.getByTestId("processing-export-blocklist").click();
  await expect(app.getByTestId("processing-toast")).toHaveText("导出了");
  const files = await page.evaluate(() => ((window as unknown as { __kotoneAppDownloads?: { name: string; text: string | null }[] }).__kotoneAppDownloads ?? []));
  expect(files.map((f) => f.name)).toContain("lol-zh-cn-blocklist.csv");
  expect(files.find((f) => f.name === "lol-zh-cn-blocklist.csv")?.text).toContain("屏蔽词,替换词");

  // “改设置”打开插件页的设置：润色那一项开着（表单照清单）
  await app.getByTestId("processing-open-settings").click();
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  await expect(page.getByTestId("plugin-settings-form")).toContainText("润色");
});

test("with a key the processing runs polish too", async ({ page }) => {
  await openVoiceInput(page, { keyReady: true, prefs: { polish: true } });
  await page.getByTestId("bridge-plugin-tab").filter({ hasText: "文字处理" }).click();
  const app = await appFrame(page, "processing");
  await expect(app.getByTestId("processing-step")).toHaveCount(3);
  await expect(app.getByTestId("processing-no-key")).toHaveCount(0);
  await app.getByTestId("processing-try-text").fill("卧槽打野");
  await app.getByTestId("processing-try").click();
  // 预览的“润色”只是在句尾加句号（看得出做过）
  await expect(app.getByTestId("processing-try-result")).toContainText("结果：哇打野。");
  await expect(app.getByTestId("processing-try-result")).not.toContainText("要 Key");
});

test("old 语音输入 locations open the plugin; 语音识别 inside them still goes to the model settings", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const parse = (where: string) => page.evaluate(`import("/src/lib/stores/navigation.ts").then((nav) => nav.parseLocation(${JSON.stringify(where)}))`);
  for (const where of ["语音输入", "语音输入法", "语音输入 → 识别记录", "语音输入法 → 识别记录", "插件 → 语音输入", "插件 → 语音输入法", "插件 → 语音输入 → 文字处理", "插件 → 语音输入法 → 文字处理"]) {
    expect(await parse(where), where).toEqual({ page: "plugin", id: "voice-input" });
  }
  for (const where of ["语音输入 → 设置", "语音输入法 → 设置", "插件 → 语音输入 → 设置", "插件 → 语音输入法 → 设置", "语音输入 → 文字处理 → 管理流程"]) {
    expect(await parse(where), where).toEqual({ page: "plugin", id: "voice-input", params: { view: "settings" } });
  }
  expect(await parse("语音输入 → 输入 → 语音识别")).toEqual({ page: "advanced", tab: "models", anchor: "models-asr" });
  await page.evaluate(`import("/src/lib/stores/navigation.ts").then((nav) => nav.openLocation("语音输入 → 设置"))`);
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-plugin-id", "voice-input");
  await expect(page.getByTestId("plugin-page")).toHaveAttribute("data-view", "settings");
  await expect(page.getByTestId("plugin-settings-form")).toBeVisible();
});

test("turned off, the plugin page says so and its tools refuse", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await page.evaluate(`import("/src/lib/plugins.ts").then((plugins) => plugins.setPluginEnabled("voice-input", false))`);
  await page.getByTestId("settings-nav-plugins").click();
  await expect(page.getByTestId("plugins-card-voice-input")).toHaveAttribute("data-enabled", "false");
  await page.getByTestId("plugins-card-voice-input-open").click();
  await expect(page.getByTestId("bridge-plugin-off")).toBeVisible();
  // 左侧栏底部网易云的小播放条不算（第 4 步 4b 起它是网易云自己的页面，一放上就加载着，没在放歌时收着）
  await expect(page.locator('iframe:not([data-testid="sidebar-plugin-app"] iframe)')).toHaveCount(0);
  const refused = await page.evaluate(`import("/src/lib/ipc/pluginsMock.ts")
    .then((plugins) => plugins.pluginCall("voice-input", "voice-input.records", {}))
    .then(() => "called", (e) => String(e))`);
  expect(refused).toContain("voice-input is off");
});

// 插件「设置」最下面的“热键”（第 4 步 8e 审查）：“语音输入”绑了键（新装绑 CapsLock）时写现在的键和“去「设置 → 热键」改”
// （glossary「热键」：别的页面只显示现在的键和去改），不再说怎么绑；别的插件绑的键不算它的。没绑的样子见 plugins/lol/e2e/lol-plugin.spec.ts
test("the settings' hotkey row shows the bound key and points to 设置 → 热键 to change it", async ({ page }, testInfo) => {
  await openVoiceInput(page);
  await page.evaluate(`Promise.all([import("/src/lib/ipc.ts"), import("/src/lib/stores/ui.ts")]).then(async ([ipc, ui]) =>
    ui.settingsStore.set(await ipc.updateSettings({ hotkeys: { bindings: [
      { key: "Ctrl+Backquote", command: "kotone.call" },
      { key: "CapsLock", automation: "voice-input.talk", press: "hold", id: "vi-talk" },
      { key: "F9", automation: "lol.shout-enemy-flash", press: "tap", id: "lol-1" },
    ] } })))`);
  await page.getByTestId("plugin-settings-button").click();
  const row = page.getByTestId("plugin-settings").locator('[data-testid="plugin-hotkey"][data-hotkey-id="talk"]');
  await expect(row).toContainText("语音输入");
  await expect(row).toHaveAttribute("data-bound", "true");
  await expect(row.getByTestId("plugin-hotkey-key")).toHaveText(["CapsLock"]);
  await expect(row.getByTestId("plugin-hotkey-hint")).toHaveCount(0);
  await expect(row.getByTestId("plugin-hotkey-bind")).toHaveText("去「设置 → 热键」改");
  await screenshot(row, { path: testInfo.outputPath("voice-input-hotkey-bound.png") });
  await row.getByTestId("plugin-hotkey-bind").click();
  await expect(page.getByTestId("hotkeys-page")).toBeVisible();
  await expect(page.getByTestId("hotkeys-row-custom.vi-talk")).toBeVisible();
});

test("the profiles page lists built-in profiles and saves custom edits", async ({ page }) => {
  await openVoiceInput(page);
  await page.getByTestId("bridge-plugin-tab").filter({ hasText: "游戏方案" }).click();
  await expect(page.getByTestId("bridge-plugin-app")).toHaveAttribute("data-uri", PROFILES);
  const app = await appFrame(page, "profiles");
  await expect(app.locator("#title")).toHaveText("游戏方案");
  await expect(app.getByTestId("profile-item")).toHaveCount(7);
  await app.getByTestId("profile-item").filter({ hasText: "League of Legends" }).click();
  await expect(app.getByTestId("profile-open-key")).toHaveValue("Enter");
  await app.getByTestId("profile-save").click();
  await expect(app.getByTestId("profiles-toast")).toHaveText("已保存");
});
