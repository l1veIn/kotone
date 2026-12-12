import { expect, test } from "@playwright/test";
import { openElsewhere } from "./nav";

test("exclusive fullscreen warning stays across pages and can be dismissed for this session", async ({ page }) => {
  await page.goto("/#/settings");
  await expect(page.getByTestId("app-frame")).toHaveAttribute("data-ready", "true");
  const banner = page.getByTestId("fullscreen-overlay-warning");
  await expect(banner).toHaveCount(0);
  const warn = () => page.evaluate(async () => {
    const { fullscreenWarningStore } = await import("/src/lib/stores/ui.ts");
    fullscreenWarningStore.set(true);
  });
  await warn();
  await expect(banner).toBeVisible();
  await expect(banner.getByRole("status")).toContainText(/无边框|borderless/i);
  await openElsewhere(page);
  await expect(banner).toBeVisible();
  await banner.getByRole("button").click();
  await warn();
  await expect(banner).toHaveCount(0);
});
