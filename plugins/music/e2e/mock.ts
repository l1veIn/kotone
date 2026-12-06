// dev:web（浏览器预览、Playwright）里的网易云音乐（ADR 034、038、068，第 4 步 4b 起页面是插件自己的 MCP App）：插件清单照
// plugin.toml（清单里写的中文就是键，英文在 messages/en.json），工具照插件 crate 回（src/app.rs 的 `state` 那个样子）。网易云账号、
// 登录、每日推荐、歌单、搜索和一个会走进度的播放器是模拟的（以前的 apps/desktop/src/lib/ipc/musicMock.ts 搬过来）；页面自己读状态
// （music.state），这里不再往外壳发 `state` 事件。
// - 登录照真的：music.login_start 开“登录网易云音乐”窗口（网易云官方登录页，预览里没有窗口）或者 `{method: "qr"}` 出一张二维码
//   → waiting，几秒后登录好；`mockMusicLogin=manual` 时不自动完成，等测试推。“在这里扫二维码”只在 URL 带 `mockMusicQr=1` 时
//   给（状态里的 `login.qrOffered`；插件不带：真机没验证过）。
// - “放”记成玩家开的（和桌面端一样看玩家刚在这个插件的页面上点过：pageClicksMock.fresh）：每次 music.play 记进
//   `window.__kotoneMusicStarted`（`{tool, playerStarted}`），测试看页面里的点击带到了。
// - 演示和 e2e 用 `window.__kotoneMusicPreview(step)` 推进："needed"（她要放歌而你没登录）/ "scanned" / "confirmed" / "closed"
//   （你关了登录窗口）/ "timeout"（登录窗口开太久关掉了）/ "expired"（二维码过期）/ "failed" / "loggedIn" / "playing" / "reset"；URL 里带 `mockMusic=loggedIn|playing|needed` 直接从
//   那一步开始。
// apps/desktop/src/lib/ipc/pluginsMock.ts 引它；页面本身（app/home.html、app/mini.html、app/cards/login.html）由 vite.config.ts 的
// mcpAppsDevServer 给。
import en from "../messages/en.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";
import { fresh } from "$lib/ipc/pageClicksMock";

// i18n-ignore-start：下面的中文是插件 crate 自己的字（清单里的中文就是键，英文在 messages/en.json；工具的回执照 Rust 原样回）和示例
// 歌名、歌单、昵称，不是宿主界面的字；一直到文件末尾
export const MUSIC_ID = "music";
export const HOME_PAGE = "ui://music/home";
export const MINI_PAGE = "ui://music/mini";
export const LOGIN_CARD = "ui://music/cards/login";
/** 页面、侧栏小页面、卡片 → 代理地址里的那一段（和后端一样是 uri 的最后一段；卡片的文件在 app/cards/ 下）。 */
export const MUSIC_PAGES: Record<string, string> = { [HOME_PAGE]: "home", [MINI_PAGE]: "mini", [LOGIN_CARD]: "login" };
/** 封面、头像的图床（资源的 `_meta.ui.csp.resourceDomains`，和 src/lib.rs 的 COVER_DOMAINS 一样）。 */
export const MUSIC_CSP = { resourceDomains: ["https://*.music.126.net"] };

export const musicManifest: PluginManifest = {
  id: MUSIC_ID,
  name: "网易云音乐",
  description: "放网易云音乐：搜歌、每日推荐、我喜欢的、私人 FM、你的歌单，Kotone 自己放；她说话时音乐自动压低",
  games: [],
  adapter: null,
  enabledByDefault: true,
  sources: [],
  pages: [],
  references: [
    { name: "NeteaseCloudMusicApi Enhanced", url: "https://github.com/NeteaseCloudMusicApiEnhanced/api-enhanced" },
    { name: "ncmapi-rs", url: "https://github.com/two-mountains/ncmapi-rs" },
    { name: "YesPlayMusic", url: "https://github.com/qier222/YesPlayMusic" },
  ],
  // 清单 [[events]]（后端 `builtin::event_specs` 放进 `plugins_list` 的清单里）
  events: [
    { type: "music.login_expired", label: "网易云的登录过期了", data: { at: "什么时候发现过期的" }, needs: [] },
    { type: "music.login_needed", label: "她要放歌，网易云还没登录", data: { neededAt: "这一回是什么时候开始的" }, needs: [] },
    { type: "music.logged_in", label: "网易云登录好了", data: { nickname: "网易云的昵称" }, needs: [] },
  ],
};

/** `plugins_list` 里走插件桥的内置插件多出来的那些（后端 `builtin::describe`）：翻译、页面、侧栏小页面、旧地址。 */
export const musicBridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: [{ uri: HOME_PAGE, title: "网易云音乐" }],
  fill: true,
  library: false,
  sidebar: { uri: MINI_PAGE },
  // 工具的显示名（清单 [[tools]] title）
  tools: [
    { name: "music.player", title: "放歌" },
    { name: "music.mode", title: "播放模式" },
    { name: "music.seek", title: "跳转播放进度" },
    { name: "music.lyrics", title: "获取歌词" },
    { name: "music.state", title: "网易云音乐的状态" },
    { name: "music.login_start", title: "登录网易云音乐" },
    { name: "music.login_cancel", title: "取消登录" },
    { name: "music.logout", title: "退出网易云登录" },
    { name: "music.search", title: "搜歌" },
    { name: "music.home", title: "每日推荐和歌单" },
    { name: "music.playlist", title: "看歌单" },
    { name: "music.play", title: "放这些歌" },
    { name: "music.control", title: "控制播放" },
    { name: "music.queue", title: "播放列表" },
    { name: "music.set_quality", title: "换音质" },
  ],
  oldPages: { "ui://kotone/music/login": LOGIN_CARD, "ui://kotone/music/home": HOME_PAGE },
};

const PAGE_TOOLS = ["state", "login_start", "login_cancel", "logout", "search", "home", "playlist", "play", "control", "queue", "set_quality"];
export const musicTools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  { name: "music.player", needs: [], visibility: ["model", "app"], page: null },
  { name: "music.mode", needs: [], visibility: ["model", "app"], page: null },
  { name: "music.seek", needs: [], visibility: ["model", "app"], page: null },
  { name: "music.lyrics", needs: [], visibility: ["model", "app"], page: null },
  ...PAGE_TOOLS.map((t) => ({ name: `music.${t}`, needs: [], visibility: ["app"] as PluginVisibility[], page: null })),
];

/** 插件页「设置」里宿主照清单画的表单（后端 `plugin_settings_form` 的样子，和 plugin.toml 的字段、`[settings.login]` 一致）。 */
export function musicSettingsForm() {
  const key = (id: string) => `plugin.${MUSIC_ID}.${id}`;
  return {
    plugin: MUSIC_ID,
    version: 1,
    groups: [],
    fields: [
      { key: key("quality"), kind: "enum", label: "音质", description: "放歌用的音质：exhigh 极高（默认，不是 VIP 也能放）、standard 标准（省流量）、lossless 无损（要网易云音乐 VIP，不是 VIP 时按极高放）", options: ["exhigh", "standard", "lossless"], default: "exhigh", required: false, common: true },
      { key: key("volume"), kind: "number", label: "音量", description: "放歌的音量，0–100（播放条上调的也存在这里）；她说话时另外压低到四分之一，不改这个数", default: 70, min: 0, max: 100, required: false, common: true },
    ],
    values: { quality: state.quality, volume: state.player.volume },
    secrets: {},
    login: { tool: "music.login_start", page: HOME_PAGE, state: "loggedIn" },
    // 状态表里的 loggedIn（插件写的，宿主读给表单）
    signedIn: !!state.account,
  };
}

// ---------------------------------------------------------------- 模拟的网易云和播放器

type Playable = "full" | "vip" | "paid" | "unavailable";
interface Track { id: string; name: string; artists: string[]; album: string; coverUrl: string | null; durationMs: number; playable: Playable; reason: string | null }
interface Playlist { id: string; name: string; coverUrl: string | null; trackCount: number; creator: string; liked: boolean; mine: boolean }
interface Account { id: string; nickname: string; avatarUrl: string | null; vip: boolean }
type Quality = "standard" | "exhigh" | "lossless";
type PlayMode = "loop" | "single" | "shuffle" | "order";
const MODE_LABELS: Record<PlayMode, string> = {
  loop: "列表循环",
  single: "单曲循环",
  shuffle: "随机播放",
  order: "顺序播放",
};
interface PlayerState {
  status: "idle" | "loading" | "playing" | "paused" | "error";
  track: Track | null; positionMs: number; durationMs: number; volume: number; mode: PlayMode; index: number; queueLength: number;
  liked: boolean; source: string | null; error: string | null;
}
interface MusicState {
  provider: "netease"; account: Account | null; login: { stage: string; qrSvg: string | null; message: string | null; qrOffered?: boolean };
  player: PlayerState; quality: Quality;
}
interface PlayArgs { tracks?: Track[]; index?: number; from?: string; playlistId?: string; query?: string }
type Row = [name: string, artists: string[], album: string, seconds: number, playable: Playable];

const POOL: Row[] = [
  ["晴天（翻唱）", ["RyaVocal"], "晴天", 270, "full"],
  ["孤勇者", ["陈奕迅"], "孤勇者", 256, "vip"],
  ["Enemy", ["Imagine Dragons", "JID"], "Arcane League of Legends", 173, "vip"],
  ["起风了", ["买辣椒也用券"], "起风了", 325, "full"],
  ["夜空中最亮的星", ["逃跑计划"], "世界", 252, "full"],
  ["平凡之路", ["朴树"], "猎户星座", 301, "full"],
  ["Legends Never Die", ["Against The Current"], "Worlds 2017", 234, "full"],
  ["Rise", ["The Glitch Mob", "Mako", "The Word Alive"], "Worlds 2018", 189, "full"],
  ["稻香", ["周杰伦"], "魔杰座", 223, "unavailable"],
  ["海阔天空", ["Beyond"], "乐与怒", 326, "paid"],
  ["Lemon", ["米津玄師"], "STRAY SHEEP", 256, "vip"],
  ["光年之外", ["G.E.M.邓紫棋"], "光年之外", 235, "full"],
  ["演员", ["薛之谦"], "绅士", 261, "full"],
  ["New Boy", ["房东的猫"], "New Boy", 228, "full"],
  ["Warriors", ["2WEI", "Edda Hayes"], "Warriors", 172, "full"],
  ["孤勇者（钢琴版）", ["纪钧瀚"], "钢琴曲集", 238, "full"],
];
const REASONS: Record<Playable, string | null> = {
  full: null, vip: "要 VIP 才能放整首", paid: "付费专辑", unavailable: "网易云没有版权",
};

function track(row: Row, index: number): Track {
  const [name, artists, album, seconds, playable] = row;
  return { id: `ne:${100000 + index}`, name, artists, album, coverUrl: null, durationMs: seconds * 1000, playable, reason: REASONS[playable] };
}
const TRACKS = POOL.map(track);
const rotate = (start: number, count: number) => Array.from({ length: count }, (_, i) => TRACKS[(start + i) % TRACKS.length]);

const ACCOUNT: Account = { id: "ne:10086", nickname: "开黑的猫", avatarUrl: null, vip: false };
const PLAYLISTS: { playlist: Playlist; tracks: Track[] }[] = [
  { playlist: { id: "ne:pl-liked", name: "开黑的猫喜欢的音乐", coverUrl: null, trackCount: 12, creator: "开黑的猫", liked: true, mine: true }, tracks: rotate(3, 12) },
  { playlist: { id: "ne:pl-game", name: "开黑歌单", coverUrl: null, trackCount: 8, creator: "开黑的猫", liked: false, mine: true }, tracks: [TRACKS[6], TRACKS[7], TRACKS[14], TRACKS[2], TRACKS[0], TRACKS[11], TRACKS[13], TRACKS[4]] },
  { playlist: { id: "ne:pl-night", name: "深夜 Lo-fi", coverUrl: null, trackCount: 6, creator: "开黑的猫", liked: false, mine: true }, tracks: rotate(9, 6) },
  { playlist: { id: "ne:pl-worlds", name: "英雄联盟 全球总决赛主题曲", coverUrl: null, trackCount: 4, creator: "英雄联盟", liked: false, mine: false }, tracks: [TRACKS[6], TRACKS[7], TRACKS[14], TRACKS[2]] },
  { playlist: { id: "ne:pl-classic", name: "华语经典", coverUrl: null, trackCount: 7, creator: "网易云音乐", liked: false, mine: false }, tracks: [TRACKS[5], TRACKS[9], TRACKS[8], TRACKS[4], TRACKS[12], TRACKS[3], TRACKS[11]] },
];
const DAILY = [TRACKS[0], TRACKS[3], TRACKS[1], TRACKS[4], TRACKS[11], TRACKS[13], TRACKS[6], TRACKS[12], TRACKS[5], TRACKS[15]];

const NEED_LOGIN = "要先登录网易云：已经打开网易云音乐的登录窗口，用网易云音乐 App 扫码";
/** 预览里“插件自己出的二维码”（不是真的码，只是一张小图）。 */
const QR_SVG = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 21 21"><rect width="21" height="21" fill="#fff"/><path d="M1 1h7v7H1zM13 1h7v7h-7zM1 13h7v7H1zM10 10h2v2h-2zM14 14h3v3h-3z" fill="#000"/></svg>';

function query(name: string): string | null {
  if (typeof window === "undefined") return null;
  const fromSearch = new URLSearchParams(window.location.search).get(name);
  if (fromSearch) return fromSearch;
  const hash = window.location.hash;
  const at = hash.indexOf("?");
  return at >= 0 ? new URLSearchParams(hash.slice(at + 1)).get(name) : null;
}

let state: MusicState = idle();
let queue: Track[] = [];
const liked = new Set<string>(PLAYLISTS[0].tracks.map((t) => t.id));
let loginTimers: ReturnType<typeof setTimeout>[] = [];
let tick: ReturnType<typeof setInterval> | null = null;
let started = false;

/** 每次“放”有没有记成玩家开的（测试看页面里的点击带到了）：`window.__kotoneMusicStarted`。 */
const startedLog: { tool: string; playerStarted: boolean }[] = typeof window !== "undefined"
  ? ((window as unknown as { __kotoneMusicStarted?: { tool: string; playerStarted: boolean }[] }).__kotoneMusicStarted ??= [])
  : [];

function idle(): MusicState {
  return {
    provider: "netease", account: null, login: { stage: "idle", qrSvg: null, message: null }, quality: "exhigh",
    player: { status: "idle", track: null, positionMs: 0, durationMs: 0, volume: 70, mode: "loop", index: 0, queueLength: 0, liked: false, source: null, error: null },
  };
}

function snapshot(): MusicState {
  state.player.liked = !!state.player.track && liked.has(state.player.track.id);
  const out = structuredClone(state);
  // “在这里扫二维码”只在开发预览里给（真机没验证过，插件不带这一项）：URL 带 `mockMusicQr=1` 时才有
  if (query("mockMusicQr") === "1") out.login.qrOffered = true;
  return out;
}

function ensureStarted() {
  if (started) return;
  started = true;
  const step = query("mockMusic");
  if (step === "loggedIn" || step === "playing") state.account = { ...ACCOUNT };
  if (step === "needed") state.login = { stage: "needed", qrSvg: null, message: null };
  if (step === "playing") void startAt(DAILY, 0, "每日推荐");
}
if (typeof window !== "undefined") {
  (window as unknown as { __kotoneMusicPreview?: (s: string) => MusicState }).__kotoneMusicPreview = preview;
}

function clearLogin() {
  for (const t of loginTimers) clearTimeout(t);
  loginTimers = [];
}

function loginStart(method: unknown): MusicState {
  if (state.account) return snapshot();
  const qr = method === "qr";
  // 窗口已经开着：再点一次只是把它拿到前面（真的后端这样），不重新计时；二维码再点一次换一张
  if (!qr && state.login.stage === "waiting" && !state.login.qrSvg) return snapshot();
  clearLogin();
  state.login = qr
    ? { stage: "waiting", qrSvg: QR_SVG, message: "用网易云音乐 App 扫这个二维码" }
    : { stage: "waiting", qrSvg: null, message: "在网易云音乐的登录窗口里扫码" };
  if (query("mockMusicLogin") !== "manual") loginTimers.push(setTimeout(() => preview("confirmed"), 4000));
  return snapshot();
}

function preview(step: string): MusicState {
  ensureStarted();
  switch (step) {
    case "needed":
      if (!state.account) state.login = { stage: "needed", qrSvg: null, message: null };
      break;
    case "scanned":
      state.login = { stage: "scanned", qrSvg: state.login.qrSvg, message: "扫好了，在手机上点确认" };
      break;
    case "closed":
      clearLogin();
      state.login = { stage: "idle", qrSvg: null, message: null };
      break;
    case "timeout":
      clearLogin();
      state.login = { stage: "expired", qrSvg: null, message: "等太久了，再点一次登录" };
      break;
    case "failed":
      clearLogin();
      state.login = { stage: "failed", qrSvg: null, message: "网易云没有回应" };
      break;
    case "confirmed":
    case "loggedIn":
      clearLogin();
      state.account = { ...ACCOUNT };
      state.login = { stage: "idle", qrSvg: null, message: null };
      break;
    case "expired":
      clearLogin();
      state.login = { stage: "expired", qrSvg: null, message: "二维码过期了，再点一次登录" };
      break;
    case "playing":
      state.account = { ...ACCOUNT };
      state.login = { stage: "idle", qrSvg: null, message: null };
      void startAt(DAILY, 0, "每日推荐");
      return snapshot();
    case "reset":
      clearLogin();
      stopTick();
      state = idle();
      queue = [];
      break;
  }
  return snapshot();
}

function stopTick() {
  if (tick) clearInterval(tick);
  tick = null;
}
function startTick() {
  stopTick();
  tick = setInterval(() => {
    if (state.player.status !== "playing") return;
    state.player.positionMs = Math.min(state.player.durationMs, state.player.positionMs + 1000);
    if (state.player.positionMs >= state.player.durationMs) void step(1, true).catch(() => {});
  }, 1000);
}

/** 从 index 往后找第一首能完整放的（ADR 034 D6：不放试听片段）。 */
function firstFull(tracks: Track[], index: number): number {
  for (let i = Math.max(0, index); i < tracks.length; i++) if (tracks[i].playable === "full") return i;
  return -1;
}

async function startAt(tracks: Track[], index: number, source: string | null): Promise<MusicState> {
  const at = firstFull(tracks, index);
  if (at < 0) throw new Error(tracks[index]?.reason ? `${tracks[index].name}：${tracks[index].reason}` : "这一组里没有能完整放的歌");
  queue = tracks.slice();
  const t = queue[at];
  state.player = { ...state.player, status: "loading", track: t, positionMs: 0, durationMs: t.durationMs, index: at, queueLength: queue.length, source, error: null };
  setTimeout(() => {
    if (state.player.track?.id !== t.id || state.player.status !== "loading") return;
    state.player.status = "playing";
    startTick();
  }, 300);
  return snapshot();
}

async function step(delta: 1 | -1, auto = false): Promise<MusicState> {
  if (!queue.length) return snapshot();
  const mode = state.player.mode;
  if (auto && mode === "single") {
    return startAt(queue, state.player.index, state.player.source);
  }
  if (mode === "shuffle" && queue.length > 1) {
    const playable = queue.map((t, idx) => (t.playable === "full" && idx !== state.player.index ? idx : -1)).filter((idx) => idx >= 0);
    if (playable.length) {
      const picked = playable[Math.floor(Math.random() * playable.length)];
      return startAt(queue, picked, state.player.source);
    }
  }
  let i = state.player.index + delta;
  while (i >= 0 && i < queue.length && queue[i].playable !== "full") i += delta;
  if (i < 0 || i >= queue.length) {
    if (mode === "loop" || mode === "single") {
      let wrap = delta > 0 ? 0 : queue.length - 1;
      while (wrap >= 0 && wrap < queue.length && queue[wrap].playable !== "full") wrap += delta;
      if (wrap >= 0 && wrap < queue.length) return startAt(queue, wrap, state.player.source);
    }
    stopTick();
    state.player = { ...state.player, status: "idle", positionMs: 0 };
    return snapshot();
  }
  return startAt(queue, i, state.player.source);
}

function mockLyrics(songId: string) {
  const tr = state.player.track?.id === songId
    ? state.player.track
    : queue.find((t) => t.id === songId) ?? TRACKS.find((t) => t.id === songId) ?? null;
  if (tr?.name.includes("钢琴版")) {
    return { songId, title: tr.name, artist: tr.artists.join(" / "), synced: false, instrumental: true, lines: [], plain: "纯音乐，请欣赏" };
  }
  const lines = [
    { timeMs: 0, text: "故事的小黄花", translation: "Little yellow flower of the story" },
    { timeMs: 12000, text: "从出生那年就飘着", translation: "Floating since the year we were born" },
    { timeMs: 30000, text: "童年的荡秋千", translation: "The swing from childhood" },
    { timeMs: 60000, text: "随记忆一直晃到现在", translation: "Swaying with memories until now" },
    { timeMs: 95000, text: "吹着前奏望着天空", translation: "Humming the intro while gazing at the sky" },
  ];
  return {
    songId,
    title: tr?.name ?? "",
    artist: tr?.artists.join(" / ") ?? "",
    synced: true,
    instrumental: false,
    lines,
    plain: lines.map((l) => l.text).join("\n"),
  };
}

function search(text: string): Track[] {
  const q = text.trim().toLowerCase();
  if (!q) return [];
  const hits = TRACKS.filter((t) => t.name.toLowerCase().includes(q) || t.artists.some((a) => a.toLowerCase().includes(q)));
  // 原唱要 VIP / 没版权时，后面跟着几首能放的翻唱（像真的网易云搜索结果）
  const covers: Track[] = [0, 1, 2].map((i) => ({
    id: `ne:${900000 + i}-${q.length}`, name: `${text.trim()}（${["翻唱", "Live", "女声版"][i]}）`, artists: [["RyaVocal", "舟子", "GYBeat"][i]],
    album: text.trim(), coverUrl: null, durationMs: (240 + i * 17) * 1000, playable: "full", reason: null,
  }));
  return [...hits, ...covers];
}

function requireLogin() {
  if (!state.account) throw new Error("要先用网易云音乐 App 扫码登录");
}

async function play(args: PlayArgs): Promise<MusicState> {
  // 音乐页的“放”没登录：和桌面端一样直接打开官网登录窗口，回“要先登录”
  if (!state.account) {
    loginStart("window");
    throw new Error(NEED_LOGIN);
  }
  if (args.tracks?.length) return startAt(args.tracks, args.index ?? 0, null);
  if (args.query) return startAt(search(args.query), 0, args.query);
  switch (args.from) {
    case "daily": return startAt(DAILY, args.index ?? 0, "每日推荐");
    case "liked": return startAt(PLAYLISTS[0].tracks, args.index ?? 0, PLAYLISTS[0].playlist.name);
    case "fm": return startAt(rotate(5, 8), 0, "私人 FM");
    case "playlist": {
      const found = PLAYLISTS.find((p) => p.playlist.id === args.playlistId);
      if (!found) throw new Error("没找到这个歌单");
      return startAt(found.tracks, args.index ?? 0, found.playlist.name);
    }
  }
  throw new Error("要放什么？");
}

async function control(action: string, value: unknown): Promise<MusicState> {
  const p = state.player;
  switch (action) {
    case "pause": if (p.status === "playing") { p.status = "paused"; } break;
    case "resume": if (p.status === "paused") { p.status = "playing"; startTick(); } break;
    case "toggle":
      if (p.status === "playing") p.status = "paused";
      else if (p.status === "paused") { p.status = "playing"; startTick(); }
      break;
    case "next": return step(1);
    case "previous": return step(-1);
    case "stop": stopTick(); state.player = { ...p, status: "idle", track: null, positionMs: 0, durationMs: 0, queueLength: 0, source: null }; queue = []; break;
    case "seek": if (p.track && typeof value === "number") p.positionMs = Math.max(0, Math.min(p.durationMs, Math.round(value))); break;
    case "mode":
      if (value === "loop" || value === "single" || value === "shuffle" || value === "order") p.mode = value;
      break;
    case "queue_play":
      if (typeof value === "number" && value >= 0 && value < queue.length) return startAt(queue, Math.round(value), p.source);
      break;
    case "queue_remove":
      if (typeof value === "number") {
        const idx = Math.round(value);
        if (idx >= 0 && idx < queue.length) {
          queue.splice(idx, 1);
          if (!queue.length) {
            stopTick();
            state.player = { ...p, status: "idle", track: null, positionMs: 0, durationMs: 0, index: 0, queueLength: 0, source: null };
          } else if (idx < p.index) {
            p.index -= 1;
            p.queueLength = queue.length;
          } else if (idx === p.index) {
            return startAt(queue, Math.min(idx, queue.length - 1), p.source);
          } else {
            p.queueLength = queue.length;
          }
        }
      }
      break;
    case "queue_clear":
      stopTick();
      queue = [];
      state.player = { ...p, status: "idle", track: null, positionMs: 0, durationMs: 0, index: 0, queueLength: 0, source: null };
      break;
    case "volume": if (typeof value === "number") p.volume = Math.max(0, Math.min(100, Math.round(value))); break;
    case "like":
      requireLogin();
      if (p.track) {
        if (value === false || (value === undefined && liked.has(p.track.id))) liked.delete(p.track.id);
        else liked.add(p.track.id);
      }
      break;
    default: throw new Error(`不认识的动作：${action}`);
  }
  return snapshot();
}

const ok = (data: unknown): PluginToolResult =>
  ({ content: { status: "ok", text: JSON.stringify(data) }, structuredContent: data as Record<string, unknown> });

/** 页面调的工具（插件开着时，pluginsMock 先看过开关；结果和桌面端一样是 structuredContent）。出错时抛出（和后端回 isError 一样）。 */
export async function musicCall(tool: string, args: Record<string, unknown>): Promise<PluginToolResult | null> {
  ensureStarted();
  switch (tool) {
    case "music.state": return ok(snapshot());
    case "music.mode": {
      const m = args.mode;
      if (m === "loop" || m === "single" || m === "shuffle" || m === "order") state.player.mode = m;
      return ok({ mode: state.player.mode, label: MODE_LABELS[state.player.mode] });
    }
    case "music.seek": {
      const p = state.player;
      if (!p.track) throw new Error("现在没在放歌");
      const raw = typeof args.positionMs === "number" ? args.positionMs : typeof args.positionSeconds === "number" ? args.positionSeconds * 1000 : NaN;
      if (!Number.isFinite(raw) || raw < 0) throw new Error("请提供 positionMs 或 positionSeconds");
      p.positionMs = Math.max(0, Math.min(p.durationMs, Math.round(raw)));
      return ok({
        status: p.status,
        playing: `${p.track.name} - ${p.track.artists.join("/")}`,
        source: p.source,
        mode: p.mode,
        modeLabel: MODE_LABELS[p.mode],
        positionMs: p.positionMs,
        durationMs: p.durationMs,
        volume: p.volume,
        liked: liked.has(p.track.id),
      });
    }
    case "music.lyrics": {
      const id = typeof args.id === "string" && args.id.trim() ? args.id.trim() : state.player.track?.id;
      if (!id) throw new Error("现在没在放歌");
      return ok(mockLyrics(id));
    }
    case "music.login_start": return ok(loginStart(args.method));
    case "music.login_cancel": clearLogin(); state.login = { stage: "idle", qrSvg: null, message: null }; return ok(snapshot());
    case "music.logout": clearLogin(); stopTick(); state = { ...idle(), quality: state.quality }; queue = []; return ok(snapshot());
    case "music.search": {
      const all = search(String(args.query ?? ""));
      const offset = Number(args.offset ?? 0);
      return ok({ tracks: all.slice(offset, offset + 30), hasMore: all.length > offset + 30 });
    }
    case "music.home":
      requireLogin();
      return ok({ daily: structuredClone(DAILY), playlists: PLAYLISTS.map((p) => structuredClone(p.playlist)) });
    case "music.playlist": {
      requireLogin();
      const found = PLAYLISTS.find((p) => p.playlist.id === args.id);
      if (!found) throw new Error("没找到这个歌单");
      return ok(structuredClone(found));
    }
    case "music.play": {
      // 和桌面端一样：这一次是玩家刚在这个插件的页面上点的，才算玩家开的（后端 `gate::started_by`）
      startedLog.push({ tool, playerStarted: fresh(MUSIC_ID) });
      return ok(await play(args as PlayArgs));
    }
    case "music.control": return ok(await control(String(args.action ?? ""), args.value));
    case "music.queue": return ok({ tracks: structuredClone(queue), index: state.player.index });
    case "music.set_quality": {
      const q = String(args.quality ?? "") as Quality;
      if (q === "standard" || q === "exhigh" || q === "lossless") state.quality = q;
      return ok(snapshot());
    }
  }
  return null;
}

/** 插件关了：和桌面端一样停下（`Plugin::settings_changed`）。 */
export function musicTurnedOff(): void {
  if (!started || !state.player.track) return;
  stopTick();
  state.player = { ...state.player, status: "idle", track: null, positionMs: 0, durationMs: 0, queueLength: 0, source: null };
  queue = [];
}
