import { expect, test } from "@playwright/test";
import { openSettingsTab } from "./nav";
import { screenshot } from "./screenshot.cjs";

// 覆盖层的穿透层（ADR 074 第 2 期）：后端发来的标注（已经换算成这块屏上的逻辑像素）照着画——框、圆圈、箭头、短文字、高亮；
// 点击穿透；到点自己拿掉；空了整个标注层都不在。弹幕轨在同一页（danmaku.spec.ts 照旧测它）。

test("the passthrough page draws the annotations it is sent and drops each one when its TTL runs out", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  await page.goto("/#/overlay");
  await page.evaluate(async () => {
    const { showAnnotationsPreview } = await import("/src/lib/overlay.ts");
    const now = Date.now();
    const soon = now + 2_500;
    showAnnotationsPreview([
      { id: 1, color: "#FFC53D", expiresAtMs: soon, kind: "rect", x: 100, y: 100, w: 200, h: 120 },
      { id: 2, color: "#FFC53D", expiresAtMs: soon, kind: "circle", cx: 600, cy: 300, r: 40 },
      { id: 3, color: "#FFC53D", expiresAtMs: soon, kind: "arrow", x1: 400, y1: 500, x2: 560, y2: 330 },
      { id: 4, color: "#FFC53D", expiresAtMs: soon, kind: "text", x: 600, y: 360, text: "龙坑" },
      { id: 5, color: "#00FF00", expiresAtMs: now + 60_000, kind: "highlight", x: 900, y: 500, w: 100, h: 80 },
      // 已经到点的不画
      { id: 6, color: "#FF0000", expiresAtMs: now - 1, kind: "rect", x: 10, y: 10, w: 10, h: 10 },
    ]);
  });
  const layer = page.getByTestId("overlay-annotations");
  const marks = page.getByTestId("overlay-mark");
  await expect(marks).toHaveCount(5);
  await expect(page.locator('[data-kind="text"] text')).toHaveText("龙坑");
  // 照后端给的位置画（逻辑像素，相对这块屏的左上角；线宽让外框多出一点）
  const box = await page.locator('[data-kind="rect"] rect').boundingBox();
  expect(box).not.toBeNull();
  expect(Math.abs(box!.x - 100)).toBeLessThanOrEqual(3);
  expect(Math.abs(box!.width - 200)).toBeLessThanOrEqual(5);
  const circle = await page.locator('[data-kind="circle"] circle').boundingBox();
  expect(Math.abs(circle!.x + circle!.width / 2 - 600)).toBeLessThanOrEqual(2);
  await expect(page.locator('[data-kind="arrow"] polygon')).toHaveCount(1);
  // 高亮的填充在同一个半透明的组里（叠在一起也只有一层的不透明度），每块自己只画边
  await expect(page.getByTestId("overlay-highlights")).toHaveAttribute("opacity", "0.25");
  await expect(page.getByTestId("overlay-highlights").locator("rect")).toHaveCount(1);
  await expect(page.locator('[data-kind="highlight"]')).toHaveAttribute("fill", "none");
  // 点击完全穿透：标注层不接鼠标，框里那一点下面不是它
  await expect(layer).toHaveCSS("pointer-events", "none");
  expect(await page.evaluate(() => document.elementFromPoint(200, 160)?.closest("svg") ?? null)).toBeNull();
  await screenshot(page, { path: testInfo.outputPath("overlay-annotations.png"), omitBackground: true });
  // 到点：前四个拿掉，高亮还在（它 60 秒）
  await expect(marks).toHaveCount(1);
  await expect(marks.first()).toHaveAttribute("data-kind", "highlight");
  // 几块高亮叠在一起：还是一个组、一层不透明度
  await page.evaluate(async () => {
    const { showAnnotationsPreview } = await import("/src/lib/overlay.ts");
    const later = Date.now() + 60_000;
    showAnnotationsPreview([0, 1, 2, 3].map((i) => (
      { id: 10 + i, color: "#00FF00", expiresAtMs: later, kind: "highlight" as const, x: 100 + i * 10, y: 100, w: 300, h: 200 })));
  });
  await expect(page.getByTestId("overlay-highlights")).toHaveCount(1);
  await expect(page.getByTestId("overlay-highlights").locator("rect")).toHaveCount(4);
  // 后端说全没了：整个标注层不在
  await page.evaluate(async () => (await import("/src/lib/overlay.ts")).showAnnotationsPreview([]));
  await expect(layer).toHaveCount(0);
});

// ADR 074 第 3 期“无内容零开销”：弹幕和标注都没有时，页面上什么都不画、也没有动画在跑（标注层只在收到新的一份或者到点时
// 重画，没有动画循环；弹幕只在飘的时候有一段动画）。穿透层窗口这时由后端整个藏起来（连同 WebView2 控制器，`set_layer`）。
test("with nothing to show the passthrough page draws nothing and runs no animation", async ({ page }) => {
  await page.goto("/#/overlay");
  await page.evaluate(async () => {
    const { showAnnotationsPreview } = await import("/src/lib/overlay.ts");
    showAnnotationsPreview([{ id: 1, color: "#FFC53D", expiresAtMs: Date.now() + 60_000, kind: "rect", x: 10, y: 10, w: 50, h: 50 }]);
  });
  // 浏览器预览里弹幕会自己飘一条示例：飘着的时候有一段动画
  await expect(page.getByTestId("danmaku-message")).toHaveCount(1);
  await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBeGreaterThan(0);
  await page.evaluate(async () => {
    (await import("/src/lib/overlay.ts")).showAnnotationsPreview([]);
    (await import("/src/lib/danmaku.ts")).showDanmakuPreview(null);
  });
  await expect(page.getByTestId("overlay-annotations")).toHaveCount(0);
  await expect(page.getByTestId("danmaku-message")).toHaveCount(0);
  expect(await page.evaluate(() => document.getAnimations().length)).toBe(0);
  expect(await page.evaluate(() => document.querySelectorAll("svg, [data-testid=danmaku-message]").length)).toBe(0);
});

test("media layer renders persistent stickers, solid masks, multiline text, and multi-track danmaku", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  await page.goto("/#/overlay");

  const tinyPng = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
  await page.evaluate(async (src) => {
    const { showAnnotationsPreview, showMediaPreview } = await import("/src/lib/overlay.ts");
    const { showDanmakuPreview } = await import("/src/lib/danmaku.ts");
    const now = Date.now();
    showAnnotationsPreview([
      { id: 1, color: "#000000", expiresAtMs: 0, kind: "rect", x: 0, y: 0, w: 1280, h: 720, fill: "#000000", opacity: 0.75, strokeWidth: 0 },
      { id: 2, color: "#FFFFFF", expiresAtMs: 0, kind: "text", x: 60, y: 60, text: "第一行\n第二行", fontSize: 28, background: "#111111" },
    ]);
    showMediaPreview([
      { id: 3, color: "#FFC53D", expiresAtMs: 0, kind: "image", x: 240, y: 80, w: 800, h: 560, src, fit: "contain", caption: "猫猫护体，别怕！" },
    ]);
    showDanmakuPreview([
      { id: 101, text: "第一条轨道", startedAtMs: now, expiresAtMs: now + 60_000, speedPxPerSec: 160, fontSize: 32, topOffsetPx: 80, color: "#FFFFFF", emote: "none", track: 0 },
      { id: 102, text: "第二条轨道", startedAtMs: now, expiresAtMs: now + 60_000, speedPxPerSec: 160, fontSize: 32, topOffsetPx: 80, color: "#00E5FF", emote: "none", track: 1 },
    ]);
  }, tinyPng);

  await expect(page.getByTestId("overlay-media")).toBeVisible();
  await expect(page.getByTestId("overlay-media")).toHaveCSS("pointer-events", "none");
  await expect(page.getByTestId("overlay-media-item")).toHaveCount(1);
  await expect(page.getByTestId("overlay-media-item").locator("figcaption")).toHaveText("猫猫护体，别怕！");
  await expect(page.locator('[data-kind="rect"]')).toHaveAttribute("fill", "#000000");
  await expect(page.locator('[data-kind="text"] tspan')).toHaveCount(2);

  const messages = page.getByTestId("danmaku-message");
  await expect(messages).toHaveCount(2);
  const firstBox = (await messages.nth(0).boundingBox())!;
  const secondBox = (await messages.nth(1).boundingBox())!;
  expect(secondBox.y).toBeGreaterThan(firstBox.y + firstBox.height - 2);

  // 清空后贴图层与标注层完整卸载
  await page.evaluate(async () => {
    const { showAnnotationsPreview, showMediaPreview } = await import("/src/lib/overlay.ts");
    const { showDanmakuPreview } = await import("/src/lib/danmaku.ts");
    showAnnotationsPreview([]);
    showMediaPreview([]);
    showDanmakuPreview(null);
  });
  await expect(page.getByTestId("overlay-media")).toHaveCount(0);
  await expect(page.getByTestId("overlay-annotations")).toHaveCount(0);
  await expect(messages).toHaveCount(0);
});

test("overlay settings default to OBS-capturable and allow pinning monitor", async ({ page }) => {
  await page.goto("/#/settings?onboarding=never");
  await openSettingsTab(page, "reply");
  const section = page.getByTestId("overlay-settings");
  await expect(section).toBeVisible();

  const hideSwitch = page.getByTestId("overlay-hide-capture");
  await expect(hideSwitch).toHaveAttribute("aria-checked", "false");
  await hideSwitch.click();
  await expect(hideSwitch).toHaveAttribute("aria-checked", "true");

  const monitorTrigger = page.getByTestId("overlay-monitor-select");
  await monitorTrigger.click();
  await page.getByRole("option", { name: "始终固定在主显示器" }).click();

  const saved = await page.evaluate(async () => (await import("/src/lib/ipc.ts")).getSettings());
  expect(saved.output.overlay).toMatchObject({ hideFromCapture: true, monitor: "primary" });
});
