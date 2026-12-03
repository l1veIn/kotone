// 放歌插件（ADR 034、038）：Kotone 自己的播放器（Rust：plugins/music，先只接网易云音乐）。
// 这里是音乐页、左侧栏的小播放条、聊天页的登录卡片共用的状态和调用；字段与后端 serde（camelCase）一致。
// 页面经插件工具（`music.state`、`music.play`……，只给页面用）读写。
// 第 4 步 4a（ADR 068）起网易云音乐走插件桥：工具的结果在 `structuredContent`（`content` 是它的 JSON 文字），不再发插件事件
// `state`（核心的实时态写进状态表）——桌面端有人看着时隔一秒读一次 `music.state`（[`POLL_MS`]）；4b 换成插件的 MCP App。
// 浏览器预览（dev:web）由 ipc/pluginsMock 转给 ipc/musicMock 里的内存状态（照旧发 `state` 事件）。
import { readable, type Readable } from "svelte/store";
import { isTauri } from "$lib/ipc";
import { listenPluginEvent, pluginCall, type Unlisten } from "$lib/plugins";
import { m } from "$lib/paraglide/messages.js";

export const PLUGIN_ID = "music";
export const PAGE_HOME = "ui://kotone/music/home";
/** 以前推送“登录过期”的卡片（ADR 043 D11）。4a 起是插件的卡片 `ui://music/cards/login`（自带的自动化“登录过期提醒”放），
 * 以前对话里记着的这个地址照插件给的 `bridge.oldPages` 显示成它；这里的 Svelte 卡片留给浏览器预览。 */
export const PAGE_LOGIN = "ui://kotone/music/login";

/** “登录过期”卡片里的数据：expired 过期了、等你登录；done 登好了（带昵称）。 */
export interface LoginCardData {
  stage: "expired" | "done";
  nickname?: string;
}
/** 插件事件：音乐的状态变了（在放的时候约每秒一次）。4a 起只有浏览器预览还发；桌面端隔 [`POLL_MS`] 读一次。 */
export const STATE_EVENT = "state";
/** 桌面端有人看着音乐状态时多久读一次（以前在放的时候事件约每秒一次）。 */
export const POLL_MS = 1000;

/** 这首能不能完整放：要 VIP、要单独买（付费专辑）、网易云没有版权 / 下架了。 */
export type MusicPlayable = "full" | "vip" | "paid" | "unavailable";
export type MusicQuality = "standard" | "exhigh" | "lossless";
/**
 * 登录网易云音乐（ADR 034）：idle 没在登录；needed 她要放歌而你没登录（她不自己弹窗，聊天页出按钮）；
 * waiting 网易云官方登录页的窗口开着、等你用 App 扫码；expired 5 分钟没登录、窗口关了；failed 出错了。
 * scanned 是旧的自制二维码流程留下的，现在不会出现。
 */
export type MusicLoginStage = "idle" | "needed" | "waiting" | "scanned" | "expired" | "failed";
export type MusicStatus = "idle" | "loading" | "playing" | "paused" | "error";

export interface MusicTrack {
  /** 带来源前缀：“ne:1901371647”。 */
  id: string;
  name: string;
  artists: string[];
  album: string;
  coverUrl: string | null;
  durationMs: number;
  playable: MusicPlayable;
  reason: string | null;
}
export interface MusicPlaylist {
  id: string;
  name: string;
  coverUrl: string | null;
  trackCount: number;
  creator: string;
  /** “我喜欢的音乐”。 */
  liked: boolean;
  /** 自己建的（不是收藏的）。 */
  mine: boolean;
}
export interface MusicAccount { id: string; nickname: string; avatarUrl: string | null; vip: boolean }
/** qrSvg 现在总是 null（登录在网易云自己的页面里扫码）；message 是一句提示或出错原因。 */
export interface MusicLogin { stage: MusicLoginStage; qrSvg: string | null; message: string | null }
export interface MusicPlayer {
  status: MusicStatus;
  track: MusicTrack | null;
  positionMs: number;
  durationMs: number;
  /** 0–100 */
  volume: number;
  index: number;
  queueLength: number;
  liked: boolean;
  /** 在放的是哪一组：每日推荐 / 歌单名 / 搜的词。 */
  source: string | null;
  error: string | null;
}
export interface MusicState {
  provider: "netease";
  account: MusicAccount | null;
  login: MusicLogin;
  player: MusicPlayer;
  quality: MusicQuality;
}
export interface MusicHome { daily: MusicTrack[]; playlists: MusicPlaylist[] }
export type MusicFrom = "daily" | "liked" | "fm" | "playlist";
export interface MusicPlayArgs {
  tracks?: MusicTrack[];
  index?: number;
  from?: MusicFrom;
  playlistId?: string;
  query?: string;
}
export type MusicAction = "pause" | "resume" | "toggle" | "next" | "previous" | "stop" | "seek" | "volume" | "like";

export const IDLE_PLAYER: MusicPlayer = {
  status: "idle", track: null, positionMs: 0, durationMs: 0, volume: 70, index: 0, queueLength: 0, liked: false, source: null, error: null,
};
export const IDLE_MUSIC: MusicState = {
  provider: "netease", account: null, login: { stage: "idle", qrSvg: null, message: null }, player: { ...IDLE_PLAYER }, quality: "exhigh",
};

const text = (value: unknown): string | null => (typeof value === "string" && value.trim() ? value : null);
const num = (value: unknown, fallback = 0): number => (typeof value === "number" && Number.isFinite(value) ? value : fallback);
const PLAYABLE: MusicPlayable[] = ["full", "vip", "paid", "unavailable"];
const STAGES: MusicLoginStage[] = ["idle", "needed", "waiting", "scanned", "expired", "failed"];
const STATUSES: MusicStatus[] = ["idle", "loading", "playing", "paused", "error"];
const QUALITIES: MusicQuality[] = ["standard", "exhigh", "lossless"];

export function normalizeTrack(value: Partial<MusicTrack> | null | undefined): MusicTrack | null {
  if (!value || typeof value !== "object" || typeof value.id !== "string") return null;
  return {
    id: value.id,
    name: text(value.name) ?? value.id,
    artists: Array.isArray(value.artists) ? value.artists.filter((a): a is string => typeof a === "string" && !!a) : [],
    album: typeof value.album === "string" ? value.album : "",
    coverUrl: text(value.coverUrl),
    durationMs: num(value.durationMs),
    playable: PLAYABLE.includes(value.playable as MusicPlayable) ? (value.playable as MusicPlayable) : "full",
    reason: text(value.reason),
  };
}
export function normalizeTracks(value: unknown): MusicTrack[] {
  return Array.isArray(value) ? value.map((t) => normalizeTrack(t)).filter((t): t is MusicTrack => !!t) : [];
}
export function normalizePlaylist(value: Partial<MusicPlaylist> | null | undefined): MusicPlaylist | null {
  if (!value || typeof value !== "object" || typeof value.id !== "string") return null;
  return {
    id: value.id, name: text(value.name) ?? value.id, coverUrl: text(value.coverUrl), trackCount: num(value.trackCount),
    creator: typeof value.creator === "string" ? value.creator : "", liked: !!value.liked, mine: !!value.mine,
  };
}

/** 后端给的状态补齐缺省字段（旧后端、模拟数据少字段也能显示）。 */
export function normalizeMusicState(value: Partial<MusicState> | null | undefined): MusicState {
  if (!value || typeof value !== "object") return structuredClone(IDLE_MUSIC);
  const login = value.login ?? IDLE_MUSIC.login;
  const player = (value.player ?? {}) as Partial<MusicPlayer>;
  const account = value.account && typeof value.account.id === "string"
    ? { id: value.account.id, nickname: text(value.account.nickname) ?? "", avatarUrl: text(value.account.avatarUrl), vip: !!value.account.vip }
    : null;
  return {
    provider: "netease",
    account,
    login: {
      stage: STAGES.includes(login.stage) ? login.stage : "idle",
      qrSvg: text(login.qrSvg),
      message: text(login.message),
    },
    player: {
      status: STATUSES.includes(player.status as MusicStatus) ? (player.status as MusicStatus) : "idle",
      track: normalizeTrack(player.track),
      positionMs: num(player.positionMs),
      durationMs: num(player.durationMs),
      volume: Math.max(0, Math.min(100, num(player.volume, 70))),
      index: num(player.index),
      queueLength: num(player.queueLength),
      liked: !!player.liked,
      source: text(player.source),
      error: text(player.error),
    },
    quality: QUALITIES.includes(value.quality as MusicQuality) ? (value.quality as MusicQuality) : "exhigh",
  };
}

/** 调放歌插件的工具（只给页面用的那些）。插件关着时后端只回 `{status: "disabled"}`：当成出错。 */
async function call<T>(tool: string, args?: Record<string, unknown>): Promise<T> {
  // 参数可能是界面里的响应式对象（$state 代理）：先变成普通 JSON（Tauri 本来也要序列化）
  const plain = args ? (JSON.parse(JSON.stringify(args)) as Record<string, unknown>) : {};
  const result = await pluginCall(PLUGIN_ID, tool, plain);
  // 走插件桥（4a 起）：数据在 structuredContent，content 是它的 JSON 文字；插件关着时宿主只回 content `{status: "disabled"}`
  let raw: unknown = result?.structuredContent ?? result?.content;
  if (typeof raw === "string") {
    try { raw = JSON.parse(raw); } catch { /* 不是 JSON：原样 */ }
  }
  const content = raw as (T & { status?: unknown; text?: unknown }) | null;
  if (content && typeof content === "object" && content.status === "disabled") {
    throw new Error(typeof content.text === "string" ? content.text : "disabled");
  }
  return content as T;
}

export async function musicState(): Promise<MusicState> {
  return normalizeMusicState(await call<MusicState>("music.state"));
}
export async function musicLoginStart(): Promise<MusicState> {
  return normalizeMusicState(await call<MusicState>("music.login_start"));
}
export async function musicLoginCancel(): Promise<MusicState> {
  return normalizeMusicState(await call<MusicState>("music.login_cancel"));
}
export async function musicLogout(): Promise<MusicState> {
  return normalizeMusicState(await call<MusicState>("music.logout"));
}
export async function musicSearch(query: string, offset = 0): Promise<{ tracks: MusicTrack[]; hasMore: boolean }> {
  const r = await call<{ tracks: unknown; hasMore: unknown }>("music.search", { query, offset });
  return { tracks: normalizeTracks(r?.tracks), hasMore: !!r?.hasMore };
}
export async function musicHome(): Promise<MusicHome> {
  const r = await call<{ daily: unknown; playlists: unknown }>("music.home");
  const playlists = Array.isArray(r?.playlists)
    ? r.playlists.map((p) => normalizePlaylist(p as Partial<MusicPlaylist>)).filter((p): p is MusicPlaylist => !!p) : [];
  // “我喜欢的音乐”排第一（后端已经这样排；这里再保证一次）
  playlists.sort((a, b) => Number(b.liked) - Number(a.liked));
  return { daily: normalizeTracks(r?.daily), playlists };
}
export async function musicPlaylist(id: string): Promise<{ playlist: MusicPlaylist; tracks: MusicTrack[] }> {
  const r = await call<{ playlist: unknown; tracks: unknown }>("music.playlist", { id });
  const playlist = normalizePlaylist(r?.playlist as Partial<MusicPlaylist>);
  if (!playlist) throw new Error(m.plugin_music_load_failed({ error: id }));
  return { playlist, tracks: normalizeTracks(r?.tracks) };
}
export async function musicPlay(args: MusicPlayArgs): Promise<MusicState> {
  return normalizeMusicState(await call<MusicState>("music.play", { ...args }));
}
export async function musicControl(action: MusicAction, value?: number | boolean): Promise<MusicState> {
  return normalizeMusicState(await call<MusicState>("music.control", value === undefined ? { action } : { action, value }));
}
export async function musicQueue(): Promise<{ tracks: MusicTrack[]; index: number }> {
  const r = await call<{ tracks: unknown; index: unknown }>("music.queue");
  return { tracks: normalizeTracks(r?.tracks), index: num(r?.index) };
}
export async function musicSetQuality(quality: MusicQuality): Promise<MusicState> {
  return normalizeMusicState(await call<MusicState>("music.set_quality", { quality }));
}

export async function subscribeMusic(callback: (state: MusicState) => void): Promise<Unlisten> {
  return listenPluginEvent<MusicState>(PLUGIN_ID, STATE_EVENT, (state) => callback(normalizeMusicState(state)));
}

/** 有人订阅时往 store 里写（没人订阅时 null）。 */
let push: ((state: MusicState) => void) | null = null;

/**
 * 音乐状态：先读一次，之后跟着事件更新（有人订阅时才连上）。读不到（插件关着）时回到空状态，
 * 免得关掉再打开插件时还显示关之前那首歌。
 */
export const musicStore: Readable<MusicState> = readable<MusicState>(structuredClone(IDLE_MUSIC), (set) => {
  let alive = true;
  let unlisten: Unlisten | undefined;
  let events = 0;
  push = set;
  void subscribeMusic((state) => { events += 1; set(state); })
    .then((un) => { if (alive) unlisten = un; else un(); })
    .catch(() => {});
  const seen = events;
  void musicState()
    .then((state) => { if (alive && events === seen) set(state); })
    .catch(() => { if (alive && events === seen) set(structuredClone(IDLE_MUSIC)); });
  // 桌面端（4a 起插件不发 `state` 事件）：隔一秒读一次；上一次还没回来就不再发
  let polling = false;
  const timer = isTauri
    ? setInterval(() => {
      if (polling) return;
      polling = true;
      void musicState()
        .then((state) => { if (alive) set(state); })
        .catch(() => { if (alive) set(structuredClone(IDLE_MUSIC)); })
        .finally(() => { polling = false; });
    }, POLL_MS)
    : null;
  return () => { alive = false; if (timer) clearInterval(timer); if (push === set) push = null; unlisten?.(); };
});

/** 重新读一次状态（插件刚打开时）；读不到时回到空状态。 */
export async function refreshMusic(): Promise<void> {
  try { const state = await musicState(); push?.(state); } catch { push?.(structuredClone(IDLE_MUSIC)); }
}

/** 要登录（聊天页显示登录卡片）：她要放歌、登录窗口开着、过期了、出错了。 */
export function loginPending(state: MusicState): boolean {
  const stage = state.login.stage;
  return !state.account && stage !== "idle";
}
/** 有歌（在放、暂停、在加载）：左侧栏显示小播放条、音乐页显示播放条。 */
export function hasTrack(state: MusicState): boolean {
  return !!state.player.track && state.player.status !== "idle";
}

export function formatDuration(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}:${seconds.toString().padStart(2, "0")}`;
}
export function artistsLine(track: Pick<MusicTrack, "artists">): string {
  return track.artists.join(" / ");
}
/** 放不了的原因（曲目列表上的小标签）；能完整放的返回空。 */
export function playableBadge(track: MusicTrack): string {
  switch (track.playable) {
    case "vip": return m.plugin_music_badge_vip();
    case "paid": return m.plugin_music_badge_paid();
    case "unavailable": return m.plugin_music_badge_unavailable();
    default: return "";
  }
}
export function qualityLabel(quality: MusicQuality): string {
  return quality === "standard" ? m.plugin_music_quality_standard() : quality === "lossless" ? m.plugin_music_quality_lossless() : m.plugin_music_quality_exhigh();
}
