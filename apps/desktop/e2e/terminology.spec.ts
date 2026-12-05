// 界面用语与 i18n 的守门测试（docs/glossary.md “界面用语（v2）”）。不开浏览器，只读源码。
//
// 1. 前端（src/**/*.svelte、*.ts）里不再写中文：文字都在 messages/zh-CN/*.json，用 m.xxx() 取。
//    注释不算；故意留下的（和后端文字比对的、存进配置的默认值、角色内容）在那一行写 `i18n-ignore` 并说明原因。
// 2. 术语表“不说”一栏的词，不出现在玩家看得到、模型会照着说的地方：界面文案、气泡和她念的固定的话、
//    设置说明、系统提示和工具说明、README、官网。注释、日志、测试不查。
// 3. inlang 插件从 node_modules 读，不从网上拉（编译时不联网、不跑网上下载的代码）。
import { expect, test } from "@playwright/test";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const app = join(here, "..");
const repo = join(app, "..", "..");
const cjk = /[一-鿿]/;
/** 插件（ADR 038）：plugins/<id>/ 下有自己的页面（ui/）和文案（messages/<语言>.json）。 */
const pluginsDir = join(repo, "plugins");
const pluginIds = readdirSync(pluginsDir).filter((id) => statSync(join(pluginsDir, id)).isDirectory());
const isFile = (path: string) => { try { return statSync(path).isFile(); } catch { return false; } };
/** 带键的文案（`plugin_<id>_*`，有 zh-CN.json）：插件的 messages/（宿主的 Paraglide 编，登记在 project.inlang，`inlang`），或者插件
 * App 自己的 app/messages/（App 自己读，不进宿主；第 4 步 8e 起英雄联盟的在这里）。两种一样查：都用到了、都有英文、不写不让用的词。 */
const pluginCatalogs = pluginIds.flatMap((id) => [
  { dir: join(pluginsDir, id, "messages"), inlang: true },
  { dir: join(pluginsDir, id, "app", "messages"), inlang: false },
].filter(({ dir }) => isFile(join(dir, "zh-CN.json")))
  .map(({ dir, inlang }) => ({ id, inlang, zh: join(dir, "zh-CN.json"), en: join(dir, "en.json") })));
/** 插件自己的 MCP App（app/src/，ADR 039 D5；文案也用 `m.<键>(…)` 取），和浏览器预览的模拟（e2e/mock.ts：第 4 步 9e-1 从插件的 ui/ 挪来，
 * 以前在 ui/ 里一样查）。 */
const pluginUiFiles = () => pluginIds.flatMap((id) => [
  ...(() => { try { return walk(join(pluginsDir, id, "app", "src"), [".svelte", ".ts"]); } catch { return []; } })(),
  ...[join(pluginsDir, id, "e2e", "mock.ts")].filter(isFile),
]);
/** 插件的名字、说明、数据开关的名字 / 说明 / 风险提示、登记的游戏事件的名字（`event_<名字>`，lib/automationTriggers.ts）由宿主按约定的键取
 * （lib/plugins.ts 的 pluginText），插件登记的命令在热键表里的名字（`command_<命令>_name`，lib/hotkeyNames.ts）、许可和出处的
 * 标题 / 正文（`notice_<条目>_title|body`，“风险和许可”弹窗）也是，代码里不直接写 m.xxx。（以前还有内置推送的
 * `push_<推送>_title|when|what`，第 9b 期跟着推送删了。） */
const pluginConventionKey = /^plugin_[a-z0-9_]+?_(name|description|source_[a-z0-9_]+_(name|desc|risk)|event_[a-z0-9_]+|command_[a-z0-9_]+_name|notice_[a-z0-9_]+_(title|body))$/;

function walk(dir: string, exts: string[]): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === "paraglide" || name === "node_modules" ? [] : walk(path, exts);
    return exts.some((ext) => name.endsWith(ext)) ? [path] : [];
  });
}

/** 去掉注释后的每一行（块注释、行注释、HTML 注释）。 */
function codeLines(text: string): [number, string][] {
  const out: [number, string][] = [];
  let block = false;
  text.split(/\r?\n/).forEach((raw, index) => {
    let line = raw;
    if (block) {
      const end = line.search(/\*\/|-->/);
      if (end < 0) return;
      line = line.slice(end + 3);
      block = false;
    }
    line = line.replace(/<!--.*?-->/g, "").replace(/\/\*.*?\*\//g, "");
    const open = line.search(/\/\*|<!--/);
    if (open >= 0) {
      block = true;
      line = line.slice(0, open);
    }
    line = line.replace(/(^|[^:"'`])\/\/.*$/, "$1");
    if (/^\s*\*/.test(line)) return;
    out.push([index + 1, line]);
  });
  return out;
}

/** 术语表“界面用语”一节“不说”一栏里的词。 */
function bannedWords(): string[] {
  const glossary = readFileSync(join(repo, "docs", "glossary.md"), "utf8");
  const section = glossary.split("## 界面用语（v2")[1].split("\n## ")[0];
  const words = new Set<string>();
  for (const line of section.split(/\r?\n/)) {
    if (!line.startsWith("| ") || line.startsWith("| 说法") || line.startsWith("| ---")) continue;
    const cells = line.trim().replace(/^\||\|$/g, "").split("|");
    for (const match of (cells[2] ?? "").matchAll(/`([^`]+)`/g)) words.add(match[1]);
  }
  return [...words];
}

/** Rust 文件里玩家看得到的字符串：去掉注释、日志、测试模块。 */
function rustStrings(path: string): [number, string][] {
  const text = readFileSync(path, "utf8").split("#[cfg(test)]")[0];
  const out: [number, string][] = [];
  for (const [line, code] of codeLines(text)) {
    if (/log::log\(|eprintln!|println!|^\s*#\[/.test(code)) continue;
    for (const match of code.matchAll(/"((?:[^"\\]|\\.)*)"/g)) out.push([line, match[1]]);
  }
  return out;
}

/**
 * Rust 文件里所有的字符串字面量（第 9b 期审查补上：[`rustStrings`] 只认同一行里一对引号，跨行的字符串——提示词里那种 `\` 续行的
 * 长段——一行都查不到）。逐字扫：跳过行注释、块注释、字符字面量（`'"'`）和生命周期；普通字符串、`r#"…"#`、`b"…"` 都算，跨行的按
 * 物理行拆开、每行带自己的行号。和 [`rustStrings`] 一样不看测试模块，开头那一行是日志、属性的不算。
 */
function rustLiterals(path: string): [number, string][] {
  const text = readFileSync(path, "utf8").split("#[cfg(test)]")[0];
  const lines = text.split(/\r?\n/);
  const out: [number, string][] = [];
  let line = 1;
  let i = 0;
  const skipStart = (start: number) => /log::log\(|eprintln!|println!|^\s*#\[/.test(lines[start - 1] ?? "");
  const emit = (start: number, body: string) => {
    if (skipStart(start)) return;
    body.split(/\r?\n/).forEach((part, k) => out.push([start + k, part]));
  };
  while (i < text.length) {
    const c = text[i];
    if (c === "\n") { line++; i++; continue; }
    if (c === "/" && text[i + 1] === "/") { while (i < text.length && text[i] !== "\n") i++; continue; }
    if (c === "/" && text[i + 1] === "*") {
      i += 2;
      while (i < text.length && !(text[i] === "*" && text[i + 1] === "/")) { if (text[i] === "\n") line++; i++; }
      i += 2;
      continue;
    }
    if (c === "'") {
      if (text[i + 1] === "\\") { i += 2; while (i < text.length && text[i] !== "'") i++; i++; continue; }
      if (text[i + 2] === "'") { i += 3; continue; }
      i++;
      continue;
    }
    const raw = /^(?:b?r)(#*)"/.exec(text.slice(i, i + 40));
    if (raw && !/[A-Za-z0-9_]/.test(text[i - 1] ?? "")) {
      const close = `"${raw[1]}`;
      const begin = i + raw[0].length;
      const end = text.indexOf(close, begin);
      const body = text.slice(begin, end < 0 ? text.length : end);
      emit(line, body);
      line += body.split("\n").length - 1;
      i = (end < 0 ? text.length : end) + close.length;
      continue;
    }
    if (c === "\"") {
      const start = line;
      let body = "";
      i++;
      while (i < text.length && text[i] !== "\"") {
        if (text[i] === "\\") { body += text.slice(i, i + 2); if (text[i + 1] === "\n") line++; i += 2; continue; }
        if (text[i] === "\n") line++;
        body += text[i];
        i++;
      }
      i++;
      emit(start, body);
      continue;
    }
    i++;
  }
  return out;
}

/** 写了 `i18n-ignore` 的行，以及 `i18n-ignore-start` 到 `i18n-ignore-end` 之间的行（行号从 1 起）。 */
function ignoredLines(text: string): Set<number> {
  const ignored = new Set<number>();
  let block = false;
  text.split(/\r?\n/).forEach((raw, index) => {
    if (raw.includes("i18n-ignore-start")) block = true;
    if (block || raw.includes("i18n-ignore")) ignored.add(index + 1);
    if (raw.includes("i18n-ignore-end")) block = false;
  });
  return ignored;
}

test("the frontend keeps its words in messages/zh-CN, not in code", () => {
  const hits: string[] = [];
  for (const file of [...walk(join(app, "src"), [".svelte", ".ts"]), ...pluginUiFiles()]) {
    // 预览用的模拟数据不是界面文字（网易云的假歌单、假歌名第 4 步 4b 搬进了插件的模拟，现在在 plugins/music/e2e/mock.ts，那里用 i18n-ignore 标着）
    if (/browserMock\.ts$|persona\.ts$|vite-env\.d\.ts$/.test(file)) continue;
    const text = readFileSync(file, "utf8");
    const ignored = ignoredLines(text);
    for (const [line, code] of codeLines(text)) {
      if (cjk.test(code) && !ignored.has(line) && !/console\.(log|warn|error|info)\(/.test(code)) {
        hits.push(`${relative(app, file)}:${line}: ${code.trim()}`);
      }
    }
  }
  expect(hits).toEqual([]);
});

test("every message in messages/zh-CN is used, and the catalogs agree with project.inlang", () => {
  const settings = JSON.parse(readFileSync(join(app, "project.inlang", "settings.json"), "utf8"));
  expect(settings.modules.every((m: string) => !/^https?:/.test(m)), "插件不从网上拉").toBe(true);
  const patterns: string[] = settings["plugin.inlang.messageFormat"].pathPattern;
  const catalogs = readdirSync(join(app, "messages", "zh-CN")).filter((n) => n.endsWith(".json"));
  expect([
    ...catalogs.map((n) => `./messages/{locale}/${n}`),
    ...pluginCatalogs.filter((p) => p.inlang).map((p) => `../../plugins/${p.id}/messages/{locale}.json`),
  ].sort()).toEqual([...patterns].sort());
  const sources = [...walk(join(app, "src"), [".svelte", ".ts"]), ...pluginUiFiles()].map((f) => readFileSync(f, "utf8")).join("\n");
  const unused: string[] = [];
  const seen = new Map<string, string>();
  const files = [
    ...catalogs.map((name) => ({ name, path: join(app, "messages", "zh-CN", name), plugin: null as string | null })),
    ...pluginCatalogs.map((p) => ({ name: relative(repo, p.zh), path: p.zh, plugin: p.id })),
  ];
  for (const { name, path, plugin } of files) {
    const messages = JSON.parse(readFileSync(path, "utf8"));
    for (const key of Object.keys(messages)) {
      if (key === "$schema") continue;
      expect(seen.has(key), `${key} 在 ${seen.get(key)} 和 ${name} 里重复`).toBe(false);
      seen.set(key, name);
      // 插件的文案以 plugin_<id>_ 开头（不和本体的撞）
      if (plugin) expect(key.startsWith(`plugin_${plugin.replace(/-/g, "_")}_`), `${name}: ${key}`).toBe(true);
      if (plugin && pluginConventionKey.test(key)) continue;
      if (!new RegExp(`\\bm\\.${key}\\b`).test(sources)) unused.push(`${name}: ${key}`);
    }
  }
  expect(unused).toEqual([]);
});

test("every message has an English translation with the same parameters", () => {
  // 英文里可以留的中文：玩家嘴里说的语音命令、唤醒词、角色名（英文界面也得照着说中文）
  const spoken = ["琴音琴音", "你好琴音", "没事了", "退下", "安静", "挂了", "停下", "可以", "不要", "允许", "拜拜", "再见",
    "琴音", "大肥鱼", "Claude大小姐", "ことね"];
  const bilingual = new Set(["locale_title"]); // “语言 / Language”：两种语言都写，选错了也找得到
  const cjkOrFullWidth = /[぀-ヿ一-鿿　-〿！-～]/;
  const params = (text: string) =>
    [...text.replace(/\\[{}]/g, "").matchAll(/\{([A-Za-z_][A-Za-z0-9_]*)\}/g)].map((m) => m[1]).sort().join(",");
  const zhDir = join(app, "messages", "zh-CN");
  const enDir = join(app, "messages", "en");
  expect(readdirSync(enDir).sort()).toEqual(readdirSync(zhDir).sort());
  const problems: string[] = [];
  const pairs = [
    ...readdirSync(zhDir).map((name) => ({ name, zh: join(zhDir, name), en: join(enDir, name) })),
    ...pluginCatalogs.map((p) => ({ name: relative(repo, p.zh), zh: p.zh, en: p.en })),
  ];
  for (const { name, zh: zhPath, en: enPath } of pairs) {
    const zh = JSON.parse(readFileSync(zhPath, "utf8"));
    const en = JSON.parse(readFileSync(enPath, "utf8"));
    for (const [key, source] of Object.entries<string>(zh)) {
      if (key === "$schema") continue;
      const value = en[key];
      if (typeof value !== "string" || !value.trim()) { problems.push(`${name} ${key}: 没有英文`); continue; }
      if (params(source) !== params(value)) problems.push(`${name} ${key}: 参数 ${params(value)} ≠ ${params(source)}`);
      const rest = spoken.reduce((text, word) => text.split(word).join(""), value);
      if (!bilingual.has(key) && cjkOrFullWidth.test(rest)) problems.push(`${name} ${key}: 英文里还有中文 ${value}`);
    }
    for (const key of Object.keys(en)) if (!(key in zh)) problems.push(`${name} ${key}: 中文里没有这条`);
  }
  expect(problems).toEqual([]);
});

test("words the glossary says not to use stay out of everything players see or she says", () => {
  const banned = bannedWords();
  expect(banned.length).toBeGreaterThan(20);
  const hits: string[] = [];
  // 纯英文的词按整词找（“ASR”不算“X-ASR”这种产品名里的一截，“Skill”不算 SKILL.md）
  const patterns = banned.map((word) => /^[A-Za-z ]+$/.test(word)
    ? new RegExp(`(?<![A-Za-z-])${word}(?![A-Za-z])`)
    : new RegExp(word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  // 照术语表不说、但这几处非留不可的（第 9b 期审查定的，每处写明理由；只按文件 + 那一段原文放行，别处照查）
  const allowed: { file: string; word: string; text: string; exact?: boolean; why: string }[] = [
    { file: "crates/kotone-agent/src/card_record.rs", word: "推送", text: "{plugin_name} 推送：",
      why: "存盘的 Notice text：旧版本只认得它，存盘格式一个字节都不改；新版本不显示它" },
    { file: "crates/kotone-agent/src/catalog.rs", word: "推送", text: "管理员 推送 提醒 太吵",
      why: "能力目录的搜索词：对的是玩家嘴里的说法（“推送太吵了”），不是给玩家看的字" },
    { file: "crates/kotone-core/src/output/settings.rs", word: "推送", text: "推送", exact: true,
      why: "说话队列配置项的搜索标签：同上，玩家说“推送太吵了”时 config.search 要找得到" },
    { file: "crates/kotone-agent/src/prompt.rs", word: "推送", text: "玩家嫌推送、提醒太多太吵",
      why: "提示词里转述玩家的原话（玩家还会这么说），不是她对玩家的说法" },
    // 第 4 步 10c 审查：“0.2.0 变了什么”那一页要说清是哪个旧开关去掉了，玩家只认得它当时的名字；照术语表“交互”那一行的写法加引号引用
    // （“原来的‘自动卡片’总开关去掉了”），只在这两处、只说它是以前的开关
    { file: "messages/zh-CN/system.json system_upgrade_reset_plugin_switches", word: "自动卡片",
      text: "0.2.0-rc.8、rc.9 在「角色 → 交互」里的“自动卡片”开关",
      why: "升级说明引用 rc.8、rc.9 里那个开关的旧名字（玩家认得的名字），说它现在去哪了" },
    { file: "crates/kotone-core/src/upgrade.rs", word: "自动卡片", text: "你以前关过“自动卡片”（0.2.0-rc.8、rc.9 在「角色 → 交互」里的那个开关）",
      why: "升级时记的那一笔：同一个旧开关、同一个说法（和上一条对上）" },
  ];
  // `only`：只查这几个词（第 9b 期补上的几处扫描先只查“推送”：扫出来的别的词是以前就有的，另记，见 9b 报告）
  const check = (where: string, text: string, only?: string[]) => {
    banned.forEach((word, index) => {
      if (only && !only.includes(word)) return;
      if (!patterns[index].test(text)) return;
      // 文件按“文件:行号”认；文案按“文件 键”整个对上
      const at = (file: string) => where.startsWith(`${file}:`) || where === file;
      if (allowed.some((a) => at(a.file) && a.word === word && (a.exact ? text === a.text : text.includes(a.text)))) return;
      hits.push(`${where}: 「${word}」 ${text.slice(0, 80)}`);
    });
  };
  for (const name of readdirSync(join(app, "messages", "zh-CN"))) {
    const messages = JSON.parse(readFileSync(join(app, "messages", "zh-CN", name), "utf8"));
    for (const [key, value] of Object.entries(messages)) if (key !== "$schema") check(`messages/zh-CN/${name} ${key}`, String(value));
  }
  // 插件的文案，以及 plugin.toml 里给她的话（系统提示）、名字和风险提示
  for (const p of pluginCatalogs) {
    const messages = JSON.parse(readFileSync(p.zh, "utf8"));
    for (const [key, value] of Object.entries(messages)) check(`${relative(repo, p.zh)} ${key}`, String(value));
  }
  // 走插件桥的内置插件（游戏库，ADR 069 第 4 期）没有 zh-CN.json：清单和页面里写的中文就是键，英文在 messages/en.json；
  // 键就是玩家看到的中文。它带给她的技能（skills/<id>/SKILL.md，她照着说）也查（App 自己带键的文案在 app/messages/ 的，
  // 例如英雄联盟，messages/en.json 照样是中文作键）
  for (const id of pluginIds) {
    if (pluginCatalogs.some((p) => p.id === id && p.inlang)) continue;
    let en: Record<string, unknown> = {};
    try { en = JSON.parse(readFileSync(join(pluginsDir, id, "messages", "en.json"), "utf8")); } catch { continue; }
    for (const key of Object.keys(en)) check(`plugins/${id}/messages/en.json 的键`, key);
    let skills: string[] = [];
    try { skills = readdirSync(join(pluginsDir, id, "skills")); } catch { /* 没带技能 */ }
    for (const skill of skills) {
      let text = "";
      try { text = readFileSync(join(pluginsDir, id, "skills", skill, "SKILL.md"), "utf8"); } catch { continue; }
      text.split(/\r?\n/).forEach((line, index) => check(`plugins/${id}/skills/${skill}/SKILL.md:${index + 1}`, line));
    }
  }
  for (const id of pluginIds) {
    let toml = "";
    try { toml = readFileSync(join(pluginsDir, id, "plugin.toml"), "utf8"); } catch { continue; }
    toml.split(/\r?\n/).forEach((line, index) => { if (!line.trimStart().startsWith("#")) check(`plugins/${id}/plugin.toml:${index + 1}`, line); });
  }
  const rust = [
    "crates/kotone-core/src/config/foundation.rs",
    // 地基各模块自己登记进配置目录的说明（说话队列 kotone.output.speech.*，ADR 073）
    "crates/kotone-core/src/output/settings.rs",
    // 配置目录的四个能力给她和外部 Agent 的说法、回执卡片上那句摘要（ADR 073 第 2 期）
    "crates/kotone-core/src/config/ops.rs",
    // 热键表里每个热键的名字和在哪改（hotkeys.status / hotkeys.conflicts 原样给她和外部 Agent，ADR 040）
    "crates/kotone-core/src/hotkey_table.rs",
    // 本体命令的名字和说明（热键表里那一行叫什么，ADR 040 D1）
    "crates/kotone-core/src/hotkey_commands.rs",
    "crates/kotone-agent/src/prompt.rs",
    "crates/kotone-agent/src/catalog.rs",
    // 卡片记进聊天的那一行、给她的那句（ADR 061；以前叫 push.rs，第 9b 期改名）
    "crates/kotone-agent/src/card_record.rs",
    "apps/desktop/src-tauri/src/bubble.rs",
    "apps/desktop/src-tauri/src/companion/fillers.rs",
    "apps/desktop/src-tauri/src/companion/voice_ask.rs",
    "apps/desktop/src-tauri/src/companion/call.rs",
    "apps/desktop/src-tauri/src/tray.rs",
    "apps/desktop/src-tauri/src/companion/companion.rs",
    // 升级时记进“0.2.0 变了什么”那一页的几笔（ADR 072，第 4 步 10c 审查补上）：本体的几步、自动化和热键那一步、各插件自己的升级、
    // 游戏库记说明的地方（`library.rs` 里搬旧游戏配置那几笔）
    ...readdirSync(join(repo, "crates", "kotone-core", "src"))
      .filter((name) => /^upgrade.*\.rs$/.test(name) && !name.endsWith("_tests.rs"))
      .map((name) => `crates/kotone-core/src/${name}`),
    "crates/kotone-script/src/upgrade.rs",
    ...pluginIds.filter((id) => existsSync(join(pluginsDir, id, "src", "upgrade.rs"))).map((id) => `plugins/${id}/src/upgrade.rs`),
    "plugins/game-library/src/library.rs",
  ];
  for (const file of rust) {
    for (const [line, value] of rustStrings(join(repo, file))) check(`${file}:${line}`, value);
    // 跨行的字符串（提示词的长段）也查（第 9b 期审查补上）
    for (const [line, value] of rustLiterals(join(repo, file))) check(`${file}:${line}`, value, ["推送"]);
  }
  // Kotone 自己带给她的技能（crates/kotone-agent/skills/<名字>/SKILL.md，她照着说；第 9b 期审查补上，插件带的上面查了）
  const ownSkills = join(repo, "crates", "kotone-agent", "skills");
  for (const skill of readdirSync(ownSkills)) {
    let text = "";
    try { text = readFileSync(join(ownSkills, skill, "SKILL.md"), "utf8"); } catch { continue; }
    text.split(/\r?\n/).forEach((line, index) => check(`crates/kotone-agent/skills/${skill}/SKILL.md:${index + 1}`, line, ["推送"]));
  }
  for (const file of ["README.md", "website/src/i18n/zh-CN.json"]) {
    readFileSync(join(repo, file), "utf8").split(/\r?\n/).forEach((line, index) => check(`${file}:${index + 1}`, line));
  }
  expect(hits).toEqual([]);
});

// 第 9b 期（ADR 068 收尾删推送）：“推送”这个概念删了，玩家看到的字里不再说“推送”（卡片、一行字、插件自带的自动化）。查本体和
// 插件的 zh-CN 文案、插件清单里不是注释的行（名字、说明、风险提示、给她的话）。旧对话里存着的那一行（Notice 的 text，旧版本才
// 显示）、她听玩家说“推送太吵了”用的搜索词不在这里。
test("players no longer see the word 推送", () => {
  const hits: string[] = [];
  for (const name of readdirSync(join(app, "messages", "zh-CN"))) {
    const messages = JSON.parse(readFileSync(join(app, "messages", "zh-CN", name), "utf8"));
    for (const [key, value] of Object.entries(messages)) if (String(value).includes("推送")) hits.push(`messages/zh-CN/${name} ${key}`);
  }
  for (const p of pluginCatalogs) {
    const messages = JSON.parse(readFileSync(p.zh, "utf8"));
    for (const [key, value] of Object.entries(messages)) if (String(value).includes("推送")) hits.push(`${relative(repo, p.zh)} ${key}`);
  }
  for (const id of pluginIds) {
    let en: Record<string, unknown> = {};
    try { en = JSON.parse(readFileSync(join(pluginsDir, id, "messages", "en.json"), "utf8")); } catch { /* 没有 */ }
    for (const key of Object.keys(en)) if (key.includes("推送")) hits.push(`plugins/${id}/messages/en.json 的键 ${key}`);
    let toml = "";
    try { toml = readFileSync(join(pluginsDir, id, "plugin.toml"), "utf8"); } catch { continue; }
    toml.split(/\r?\n/).forEach((line, index) => {
      if (!line.trimStart().startsWith("#") && line.includes("推送")) hits.push(`plugins/${id}/plugin.toml:${index + 1}`);
    });
  }
  expect(hits).toEqual([]);
});
