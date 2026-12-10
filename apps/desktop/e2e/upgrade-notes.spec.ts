// “欢迎回到 Kotone 0.2.0”升级欢迎页（ADR 072“搬完告诉玩家” + 0.1.x 老用户升级体验）：
// 升级后首次打开显示简洁安心卡（强调原用法完全没变 + 亮出原热键）与 DeepSeek Key 推荐卡；
// 完整迁移清单、备份与回滚说明默认折叠在下方，展开后每节齐全；点“先只用原来的语音输入”/“知道了”后不再自动弹出，「关于」里可再看；
// 新装的不出来、「关于」里也没有入口。浏览器预览里用 `window.__kotoneUpgradeNotesSeed` 模拟升级记录，不碰真数据。
import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

/** 界面上的中文原文（固定的几句全文对上，改了说法这里跟着就对，漏了一条就不对）。 */
const zh: Record<string, string> = JSON.parse(
  readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "messages", "zh-CN", "system.json"), "utf8"),
);

type Note = { atMs: number; what: string; kind: string; step?: string; path?: string; error?: string };
type Seed = {
  notes: Note[];
  backupDir?: string | null;
  home?: string;
  readError?: string;
  readErrorFrom?: number;
  dismissError?: string;
};

const BACKUP = "C:\\Users\\me\\.kotone\\backup-before-0.2";
const NOTES: Note[] = [
  { atMs: 1, step: "backup", kind: "backup", path: BACKUP,
    what: `升级以前的数据整份备份在 ${BACKUP}（模型和缓存没有备份）；要回到 0.2.0 以前的版本，用这个文件夹` },
  { atMs: 2, step: "settings", kind: "reset", what: "对局复盘的开关恢复了默认（开）：复盘现在是游戏库自带的自动化" },
  { atMs: 3, step: "game-library", kind: "carried", what: "自己加的游戏「我的游戏」搬进了游戏库" },
  { atMs: 4, step: "hotkeys", kind: "changed", what: "热键「F6」变成了自动化“热键：查战绩”：去「自动化」页点“允许”" },
  { atMs: 5, step: "instances", kind: "carried", what: "说话键 CapsLock（按住说话）照旧" },
  { atMs: 6, step: "companion-notes", kind: "error", what: "写给她的「英雄联盟」说明没写进她的记忆", error: "拒绝访问" },
  // 以前写的、没有步骤的（第 2–4 步各期）
  { atMs: 7, kind: "changed", what: "以前的一句没有步骤的变化" },
];

async function open(page: Page, seed: Seed | null, automations: unknown[] = [], onboarding = "never") {
  await page.addInitScript(([value, autos]) => {
    const w = window as unknown as { __kotoneUpgradeNotesSeed?: unknown; __kotoneAutomationSeed?: unknown };
    if (value) w.__kotoneUpgradeNotesSeed = value;
    w.__kotoneAutomationSeed = autos;
  }, [seed, automations] as const);
  await page.goto(`/#/settings?onboarding=${onboarding}`);
  await settingsReady(page);
}

/** 设置页启动时那一串做完了（要不要打开这一页已经定了）：再断言“没有出来”才算数。 */
async function settingsReady(page: Page) {
  await expect(page.getByTestId("app-frame")).toHaveAttribute("data-ready", "true");
}

async function openAbout(page: Page) {
  await page.getByRole("button", { name: "关于", exact: true }).click();
  await expect(page.getByTestId("about-page")).toBeVisible();
  // 「关于」查过有没有升级记录了：再断言入口有没有
  await expect(page.getByTestId("about-upgrade-checked")).toBeAttached();
}

async function expandDetails(page: Page) {
  const toggle = page.getByTestId("upgrade-details-toggle");
  await expect(toggle).toBeVisible();
  if ((await toggle.getAttribute("aria-expanded")) !== "true") {
    await toggle.click();
  }
  await expect(page.getByTestId("upgrade-details")).toBeVisible();
}

const upgraded = { notes: NOTES, backupDir: BACKUP, home: "C:\\Users\\me\\.kotone" };

test("升级以后第一次打开：首屏简洁展示旧习惯照旧与 DeepSeek Key 推荐，展开后完整迁移清单/备份/回滚齐全", async ({ page }) => {
  await open(page, upgraded);
  const dialog = page.getByTestId("upgrade-notes");
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveAttribute("data-ready", "true");
  await expect(dialog.getByRole("heading", { name: zh.system_upgrade_welcome_title })).toBeVisible();
  await expect(dialog).toContainText(zh.system_upgrade_welcome_subtitle);

  // 首屏安心卡：原热键高亮 + 核心定心丸
  const reassurance = dialog.getByTestId("upgrade-reassurance");
  await expect(reassurance).toBeVisible();
  await expect(reassurance.getByTestId("upgrade-hotkey-highlights")).toContainText("说话键 CapsLock（按住说话）照旧");
  await expect(reassurance).toContainText(zh.system_upgrade_reassurance_hotkey);

  // 强烈推荐填入 DeepSeek Key 卡片（浏览器预览默认未绑定琴音连接）
  const cta = dialog.getByTestId("upgrade-deepseek-cta");
  await expect(cta).toBeVisible();
  await expect(cta).toContainText(zh.system_upgrade_cta_title);
  await expect(dialog.getByTestId("upgrade-notes-setup-key")).toBeVisible();

  // 出错了：单列在顶部（不藏在折叠里），带原因
  const errors = dialog.getByTestId("upgrade-errors");
  await expect(errors.getByTestId("upgrade-error")).toHaveCount(1);
  await expect(errors).toContainText("写给她的「英雄联盟」说明没写进她的记忆");
  await expect(errors).toContainText("原因：拒绝访问");

  // 完整迁移清单默认折叠，点击后展开
  await expect(dialog.getByTestId("upgrade-details")).toHaveCount(0);
  await expandDetails(page);

  // 照搬了的：固定的名字 + 记下的（游戏库、插件带的自动化和键两组）
  const carried = dialog.getByTestId("upgrade-carried");
  await expect(carried).toContainText("你的 Key 和 API 连接");
  await expect(carried).toContainText("你自己写的自动化");
  await expect(carried).toContainText("每个游戏的聊天键和频道");
  await expect(carried).toContainText("网易云音乐的登录（不用重新登录）");
  await expect(carried).toContainText(zh.system_upgrade_carried_mcp);
  await expect(carried).toContainText("英雄联盟插件自带的那条上");
  const carriedGroups = carried.getByTestId("upgrade-group");
  await expect(carriedGroups).toHaveCount(2);
  await expect(carriedGroups.nth(0)).toHaveAttribute("data-step", "game-library");
  await expect(carriedGroups.nth(0)).toContainText("游戏库");
  await expect(carriedGroups.nth(0)).toContainText("自己加的游戏「我的游戏」搬进了游戏库");
  await expect(carriedGroups.nth(1)).toHaveAttribute("data-step", "instances");
  await expect(carriedGroups.nth(1)).toContainText("说话键 CapsLock（按住说话）照旧");

  // 恢复了默认的：固定的名字 + 记下的
  const reset = dialog.getByTestId("upgrade-reset");
  await expect(reset).toContainText("对局复盘的开关：复盘现在是游戏库自带的自动化");
  await expect(reset).toContainText("网易云音乐的音质");
  await expect(reset).toContainText("「角色 → 交互」里的“自动卡片”开关");
  await expect(reset.getByTestId("upgrade-group")).toHaveCount(1);
  await expect(reset.getByTestId("upgrade-note")).toHaveText(["对局复盘的开关恢复了默认（开）：复盘现在是游戏库自带的自动化"]);

  // 别的变化：热键一组，没有步骤的放最后“其他”
  const changed = dialog.getByTestId("upgrade-changed");
  const changedGroups = changed.getByTestId("upgrade-group");
  await expect(changedGroups).toHaveCount(2);
  await expect(changedGroups.nth(0)).toHaveAttribute("data-step", "hotkeys");
  await expect(changedGroups.nth(1)).toHaveAttribute("data-step", "other");
  await expect(changedGroups.nth(1)).toContainText("其他");
  await expect(changedGroups.nth(1)).toContainText("以前的一句没有步骤的变化");

  // 出错条目不混进明细节
  await expect(dialog.getByTestId("upgrade-note").filter({ hasText: "没写进她的记忆" })).toHaveCount(0);

  // 备份在哪：路径、打开文件夹、备份那一笔
  const backup = dialog.getByTestId("upgrade-backup");
  await expect(backup.getByTestId("upgrade-backup-dir")).toHaveText(BACKUP);
  await expect(backup.getByTestId("upgrade-backup-intro")).toHaveText(zh.system_upgrade_backup_dir);
  await expect(backup.getByTestId("upgrade-backup-note")).toContainText("模型和缓存没有备份");
  await backup.getByTestId("upgrade-backup-open").click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { __kotoneUpgradeBackupOpened?: number }).__kotoneUpgradeBackupOpened ?? 0)).toBe(1);

  // 不能直接装回旧版本（写明数据文件夹）
  const rollback = dialog.getByTestId("upgrade-rollback");
  await expect(rollback).toContainText("不能直接装回 0.2.0 以前的版本");
  await expect(rollback).toContainText("C:\\Users\\me\\.kotone");
  await expect(rollback.getByTestId("upgrade-rollback-steps").getByRole("listitem")).toHaveText([
    zh.system_upgrade_rollback_step_quit,
    zh.system_upgrade_rollback_step_install,
    zh.system_upgrade_rollback_step_rename.replace("{home}", "C:\\Users\\me\\.kotone"),
    zh.system_upgrade_rollback_step_copy,
    zh.system_upgrade_rollback_step_models,
    zh.system_upgrade_rollback_step_open,
  ]);
  await expect(rollback).toContainText("装完先别打开它");
  await expect(rollback).toContainText("upgrade-notes-seen.json");
  await expect(rollback).not.toContainText("恢复默认");

  // 0.2.0 还有这些变化：6 条全文、照这个先后
  await expect(dialog.getByTestId("upgrade-more").getByRole("listitem")).toHaveText([
    zh.system_upgrade_more_welcome,
    zh.system_upgrade_more_stop,
    zh.system_upgrade_more_asr,
    zh.system_upgrade_more_hotkeys.replace("{name}", "琴音"),
    zh.system_upgrade_more_lua,
    zh.system_upgrade_more_agent,
  ]);
  // 没有改写过的自动化：这一节不出来
  await expect(dialog.getByTestId("upgrade-renamed")).toHaveCount(0);
});

test("点“填入 DeepSeek Key”关闭升级页、记下已读并直接进入填 Key 引导步骤", async ({ page }) => {
  await open(page, upgraded);
  await expect(page.getByTestId("upgrade-notes")).toBeVisible();
  await page.getByTestId("upgrade-notes-setup-key").click();
  await expect(page.getByTestId("upgrade-notes")).toHaveCount(0);
  await expect(page.getByTestId("onboarding-key-step")).toBeVisible();

  await page.reload();
  await settingsReady(page);
  await expect(page.getByTestId("upgrade-notes")).toHaveCount(0);
});

test("点“回到旧版琴音”快捷入口与「关于」里的入口：直接展开并定位到回滚区，带下载旧版与打开数据目录按钮", async ({ page }) => {
  await open(page, upgraded);
  const dialog = page.getByTestId("upgrade-notes");
  await expect(dialog.getByTestId("upgrade-details")).toHaveCount(0);
  await dialog.getByTestId("upgrade-rollback-shortcut").click();
  await expect(dialog.getByTestId("upgrade-details")).toBeVisible();
  await expect(dialog.getByTestId("upgrade-rollback-download")).toBeVisible();
  await dialog.getByTestId("upgrade-rollback-open-home").click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { __kotoneUpgradeHomeOpened?: number }).__kotoneUpgradeHomeOpened ?? 0)).toBe(1);
  await dialog.getByTestId("upgrade-notes-got-it").click();

  await openAbout(page);
  await page.getByTestId("about-upgrade-rollback").click();
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("upgrade-details")).toBeVisible();
  await expect(dialog.getByTestId("upgrade-rollback")).toBeVisible();
});

test("点“先只用原来的语音输入”以后不再自动出来；「关于」里能再打开", async ({ page }) => {
  await open(page, upgraded);
  await expect(page.getByTestId("upgrade-notes")).toBeVisible();
  await page.getByTestId("upgrade-notes-got-it").click();
  await expect(page.getByTestId("upgrade-notes")).toHaveCount(0);

  await page.reload();
  await settingsReady(page);
  await expect(page.getByTestId("upgrade-notes")).toHaveCount(0);
  await openAbout(page);
  await expect(page.getByTestId("upgrade-notes")).toHaveCount(0);

  await page.getByTestId("about-upgrade-notes").click();
  const dialog = page.getByTestId("upgrade-notes");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId("upgrade-errors")).toContainText("原因：拒绝访问");
  await dialog.getByTestId("upgrade-notes-got-it").click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("about-page")).toBeVisible();
});

test("新装的（没有升级记录）：不出来，「关于」里也没有入口", async ({ page }) => {
  await open(page, null);
  await openAbout(page);
  await expect(page.getByTestId("check-updates")).toBeVisible();
  await expect(page.getByTestId("about-upgrade-notes")).toHaveCount(0);
  await expect(page.getByTestId("upgrade-notes")).toHaveCount(0);
});

test("已按新名字改写的自动化列出名字，点了去「自动化」页；没有备份时说没找到", async ({ page }) => {
  await open(page, { notes: NOTES.filter((n) => n.kind !== "backup"), backupDir: null, home: "C:\\k" }, [
    { name: "我的弹幕提醒", source: "danmaku(\"买眼\")\n", createdBy: "user", renamedIn: "0.2.0" },
    { name: "没改过的", source: "say(\"好\")\n", createdBy: "user" },
  ]);
  const dialog = page.getByTestId("upgrade-notes");
  await expect(dialog).toBeVisible();
  await expandDetails(page);
  await expect(dialog.getByTestId("upgrade-backup-none")).toBeVisible();
  await expect(dialog.getByTestId("upgrade-backup-open")).toHaveCount(0);
  const renamed = dialog.getByTestId("upgrade-renamed-automation");
  await expect(renamed).toHaveText(["我的弹幕提醒"]);
  await renamed.click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("settings-nav-automation")).toHaveAttribute("aria-current", "page");
  // 只是关掉、没点“知道了”：再打开还会出来
  await page.reload();
  await expect(page.getByTestId("upgrade-notes")).toBeVisible();
});

test("新手引导走完才出来：引导在的时候不盖在上面，点了“稍后配置”接着出来", async ({ page }) => {
  await open(page, upgraded, [], "always");
  await expect(page.getByTestId("onboarding")).toBeVisible();
  await expect(page.getByTestId("upgrade-notes")).toHaveCount(0);
  await page.getByTestId("onboarding-later").click();
  await expect(page.getByTestId("onboarding")).toHaveCount(0);
  await expect(page.getByTestId("upgrade-notes")).toBeVisible();
});

test("备份没做完：换一句（不说“整份备份”），出错那一笔在“出错了”里；.partial 也一样", async ({ page }) => {
  const partial = `${BACKUP}.partial`;
  await open(page, {
    notes: [
      { atMs: 1, step: "backup", kind: "error", path: partial, error: "a.json：拒绝访问",
        what: `升级以前的数据没有备份完整（a.json：拒绝访问）：已经复制的在 ${partial}，没复制成的不会再补；升级照常做完了` },
      ...NOTES.filter((n) => n.kind !== "backup"),
    ],
    backupDir: partial,
    home: "C:\\Users\\me\\.kotone",
  });
  const dialog = page.getByTestId("upgrade-notes");
  await expect(dialog.getByTestId("upgrade-errors")).toContainText("没有备份完整");
  await expect(dialog.getByTestId("upgrade-errors")).toContainText("原因：a.json：拒绝访问");
  await expandDetails(page);
  const backup = dialog.getByTestId("upgrade-backup");
  await expect(backup.getByTestId("upgrade-backup-intro")).toHaveText(zh.system_upgrade_backup_dir_incomplete);
  await expect(backup).not.toContainText("整份备份");
  await expect(backup.getByTestId("upgrade-backup-dir")).toHaveText(partial);
});

test("读不到升级记录：照实说读不到，不说没有备份、不出空括号", async ({ page }) => {
  // 启动时那一次读到了（出来了），这一页自己读的那一次读不到
  await open(page, { ...upgraded, readError: "upgrade-notes.json 读不了", readErrorFrom: 2 });
  const dialog = page.getByTestId("upgrade-notes");
  await expect(dialog).toHaveAttribute("data-ready", "true");
  await expect(dialog.getByTestId("upgrade-load-error")).toHaveText("读不到升级记录：upgrade-notes.json 读不了");
  await expandDetails(page);
  const backup = dialog.getByTestId("upgrade-backup");
  await expect(backup).toContainText("读不到升级记录：upgrade-notes.json 读不了");
  await expect(backup.getByTestId("upgrade-backup-none")).toHaveCount(0);
  await expect(dialog).not.toContainText("（）");
  await expect(dialog.getByTestId("upgrade-rollback-steps")).toContainText(zh.system_upgrade_rollback_step_rename_unknown);
});

test("“先只用原来的语音输入”记不下：照实说下次还会出来，刷新以后真的还出来", async ({ page }) => {
  await open(page, { ...upgraded, dismissError: "磁盘满了" });
  await page.getByTestId("upgrade-notes-got-it").click();
  await expect(page.getByText("没记下，下次打开还会出来：磁盘满了")).toBeVisible();
  await expect(page.getByTestId("upgrade-notes")).toHaveCount(0);
  await page.reload();
  await expect(page.getByTestId("upgrade-notes")).toBeVisible();
});
