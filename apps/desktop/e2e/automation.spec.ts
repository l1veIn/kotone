import { expect, test, type Page } from "@playwright/test";
import { screenshot } from "./screenshot.cjs";
import { BASE_TEMPLATE_COUNT } from "./nav";

// 「自动化」页（ADR 013 §8、ADR 045）：浏览器预览用示例数据，不运行任何程序。动作只有程序一种：
// 新建先选样子（说一句 / 放一行字 / 让她做 / 空白程序，和以前本体装的提醒、按键连点类，ADR 067 第 5 期）；▶ 只对用到游戏窗口的先倒数。
// 本体不内置任何自动化：列表里都是玩家（和她）的，没有“内置”标。

async function openAutomation(page: Page, tab: "overview" | "rules" | "activity" = "rules") {
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-automation").click();
  if (tab !== "overview") await page.getByTestId(`automation-nav-${tab}`).click();
  return page.getByTestId("automation-page");
}

test("activity home and library share live runs, reminders and history", async ({ page, baseURL }, testInfo) => {
  const origin = new URL(baseURL!).origin;
  const external: string[] = [];
  page.on("request", (request) => {
    // 本机回环上的（插件 MCP App 的沙盒代理页，预览里在 127.0.0.1 的另一个端口上）不算往外发
    if (/^https?:/.test(request.url()) && new URL(request.url()).origin !== origin && !/^(127\.0\.0\.1|localhost)$/.test(new URL(request.url()).hostname)) external.push(request.url());
  });
  await page.setViewportSize({ width: 1040, height: 1000 });
  const automation = await openAutomation(page, "activity");
  await expect(automation.getByRole("heading", { name: "自动化", exact: true })).toBeVisible();
  await expect(automation.getByText(/界面预览/)).toBeVisible();
  // 没有旧版“进行中 / 已保存”分页
  await expect(page.getByTestId("automation-nav-open")).toHaveCount(0);
  await expect(automation.getByText("Ctrl+Shift+F12", { exact: true })).toBeVisible();

  await expect(automation.getByTestId("automation-active")).toContainText("每秒按 Q");
  await expect(automation.getByTestId("automation-pending")).toContainText("打野有闪了");
  await expect(automation.getByTestId("automation-history")).toContainText("变黑就按回车");
  await screenshot(page, { path: testInfo.outputPath("activity-live.png"), animations: "disabled" });
  await automation.getByTestId("automation-nav-rules").click();
  const items = automation.getByTestId("automation-item");
  await expect(items).toHaveCount(4);
  // 本体不内置任何自动化（ADR 067 第 5 期）：没有“内置”标、不再把提醒排第一，都按名字排（“X 秒之后提醒我”是玩家自己的一条）
  await expect(items.first()).toContainText("界面示例：喝水提醒");
  await expect(items.last()).toContainText("X 秒之后提醒我");
  await expect(automation.getByText("内置", { exact: true })).toHaveCount(0);
  // 动作不再分种类：没有“播报”“程序”的标签；用到游戏窗口的写出来，会叫她的带个小标记
  await expect(automation.getByText("播报", { exact: true })).toHaveCount(0);
  const pressQ = items.filter({ hasText: "界面示例：连按某键" });
  await expect(pressQ.getByTestId("automation-item-window")).toHaveText("操作游戏窗口");
  await expect(items.first().getByTestId("automation-item-window")).toHaveCount(0);
  await expect(items.filter({ hasText: "界面示例：进加载界面看对面" }).getByTestId("automation-item-asks")).toHaveText("会叫琴音");
  await expect(pressQ.getByTestId("automation-item-asks")).toHaveCount(0);
  // 运行中的自动化：■ 停止；定时的显示“每天 22:00 · 下次 …”
  await expect(pressQ.getByTestId("automation-item-running")).toBeVisible();
  await expect(pressQ.getByTestId("automation-item-stop")).toBeVisible();
  await expect(items.filter({ hasText: "界面示例：喝水提醒" }).getByTestId("automation-item-schedule")).toContainText(/每天 22:00 · 下次/);
  // 不属于任何自动化的提醒（她设的，临时的）排在最上面，也能停
  const loose = automation.getByTestId("automation-loose");
  await expect(loose).toHaveCount(1);
  await expect(loose).toContainText("界面示例：打野有闪了");
  await expect(loose).toContainText(/临时提醒/);
  await screenshot(page, { path: testInfo.outputPath("automation-list.png"), animations: "disabled", fullPage: true });

  // 停下：运行中的停掉，等待中的提醒留着（ADR 045 D6）
  await automation.getByTestId("automation-stop-all").click();
  await expect(page.locator("[data-sonner-toast]").filter({ hasText: "已停止 1 个自动化" })).toBeVisible();
  await expect(pressQ.getByTestId("automation-item-play")).toBeVisible();
  await expect(loose).toHaveCount(1);
  await expect(automation.getByTestId("automation-stop-all")).toBeDisabled();
  await loose.getByTestId("automation-stop").click();
  await expect(loose).toHaveCount(0);

  // 详情：做什么（用不用游戏窗口）、参数、定时、最近的执行
  await pressQ.getByTestId("automation-item-toggle").click();
  const details = pressQ.getByTestId("automation-details");
  await expect(details.getByTestId("automation-detail-does")).toHaveText("运行一段程序 · 会操作游戏窗口（▶ 先倒数，让你切到游戏）");
  await expect(details).toContainText("按键、间隔（毫秒）、次数");
  await expect(details).toContainText("不定时");
  await expect(details.getByTestId("automation-run")).toHaveCount(1);
  // 用到游戏窗口的 ▶ 先填参数、倒数几秒（切到游戏）
  await pressQ.getByTestId("automation-item-play").click();
  await expect(pressQ.getByTestId("automation-run-panel").getByLabel("倒数秒数")).toBeVisible();
  await pressQ.getByTestId("automation-run-panel").getByRole("button", { name: "取消", exact: true }).click();

  // 全部记录：提醒写回答方式，没有种类标签
  await automation.getByTestId("automation-nav-activity").click();
  await expect(automation.getByTestId("automation-active")).toHaveCount(0);
  await expect(automation.getByTestId("automation-pending")).toHaveCount(0);
  await expect(page.locator("[data-sonner-toast]")).toHaveCount(0, { timeout: 10000 });
  await screenshot(page, { path: testInfo.outputPath("activity-idle.png"), animations: "disabled" });
  const history = automation.getByTestId("automation-history").getByTestId("automation-run");
  await expect(history).toHaveCount(3);
  const done = history.filter({ hasText: "界面示例：变黑就按回车" });
  await done.getByText("执行详情").click();
  await expect(done.getByText(/跑完 · 输入 1 次/)).toBeVisible();
  const reminder = history.filter({ hasText: "界面示例：打野有闪了" });
  await expect(reminder).toContainText("语音 + 弹幕");
  await expect(reminder).toContainText("已取消");
  expect(external).toEqual([]);
});

// 以前是本体装的“X 秒之后提醒我”；ADR 067 第 5 期起是玩家自己的一条（样子“X 秒之后提醒我”，或老用户升级后留下来的），▶ 照旧
test("a reminder automation asks what and when, then waits under its own item", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 900 });
  const automation = await openAutomation(page);
  const remind = automation.getByTestId("automation-item").filter({ hasText: "X 秒之后提醒我" });
  await remind.getByTestId("automation-item-play").click();
  const panel = remind.getByTestId("automation-run-panel");
  await expect(panel).toContainText("几秒之后");
  await expect(panel).toContainText("缺省：60");
  // 不用游戏窗口：不倒数
  await expect(panel.getByLabel("倒数秒数")).toHaveCount(0);
  await panel.getByTestId("automation-run-start").click();
  await expect(page.locator("[data-sonner-toast]").filter({ hasText: "缺少参数 提醒什么" })).toBeVisible();
  await panel.getByLabel("X 秒之后提醒我 提醒什么").fill("打小龙");
  await panel.getByLabel("X 秒之后提醒我 提醒什么").blur();
  await panel.getByLabel("X 秒之后提醒我 几秒之后").fill("300");
  await panel.getByLabel("X 秒之后提醒我 几秒之后").blur();
  await panel.getByTestId("automation-run-start").click();
  await expect(page.locator("[data-sonner-toast]").filter({ hasText: "已安排" })).toBeVisible();
  // 排上的提醒挂在提醒自己那一项下面，不再出现在“临时提醒”里；▶ 还能再排一条
  const waiting = remind.getByTestId("automation-item-pending");
  await expect(waiting).toHaveCount(1);
  await expect(waiting).toContainText("打小龙");
  await expect(waiting).toContainText(/[45] 分 \d+ 秒后/);
  await expect(automation.getByTestId("automation-loose").filter({ hasText: "打小龙" })).toHaveCount(0);
  await expect(remind.getByTestId("automation-item-play")).toBeVisible();
  await screenshot(page, { path: testInfo.outputPath("automation-reminder-pending.png"), animations: "disabled" });
  // 单条取消；记录也在它自己那一项下
  await waiting.getByTestId("automation-item-pending-cancel").click();
  await expect(waiting).toHaveCount(0);
  await remind.getByTestId("automation-item-toggle").click();
  const runs = remind.getByTestId("automation-details").getByTestId("automation-run");
  await expect(runs).toHaveCount(1);
  await expect(runs).toContainText("打小龙");
  await expect(runs).toContainText("语音 + 弹幕");
  await expect(runs).toContainText("已取消");
});

test("new automations start from a template: say, push, ask her, blank program, reminder and key programs", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 1400 });
  const automation = await openAutomation(page);
  await automation.getByTestId("automation-new").click();
  const templates = automation.getByTestId("automation-template");
  // 预览里没有用着一条龙预设的插件：只有总会列的那些
  await expect(templates).toHaveCount(BASE_TEMPLATE_COUNT);
  await expect(automation.locator('[data-template="onedragon-push"]')).toHaveCount(0);
  await expect(templates.nth(0)).toContainText("说一句");
  await expect(templates.nth(1)).toContainText("放一行字");
  await expect(templates.nth(2)).toContainText("让琴音做");
  await expect(templates.nth(2)).toContainText("每局最多 3 次");
  await expect(templates.nth(3)).toContainText("空白程序");
  // 以前本体装的提醒和按键连点类现在是样子（ADR 067 第 5 期），不再“复制内置的按键程序”
  for (const [at, name] of ["X 秒之后提醒我", "每隔几毫秒按一个键", "连点鼠标", "按住一个键几秒", "按一串键（连招）",
    "每隔几秒在聊天里发一句", "看到某段文字就点它或按键", "看到某个颜色就按键"].entries()) {
    await expect(templates.nth(4 + at)).toContainText(name);
  }
  await expect(automation.getByTestId("automation-template-keys")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("automation-templates.png"), animations: "disabled", fullPage: true });

  // 说一句：只填参数，程序折叠着
  await automation.locator('[data-template="say"]').click();
  const editor = automation.getByTestId("automation-editor");
  await expect(editor.getByTestId("automation-template-note")).toContainText("说一句");
  await expect(editor.getByTestId("automation-source")).toHaveCount(0);
  await expect(editor.getByTestId("automation-source-preview")).toHaveText("say(args.text)");
  await expect(editor.getByLabel("说什么", { exact: true })).toHaveValue("该看小地图了");
  await editor.getByLabel("自动化名字").fill("看小地图");
  await editor.getByLabel("说什么", { exact: true }).fill("该看一眼小地图了");
  await editor.getByLabel("说什么", { exact: true }).blur();
  await screenshot(page, { path: testInfo.outputPath("automation-editor-say.png"), animations: "disabled", fullPage: true });
  await editor.getByRole("button", { name: "保存", exact: true }).click();
  const say = automation.getByTestId("automation-item").filter({ hasText: "看小地图" });
  await expect(say).toBeVisible();
  await expect(say.getByTestId("automation-item-window")).toHaveCount(0);
  // 不用游戏窗口：▶ 不倒数，直接运行
  await say.getByTestId("automation-item-play").click();
  await expect(say.getByTestId("automation-run-panel")).toContainText("缺省：该看一眼小地图了");
  await expect(say.getByTestId("automation-run-panel").getByLabel("倒数秒数")).toHaveCount(0);
  await say.getByTestId("automation-run-start").click();
  await expect(page.locator("[data-sonner-toast]").filter({ hasText: "已开始" })).toBeVisible();
  await say.getByTestId("automation-item-toggle").click();
  await expect(say.getByTestId("automation-detail-does")).toHaveText("运行一段程序 · 不操作游戏窗口（▶ 马上开始）");
  await expect(say.getByTestId("automation-run")).toHaveCount(1);
  // 编辑：程序折叠，展开能看到（也能收起）
  await say.getByTestId("automation-edit").click();
  await expect(editor.getByLabel("说什么", { exact: true })).toHaveValue("该看一眼小地图了");
  await editor.getByTestId("automation-source-toggle").click();
  await expect(editor.getByTestId("automation-source")).toHaveValue("say(args.text)");
  await expect(editor.getByTestId("automation-param")).toHaveCount(1);
  await editor.getByRole("button", { name: "取消", exact: true }).click();

  // 放一行字（以前叫“推送一条”，第 9b 期改名）
  await automation.getByTestId("automation-new").click();
  await automation.locator('[data-template="push"]').click();
  await expect(editor.getByTestId("automation-source-preview")).toHaveText("line(args.text)");
  await expect(editor.getByLabel("显示什么", { exact: true })).toHaveValue("记得买真眼");
  await editor.getByLabel("自动化名字").fill("买眼");
  await editor.getByRole("button", { name: "保存", exact: true }).click();
  await expect(automation.getByTestId("automation-item").filter({ hasText: "买眼" })).toBeVisible();

  // 让她做：会叫她，写清楚花 AI 调用；不交给她当工具
  await automation.getByTestId("automation-new").click();
  await automation.locator('[data-template="ask"]').click();
  await expect(editor.getByTestId("automation-ask-cost")).toContainText("每局最多 3 次");
  await expect(editor.getByTestId("automation-source-preview")).toHaveText("ask(args.request)");
  await editor.getByLabel("自动化名字").fill("问问局势");
  await editor.getByRole("button", { name: "保存", exact: true }).click();
  const ask = automation.getByTestId("automation-item").filter({ hasText: "问问局势" });
  await expect(ask.getByTestId("automation-item-asks")).toHaveText("会叫琴音");
  await ask.getByTestId("automation-item-toggle").click();
  await expect(ask.getByTestId("automation-detail-does")).toContainText("会叫琴音：每运行一次花一次 AI 调用");
  await expect(ask.getByTestId("saved-automation-agent")).toBeHidden();

  // 空白程序：直接写源码
  await automation.getByTestId("automation-new").click();
  await automation.locator('[data-template="blank"]').click();
  await expect(editor.getByTestId("automation-source")).toHaveValue(/-- 在这里写程序/);
  await expect(editor.getByTestId("automation-param")).toHaveCount(0);
  await editor.getByLabel("自动化名字").fill("喝水");
  await editor.getByTestId("automation-source").fill('danmaku("该喝水了")');
  await editor.getByRole("button", { name: "保存", exact: true }).click();
  const blank = automation.getByTestId("automation-item").filter({ hasText: "喝水" }).filter({ hasNotText: "界面示例" });
  await expect(blank).toBeVisible();
  await blank.getByTestId("automation-item-toggle").click();
  await blank.getByTestId("automation-edit").click();
  // 没有参数的直接展开源码
  await expect(editor.getByTestId("automation-source")).toHaveValue('danmaku("该喝水了")');
  await editor.getByRole("button", { name: "取消", exact: true }).click();
  await expect(automation.getByTestId("automation-item")).toHaveCount(8);
});

// ADR 067 第 5 期：「新建自动化」选一个按键连点类的样子，存下来是玩家自己的一条（不标“内置”，用到游戏窗口）；样子本身不装进库、
// 不在列表里，选过之后还在“新建”里能再选。
test("picking a key template makes your own automation and the template stays out of the list", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 1400 });
  const automation = await openAutomation(page);
  const items = automation.getByTestId("automation-item");
  await expect(items).toHaveCount(4);
  for (const name of ["每隔几毫秒按一个键", "连点鼠标", "按住一个键几秒"]) await expect(items.filter({ hasText: name })).toHaveCount(0);

  await automation.getByTestId("automation-new").click();
  await automation.locator('[data-template="key-repeat"]').click();
  const editor = automation.getByTestId("automation-editor");
  await expect(editor.getByTestId("automation-template-note")).toContainText("每隔几毫秒按一个键");
  await expect(editor.getByLabel("按哪个键", { exact: true })).toHaveValue("F");
  await expect(editor.getByTestId("automation-source-preview")).toHaveText(/every\(args\.interval_ms/);
  await editor.getByLabel("自动化名字").fill("连按 E 拾取");
  await editor.getByLabel("按哪个键", { exact: true }).fill("E");
  await editor.getByLabel("按哪个键", { exact: true }).blur();
  await screenshot(page, { path: testInfo.outputPath("automation-template-keys.png"), animations: "disabled", fullPage: true });
  await editor.getByRole("button", { name: "保存", exact: true }).click();

  const mine = items.filter({ hasText: "连按 E 拾取" });
  await expect(mine).toBeVisible();
  await expect(mine.getByTestId("automation-item-window")).toHaveText("操作游戏窗口");
  await expect(mine.getByText("内置", { exact: true })).toHaveCount(0);
  await expect(items).toHaveCount(5);
  // 样子本身不在列表里
  await expect(items.filter({ hasText: "每隔几毫秒按一个键" })).toHaveCount(0);
  await mine.getByTestId("automation-item-toggle").click();
  await mine.getByTestId("automation-edit").click();
  await expect(editor.getByLabel("按哪个键", { exact: true })).toHaveValue("E");
  await editor.getByRole("button", { name: "取消", exact: true }).click();
  // 还能再选同一个样子
  await automation.getByTestId("automation-new").click();
  await expect(automation.locator('[data-template="key-repeat"]')).toBeVisible();
});

test("a built-in key program can be copied and changed into your own", async ({ page }) => {
  await page.setViewportSize({ width: 1040, height: 1100 });
  const automation = await openAutomation(page);
  const pressQ = automation.getByTestId("automation-item").filter({ hasText: "界面示例：连按某键" });
  await pressQ.getByTestId("automation-item-toggle").click();
  await pressQ.getByTestId("automation-copy").click();
  const editor = automation.getByTestId("automation-editor");
  await expect(editor.getByRole("heading", { name: "新建自动化" })).toBeVisible();
  await expect(automation.getByTestId("automation-template")).toHaveCount(0);
  await expect(editor.getByLabel("自动化名字")).toHaveValue("界面示例：连按某键（副本）");
  await expect(editor.getByTestId("automation-source-preview")).toHaveText(/^every\(args\.interval/);
  await editor.getByLabel("按键", { exact: true }).fill("E");
  await editor.getByLabel("按键", { exact: true }).blur();
  await editor.getByRole("button", { name: "保存", exact: true }).click();
  const copy = automation.getByTestId("automation-item").filter({ hasText: "（副本）" });
  await expect(copy.getByTestId("automation-item-window")).toHaveText("操作游戏窗口");
  await expect(automation.getByTestId("automation-item")).toHaveCount(5);
});

test("saved automations can be created with params and a schedule, edited and deleted", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 1100 });
  const automation = await openAutomation(page);
  await expect(automation.getByTestId("automation-item")).toHaveCount(4);

  await automation.getByTestId("automation-new").click();
  await automation.locator('[data-template="blank"]').click();
  const editor = automation.getByTestId("automation-editor");
  await editor.getByLabel("自动化名字").fill("每隔一会按 E");
  await editor.getByTestId("automation-source").fill("every(args.interval, function() key(args.key) end, { times = 3 })");
  await editor.getByRole("button", { name: "添加参数", exact: true }).click();
  await editor.getByRole("button", { name: "添加参数", exact: true }).click();
  await expect(editor.getByTestId("automation-param")).toHaveCount(2);
  await editor.getByLabel("参数 1 名").fill("interval");
  await editor.getByLabel("参数 1 名").blur();
  await editor.getByLabel("参数 1 显示名").fill("间隔");
  await editor.getByLabel("参数 1 显示名").blur();
  await editor.getByLabel("参数 2 名").fill("key");
  await editor.getByLabel("参数 2 名").blur();
  await editor.getByLabel("参数 2 类型").click();
  await page.getByRole("option", { name: "按键", exact: true }).click();
  await expect(editor.getByTestId("automation-param").nth(1)).toContainText("没有缺省值 = 运行时必须填");
  // 定时：工作日 09:30
  await editor.getByTestId("automation-schedule-enabled").check();
  await editor.getByLabel("定时方式").click();
  await page.getByRole("option", { name: "工作日（周一到周五）", exact: true }).click();
  await editor.getByTestId("automation-schedule-time").fill("09:30");
  await expect(editor.getByTestId("automation-schedule")).toContainText("30 9 * * 1-5");
  await editor.getByLabel("定时 key").fill("E");
  await editor.getByLabel("定时 key").blur();
  await screenshot(page, { path: testInfo.outputPath("automation-editor.png"), fullPage: true });
  await editor.getByRole("button", { name: "保存", exact: true }).click();

  const saved = automation.getByTestId("automation-item").filter({ hasText: "每隔一会按 E" });
  await expect(saved).toBeVisible();
  await expect(saved.getByTestId("automation-item-schedule")).toContainText(/工作日 09:30 · 下次/);
  // 程序里有 key()：用到游戏窗口
  await expect(saved.getByTestId("automation-item-window")).toBeVisible();
  await saved.getByTestId("automation-item-toggle").click();
  await expect(saved.getByTestId("automation-details")).toContainText("间隔、key");
  await expect(saved.getByTestId("automation-details")).toContainText("30 9 * * 1-5");
  await saved.getByTestId("automation-edit").click();
  await expect(editor.getByLabel("自动化名字")).toHaveValue("每隔一会按 E");
  await expect(editor.getByTestId("automation-schedule-time")).toHaveValue("09:30");
  // 有参数：程序折叠，参数在上面直接填（没有缺省值的标 *）
  await expect(editor.getByTestId("automation-fill")).toContainText("间隔");
  await expect(editor.getByTestId("automation-fill")).toContainText(/key\s*\*/);
  await editor.getByLabel("自动化名字").fill("每隔一会按某键");
  await editor.getByRole("button", { name: "保存", exact: true }).click();
  const renamed = automation.getByTestId("automation-item").filter({ hasText: "每隔一会按某键" });
  await expect(renamed).toBeVisible();
  // 编辑完回到列表，详情还开着
  await expect(renamed.getByTestId("automation-details")).toBeVisible();
  await renamed.getByTestId("automation-delete").click();
  await renamed.getByRole("button", { name: "确认删除", exact: true }).click();
  await expect(automation.getByTestId("automation-item")).toHaveCount(4);
});

test("game events: the LoL template is off, and an 'ask her' automation saves with its trigger (ADR 036)", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 1100 });
  const automation = await openAutomation(page);

  // 关着的事件触发：列表里不显示触发，详情里写“已暂停”（以前用本体装的“英雄联盟进加载界面播报突破口”看，ADR 067 第 5 期起它是
  // 英雄联盟插件带的实例，这里换成玩家自己的同样一条）
  const template = automation.getByTestId("automation-item").filter({ hasText: "界面示例：进加载界面看对面" });
  await expect(template.getByText("内置", { exact: true })).toHaveCount(0);
  await expect(template.getByTestId("automation-item-asks")).toHaveText("会叫琴音");
  await expect(template.getByTestId("automation-item-trigger")).toHaveCount(0);
  await template.getByTestId("automation-item-toggle").click();
  await expect(template.getByTestId("automation-detail-trigger")).toHaveText("已暂停（League of Legends · 阶段变化 · 每局一次）");
  // 会叫她的不交给她当工具
  await expect(template.getByTestId("saved-automation-agent")).toBeHidden();

  await automation.getByTestId("automation-new").click();
  await automation.locator('[data-template="ask"]').click();
  const editor = automation.getByTestId("automation-editor");
  await editor.getByLabel("自动化名字").fill("进对局一分钟提醒买眼");
  await editor.getByLabel("让她做什么", { exact: true }).fill("提醒我买真眼，一句话");
  await editor.getByLabel("让她做什么", { exact: true }).blur();
  await expect(editor.getByTestId("automation-ask-cost")).toContainText("每局最多 3 次");
  await editor.getByTestId("automation-trigger-enabled").check();
  await editor.getByTestId("automation-trigger-game").click();
  await page.getByRole("option", { name: "League of Legends", exact: true }).click();
  // 英雄联盟专用的事带“哪一边”。“阶段变化”（和“进入某阶段满多少秒”）是游戏中心发的，ADR 069 第 4 期删了：不在选择里，
  // 游戏开了 / 关了这些是游戏库的事
  await editor.getByTestId("automation-trigger-event").click();
  await expect(page.getByRole("option", { name: "阶段变化", exact: true })).toHaveCount(0);
  await expect(page.getByRole("option", { name: "游戏关了", exact: true })).toHaveCount(1);
  await page.getByRole("option", { name: "三杀以上", exact: true }).click();
  await expect(editor.getByTestId("automation-trigger-team")).toBeVisible();
  await expect(editor.getByTestId("automation-trigger-phase")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("automation-trigger.png"), fullPage: true });
  await editor.getByRole("button", { name: "保存", exact: true }).click();

  const saved = automation.getByTestId("automation-item").filter({ hasText: "进对局一分钟提醒买眼" });
  await expect(saved.getByTestId("automation-item-trigger")).toHaveText("League of Legends · 三杀以上 · 每局一次");
  await saved.getByTestId("automation-item-toggle").click();
  await expect(saved.getByTestId("automation-detail-does")).toContainText("会叫琴音");
  await saved.getByTestId("automation-edit").click();
  await expect(editor.getByTestId("automation-trigger-event")).toContainText("三杀以上");
  await expect(editor.getByLabel("让她做什么", { exact: true })).toHaveValue("提醒我买真眼，一句话");
});

test("activity controls and the schedule shortcut work in a narrow window", async ({ page }) => {
  await page.setViewportSize({ width: 460, height: 740 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByRole("button", { name: /进行中的自动化/ }).click();
  const home = page.getByTestId("automation-page");
  const active = home.getByTestId("automation-active");
  const pending = home.getByTestId("automation-pending");
  await active.getByRole("button", { name: /停止/ }).click();
  await expect(active).toHaveCount(0);
  await pending.getByRole("button", { name: /取消/ }).click();
  await expect(pending).toHaveCount(0);
  await home.getByTestId("automation-nav-overview").click();
  await home.getByTestId("automation-overview-rules").getByRole("button", { name: /喝水提醒/ }).click();
  const item = home.getByTestId("automation-item").filter({ hasText: "界面示例：喝水提醒" });
  await expect(item.getByTestId("automation-item-toggle")).toBeFocused();
  await expect(item.getByTestId("automation-details")).toBeVisible();
});

test("an automation she saved waits for your OK; allowing clears it, and a changed program needs it again (ADR 046)", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 1100 });
  // 她存的：改设置要你允许，放歌默认能调
  const source = 'tool("settings.update", { patch = { ui = { theme = "dark" } } })\ntool("music.player", { action = "play", query = "晚安" })\nsay("换好了")';
  await page.addInitScript((source) => {
    (window as unknown as { __kotoneAutomationSeed: unknown }).__kotoneAutomationSeed = [{ name: "晚上换深色", source }];
  }, source);
  const automation = await openAutomation(page, "overview");

  // 概览页：等你确认的在顶部醒目展示，写着要允许什么；点开直达触发规则页里它那一项
  const waiting = automation.getByTestId("automation-waiting");
  await expect(waiting.getByTestId("automation-waiting-item")).toHaveCount(1);
  await expect(waiting).toContainText("晚上换深色");
  await expect(waiting).toContainText("settings.update：会修改设置");
  await screenshot(page, { path: testInfo.outputPath("activity-waiting.png"), animations: "disabled" });
  await waiting.getByTestId("automation-waiting-item").click();
  const item = automation.getByTestId("automation-item").filter({ hasText: "晚上换深色" });
  await expect(item.getByTestId("automation-item-waiting")).toHaveText("等你确认");
  await expect(item.getByTestId("automation-item-unusable")).toHaveCount(0);
  // 点开：会调用哪些、要允许什么、你允许的是哪段程序
  const tools = item.getByTestId("automation-details").getByTestId("automation-tools");
  await expect(tools.getByTestId("automation-tool")).toHaveText(["settings.update", "放歌（music.player）"]);
  await expect(tools.getByTestId("automation-tools-confirm")).toContainText("settings.update：会修改设置");
  await expect(tools.getByTestId("automation-tools-source")).toContainText('tool("settings.update"');
  await screenshot(page, { path: testInfo.outputPath("automation-waiting.png"), animations: "disabled", fullPage: true });
  // 允许之前 ▶ 不运行，只是点开这一块
  await item.getByTestId("automation-item-toggle").click();
  await expect(item.getByTestId("automation-details")).toHaveCount(0);
  await item.getByTestId("automation-item-play").click();
  await expect(item.getByTestId("automation-tools-confirm")).toBeVisible();
  await expect(item.getByTestId("automation-run-panel")).toHaveCount(0);

  // 允许：标记和确认那一块都没了，首页也不再列；▶ 能运行了
  await item.getByTestId("automation-allow").click();
  await expect(page.locator("[data-sonner-toast]").filter({ hasText: "允许了：「晚上换深色」运行的时候不再问你" })).toBeVisible();
  await expect(item.getByTestId("automation-item-waiting")).toHaveCount(0);
  await expect(item.getByTestId("automation-tools-confirm")).toHaveCount(0);
  await expect(item.getByTestId("automation-tool")).toHaveText(["settings.update", "放歌（music.player）"]);
  await item.getByTestId("automation-item-play").click();
  await expect(page.locator("[data-sonner-toast]").filter({ hasText: "已开始" })).toBeVisible();
  await automation.getByTestId("automation-nav-overview").click();
  await expect(automation.getByTestId("automation-waiting")).toHaveCount(0);
  await automation.getByTestId("automation-nav-rules").click();

  // 改了程序要重新允许：存的按钮变成“允许并保存”；改回原样又不用
  await item.getByTestId("automation-item-toggle").click();
  await item.getByTestId("automation-edit").click();
  const editor = automation.getByTestId("automation-editor");
  await expect(editor.getByTestId("automation-tool")).toHaveText(["settings.update", "放歌（music.player）"]);
  await expect(editor.getByTestId("automation-save")).toHaveText("保存");
  await editor.getByTestId("automation-source").fill(`${source}\ntool("lol.scout")`);
  await expect(editor.getByTestId("automation-save")).toHaveText("允许并保存");
  await expect(editor.getByTestId("automation-tools-confirm")).toContainText("settings.update：会修改设置");
  // 调不了的写原因，照样能存
  await expect(editor.getByTestId("automation-tools-unusable")).toContainText("lol.scout 的结果是别人写的字");
  await expect(editor.getByTestId("automation-tools-unusable")).toContainText("照样能存");
  await screenshot(page, { path: testInfo.outputPath("automation-editor-allow.png"), animations: "disabled", fullPage: true });
  await editor.getByTestId("automation-source").fill(source);
  await expect(editor.getByTestId("automation-save")).toHaveText("保存");
  // 工具名不是直接写的：说清楚，存不进来
  await editor.getByTestId("automation-source").fill("tool(args.name)");
  await expect(editor.getByTestId("automation-tools-error")).toContainText("tool() 的第一个参数要直接写工具名");
  await editor.getByTestId("automation-save").click();
  await expect(editor.getByRole("alert")).toContainText("tool() 的第一个参数要直接写工具名");
  // 存下改过的程序：点“允许并保存”就一起允许了；调不了的那个让它标“用不了”
  await editor.getByTestId("automation-source").fill(`${source}\ntool("lol.scout")`);
  await expect(editor.getByTestId("automation-save")).toHaveText("允许并保存");
  await editor.getByTestId("automation-save").click();
  await expect(editor).toHaveCount(0);
  await expect(item.getByTestId("automation-item-waiting")).toHaveCount(0);
  await expect(item.getByTestId("automation-item-unusable")).toHaveText("用不了");
  await expect(item.getByTestId("automation-tools-unusable")).toContainText("lol.scout");
  await item.getByTestId("automation-item-play").click();
  await expect(page.locator("[data-sonner-toast]").filter({ hasText: "lol.scout 的结果是别人写的字" })).toBeVisible();
});

test("a state-condition automation shows its condition, can be paused and keeps it on save (ADR 075)", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 1100 });
  // 她存的一条按状态条件触发的（条件是程序，界面只显示、能开关；措辞待玩家定）
  await page.addInitScript(() => {
    (window as unknown as { __kotoneAutomationSeed: unknown }).__kotoneAutomationSeed = [{
      name: "存款够了提醒", source: 'say("钱够了")',
      on: { state: "farm", when: "me.gold >= 3000 and me.alive", forSecs: 2, resetWhen: "me.gold < 2500", enabled: true },
    }];
  });
  const automation = await openAutomation(page);
  const rule = "状态条件 · farm · me.gold >= 3000 and me.alive · 连续 2 秒 · 等 me.gold < 2500 成立后才再触发";
  const item = automation.getByTestId("automation-item").filter({ hasText: "存款够了提醒" });
  await expect(item.getByTestId("automation-item-trigger")).toHaveText(rule);
  // 不按事件目录猜“不会发生”
  await expect(item.getByTestId("automation-item-trigger-off")).toHaveCount(0);
  await item.getByTestId("automation-item-toggle").click();
  await expect(item.getByTestId("automation-details")).toContainText("状态条件");
  await expect(item.getByTestId("automation-detail-trigger")).toHaveText(rule);

  // 编辑：没有游戏事件那一块，状态条件照原文显示、只能开关
  await item.getByTestId("automation-edit").click();
  const editor = automation.getByTestId("automation-editor");
  await expect(editor.getByTestId("automation-trigger")).toHaveCount(0);
  await expect(editor.getByTestId("automation-state-trigger")).toContainText("按状态条件运行");
  await expect(editor.getByTestId("automation-state-trigger-rule")).toHaveText(rule);
  await expect(editor.getByTestId("automation-state-trigger-enabled")).toBeChecked();
  await screenshot(page, { path: testInfo.outputPath("automation-state-trigger.png"), fullPage: true });
  await editor.getByTestId("automation-state-trigger-enabled").uncheck();
  await editor.getByRole("button", { name: "保存", exact: true }).click();

  // 存下来条件还在，只是暂停了
  const paused = automation.getByTestId("automation-item").filter({ hasText: "存款够了提醒" });
  await expect(paused.getByTestId("automation-item-trigger")).toHaveCount(0);
  await expect(paused.getByTestId("automation-detail-trigger")).toHaveText(`已暂停（${rule}）`);
  await paused.getByTestId("automation-edit").click();
  await expect(editor.getByTestId("automation-state-trigger-enabled")).not.toBeChecked();
  await expect(editor.getByTestId("automation-state-trigger-rule")).toHaveText(rule);
});

test("a state condition on a plugin's namespace shows the plugin's name, not its id (ADR 075 review)", async ({ page }) => {
  // 装着的插件（预览里的音乐插件）显示插件名；没装的（上面的 farm）照 id
  await page.addInitScript(() => {
    (window as unknown as { __kotoneAutomationSeed: unknown }).__kotoneAutomationSeed = [{
      name: "在放歌提醒", source: 'say("在放歌")',
      on: { state: "music", when: "playing ~= nil", enabled: true },
    }];
  });
  const automation = await openAutomation(page);
  const item = automation.getByTestId("automation-item").filter({ hasText: "在放歌提醒" });
  await expect(item.getByTestId("automation-item-trigger")).toHaveText("状态条件 · 网易云音乐 · playing ~= nil");
});

test("dashboard overview shows metrics, 4 trigger capability guides, dual previews and quick jumps", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1100, height: 1000 });
  const automation = await openAutomation(page, "overview");

  // 顶部分段导航栏：默认选中概览
  await expect(automation.getByTestId("automation-nav-overview")).toHaveAttribute("aria-current", "page");
  await expect(automation.getByTestId("automation-nav").getByRole("button")).toHaveText(["概览", "触发规则", /最近活动/]);

  // 核心指标卡：已启用规则、近期运行、待处理（无待确认时显示“状态正常”）
  await expect(automation.getByTestId("automation-metric-rules")).toContainText("1");
  await expect(automation.getByTestId("automation-metric-rules")).toContainText("/ 4");
  await expect(automation.getByTestId("automation-metric-rules")).toContainText("自定义 4 · 插件自带 0");
  await expect(automation.getByTestId("automation-metric-runs")).toContainText("3");
  await expect(automation.getByTestId("automation-metric-runs")).toContainText("运行中 1 · 等待 1");
  await expect(automation.getByTestId("automation-metric-review")).toHaveAttribute("data-attention", "false");
  await expect(automation.getByTestId("automation-metric-review")).toContainText("状态正常");

  // 4 张能力引导卡片
  await expect(automation.getByTestId("automation-guide-event")).toContainText("游戏 / 插件事件");
  await expect(automation.getByTestId("automation-guide-state")).toContainText("状态条件");
  await expect(automation.getByTestId("automation-guide-hotkey")).toContainText("热键触发");
  await expect(automation.getByTestId("automation-guide-schedule")).toContainText("定时计划");

  // 双栏摘要预览：最近活动 + 常用规则
  await expect(automation.getByTestId("automation-overview-activity").getByTestId("automation-overview-run")).toHaveCount(3);
  await expect(automation.getByTestId("automation-overview-rules").getByTestId("automation-overview-rule")).toHaveCount(4);
  await screenshot(page, { path: testInfo.outputPath("automation-overview.png"), animations: "disabled", fullPage: true });

  // 常用规则快捷开关：暂停再恢复「喝水提醒」
  const drinkRule = automation.getByTestId("automation-overview-rule").filter({ hasText: "界面示例：喝水提醒" });
  const drinkSwitch = drinkRule.getByTestId("automation-overview-rule-toggle");
  await expect(drinkSwitch).toHaveAttribute("data-state", "checked");
  await drinkSwitch.click();
  await expect(drinkSwitch).toHaveAttribute("data-state", "unchecked");
  await expect(automation.getByTestId("automation-metric-rules")).toContainText("0");
  await drinkSwitch.click();
  await expect(drinkSwitch).toHaveAttribute("data-state", "checked");

  // 概览卡片快捷跳转：点击「查看全部」→ 最近活动；点击「管理全部」→ 触发规则
  await automation.getByTestId("automation-overview-view-activity").click();
  await expect(automation.getByTestId("automation-nav-activity")).toHaveAttribute("aria-current", "page");
  await automation.getByTestId("automation-nav-overview").click();
  await automation.getByTestId("automation-overview-view-rules").click();
  await expect(automation.getByTestId("automation-nav-rules")).toHaveAttribute("aria-current", "page");

  // 点击「事件」引导卡进入新建：选完模板后自动开启「按游戏事件运行」，取消后回到概览
  await automation.getByTestId("automation-nav-overview").click();
  await automation.getByTestId("automation-guide-event").click();
  await expect(automation.getByTestId("automation-preset-banner")).toHaveAttribute("data-preset", "event");
  await automation.locator('[data-template="say"]').click();
  await expect(automation.getByTestId("automation-trigger-enabled")).toBeChecked();
  await automation.getByRole("button", { name: "取消", exact: true }).click();
  await expect(automation.getByTestId("automation-nav-overview")).toHaveAttribute("aria-current", "page");

  // 点击「定时计划」引导卡进入新建：选完模板后自动开启「定时运行」
  await automation.getByTestId("automation-guide-schedule").click();
  await expect(automation.getByTestId("automation-preset-banner")).toHaveAttribute("data-preset", "schedule");
  await automation.locator('[data-template="say"]').click();
  await expect(automation.getByTestId("automation-schedule-enabled")).toBeChecked();
  await automation.getByRole("button", { name: "取消", exact: true }).click();
  await expect(automation.getByTestId("automation-nav-overview")).toHaveAttribute("aria-current", "page");
});

test("rules view filters by category and keyword; review metric jumps straight to confirm filter", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 1000 });
  await page.addInitScript(() => {
    (window as unknown as { __kotoneAutomationSeed: unknown }).__kotoneAutomationSeed = [{
      name: "待确认示例规则",
      source: 'tool("settings.update", { patch = {} })\nsay("ok")',
    }];
  });
  const automation = await openAutomation(page, "overview");

  // 有待确认规则时指标卡高亮，点击一键切到触发规则的「需确认」筛选
  const reviewCard = automation.getByTestId("automation-metric-review");
  await expect(reviewCard).toHaveAttribute("data-attention", "true");
  await expect(reviewCard).toContainText("1 条需确认");
  await reviewCard.click();
  await expect(automation.getByTestId("automation-nav-rules")).toHaveAttribute("aria-current", "page");
  await expect(automation.getByTestId("automation-filter-confirm")).toHaveAttribute("aria-pressed", "true");
  await expect(automation.getByTestId("automation-item")).toHaveCount(1);
  await expect(automation.getByTestId("automation-item")).toContainText("待确认示例规则");

  // 切换分类筛选胶囊：已启用 / 我创建的 / 插件自带 / 全部
  await automation.getByTestId("automation-filter-enabled").click();
  await expect(automation.getByTestId("automation-item")).toHaveCount(1);
  await expect(automation.getByTestId("automation-item")).toContainText("界面示例：喝水提醒");

  await automation.getByTestId("automation-filter-plugin").click();
  await expect(automation.getByTestId("automation-rules-filtered-empty")).toBeVisible();
  await automation.getByTestId("automation-rules-reset").click();
  await expect(automation.getByTestId("automation-filter-all")).toHaveAttribute("aria-pressed", "true");
  await expect(automation.getByTestId("automation-item")).toHaveCount(5);

  // 关键词搜索 + 清除
  const search = automation.getByTestId("automation-rules-search");
  await search.fill("连按某键");
  await expect(automation.getByTestId("automation-item")).toHaveCount(1);
  await expect(automation.getByTestId("automation-item")).toContainText("界面示例：连按某键");
  await automation.getByTestId("automation-rules-search-clear").click();
  await expect(automation.getByTestId("automation-item")).toHaveCount(5);

  // 深度链接定位某条规则：自动切到 rules 并展开目标规则
  await automation.getByTestId("automation-nav-overview").click();
  await page.evaluate(async () => {
    (await import("/src/lib/stores/navigation.ts")).openTarget({ page: "automation", anchor: "preview-auto-2" });
  });
  await expect(automation.getByTestId("automation-nav-rules")).toHaveAttribute("aria-current", "page");
  const target = automation.getByTestId("automation-item").filter({ hasText: "界面示例：喝水提醒" });
  await expect(target.getByTestId("automation-details")).toBeVisible();
});

test("activity view filters by status and clears finished history while keeping live runs", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 1000 });
  const automation = await openAutomation(page, "activity");

  // 全部：1 运行中 + 1 等待中 + 1 已完成历史
  await expect(automation.getByTestId("automation-active")).toBeVisible();
  await expect(automation.getByTestId("automation-pending")).toBeVisible();
  await expect(automation.getByTestId("automation-history").getByTestId("automation-run")).toHaveCount(1);

  // 运行中筛选：仅看进行中/等待中，不显示历史
  await automation.getByTestId("automation-activity-filter-running").click();
  await expect(automation.getByTestId("automation-active")).toBeVisible();
  await expect(automation.getByTestId("automation-pending")).toBeVisible();
  await expect(automation.getByTestId("automation-history")).toHaveCount(0);

  // 成功筛选：仅看已完成
  await automation.getByTestId("automation-activity-filter-success").click();
  await expect(automation.getByTestId("automation-active")).toHaveCount(0);
  await expect(automation.getByTestId("automation-history").getByTestId("automation-run")).toHaveCount(1);
  await expect(automation.getByTestId("automation-history")).toContainText("变黑就按回车");

  // 失败筛选：当前无失败记录
  await automation.getByTestId("automation-activity-filter-failed").click();
  await expect(automation.getByTestId("automation-activity-empty")).toBeVisible();

  // 回到全部并清空历史记录：历史清空、运行中与等待中保留
  await automation.getByTestId("automation-activity-filter-all").click();
  await automation.getByTestId("automation-activity-clear").click();
  await expect(page.locator("[data-sonner-toast]").filter({ hasText: "已清空 1 条历史记录" })).toBeVisible();
  await expect(automation.getByTestId("automation-active")).toBeVisible();
  await expect(automation.getByTestId("automation-pending")).toBeVisible();
  await expect(automation.getByTestId("automation-history").getByTestId("automation-run")).toHaveCount(0);
  await expect(automation.getByTestId("automation-activity-clear")).toBeDisabled();
});
