// 配置目录（ADR 073）在界面上的两处：设置页的“查找设置”（第 3 期，只读：查三类配置、看说明、现在的值、默认值、改没改过，
// “去改”跳到它原来的位置）和回执卡片上那句摘要的多语言（第 3 期：插件的设置、插件带的自动化的参数照插件自己的
// `messages/<语言>.json` 换；Kotone 自己的设置目录里只有中文的名字，英文界面里照写中文）。
// 后端：`config_catalog_search`（桌面端 `foundation/config_cmd.rs`，和她的 `config.search` 同一份目录、同一段逻辑，`secret` 一律 `***`）。
import { invoke } from "@tauri-apps/api/core";
import { get } from "svelte/store";
import { isTauri } from "./ipc";
import * as browser from "./ipc/browserMock";
import { currentLocale } from "./locale";
import type { PluginMessages } from "./mcpServers";
import { m } from "./paraglide/messages.js";
import { pluginsStore } from "./plugins";
import { openLocation, openTarget } from "./stores/navigation";
import { pluginMessagesOf, thirdPartyText } from "./pluginI18n";

/** 目录里的一项（后端 `kotone_core::config::ops::describe`）。 */
export interface ConfigField {
  key: string;
  kind: string;
  label: string;
  description: string;
  options?: string[];
  /** 选项的名字（Kotone 自己的有：`one-shot` → 说一句就走）；界面上显示名字不显示 id。 */
  optionNames?: Record<string, string>;
  default?: unknown;
  min?: number | null;
  max?: number | null;
  value: unknown;
  modified: boolean;
  settable: boolean;
  whyNot?: string;
  /** 它原来在哪（“插件 → 你好 → 设置”“自动化 → 英雄联盟 → …”“设置 → 声音”）；没有界面上的位置时没有。 */
  page?: string;
}

export interface ConfigSearchResult {
  fields: ConfigField[];
  total: number;
  truncated: boolean;
  note?: string;
}

/** 查目录（只读）。空关键词列出全部（最多 20 项，`total` 是一共几项）。 */
export async function searchConfig(query: string, onlyModified = false): Promise<ConfigSearchResult> {
  if (!isTauri) return browser.configCatalogSearch(query, onlyModified);
  return invoke<ConfigSearchResult>("config_catalog_search", { query, onlyModified });
}

export type ConfigNamespace = "kotone" | "plugin" | "automation";

/** 键的命名空间和它属于哪个插件（`plugin.<插件>.*`、`automation.<插件>.<自动化>.*`）。 */
export function namespaceOf(key: string): { namespace: ConfigNamespace; plugin: string | null } {
  const [first, second] = key.split(".");
  if (first === "plugin" || first === "automation") return { namespace: first, plugin: second ?? null };
  return { namespace: "kotone", plugin: null };
}

/** 插件自己的文字（`messages/<语言>.json`，经插件清单的 `remote.i18n`；走插件桥的内置插件经 `bridge.i18n`）。 */
function pluginMessages(plugin: string | null): PluginMessages | null {
  if (!plugin) return null;
  return pluginMessagesOf(get(pluginsStore).find((p) => p.manifest.id === plugin));
}

/** 这一项给玩家看的字换成界面语言的：插件的设置、插件带的自动化的参数照插件自己的文字；Kotone 自己的照原样。 */
export function localizeField(field: ConfigField, locale: string = currentLocale()): ConfigField {
  const i18n = pluginMessages(namespaceOf(field.key).plugin);
  if (!i18n) return field;
  const t = (text: string) => thirdPartyText(i18n, text, locale);
  const value = (v: unknown) => (typeof v === "string" ? t(v) : v);
  return {
    ...field,
    label: t(field.label),
    description: t(field.description),
    options: field.options?.map(t),
    default: value(field.default),
    value: value(field.value),
    page: field.page,
  };
}

/** 一个值写成给人看的样子。 */
export function valueText(value: unknown): string {
  if (value === null || value === undefined || value === "") return m.system_config_search_empty_value();
  if (value === true) return m.system_config_search_on();
  if (value === false) return m.system_config_search_off();
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}

/** 结构化的值（热键表、避让区这类整组的）：查找框里不摊开，只说去原来的位置看。 */
export function isStructured(field: ConfigField): boolean {
  return field.kind === "json" || field.kind === "rect_list";
}

/** 这一项的一个值写成给人看的样子：有选项名字的写名字。 */
export function fieldValueText(field: ConfigField, value: unknown): string {
  if (typeof value === "string" && field.optionNames?.[value]) return field.optionNames[value];
  return valueText(value);
}

/** 能不能跳到它原来的位置（插件的设置 → 插件页，参数 → 「自动化」页，Kotone 自己的 → 设置说明里写的位置）。 */
export function canOpen(field: ConfigField): boolean {
  const { namespace, plugin } = namespaceOf(field.key);
  if (namespace === "plugin") return !!plugin && get(pluginsStore).some((p) => p.manifest.id === plugin);
  if (namespace === "automation") return true;
  return !!field.page;
}

/** 跳到它原来的位置（只读：不在这里改值）。 */
export function openField(field: ConfigField): boolean {
  const { namespace, plugin } = namespaceOf(field.key);
  if (namespace === "plugin" && plugin) {
    openTarget({ page: "plugin", id: plugin });
    return true;
  }
  if (namespace === "automation") {
    const parts = field.key.split(".");
    const ruleId = parts.length >= 3 ? `${parts[1]}.${parts[2]}` : undefined;
    openTarget({ page: "automation", tab: "rules", ...(ruleId ? { anchor: ruleId } : {}) });
    return true;
  }
  return field.page ? openLocation(field.page) : false;
}

/** 回执上的一项（后端 `ops::Item`）。 */
export interface ReceiptItem {
  key: string;
  label: string;
  before: unknown;
  after: unknown;
  /** 插件带的自动化那一条的开关（收尾小修 11c）：`label` 是那条自动化的名字，写“关掉了 / 打开了”。 */
  switch?: boolean;
}

/**
 * 回执的那句摘要：中文界面用后端写好的那句（“把低紧急度提醒合并等待 300 → 800 毫秒”，选项写名字、带单位）；别的语言照每一项
 * 现拼（名字 前 → 后），插件的名字和值照插件自己的文字换，Kotone 自己的名字目录里只有中文、照写。
 */
export function receiptSummary(summary: string, items: ReceiptItem[], locale: string = currentLocale()): string {
  if (locale.toLowerCase().startsWith("zh") || !items.length) return summary;
  return items.map((item) => {
    const i18n = pluginMessages(namespaceOf(item.key).plugin);
    const t = (v: unknown) => (i18n && typeof v === "string" ? thirdPartyText(i18n, v, locale) : v);
    if (item.switch) {
      const name = String(t(item.label));
      return item.after === true ? m.chat_config_receipt_switch_on({ name }) : m.chat_config_receipt_switch_off({ name });
    }
    return m.chat_config_receipt_item({
      label: String(t(item.label)),
      before: valueText(t(item.before)),
      after: valueText(t(item.after)),
    });
  }).join(m.chat_config_receipt_item_separator());
}
