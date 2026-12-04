// 插件的设置表单（ADR 066 第 2 期，“设置由清单声明”）：界面那一半。后端 `kotone_plugin::host::settings`（宿主：查值、必填、
// 保存前测试、secret 进凭据库、settings_changed、迁格式），外壳命令 `plugin_settings_form` / `plugin_settings_save`
// （`plugins/host/mod.rs`）。
//
// - 字段是 Kotone 唯一的字段定义（`kotone_core::config::FieldSpec`，ADR 073 以后自动化参数也用它）：键 `plugin.<id>.<短名>`；
// - 值按短名；`secret` 不在 `values` 里，只知道存了没有（`secrets[短名].set`）、插件报没报失效（`invalid`）；
// - 只有走插件桥（新宿主）、清单里有 `[[settings.fields]]` 的插件有表单；别的（还在老宿主里的内置插件）是 null，插件页照旧。
//
// 浏览器预览（dev:web、Playwright）：页面加载前放 `window.__kotonePluginSettingsSeed`（插件 id → `{ form, reject? }`）当作这些
// 插件有表单。`reject` 模拟保存前测试不过：某个 secret 填了这个值就回 `{kind: "test", message}`，什么都不存；`offline` 模拟
// 插件这时起不来（按游戏启动但游戏没开、已停止、出错）：不试，直接存，回的表单标 `untested`。预览后端里走插件桥的内置插件自己
// 带的表单（`pluginsMock.previewSettingsForms`，例如语音输入）不放也有；只在预览里才去读（动态引入，桌面端不带）。

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { get } from "svelte/store";
import { isTauri } from "./ipc";
import { localizeSettingsForm, pluginMessagesOf } from "./pluginI18n";
import { pluginsStore } from "./plugins";

export type FieldKind = "string" | "number" | "boolean" | "enum" | "secret" | "directory" | "file";

/** 一个设置项（后端 `kotone_core::config::FieldSpec`）。 */
export interface FieldSpec {
  key: string;
  kind: FieldKind;
  label: string;
  description: string;
  options?: string[];
  /** 选项给玩家看的字（值 → 字，界面按语言换的，ADR 066“国际化”）；没有的照值显示。存的一直是值。 */
  optionLabels?: Record<string, string>;
  default?: unknown;
  required: boolean;
  min?: number;
  max?: number;
  /** 另一个字段（完整键）等于这个值时才显示。 */
  showIf?: { field: string; equals: unknown };
  group?: string;
  /** false 的收进“更多”。 */
  common: boolean;
  tags?: string[];
}

export interface FieldGroup {
  id: string;
  label: string;
  description?: string;
}

export interface SecretState {
  set: boolean;
  /** 插件报了失效（给你看的原因，可能是空的）。 */
  invalid?: string;
}

/** 后端 `SettingsForm`。 */
export interface SettingsForm {
  plugin: string;
  version: number;
  fields: FieldSpec[];
  groups: FieldGroup[];
  values: Record<string, unknown>;
  secrets: Record<string, SecretState>;
  /** 保存前要调的工具（`[settings.test]`）。 */
  test?: string;
  /** 插件自己的登录流程（`[settings.login]`，第 4 步 ADR 068）：“登录”调这个工具（页面调用），有 `page` 的再打开那一页；`state` 是
   * 状态表里“登录了”的那一项。 */
  login?: { tool: string; page?: string; state?: string };
  /** 登录了没有（`login.state` 那一项，宿主从状态表读；不知道时没有）：登着时不显示“登录”那一条。 */
  signedIn?: boolean;
  /** 去插件某一页的入口（`[[settings.pages]]`，第 4 步 8e）：插件页「设置」里每个一行“打开”。 */
  pages?: { uri: string; label: string; description?: string }[];
  /** 只在保存回来的表单上：写了保存前测试，但插件这时没在运行、起不来，没试就存下了。 */
  untested?: boolean;
}

/** 这次要存的（只写改了的）：`values` 里 null = 恢复默认，`secrets` 里 null = 清掉。 */
export interface SettingsChange {
  values: Record<string, unknown>;
  secrets: Record<string, string | null>;
}

/** 存不了的原因（后端 `SaveError`）。 */
export interface SaveError {
  kind: "noSettings" | "invalid" | "required" | "test" | "store";
  message: string;
  field?: string;
}

/** 表单要重新读（插件报了凭据失效、迁了格式）；载荷是插件 id。 */
export const PLUGIN_SETTINGS_EVENT = "kotone://plugin-settings";

/** 键的最后一段（存值用的短名）。 */
export function shortName(key: string): string {
  return key.slice(key.lastIndexOf(".") + 1);
}

/** 按条件显示：看的那个字段现在的值等于它要的值（看的字段自己不显示时也不显示；secret 不在 values 里，看它的一律不显示）。 */
export function fieldVisible(fields: FieldSpec[], field: FieldSpec, values: Record<string, unknown>, depth = 0): boolean {
  if (!field.showIf) return true;
  if (depth > fields.length) return false;
  const target = fields.find((f) => f.key === field.showIf!.field);
  if (!target) return false;
  return JSON.stringify(values[shortName(target.key)]) === JSON.stringify(field.showIf.equals)
    && fieldVisible(fields, target, values, depth + 1);
}

/** 存不了的原因说成一句话（后端回的 `{kind, message}`，或者别的错误）。 */
export function saveErrorText(error: unknown): string {
  if (error && typeof error === "object" && "message" in error) return String((error as { message: unknown }).message);
  return String(error);
}

// ---------------------------------------------------------------- 浏览器预览

interface Seeded {
  form: SettingsForm;
  /** 某个 secret 填了这个值就“保存前测试不过”。 */
  reject?: { secret: string; value: string; message: string };
  /** 插件起不来：不试，直接存。 */
  offline?: boolean;
}

let seeded: Record<string, Seeded> | null = null;

async function preview(): Promise<Record<string, Seeded>> {
  if (!seeded) {
    const holder = globalThis as { __kotonePluginSettingsSeed?: Record<string, Seeded> };
    const { previewSettingsForms } = await import("./ipc/pluginsMock");
    seeded ??= structuredClone({
      ...(previewSettingsForms() as Record<string, Seeded>),
      ...(holder.__kotonePluginSettingsSeed ?? {}),
    });
  }
  return seeded;
}

function fits(field: FieldSpec, value: unknown): boolean {
  switch (field.kind) {
    case "boolean": return typeof value === "boolean";
    case "number": return typeof value === "number" && Number.isFinite(value)
      && (field.min === undefined || value >= field.min) && (field.max === undefined || value <= field.max);
    case "enum": return typeof value === "string" && (field.options ?? []).includes(value);
    default: return typeof value === "string";
  }
}

/** 预览里表单上的值照 `plugins.<id>.settings` 现在存的（和后端一样每次从设置读）：插件自己经桥改过的（同传首页的“听哪个程序”“译成”，
 * 第 4 步 6b）也看得到，再存时不拿旧值盖掉。只认表单里有的字段。 */
async function withSaved(id: string, form: SettingsForm): Promise<void> {
  const { getSettings } = await import("./ipc/browserMock");
  const saved = ((await getSettings()).plugins?.[id]?.settings ?? {}) as Record<string, unknown>;
  for (const field of form.fields) {
    const short = shortName(field.key);
    if (field.kind !== "secret" && short in saved && fits(field, saved[short])) form.values[short] = saved[short];
  }
}

/** 预览里照后端的规矩存（只是近似：真的规矩在 `kotone_plugin::host::settings`，那边有测试）。 */
async function previewSave(id: string, change: SettingsChange): Promise<SettingsForm> {
  const entry = (await preview())[id];
  // i18n-ignore-start：预览里模拟后端的错误（真实应用里来自后端）
  if (!entry) throw { kind: "noSettings", message: `插件 ${id} 没有设置` } satisfies SaveError;
  const { form } = entry;
  await withSaved(id, form);
  const next = { ...form.values };
  for (const [short, value] of Object.entries(change.values)) {
    const field = form.fields.find((f) => shortName(f.key) === short && f.kind !== "secret");
    if (!field) throw { kind: "invalid", field: short, message: `没有设置 ${short}` } satisfies SaveError;
    if (value === null) {
      if (field.default === undefined) delete next[short];
      else next[short] = field.default;
      continue;
    }
    if (!fits(field, value)) throw { kind: "invalid", field: short, message: `「${field.label}」的值不对` } satisfies SaveError;
    next[short] = value;
  }
  for (const field of form.fields) {
    if (!field.required || !fieldVisible(form.fields, field, next)) continue;
    const short = shortName(field.key);
    const filled = field.kind === "secret"
      ? (short in change.secrets ? change.secrets[short] !== null : form.secrets[short]?.set)
      : next[short] !== undefined && next[short] !== "";
    if (!filled) throw { kind: "required", field: short, message: `「${field.label}」要填` } satisfies SaveError;
  }
  const reject = entry.reject;
  if (form.test && !entry.offline && reject && change.secrets[reject.secret] === reject.value) {
    throw { kind: "test", message: reject.message } satisfies SaveError;
  }
  // i18n-ignore-end
  form.values = next;
  for (const [short, value] of Object.entries(change.secrets)) {
    form.secrets[short] = { set: value !== null };
  }
  // 和后端一样存进 `plugins.<id>.settings`（预览里的插件工具照它读，例如游戏语音的麦克风；动态引入，桌面端不带）
  const { updateSettings } = await import("./ipc/browserMock");
  await updateSettings({ plugins: { [id]: { settings: structuredClone(next) } } } as Parameters<typeof updateSettings>[0]);
  return { ...structuredClone(form), untested: !!form.test && !!entry.offline };
}

// ---------------------------------------------------------------- 命令

/** 插件页的设置表单；这个插件没有（不在新宿主里、清单里没有设置）是 null。 */
export async function loadSettingsForm(id: string): Promise<SettingsForm | null> {
  if (!isTauri) {
    const entry = (await preview())[id];
    if (!entry) return null;
    const form = structuredClone(entry.form);
    await withSaved(id, form);
    // 登录了没有是插件现在的样子（后端每次从状态表读）：预览照假后端现在的重读
    const { previewSettingsForms } = await import("./ipc/pluginsMock");
    const live = previewSettingsForms()[id]?.form as SettingsForm | undefined;
    if (live?.signedIn !== undefined) form.signedIn = live.signedIn;
    return localized(id, form);
  }
  const form = (await invoke<SettingsForm | null>("plugin_settings_form", { id })) ?? null;
  return form ? localized(id, form) : null;
}

/** 存（保存前测试、查值都在后端）；不行就抛 [`SaveError`]，什么都没存。 */
export async function saveSettingsForm(id: string, change: SettingsChange): Promise<SettingsForm> {
  if (!isTauri) return localized(id, await previewSave(id, change));
  return localized(id, await invoke<SettingsForm>("plugin_settings_save", { id, change }));
}

/** 第三方插件表单上的字换成界面语言的（ADR 066“国际化”：插件自己的 messages/<语言>.json，经插件清单的 `remote.i18n`；走插件桥的
 * 内置插件经 `bridge.i18n`）。 */
function localized(id: string, form: SettingsForm): SettingsForm {
  return localizeSettingsForm(form, pluginMessagesOf(get(pluginsStore).find((p) => p.manifest.id === id)));
}

/** 表单要重新读（插件报了凭据失效、迁了格式）；返回取消订阅。 */
export function onSettingsFormChanged(handler: (plugin: string) => void): Promise<UnlistenFn> {
  if (!isTauri) return Promise.resolve(() => {});
  return listen<string>(PLUGIN_SETTINGS_EVENT, (event) => handler(event.payload));
}
