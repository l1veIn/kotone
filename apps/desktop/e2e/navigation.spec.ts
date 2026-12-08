import { expect, test } from "@playwright/test";
import { fileURLToPath } from "node:url";
import { openChat, openElsewhere, openSettingsTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

/** 设置重排的截图（交接第十一节第 8 条）放在仓库的 target/plugin-shots/round7/。 */
const round7 = (name: string) => fileURLToPath(new URL(`../../../target/plugin-shots/round7/${name}.png`, import.meta.url));

// ADR 028：麦克风和“录音时降低扬声器音量”放在「设置 → 声音」（以前语音输入和呼叫共用；语音输入随 ADR 056 删掉了）。
test("speaker volume reduction is off by default and saves from the shared sound settings", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await openSettingsTab(page, "sound");
  const lowerVolume = page.getByRole("switch", { name: "录音时降低扬声器音量" });
  await expect(lowerVolume).toBeVisible();
  await expect(lowerVolume).not.toBeChecked();
  await lowerVolume.click();
  await expect(lowerVolume).toBeChecked();
  await openElsewhere(page);
  await openSettingsTab(page, "sound");
  await expect(lowerVolume).toBeChecked();
  await lowerVolume.click();
  await expect(lowerVolume).not.toBeChecked();
});

// ADR 028：打开就是聊天页；侧栏上面是新对话和对话列表，底部固定「游戏陪玩」分组和一项「语音输入」；
// 唤醒、交互、权限、用量在角色页（2026-11-25 从「设置」的陪玩组搬来，交接第十一节第 8 条）；「设置」只剩一排；所有设置页内容宽度一致。
test("chat is home; sidebar groups; companion settings live on her page; one content width", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  const sidebar = page.getByTestId("app-sidebar");
  await expect(sidebar.getByTestId("sidebar-group-0")).toHaveText("游戏陪玩");
  // 语音输入搬进了插件（ADR 038）：左侧栏没有单独一项、也没有“语音输入”一组，从「插件」进
  await expect(sidebar.getByTestId("sidebar-group-1")).toHaveCount(0);
  await expect(sidebar.getByTestId("settings-nav-assistant")).toHaveText("琴音");
  await expect(sidebar.getByTestId("settings-nav-game")).toHaveText("游戏库");
  await expect(sidebar.getByTestId("settings-nav-automation")).toHaveText("自动化");
  await expect(sidebar.getByTestId("settings-nav-general")).toHaveCount(0);
  await expect(sidebar.getByTestId("settings-nav-plugins")).toHaveText("插件");
  await expect(sidebar.getByTestId("settings-nav-processing")).toHaveCount(0);
  await expect(sidebar.getByTestId("settings-nav-history")).toHaveCount(0);
  await expect(sidebar.getByTestId("settings-nav-talk")).toHaveCount(0);
  await expect(sidebar.getByTestId("settings-nav-advanced")).toHaveText("设置");
  // 对话列表在分组上面
  const listBox = await sidebar.getByTestId("sidebar-conversations").boundingBox();
  const groupBox = await sidebar.getByTestId("sidebar-group-0").boundingBox();
  expect(listBox!.y).toBeLessThan(groupBox!.y);
  await screenshot(page, { path: testInfo.outputPath("home.png") });

  // 角色页的分页：角色 · 记忆 · 技能 · 唤醒 · 交互 · 权限 · 用量（玩家原话：“现在这个页面有角色、记忆、技能，再加上唤醒、交互、权限、用量”）
  await sidebar.getByTestId("settings-nav-assistant").click();
  await expect(page.getByTestId("assistant-nav-identity")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("assistant-nav").getByRole("button")).toHaveText(["角色", "记忆", "技能", "唤醒", "交互", "权限", "用量"]);
  await expect(page.getByTestId("assistant-nav-settings")).toHaveCount(0);
  await expect(page.getByTestId("assistant-nav-chat")).toHaveCount(0);
  await expect(page.getByTestId("assistant-open-settings")).toHaveCount(0);
  for (const [tab, texts] of [
    ["call", ["呼叫琴音", "呼叫键", "快捷指令", "语音唤醒"]],
    ["reply", ["悬浮窗", "声音与弹幕", "回答方式", "她用的模型在聊天页输入框旁边选"]],
    ["permissions", ["她怎么做事"]],
    ["usage", ["用量与费用"]],
  ] as const) {
    await page.getByTestId(`assistant-nav-${tab}`).click();
    for (const text of texts) await expect(page.getByTestId(`settings-${tab}`), `${tab} · ${text}`).toContainText(text);
  }
  // 选模型不在「交互」里了（在聊天页输入框旁）；悬浮窗搬去了「设置 → 聊天」
  await page.getByTestId("assistant-nav-reply").click();
  await expect(page.getByTestId("settings-reply-model-moved")).toBeVisible();
  await expect(page.getByTestId("settings-reply-bubble-moved")).toBeVisible();
  await expect(page.getByTestId("settings-reply").getByTestId("bubble-settings")).toHaveCount(0);
  await expect(page.getByTestId("settings-reply").getByTestId("assistant-model")).toHaveCount(0);
  await expect(page.getByTestId("settings-reply").getByLabel("她用的 API 连接")).toHaveCount(0);
  await page.getByTestId("settings-reply-open-chat").click();
  await expect(page.getByTestId("advanced-nav-chat")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("bubble-settings")).toBeVisible();
  await sidebar.getByTestId("settings-nav-assistant").click();
  for (const tab of ["identity", "memory", "skills", "call", "reply", "permissions", "usage"] as const) {
    await page.getByTestId(`assistant-nav-${tab}`).click();
    await page.getByRole("main").evaluate((element) => { element.scrollTop = 0; });
    await screenshot(page, { path: round7(`role-${tab}`), animations: "disabled" });
  }

  // 「设置」只剩一排（不写组名），说明下面一行指向她的页面
  await sidebar.getByTestId("settings-nav-advanced").click();
  await expect(page.getByTestId("advanced-nav").getByRole("button")).toHaveText(["模型", "API 连接", "声音", "热键", "权限", "调参", "外观", "聊天", "系统", "浏览器"]);
  await expect(page.getByTestId("advanced-group-陪玩")).toHaveCount(0);
  await expect(page.getByTestId("advanced-group-通用")).toHaveCount(0);
  await expect(page.getByTestId("advanced-companion-moved")).toContainText("唤醒、交互和用量在琴音自己的页面里");
  await screenshot(page, { path: round7("settings"), animations: "disabled" });
  await page.getByTestId("advanced-open-companion").click();
  await expect(page.getByTestId("assistant-nav-call")).toHaveAttribute("aria-current", "page");

  // 所有设置页内容列一样宽（包括模型、连接这些以前更宽的页）
  const widths: number[] = [];
  for (const nav of ["game", "automation", "about"]) {
    await page.getByTestId(`settings-nav-${nav}`).click();
    widths.push(await page.locator("main .ui-scope").first().evaluate((el) => el.getBoundingClientRect().width));
  }
  for (const tab of ["system", "models", "connections", "appearance", "chat", "call", "reply"]) {
    await openSettingsTab(page, tab);
    // 唤醒、交互在角色页：量那一页的内容列（聊天藏着也挂在页面里）
    const column = tab === "call" || tab === "reply" ? page.getByTestId(`assistant-${tab}-tab`) : page.locator("main .ui-scope").first();
    widths.push(await column.evaluate((el) => el.getBoundingClientRect().width));
    if (tab === "models" || tab === "connections") await screenshot(page, { path: testInfo.outputPath(`settings-${tab}.png`) });
  }
  await screenshot(page, { path: testInfo.outputPath("settings-appearance.png") });
  expect(new Set(widths.map((w) => Math.round(w))).size).toBe(1);
});

// 设置重排（交接第十一节第 8 条）：旧地址都还认，落到新位置——她的 ui.open（ui://kotone/settings/call 等）、
// 旧对话里的“去看看”（「设置 → 怎么叫她 → 呼叫键」）、新写法（「琴音 → 唤醒 → 呼叫键」）。
test("old settings addresses for wake-up, interaction and usage land on her page; permissions is Settings → Permissions", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await expect(page.getByTestId("assistant-chat")).toBeVisible();
  // ADR 059 第 3 期：权限挪回「设置 → 权限」（ui://kotone/settings/permissions 打开那一页，不再是角色页的分页）
  await openChat(page);
  expect(await page.evaluate(() => (window as unknown as { kotoneUiOpen: (e: unknown) => string | null }).kotoneUiOpen({ uri: "ui://kotone/settings/permissions" }))).toBe("shown");
  await expect(page.getByTestId("advanced-nav-permissions")).toHaveAttribute("aria-current", "page");
  await expect(page.getByTestId("permissions-page")).toBeVisible();
  for (const [section, tab] of [["call", "call"], ["reply", "reply"], ["usage", "usage"]] as const) {
    // 从聊天页打开：她带你过去（玩家在别的页面时先放进右侧栏等玩家点，见 ui-open.spec.ts）
    await openChat(page);
    expect(await page.evaluate((uri) => (window as unknown as { kotoneUiOpen: (e: unknown) => string | null }).kotoneUiOpen({ uri }), `ui://kotone/settings/${section}`)).toBe("shown");
    await expect(page.getByTestId(`assistant-nav-${tab}`), section).toHaveAttribute("aria-current", "page");
    await expect(page.getByTestId(`settings-${tab}`), section).toBeVisible();
  }
  // 设置里还在的分页照旧
  await openChat(page);
  expect(await page.evaluate(() => (window as unknown as { kotoneUiOpen: (e: unknown) => string | null }).kotoneUiOpen({ uri: "ui://kotone/settings/models" }))).toBe("shown");
  await expect(page.getByTestId("advanced-nav-models")).toHaveAttribute("aria-current", "page");
  for (const [where, tab, anchor] of [
    ["设置 → 怎么叫她 → 呼叫键", "call", "settings-call-hotkey"],
    ["琴音 → 唤醒 → 语音唤醒", "call", "settings-call-wake"],
    ["琴音 → 设置 → 快捷指令", "call", "companion-title"],
    ["琴音 → 交互 → 声音与弹幕", "reply", "settings-reply-output"],
    // 角色页的「权限」分页只剩她做事的几个习惯（执行中先接一句……；对局复盘的开关搬去了游戏库自带的自动化，ADR 069 第 3 期），设置说明里写的位置还是它
    ["琴音 → 权限", "permissions", ""],
    ["琴音 → 用量", "usage", ""],
  ] as const) {
    await page.getByTestId("settings-nav-game").click();
    await page.evaluate(async (w) => (await import("/src/lib/stores/navigation.ts")).openLocation(w), where);
    await expect(page.getByTestId(`assistant-nav-${tab}`), where).toHaveAttribute("aria-current", "page");
    if (anchor) await expect(page.locator(`#${anchor}`), where).toBeInViewport();
  }
  // 悬浮窗与聊天流已整合至「设置 → 聊天」：新旧路径都直达那里
  for (const where of ["设置 → 聊天", "设置 → 聊天 → 悬浮窗", "琴音 → 交互 → 悬浮窗", "设置 → 她怎么回答 → 气泡"]) {
    await page.getByTestId("settings-nav-game").click();
    await page.evaluate(async (w) => (await import("/src/lib/stores/navigation.ts")).openLocation(w), where);
    await expect(page.getByTestId("advanced-nav-chat"), where).toHaveAttribute("aria-current", "page");
    if (where !== "设置 → 聊天") await expect(page.locator("#bubble-settings"), where).toBeInViewport();
  }
  // 「设置 → 权限」是那一张权限表（ADR 059 第 3 期）
  await page.getByTestId("settings-nav-game").click();
  await page.evaluate(async () => (await import("/src/lib/stores/navigation.ts")).openLocation("设置 → 权限"));
  await expect(page.getByTestId("advanced-nav-permissions")).toHaveAttribute("aria-current", "page");
  // 「她用的模型」的旧位置都落到聊天页
  for (const where of ["设置 → 她怎么回答 → 她用的模型", "琴音 → 设置 → AI 连接", "聊天页 → 她用的模型"]) {
    expect(await page.evaluate(async (w) => (await import("/src/lib/stores/navigation.ts")).parseLocation(w), where), where)
      .toEqual({ page: "assistant", section: "chat", anchor: "chat-model" });
  }
});

test("settings descriptions collapse into ⓘ HelpTip popovers (hover, click-pin, focus, Esc) while live status stays inline", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/#/settings?onboarding=never");
  await openSettingsTab(page, "sound");

  // SettingsSection 说明默认收进 ⓘ 气泡，不直接平铺占用页面
  const sectionHelp = page.getByTestId("sound-microphone-help");
  const sectionTip = page.getByTestId("sound-microphone-help-content");
  await expect(sectionHelp).toBeVisible();
  await expect(sectionHelp).toHaveAttribute("aria-expanded", "false");
  await expect(sectionTip).toHaveCount(0);
  await expect(page.getByText("呼叫和唤醒词共用。")).toHaveCount(0);

  // Hover 展开，移进气泡内不会闪烁关闭
  await sectionHelp.hover();
  await expect(sectionHelp).toHaveAttribute("aria-expanded", "true");
  await expect(sectionTip).toBeVisible();
  await expect(sectionTip).toContainText("呼叫和唤醒词共用。");
  await sectionTip.hover();
  await page.waitForTimeout(220);
  await expect(sectionTip).toBeVisible();

  // 按 Esc 立即关闭
  await page.keyboard.press("Escape");
  await expect(sectionTip).toHaveCount(0);
  await expect(sectionHelp).toHaveAttribute("aria-expanded", "false");

  // 点击切换固定，移开鼠标保持展开，点外部关闭
  await sectionHelp.click();
  await expect(sectionTip).toBeVisible();
  await page.mouse.move(10, 10);
  await page.waitForTimeout(220);
  await expect(sectionTip).toBeVisible();
  // 防视口裁切：气泡位于可视区域内
  const tipBox = await sectionTip.boundingBox();
  expect(tipBox).not.toBeNull();
  expect(tipBox!.x).toBeGreaterThanOrEqual(0);
  expect(tipBox!.y).toBeGreaterThanOrEqual(0);
  expect(tipBox!.x + tipBox!.width).toBeLessThanOrEqual(1280);
  expect(tipBox!.y + tipBox!.height).toBeLessThanOrEqual(860);
  await page.mouse.click(10, 10);
  await expect(sectionTip).toHaveCount(0);

  // 键盘 Focus 展开，按 Esc 关闭（也验证 ToggleField 透传 SettingsRow 的 ⓘ 气泡）
  const duckHelp = page.locator("label", { hasText: "录音时降低扬声器音量" }).locator("..").locator('[data-slot="help-tip-trigger"]');
  await expect(duckHelp).toBeVisible();
  await page.keyboard.press("Tab");
  await duckHelp.focus();
  const duckTip = page.locator('[data-slot="help-tip-content"]');
  await expect(duckTip).toBeVisible();
  await expect(duckTip).toContainText("她在听你说话时暂时降低扬声器音量，结束后恢复。");
  await page.keyboard.press("Escape");
  await expect(duckTip).toHaveCount(0);

  // 高优先级运行状态保留直出（inlineDescription）：系统页的“当前进程权限”
  await openSettingsTab(page, "system");
  await expect(page.getByText("当前进程权限")).toBeVisible();
  await expect(page.getByText(/^(普通用户|管理员|检测中…)$/)).toBeVisible();
});
