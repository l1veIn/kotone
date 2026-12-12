// 第三方插件给玩家看的字换语言（ADR 066“国际化”，插件标准 3.12）：清单里写的是键或默认语言的字，插件文件夹里的
// `messages/<BCP47>.json` 是“键 → 字”。后端（`kotone_plugin::host::third_party::Server::messages`）把这些文件交过来
// （`plugins_list` 每项的 `remote.i18n`，语言标签小写），这里按玩家现在的界面语言挑：
//   界面语言（zh-CN）→ 它的主语言（zh）→ 清单默认（`[i18n] default`）→ 清单里原样写的字。
// 照 Rust 那边的参考实现 `kotone_plugin::i18n::resolve`（同一个顺序；两边由测试对拍：Rust 的
// falls_back_zh_cn_then_zh_then_the_manifest_default 和 e2e/plugin-sidebar.spec.ts 的 messageChain / thirdPartyText 那条用同一组例子）。换界面语言整个窗口重新加载，插件清单重新读，所以只在读进来时换一次：
// 插件清单（`listPlugins`）和设置表单（`pluginSettings.ts`）。
// 内置插件的字走 Kotone 自己的文案（`plugins.ts` 的 `pluginText`），不走这里；走插件桥的内置插件（`bridge.i18n`）例外，和第三方的一样。
// 宿主显示第三方插件的文字时标出来源（插件卡片的“第三方”、设置表单上面那一句、事件后面的“第三方插件 …”、侧栏小页面上的名字）。
import { currentLocale } from "./locale";
import type { PluginMessages } from "./mcpServers";
import type { PluginInfo } from "./plugins";
import type { SettingsForm } from "./pluginSettings";

/** 要找的语言（小写、不重复）：界面语言、它的主语言、清单默认。 */
export function messageChain(locale: string, fallback?: string | null): string[] {
  const out: string[] = [];
  const push = (tag: string | null | undefined) => {
    const clean = (tag ?? "").trim().toLowerCase();
    if (clean && !out.includes(clean)) out.push(clean);
  };
  push(locale);
  if (locale.includes("-")) push(locale.split("-")[0]);
  push(fallback);
  return out;
}

/** 清单里写的一句字（键或默认语言的字）换成界面语言的；都没有就原样。 */
export function thirdPartyText(i18n: PluginMessages | null | undefined, text: string, locale: string = currentLocale()): string {
  if (!i18n || !text) return text;
  for (const tag of messageChain(locale, i18n.default)) {
    const hit = i18n.messages?.[tag]?.[text];
    if (typeof hit === "string") return hit;
  }
  return text;
}

/**
 * 插件报的数据开关用不了的原因（`kotone/source.status` 的 `reason`）换成界面语言的：整句是键就整句换；“固定的一句（细节）”只换括号
 * 前面那句，括号里的（系统错误这类）照原样（插件标准 5.2，第 4 步 5b）。
 */
export function sourceReasonText(i18n: PluginMessages | null | undefined, raw: string, locale: string = currentLocale()): string {
  const whole = thirdPartyText(i18n, raw, locale);
  if (whole !== raw) return whole;
  const split = /^([\s\S]*?)（([^（）]*)）$/.exec(raw);
  if (!split) return raw;
  const head = thirdPartyText(i18n, split[1], locale);
  return head === split[1] ? raw : `${head} (${split[2]})`;
}

/** 一个插件自己的文字：第三方的 `remote.i18n`；走插件桥的内置插件（游戏库，ADR 069 第 4 期）的 `bridge.i18n`。都没有是 null。 */
export function pluginMessagesOf(plugin: PluginInfo | null | undefined): PluginMessages | null {
  const p = plugin as { remote?: { i18n?: PluginMessages | null } | null; bridge?: { i18n?: PluginMessages | null } | null } | null | undefined;
  return p?.remote?.i18n ?? p?.bridge?.i18n ?? null;
}

type Remote = { i18n?: PluginMessages | null; pages?: { title: string }[]; cards?: { title: string }[]; toolList?: { title?: string | null; description?: string | null }[];
  kotoneManifest?: { manifest?: { events?: { label: string }[] } }; watches?: { label: string }[]; watchStopped?: { label: string } | null };

/** 插件清单里第三方插件（带了文字的）给玩家看的字（走插件桥的内置插件：名字、说明、页面标题、事件名、数据开关、许可）：名字、说明、数据开关、许可、页面标题、工具名字和说明、事件（含卡片上“观察项停下了”
 * 那句里的事件名）。原地换。 */
export function localizePlugins(list: PluginInfo[], locale: string = currentLocale()): PluginInfo[] {
  for (const plugin of list) {
    // 走插件桥的内置插件（游戏库，ADR 069 第 4 期）：翻译在 `bridge.i18n`（插件自己的 messages/，和第三方的一个样子），
    // 名字、说明、页面标题照同一套换
    const bridge = (plugin as { bridge?: { i18n?: PluginMessages | null; pages?: { title: string }[]; cards?: { title: string }[]; tools?: { title: string }[];
      hotkeys?: { label: string; description: string }[] } }).bridge;
    if (bridge?.i18n && Object.keys(bridge.i18n.messages ?? {}).length) {
      const t = (text: string) => thirdPartyText(bridge.i18n, text, locale);
      plugin.manifest.name = t(plugin.manifest.name);
      plugin.manifest.description = t(plugin.manifest.description);
      for (const page of bridge.pages ?? []) page.title = t(page.title);
      for (const card of bridge.cards ?? []) card.title = t(card.title);
      // 工具的名字（聊天里工具那一行、后台的事、「设置 → 权限」找不到中文名时用，pluginUi.pluginToolLabel）
      for (const tool of bridge.tools ?? []) tool.title = t(tool.title);
      // 声明的热键（插件页「设置」里“去绑键”那一行，第 4 步 8e）
      for (const hotkey of bridge.hotkeys ?? []) {
        hotkey.label = t(hotkey.label);
        hotkey.description = t(hotkey.description);
      }
      // 事件的名字（自动化的触发选择、触发说明里的“游戏关了”，后端 `plugins_list` 给走桥插件的清单带上的 `events`）
      for (const event of plugin.manifest.events ?? []) event.label = t(event.label);
      // 数据开关、许可（“风险和许可”弹窗；后端照新清单合成进老清单，第 4 步 5a 原神起）
      for (const source of plugin.manifest.sources ?? []) {
        source.name = t(source.name);
        source.description = t(source.description);
        if (source.risk) source.risk = t(source.risk);
      }
      for (const notice of plugin.manifest.notices ?? []) {
        notice.title = t(notice.title);
        notice.body = t(notice.body);
      }
    }
    const remote = (plugin as { remote?: Remote }).remote;
    const i18n = remote?.i18n;
    if (!remote || !i18n || !Object.keys(i18n.messages ?? {}).length) continue;
    const t = (text: string) => thirdPartyText(i18n, text, locale);
    const m = plugin.manifest;
    m.name = t(m.name);
    m.description = t(m.description);
    for (const source of m.sources ?? []) {
      source.name = t(source.name);
      source.description = t(source.description);
      if (source.risk) source.risk = t(source.risk);
    }
    for (const notice of m.notices ?? []) {
      notice.title = t(notice.title);
      notice.body = t(notice.body);
    }
    for (const page of remote.pages ?? []) page.title = t(page.title);
    for (const card of remote.cards ?? []) card.title = t(card.title);
    for (const tool of remote.toolList ?? []) {
      if (tool.title) tool.title = t(tool.title);
      if (tool.description) tool.description = t(tool.description);
    }
    for (const event of remote.kotoneManifest?.manifest?.events ?? []) event.label = t(event.label);
    for (const watch of remote.watches ?? []) watch.label = t(watch.label);
    if (remote.watchStopped) remote.watchStopped.label = t(remote.watchStopped.label);
  }
  return list;
}

/**
 * 设置表单给玩家看的字：字段的名字和说明、分组的名字和说明、`enum` 选项显示的字。原地换。
 * 选项（`enum` 的 `options`）是存进设置的值，值不变：只把显示的字拿去查（`optionLabels`），查不到照原文。
 */
export function localizeSettingsForm(form: SettingsForm, i18n: PluginMessages | null | undefined, locale: string = currentLocale()): SettingsForm {
  if (!i18n || !Object.keys(i18n.messages ?? {}).length) return form;
  const t = (text: string) => thirdPartyText(i18n, text, locale);
  for (const field of form.fields) {
    field.label = t(field.label);
    field.description = t(field.description);
    if (field.options?.length) field.optionLabels = Object.fromEntries(field.options.map((o) => [o, t(o)]));
  }
  for (const group of form.groups) {
    group.label = t(group.label);
    if (group.description) group.description = t(group.description);
  }
  // 设置里去插件某一页的入口（`[[settings.pages]]`，第 4 步 8e）
  for (const page of form.pages ?? []) {
    page.label = t(page.label);
    if (page.description) page.description = t(page.description);
  }
  return form;
}
