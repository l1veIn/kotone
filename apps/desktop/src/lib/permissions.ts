// 「设置 → 权限」（ADR 059 第 3 期）：一张权限表——谁在调用 × 做什么（只读 / 动本机 / 动游戏 / 对外）→ 允许 / 先问我 / 禁止。
// 后端照真实的判断（kotone_core::permissions）数出每一行每一档的结论，页面只照着显示；能改的是她那一行的规则（模式、按工具，
// agent_set_permissions）、按游戏的两个开关、同意过的网站、外部 Agent 每条连接的完全信任。
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./ipc";
import * as browserMock from "./ipc/browserMock";
import type { Permissions, PermissionRule } from "./agent";

export type Effect = "read" | "local" | "game" | "external";
export const EFFECTS: readonly Effect[] = ["read", "local", "game", "external"];
export type CallerRow = "companion" | "automationPlayer" | "automationCompanion" | "automationPlugin" | "externalAgent";
/** 这一档里有几个能力照真实判断是允许 / 先问（自动化：保存时确认）/ 禁止 / 要看按游戏、按网站的规则（`scoped`）。 */
export interface EffectCounts { allow: number; ask: number; deny: number; scoped: number }
export interface OverviewRow { caller: CallerRow; effects: Record<Effect, EffectCounts>; note: "saved" | "plugin" | null }
export interface GamePermissions { id: string; name: string; automationInput: boolean; act: PermissionRule }
export interface PermissionsOverview { rows: OverviewRow[]; companion: Permissions; games: GamePermissions[]; sites: string[] }
export interface ExternalAgentRow { connection: string; agent: string; fullTrust: boolean; lastSeenMs: number | null; kept?: boolean }

export async function permissionsOverview(): Promise<PermissionsOverview> {
  if (!isTauri) return browserMock.permissionsOverview() as Promise<PermissionsOverview>;
  return invoke("permissions_overview");
}
export async function setGamePermissions(id: string, automationInput: boolean, act: PermissionRule): Promise<void> {
  if (!isTauri) return browserMock.permissionsSetGame({ id, automationInput, act });
  return invoke("permissions_set_game", { id, automationInput, act });
}
export async function revokeSite(site: string): Promise<void> {
  if (!isTauri) return browserMock.permissionsRevokeSite({ site });
  return invoke("permissions_revoke_site", { site });
}
export async function externalAgents(): Promise<ExternalAgentRow[]> {
  if (!isTauri) return browserMock.permissionsExternalAgents();
  return invoke("permissions_external_agents");
}
export async function setExternalTrust(connection: string, agent: string, trusted: boolean): Promise<void> {
  if (!isTauri) return browserMock.permissionsSetExternalTrust({ connection, agent, trusted });
  return invoke("permissions_set_external_trust", { connection, agent, trusted });
}
