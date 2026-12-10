// “0.2.0 变了什么”那一页（ADR 072“搬完告诉玩家”，第 4 步 10c）：读升级时记下的几笔（后端 `kotone_core::upgrade::notes`，每一笔
// 在写它的地方就带着 `kind`，这里不猜）、记“知道了”、打开备份文件夹。
// 浏览器预览：页面加载前放 `window.__kotoneUpgradeNotesSeed`（`{notes, backupDir?, home?}`）当作升级过的；不放就是新装的（没有
// 记下的，这一页不出现）。“知道了”记在 localStorage，刷新以后还在（真实应用记在 `<KOTONE_HOME>/upgrade-notes-seen.json`）。
// 测出错的样子：`readError`（从第 `readErrorFrom` 次读起读不到，默认第 1 次）、`dismissError`（“知道了”记不下）。
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./ipc";

/** 一笔算哪一类：照搬了的 / 恢复了默认的 / 别的变化 / 备份在哪 / 出错了。 */
export type UpgradeNoteKind = "carried" | "reset" | "changed" | "backup" | "error";

/** 记下这一笔的那一步（后端 `STEPS`，按启动时的先后）；以前写的没有。 */
export const UPGRADE_STEPS = [
  "backup", "settings", "game-library", "companion-notes", "permissions", "automations", "instances", "hotkeys", "roles",
] as const;
export type UpgradeStep = (typeof UPGRADE_STEPS)[number];

export interface UpgradeNote {
  atMs: number;
  /** 给玩家看的那句话（后端写的原文）。 */
  what: string;
  kind: UpgradeNoteKind;
  step?: string | null;
  /** 备份文件夹（备份那一笔、备份没做完整的出错那一笔）。 */
  path?: string | null;
  /** 出错的原因。 */
  error?: string | null;
}

export interface UpgradeNotes {
  notes: UpgradeNote[];
  /** 点过“知道了”：不再自动打开。 */
  seen: boolean;
  /** 备份文件夹（不在是 null）。 */
  backupDir: string | null;
  /** Kotone 的数据文件夹。 */
  home: string;
}

type Seed = {
  notes?: UpgradeNote[];
  backupDir?: string | null;
  home?: string;
  readError?: string;
  readErrorFrom?: number;
  dismissError?: string;
};
let previewReads = 0;
const SEEN_KEY = "kotone.preview.upgradeNotesSeen";

function seed(): Seed | null {
  if (typeof window === "undefined") return null;
  return (window as unknown as { __kotoneUpgradeNotesSeed?: Seed }).__kotoneUpgradeNotesSeed ?? null;
}

function previewSeen(): boolean {
  try { return localStorage.getItem(SEEN_KEY) === "1"; } catch { return false; }
}

export async function getUpgradeNotes(): Promise<UpgradeNotes> {
  if (isTauri) return invoke<UpgradeNotes>("upgrade_notes_get");
  const s = seed();
  previewReads += 1;
  if (s?.readError && previewReads >= (s.readErrorFrom ?? 1)) throw new Error(s.readError);
  return {
    notes: structuredClone(s?.notes ?? []),
    seen: previewSeen(),
    backupDir: s?.backupDir ?? null,
    home: s?.home ?? "",
  };
}

/** 点了“知道了”。 */
export async function dismissUpgradeNotes(): Promise<void> {
  if (isTauri) return invoke<void>("upgrade_notes_dismiss");
  const error = seed()?.dismissError;
  if (error) throw new Error(error);
  try { localStorage.setItem(SEEN_KEY, "1"); } catch { /* 只是预览 */ }
}

/** 在资源管理器里打开备份文件夹（后端只开数据文件夹里的那一个，不收路径）。 */
export async function openUpgradeBackup(): Promise<void> {
  if (isTauri) return invoke<void>("upgrade_notes_open_backup");
  const w = globalThis as { __kotoneUpgradeBackupOpened?: number };
  w.__kotoneUpgradeBackupOpened = (w.__kotoneUpgradeBackupOpened ?? 0) + 1;
}

/** 在资源管理器里打开 Kotone 数据文件夹（回到旧版时直接定位）。 */
export async function openUpgradeHome(): Promise<void> {
  if (isTauri) return invoke<void>("upgrade_notes_open_home");
  const w = globalThis as { __kotoneUpgradeHomeOpened?: number };
  w.__kotoneUpgradeHomeOpened = (w.__kotoneUpgradeHomeOpened ?? 0) + 1;
}

/** 一类里的几笔按记下它的那一步分组（步骤的先后；没有步骤的、认不得的放最后），组里照记下的先后。 */
export function groupByStep(notes: UpgradeNote[]): { step: UpgradeStep | null; notes: UpgradeNote[] }[] {
  const known = (step: string | null | undefined): UpgradeStep | null =>
    (UPGRADE_STEPS as readonly string[]).includes(step ?? "") ? (step as UpgradeStep) : null;
  const order = [...UPGRADE_STEPS, null];
  return order
    .map((step) => ({ step, notes: notes.filter((n) => known(n.step) === step) }))
    .filter((group) => group.notes.length > 0);
}
