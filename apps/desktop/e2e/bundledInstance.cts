// 插件自带的一条自动化（automations/<id>.luau）在预览里的样子（后端 `automation_get` 给的实例，ADR 067）：从 .luau 开头的说明
// （`--[[kotone` 到 `]]` 之间的 TOML）读出来生成，不手写——插件改了说明，测试跟着变。形状照 hello 的样本
// crates/kotone-plugin/examples/hello/automation-instance.json（后端的测试 `automation_json` 对着它）。放进页面的
// `window.__kotonePluginAutomationSeed`（apps/desktop/src/lib/automation.ts）。是 .cts（和 screenshot.cts 一样）：本体的 spec 和
// plugins/*/e2e 的 spec 都引用它（`import { bundledInstance } from "./bundledInstance.cjs"`）。
// 说明里只用到简单的 TOML：`键 = 值`（字符串、数字、布尔、字符串数组、一层的内联表 `on = { event = [...] }`）和 `[[params]]`。
import { readFileSync } from "node:fs";
import { join } from "node:path";

type Header = Record<string, unknown> & { params?: Record<string, unknown>[] };

/** `键 = 值` 的值：内联表的键加上引号以后当 JSON 读（TOML 的基本字符串、数字、布尔、数组和 JSON 写法一样）。 */
function value(raw: string): unknown {
  const text = raw.trim();
  return JSON.parse(text.startsWith("{") ? text.replace(/([A-Za-z_][A-Za-z0-9_]*)\s*=/g, "\"$1\":") : text);
}

/** 读 .luau 开头的说明。 */
export function readHeader(file: string): { header: Header; body: string; text: string } {
  const text = readFileSync(file, "utf8").replace(/\r\n/g, "\n");
  const lines = text.split("\n");
  if (lines[0].trim() !== "--[[kotone") throw new Error(`${file}: no --[[kotone header`);
  const end = lines.indexOf("]]");
  const header: Header = {};
  let target: Record<string, unknown> = header;
  for (const line of lines.slice(1, end)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    if (trimmed === "[[params]]") {
      target = {};
      (header.params ??= []).push(target);
      continue;
    }
    const at = trimmed.indexOf("=");
    target[trimmed.slice(0, at).trim()] = value(trimmed.slice(at + 1));
  }
  return { header, body: lines.slice(end + 1).join("\n"), text };
}

const KINDS: Record<string, string> = { number: "number", enum: "choice", string: "text", boolean: "boolean" };

/** 实例（`automation_get` 的样子）。`plugin`、`pluginName`、`pluginVersion` 是插件的；`change` 盖在实例上（例如关着的 `{enabled: false}`）。 */
export function bundledInstance(file: string, plugin: { id: string; name: string; version: string },
  change: { enabled?: boolean } = {}): Record<string, unknown> {
  const base = JSON.parse(readFileSync(join(__dirname, "..", "..", "..", "crates", "kotone-plugin", "examples", "hello",
    "automation-instance.json"), "utf8"));
  const { header, body, text } = readHeader(file);
  const id = String(header.id);
  const params = header.params ?? [];
  const pick = (p: Record<string, unknown>, keys: string[]) => Object.fromEntries(keys.filter((k) => p[k] !== undefined).map((k) => [k, p[k]]));
  const enabled = change.enabled ?? header.default_enabled === true;
  const on = header.on as { event?: string[] } | undefined;
  // 热键触发（ADR 063 `hotkey = { press = "tap" | "hold", default_key = "…" }`）：照后端 `InstanceView.hotkey` 的样子
  const hotkey = header.hotkey as { press?: string; default_key?: string } | undefined;
  return {
    ...base,
    id: `${plugin.id}.${id}`,
    name: header.name,
    description: header.description ?? "",
    params: params.map((p) => ({ name: p.id, label: p.label, description: p.description ?? "", type: KINDS[String(p.type)] ?? "text",
      ...pick(p, ["options", "min", "max", "default"]) })),
    action: { kind: "program", source: body },
    on: on?.event ? { ...base.on, event: on.event } : null,
    requiresEvent: !!on?.event && !hotkey && !header.schedule,
    instance: {
      ...base.instance,
      plugin: plugin.id, pluginName: plugin.name, automation: id, pluginVersion: plugin.version,
      enabled, defaultEnabled: header.default_enabled === true,
      ...(header.update ? { update: header.update } : {}),
      ...(hotkey ? { hotkey: { press: hotkey.press ?? "tap", ...(hotkey.default_key ? { defaultKey: hotkey.default_key } : {}) } } : {}),
      fields: params.map((p) => ({ key: `automation.${plugin.id}.${id}.${p.id}`, kind: p.type, label: p.label, description: p.description ?? "",
        ...pick(p, ["options", "min", "max", "default"]), required: false, common: true })),
      values: Object.fromEntries(params.map((p) => [p.id, p.default])),
      changed: [],
      file: text,
    },
  };
}
