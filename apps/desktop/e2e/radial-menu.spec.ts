import { expect, test } from "@playwright/test";
import { openSettingsTab } from "./nav";

test("overlay radial menu renders deadzone cancel, hover pop, confirm pulse and hides when closed", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  await page.goto("/#/overlay");

  await expect(page.getByTestId("radial-menu")).toHaveCount(0);

  const sampleSlots = [
    {
      index: 0,
      id: "slot-1",
      label: "报状态",
      icon: "eye",
      kind: "ask",
      subtitle: "帮我看一眼当前情况",
      available: true,
      blockedReason: null,
    },
    {
      index: 1,
      id: "slot-2",
      label: "更多",
      icon: "layers",
      kind: "submenu",
      subtitle: "2 项操作",
      available: true,
      blockedReason: null,
    },
    {
      index: 2,
      id: "slot-3",
      label: "发消息",
      icon: "send",
      kind: "tool",
      subtitle: "发到游戏聊天",
      available: false,
      blockedReason: "需在权限里改为允许",
    },
    {
      index: 3,
      id: "slot-4",
      label: "",
      icon: "",
      kind: "empty",
      subtitle: "",
      available: false,
      blockedReason: null,
    },
    {
      index: 4,
      id: "slot-5",
      label: "报点",
      icon: "flag",
      kind: "ask",
      subtitle: "留意关键位置",
      available: true,
      blockedReason: null,
    },
    {
      index: 5,
      id: "slot-6",
      label: "提醒",
      icon: "bell",
      kind: "ask",
      subtitle: "记一下待会儿提醒",
      available: true,
      blockedReason: null,
    },
  ];

  // 1. 打开并停在中心死区
  await page.evaluate(async (slots) => {
    const { showRadialPreview } = await import("/src/lib/radialMenu.ts");
    showRadialPreview({
      open: true,
      revision: 1,
      centerX: 640,
      centerY: 360,
      deadzonePx: 38,
      slotCount: 6,
      setName: "全局轮盘",
      gameId: null,
      submenuTitle: null,
      cursorAngleDeg: 0,
      cursorDistancePx: 12,
      hoveredSlot: null,
      confirmedSlot: null,
      soundEnabled: false,
      soundVolume: 55,
      slots: slots as never,
    });
  }, sampleSlots);

  const menu = page.getByTestId("radial-menu");
  await expect(menu).toBeVisible();
  await expect(menu).toHaveAttribute("data-open", "true");
  await expect(menu).toHaveCSS("pointer-events", "none");
  await expect(page.getByTestId("radial-center")).toContainText("松开取消");
  await expect(page.getByTestId("radial-indicator")).toBeVisible();
  await expect(page.getByTestId("radial-submenu-badge")).toHaveCount(1);
  await expect(page.locator("[data-testid^='radial-sector-']")).toHaveCount(6);
  await expect(page.getByTestId("radial-sector-2")).toHaveAttribute("data-available", "false");

  // 2. 指针移入第 0 扇区
  await page.evaluate(async (slots) => {
    const { showRadialPreview } = await import("/src/lib/radialMenu.ts");
    showRadialPreview({
      open: true,
      revision: 2,
      centerX: 640,
      centerY: 360,
      deadzonePx: 38,
      slotCount: 6,
      setName: "全局轮盘",
      gameId: null,
      submenuTitle: null,
      cursorAngleDeg: 5,
      cursorDistancePx: 92,
      hoveredSlot: 0,
      confirmedSlot: null,
      soundEnabled: false,
      soundVolume: 55,
      slots: slots as never,
    });
  }, sampleSlots);

  await expect(page.getByTestId("radial-sector-0")).toHaveAttribute("data-active", "true");
  await expect(page.getByTestId("radial-sector-1")).toHaveAttribute("data-active", "false");
  await expect(page.getByTestId("radial-center")).toContainText("报状态");

  // 3. 松开确认第 0 扇区：先闪确认态，随后自动收起
  await page.evaluate(async (slots) => {
    const { showRadialPreview } = await import("/src/lib/radialMenu.ts");
    showRadialPreview({
      open: false,
      revision: 3,
      centerX: 640,
      centerY: 360,
      deadzonePx: 38,
      slotCount: 6,
      setName: "全局轮盘",
      gameId: null,
      submenuTitle: null,
      cursorAngleDeg: 5,
      cursorDistancePx: 92,
      hoveredSlot: 0,
      confirmedSlot: 0,
      soundEnabled: false,
      soundVolume: 55,
      slots: slots as never,
    });
  }, sampleSlots);

  await expect(page.getByTestId("radial-sector-0")).toHaveAttribute("data-confirmed", "true");
  await expect(page.getByTestId("radial-menu")).toHaveCount(0);

  // 4. 再次打开后直接取消关闭
  await page.evaluate(async (slots) => {
    const { showRadialPreview } = await import("/src/lib/radialMenu.ts");
    showRadialPreview({
      open: true,
      revision: 4,
      centerX: 640,
      centerY: 360,
      deadzonePx: 38,
      slotCount: 6,
      setName: "全局轮盘",
      gameId: null,
      submenuTitle: null,
      cursorAngleDeg: 0,
      cursorDistancePx: 0,
      hoveredSlot: null,
      confirmedSlot: null,
      soundEnabled: false,
      soundVolume: 55,
      slots: slots as never,
    });
  }, sampleSlots);
  await expect(page.getByTestId("radial-menu")).toBeVisible();

  await page.evaluate(async (slots) => {
    const { showRadialPreview } = await import("/src/lib/radialMenu.ts");
    showRadialPreview({
      open: false,
      revision: 5,
      centerX: 640,
      centerY: 360,
      deadzonePx: 38,
      slotCount: 6,
      setName: "全局轮盘",
      gameId: null,
      submenuTitle: null,
      cursorAngleDeg: 0,
      cursorDistancePx: 0,
      hoveredSlot: null,
      confirmedSlot: null,
      soundEnabled: false,
      soundVolume: 55,
      slots: slots as never,
    });
  }, sampleSlots);
  await expect(page.getByTestId("radial-menu")).toHaveCount(0);
});

test("settings WYSIWYG radial editor edits slots, presets, per-game sets, and tests feel live", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await page.goto("/#/settings?onboarding=never");
  await openSettingsTab(page, "hotkeys");

  const editor = page.getByTestId("radial-menu-editor");
  await expect(editor).toBeVisible();

  // 1. 切换 4 / 6 / 8 扇区数量
  await expect(editor.locator("[data-testid^='radial-editor-sector-']")).toHaveCount(6);
  await editor.getByTestId("radial-count-4").click();
  await expect(editor.locator("[data-testid^='radial-editor-sector-']")).toHaveCount(4);
  await editor.getByTestId("radial-count-8").click();
  await expect(editor.locator("[data-testid^='radial-editor-sector-']")).toHaveCount(8);
  await editor.getByTestId("radial-count-6").click();
  await expect(editor.locator("[data-testid^='radial-editor-sector-']")).toHaveCount(6);

  // 2. 点击第 0 扇区，改为问琴音并保存
  await editor.getByTestId("radial-editor-sector-0").click();
  await editor.getByTestId("radial-kind-ask").click();
  await editor.getByTestId("radial-slot-label").fill("查态势");
  await editor.getByTestId("radial-ask-text").fill("帮我看看现在场上局势");
  await expect(editor.getByTestId("radial-editor-sector-0")).toContainText("查态势");
  await editor.getByTestId("radial-save").click();

  const savedAfterSlot = await page.evaluate(async () => (await import("/src/lib/ipc/browserMock.ts")).getSettings());
  expect(savedAfterSlot.radialMenu?.defaultSet.slots[0]?.label).toBe("查态势");
  expect(savedAfterSlot.radialMenu?.defaultSet.slots[0]?.action).toEqual({
    type: "ask",
    text: "帮我看看现在场上局势",
  });

  // 3. 一键填入常用预设，并进入第 4 格（下标 3）子轮盘再返回
  await editor.getByTestId("radial-preset-btn").click();
  await expect(editor.getByTestId("radial-editor-sector-0")).toContainText("报状态");
  await editor.getByTestId("radial-editor-sector-3").click();
  await editor.getByTestId("radial-edit-submenu").click();
  await expect(editor.getByTestId("radial-submenu-banner")).toBeVisible();
  await expect(editor.locator("[data-testid^='radial-editor-sector-']")).toHaveCount(4);
  await editor.getByTestId("radial-back-root").click();
  await expect(editor.getByTestId("radial-submenu-banner")).toHaveCount(0);
  await expect(editor.locator("[data-testid^='radial-editor-sector-']")).toHaveCount(6);

  // 4. 添加并切换按游戏覆盖，再删除
  await editor.getByTestId("radial-add-game-input").fill("demo-game");
  await editor.getByTestId("radial-add-game-btn").click();
  await expect(editor.getByTestId("radial-set-game-demo-game")).toBeVisible();
  await editor.getByTestId("radial-set-default").click();
  await editor.getByTestId("radial-set-game-demo-game").click();
  await editor.getByTestId("radial-remove-game-btn").click();
  await expect(editor.getByTestId("radial-set-game-demo-game")).toHaveCount(0);

  // 5. 开启「试手感」交互预览并移动指针到正上方第 0 扇区
  await editor.getByTestId("radial-preview-toggle").click();
  const svgBox = await editor.getByTestId("radial-editor-svg").boundingBox();
  expect(svgBox).not.toBeNull();
  const cx = svgBox!.x + svgBox!.width / 2;
  const cy = svgBox!.y + svgBox!.height / 2;
  await page.mouse.move(cx, cy - 90);
  await expect(editor.getByTestId("radial-editor-sector-0")).toHaveAttribute("data-preview-active", "true");
  await expect(editor.getByTestId("radial-editor-center")).toContainText("报状态");
});
