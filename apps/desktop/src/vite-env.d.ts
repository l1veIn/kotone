/// <reference types="vite/client" />

/** Vite define 注入的应用版本（单一来源：apps/desktop/package.json，见 vite.config.ts） */
declare const __APP_VERSION__: string;

/** Vite define 注入的插件名字 → 插件 id（plugins/<id>/plugin.toml 的 `name`，见 vite.config.ts 的 pluginNames） */
declare const __PLUGIN_NAMES__: Record<string, string>;
