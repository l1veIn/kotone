import { expect, test } from "@playwright/test";
import { screenshot } from "./screenshot.cjs";

// 「游戏适配」：启动路径（launchPath）等。保存时整份 profile 原样带回：新字段和原有字段都不能丢。
// “允许自动化输入”“让她操作”两个开关挪到了「设置 → 权限」（ADR 059 第 3 期），测试在 permissions.spec.ts。

test("game profile saves the launch path without dropping other fields; the two permission switches moved to Settings → Permissions", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-game").click();
  await expect(page.getByRole("heading", { name: "游戏列表", exact: true })).toBeVisible();
  await page.getByTestId("manage-game-profiles").click();

  // 两个开关不在这里了：一句话指到「设置 → 权限」
  const generic = page.getByTestId("game-profile-generic");
  await generic.getByRole("button", { name: "编辑", exact: true }).click();
  await expect(generic.getByTestId("profile-allow-automation-input")).toHaveCount(0);
  await expect(generic.getByTestId("profile-computer-use")).toHaveCount(0);
  await expect(generic.getByTestId("profile-permissions-moved")).toContainText("设置 → 权限");
  await expect(generic.getByTestId("profile-launch-path")).toHaveValue("");
  await generic.getByRole("button", { name: "收起", exact: true }).click();

  const lol = page.getByTestId("game-profile-lol");
  await lol.getByRole("button", { name: "编辑", exact: true }).click();
  const editor = lol.getByTestId("game-profile-editor");
  await expect(editor.getByTestId("profile-launch-path")).toHaveValue("C:\\Riot Games\\Riot Client\\RiotClientServices.exe");
  await editor.getByTestId("profile-launch-path").fill("steam://rungameid/570");
  await editor.getByTestId("profile-companion-notes").fill("聊天在左下角");
  await screenshot(editor, { path: testInfo.outputPath("game-profile-editor.png") });
  await editor.getByRole("button", { name: "保存", exact: true }).click();
  await expect(page.getByTestId("game-profile-editor")).toHaveCount(0);

  const saved = await page.evaluate(async () =>
    (await import("/src/lib/ipc.ts")).listProfiles().then((list) => list.find((p) => p.id === "lol")));
  expect(saved).toMatchObject({
    launchPath: "steam://rungameid/570",
    companionNotes: "聊天在左下角",
    openChatKey: "Enter",
    sendKey: "Enter",
    preSendDelayMs: 100,
    icon: "lol-kotone.webp",
    hotwords: ["闪现", "大龙", "gank", "打野", "推塔", "回城"],
  });
  expect(saved?.channels).toHaveLength(2);

  // 再打开编辑器：读回的是刚保存的值
  await lol.getByRole("button", { name: "编辑", exact: true }).click();
  await expect(lol.getByTestId("profile-launch-path")).toHaveValue("steam://rungameid/570");
  // “去改”打开「设置 → 权限」
  await lol.getByTestId("profile-open-permissions").click();
  await expect(page.getByTestId("permissions-game-lol")).toBeVisible();
});

test("notes moved into her memory are read-only on the old game page and point to Memory", async ({ page }, testInfo) => {
  // ADR 072 升级：陪玩说明搬进了她的游戏记忆的游戏（后端列游戏配置时标 notesInMemory），旧页面这一栏只读，一句话指到角色页「记忆」
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await page.evaluate(async () => {
    const ipc = await import("/src/lib/ipc.ts");
    const lol = (await ipc.listProfiles()).find((p) => p.id === "lol");
    if (lol) await ipc.saveProfile({ ...lol, companionNotes: "聊天在右下角", notesInMemory: true });
  });
  await page.getByTestId("settings-nav-game").click();
  await page.getByTestId("manage-game-profiles").click();
  // 没搬过的游戏照旧能写
  const generic = page.getByTestId("game-profile-generic");
  await generic.getByRole("button", { name: "编辑", exact: true }).click();
  await expect(generic.getByTestId("profile-companion-notes")).not.toHaveAttribute("readonly", "");
  await expect(generic.getByTestId("profile-companion-notes-moved")).toHaveCount(0);
  await generic.getByRole("button", { name: "收起", exact: true }).click();
  const lol = page.getByTestId("game-profile-lol");
  await lol.getByRole("button", { name: "编辑", exact: true }).click();
  const notes = lol.getByTestId("profile-companion-notes");
  await expect(notes).toHaveValue("聊天在右下角");
  await expect(notes).toHaveAttribute("readonly", "");
  await expect(lol.getByTestId("profile-companion-notes-moved")).toContainText("去角色页「记忆」改");
  await screenshot(lol, { path: testInfo.outputPath("game-profile-notes-moved.png") });
  await lol.getByTestId("profile-open-memory").click();
  await expect(page.getByTestId("memory-tab")).toBeVisible();
});

test("auto-detect lists installed games, matching ones first, and fills the launch path", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-game").click();
  await page.getByTestId("manage-game-profiles").click();
  const lol = page.getByTestId("game-profile-lol");
  await lol.getByRole("button", { name: "编辑", exact: true }).click();
  const editor = lol.getByTestId("game-profile-editor");
  await editor.getByTestId("profile-detect-games").click();
  const list = editor.getByTestId("profile-detected-games");
  // 英雄联盟的配置：进程名对得上的国服排第一
  await expect(list.locator("button").first()).toContainText("英雄联盟（国服）");
  await expect(list).toContainText("原神");
  await screenshot(editor, { path: testInfo.outputPath("game-profile-detect.png") });
  await editor.getByTestId("profile-detected-tencent:lol").click();
  await expect(editor.getByTestId("profile-launch-path")).toHaveValue('"C:\\WeGameApps\\英雄联盟\\WeGameLauncher\\launcher.exe"');
  await expect(list).toHaveCount(0);
});

test("local library opens the selected game's plugins and settings, then returns to its row", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1040, height: 800 });
  await page.goto("/#/settings?onboarding=never");
  await page.evaluate(() => localStorage.removeItem("kotone.installedGames"));
  await page.getByTestId("settings-nav-game").click();
  const list = page.getByTestId("installed-games");
  await expect(list.getByTestId("installed-game")).toHaveCount(3);
  const lol = list.locator('[data-game-id="tencent:lol"]');
  await expect(lol).toContainText("腾讯");
  await expect(lol.getByTestId("installed-game-icon")).toBeVisible();
  await expect(page.getByTestId("game-profile-lol")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("local-game-list.png"), animations: "disabled" });
  await lol.getByTestId("installed-game-detail").click();
  await expect(page.getByRole("heading", { name: "英雄联盟（国服）" })).toBeVisible();
  await expect(page.getByTestId("game-related-plugins")).toContainText("英雄联盟插件");
  const profile = page.getByTestId("game-profile-lol");
  await expect(profile).toContainText("闪现");
  await expect(page.getByTestId("game-profile-generic")).toHaveCount(0);
  await screenshot(page, { path: testInfo.outputPath("local-game-detail.png"), animations: "disabled" });
  await profile.getByRole("button", { name: "编辑", exact: true }).click();
  await expect(profile.getByTestId("game-profile-editor")).toBeVisible();
  await page.getByTestId("back-to-games").click();
  await expect(lol.getByTestId("installed-game-detail")).toBeFocused();
  await list.locator('[data-game-id="hoyo:hk4e_cn"]').getByTestId("installed-game-detail").click();
  await expect(page.getByText("这款游戏还没有专属配置。")).toBeVisible();
  await expect(page.getByTestId("game-related-plugins")).toContainText("暂无关联插件");
  await page.getByTestId("back-to-games").click();
  await list.getByTestId("installed-games-detect").click();
  await expect(list.getByTestId("installed-game")).toHaveCount(3);
});

// 控制台通道（ADR 032 决定 3）：只有声明了 consoleChat 的配置才有开关；内置配置都不带。
test("console chat switch shows only for profiles that declare it and reports the game folder", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await page.evaluate(async () => {
    const ipc = await import("/src/lib/ipc.ts");
    await ipc.saveProfile({
      id: "dota2", displayName: "Dota 2", processNames: ["dota2.exe"],
      openChatKey: "Enter", sendKey: "Enter", preOpenDelayMs: 20, prePasteDelayMs: 20, preSendDelayMs: 100,
      preferClipboardPaste: false, hotwords: [],
      channels: [
        { id: "team", displayName: "队伍", default: true, consoleCommand: "say_team" },
        { id: "all", displayName: "所有人", openChatKey: "Shift+Enter", consoleCommand: "say" },
      ],
      consoleChat: { cfgDir: "game/dota/cfg" },
    });
  });
  await page.getByTestId("settings-nav-game").click();
  await page.getByTestId("manage-game-profiles").click();

  const lol = page.getByTestId("game-profile-lol");
  await lol.getByRole("button", { name: "编辑", exact: true }).click();
  await expect(lol.getByTestId("game-profile-editor")).toBeVisible();
  await expect(lol.getByTestId("game-profile-console-chat")).toHaveCount(0);
  await lol.getByRole("button", { name: "收起", exact: true }).click();

  const dota = page.getByTestId("game-profile-dota2");
  await dota.getByRole("button", { name: "编辑", exact: true }).click();
  const section = dota.getByTestId("game-profile-console-chat");
  await expect(section).toContainText("autoexec.cfg");
  await expect(section).toContainText("封号风险");
  const toggle = section.getByTestId("profile-console-chat");
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect(section.getByTestId("profile-console-chat-status")).toContainText("game\\dota\\cfg");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await expect(section.getByTestId("profile-console-chat-status")).toContainText("已打开");
  await expect(section.getByTestId("profile-console-chat-status")).toContainText("F23");
  await screenshot(section, { path: testInfo.outputPath("console-chat.png") });
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  // 开关不改 profile：保存的配置里没有多出别的东西
  const saved = await page.evaluate(async () =>
    (await import("/src/lib/ipc.ts")).listProfiles().then((list) => list.find((p) => p.id === "dota2")));
  expect(saved?.consoleChat).toEqual({ cfgDir: "game/dota/cfg" });
});

// ADR 035 D5 → ADR 038：英雄联盟的配置里有英雄联盟插件给的一节：“读客户端数据”开关（默认开），
// 改的是插件的设置 plugins.lol.sources.client，不随“保存”走。风险提示不摆在这里（ADR 043 D8：插件的“风险和许可”弹窗，
// e2e/plugin-risk.spec.ts）。
test("the League profile shows the plugin's client-data switch and saves plugins.lol.sources.client", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto("/#/settings?onboarding=never");
  await page.getByTestId("settings-nav-game").click();
  await page.getByTestId("manage-game-profiles").click();

  // 别的游戏没有这个开关
  const generic = page.getByTestId("game-profile-generic");
  await generic.getByRole("button", { name: "编辑", exact: true }).click();
  await expect(generic.getByTestId("game-profile-lol-data")).toHaveCount(0);
  // 通用配置没有进程名，不算一个游戏：没有游戏事件
  await expect(generic.getByTestId("game-profile-events")).toHaveCount(0);
  await generic.getByRole("button", { name: "收起", exact: true }).click();

  const lol = page.getByTestId("game-profile-lol");
  await lol.getByRole("button", { name: "编辑", exact: true }).click();
  const box = lol.getByTestId("game-profile-lol-data");
  await expect(box).toContainText("读客户端数据");
  await expect(box).not.toContainText("可能违反腾讯的用户协议");
  const toggle = box.getByTestId("profile-lol-data");
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await screenshot(box, { path: testInfo.outputPath("lol-data-switch.png") });

  // 游戏事件（ADR 036）：通用的加英雄联盟局内的；浏览器预览里没有游戏在跑
  const events = lol.getByTestId("game-profile-events");
  await expect(events.getByTestId("game-profile-events-now")).toHaveText("现在没在跑");
  await expect(events.getByTestId("game-profile-events-list")).toContainText("阶段变化");
  await expect(events.getByTestId("game-profile-events-list")).toContainText("拿了大龙");

  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  const settings = await page.evaluate(async () => (await import("/src/lib/ipc.ts")).getSettings());
  expect(settings.plugins?.lol?.sources).toEqual({ client: false });
  // 读客户端数据关了：只剩通用的事
  await expect(events.getByTestId("game-profile-events-list")).not.toContainText("拿了大龙");
  await expect(events).toContainText("“读客户端数据”关着");
});
