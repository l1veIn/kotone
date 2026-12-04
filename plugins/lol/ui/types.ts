// 英雄联盟插件页面的数据（照 MCP Apps 的 structuredContent）：和后端 plugins/lol/src/pages.rs 一一对应。
export const PAGE_LOL_HOME = "ui://kotone/lol/home";
export const PAGE_MATCH = "ui://kotone/lol/match";
export const PAGE_PLAYER = "ui://kotone/lol/player";
export const PAGE_GAME = "ui://kotone/lol/game";

/**
 * 图（ADR 039 D6，调研 G0.1）：数据里只有 id 和客户端的资源路径（`icon`、`profileIcon`、`crest`、`championIcon`，
 * 例如 `/lol-game-data/assets/v1/champion-icons/103.png`），拿不到时是空字符串。页面自己决定从哪取：
 * Kotone 里经回环代理的素材层，别的宿主换成 CommunityDragon 的地址。下面带 `?` 的字段是 2026-11-25 加的。
 */
export interface Champion { id: number; label: string; short: string; alias: string; icon?: string }

/** 召唤师技能、符文、符文系。 */
export interface Iconed { id: number; name: string; icon: string }
/** 装备：`slot` 0–6（6 是饰品），空格不列。 */
export interface Item extends Iconed { slot: number }
/** 海克斯：`rarity` 是 `kSilver` / `kGold` / `kPrismatic`，不知道时空。 */
export interface Augment extends Iconed { rarity: string }
/** 符文：海斗、斗魂竞技场没有符文时整个是 null。 */
export interface Perks { keystone: Iconed | null; primaryStyle: Iconed | null; subStyle: Iconed | null }
/** 一个排位队列；没定级时 `tier` 空、`label` 是“未定级”。 */
export interface Ranked {
  queue: string; tier: string; division: string; lp: number; wins: number; losses: number;
  highestTier: string; label: string; crest: string;
}
/** 单双排、灵活组排；没查到的是 null。 */
export interface Ranks { solo: Ranked | null; flex: Ranked | null }

export interface Summary {
  games: number; wins: number; losses: number;
  /** 正数 = 连胜几局，负数 = 连败几局。 */
  streak: number;
  kda: number; deaths: number;
  modeGames: number; modeWins: number; modeDpm: number;
  champGames: number; champWins: number;
}

export interface RecentGame { gameId: number; win: boolean; championId: number; championIcon?: string; kills: number; deaths: number; assists: number }

export interface MatchPlayer {
  puuid: string;
  champion: Champion;
  name: string;
  riotId: string;
  me: boolean;
  ally: boolean;
  /** 开黑分组（同一边同一个数 = 一起排的）。 */
  party: number | null;
  /** 还在查。 */
  pending: boolean;
  hidden: boolean;
  rank: string | null;
  error: string | null;
  summary: Summary | null;
  /** 标签：`{kind, text}`（2026-11-25 起带种类，App 按种类上色）；旧数据是一句话。 */
  tags: (string | { kind: string; text: string })[];
  recent: RecentGame[];
  /** 看得到是谁没有（ADR 043 D9）：known / hidden（隐藏了身份）/ name_hidden（选人时看不到名字）/ bot（电脑）。 */
  identity?: "known" | "hidden" | "name_hidden" | "bot";
  profileIconId?: number | null;
  profileIcon?: string;
  /** 还在查、查不到时 null。 */
  summonerLevel?: number | null;
  spells?: Iconed[];
  /** `TOP` / `JUNGLE` / `MIDDLE` / `BOTTOM` / `UTILITY`；大乱斗这类没有分路时空。 */
  position?: string;
  ranked?: Ranks;
}

export interface MatchData {
  gameId: number; queueId: number; mode: string; random: boolean; waiting: number;
  allies: MatchPlayer[]; enemies: MatchPlayer[];
}

export interface Named { id: number; name: string }

export interface PlayerGame {
  gameId: number; queueId: number; queue: string; createdMs: number; durationS: number;
  champion: Champion; win: boolean; kills: number; deaths: number; assists: number;
  damage: number; dpm: number; gold: number; cs: number; augments: (Named & Partial<Augment>)[];
  level?: number; spells?: Iconed[]; items?: Item[]; perks?: Perks | null;
}

export interface PlayerData {
  puuid: string; riotId: string; hidden: boolean; rank: string | null; error: string | null;
  profileIconId?: number | null; profileIcon?: string; summonerLevel?: number | null; ranked?: Ranks;
  profileBackground?: string | null;
  summary: Summary | null;
  champions: { champion: Champion; games: number; wins: number }[];
  games: PlayerGame[];
}

export interface HistoryPage {
  puuid: string; offset: number; pageSize: 10 | 20; games: PlayerGame[];
  hasMore: boolean; nextOffset: number | null; clientGames: number;
}

export interface GamePlayer {
  puuid: string; riotId: string; champion: Champion; level: number;
  kills: number; deaths: number; assists: number; damage: number; dpm: number; gold: number; cs: number;
  items: (Named & Partial<Item>)[]; augments: (Named & Partial<Augment>)[];
  profileIconId?: number | null; profileIcon?: string; spells?: Iconed[]; perks?: Perks | null;
}

export interface GameData {
  gameId: number; queueId: number; queue: string; createdMs: number; durationS: number;
  teams: { teamId: number; win: boolean; players: GamePlayer[] }[];
}

/** 工具没给页面时（不在对局里、客户端没开）给她的那份：`{status, text}`。 */
export function statusText(content: unknown): string {
  if (content && typeof content === "object" && "text" in content) return String((content as { text: unknown }).text ?? "");
  return typeof content === "string" ? content : "";
}

// ---------- 第 3 步：网上的统计（和后端 plugins/lol/src/stats_tools.rs 一一对应） ----------
export const PAGE_CHAMPION = "ui://kotone/lol/champion";
export const PAGE_TIER = "ui://kotone/lol/tier";
/** 只在推送里出现的两张卡片（ADR 043 D7，和后端 plugins/lol/src/pushes.rs 一致）：选英雄（原来的选英雄覆盖层）、
 * 问要不要下载海克斯三选一要的本地文字识别模型。 */
export const PAGE_CHAMP_SELECT = "ui://kotone/lol/champ-select";
export const PAGE_AUGMENT_OCR = "ui://kotone/lol/augment-ocr";
/** 海斗三选一的卡片（ADR 043 D7 的 2026-11-26 晚修订）、你阵亡时对面的装备（B 轮），和后端 plugins/lol/src/pushes.rs 一致。 */
export const PAGE_AUGMENT_PICK = "ui://kotone/lol/augment-pick";
export const PAGE_ENEMY_BUILD = "ui://kotone/lol/enemy-build";
/** 自带的自动化“我阵亡时看对面装备”放的卡片的地址（第 4 步 8b-1，ADR 068 `ui://<插件>/cards/…`）：8d 以前由 [`PAGE_ENEMY_BUILD`] 接住。 */
export const CARD_ENEMY_BUILD = "ui://lol/cards/enemy-build";
/** 卡片那五条自带的自动化放的卡片的地址（第 4 步 8b-2）：8d 以前由旧页面接住。四张大卡片只带 `{kind, key}`，旧页面用 `lol.card`
 * 取数据；三选一、问要不要下载的卡片带着整份数据。 */
export const CARD_OPENING = "ui://lol/cards/opening";
export const CARD_SUMMARY = "ui://lol/cards/summary";
export const CARD_TODAY = "ui://lol/cards/today";
export const CARD_CHAMP_SELECT = "ui://lol/cards/champ-select";
export const CARD_AUGMENT_PICK = "ui://lol/cards/augment-pick";
export const CARD_AUGMENT_OCR = "ui://lol/cards/augment-ocr";
/** 0.2 清单里的地址（第 4 步 8d-2b 起英雄联盟走插件桥，页面、卡片都在插件自己的命名空间 `ui://lol/…`；旧地址照插件的
 * `OLD_PAGES`（`bridge.oldPages`）改过来）：插件页先开的两页、她调 `lol.scout` 的结果卡片。 */
export const BRIDGE_HOME = "ui://lol/home";
export const BRIDGE_MATCH = "ui://lol/match";
export const CARD_MATCH = "ui://lol/cards/match";
/** 是不是“这局”（外壳的三处特判：悬浮窗里开局战绩的样子、点它打开插件页的「这局」）：旧地址、新的整页、她调 `lol.scout` 的结果卡片、
 * 自带的自动化放的开局战绩卡片都算（8d-2b 到 8d-3 新旧地址都认）。 */
export function isMatchPage(uri: string | null | undefined): boolean {
  return uri === PAGE_MATCH || uri === BRIDGE_MATCH || uri === CARD_MATCH || uri === CARD_OPENING;
}
/** 只在推送里出现：进房间或排队时的“今天的状态”（ADR 043 B 轮，和后端 plugins/lol/src/pages.rs 的 PAGE_TODAY 一致）。 */
export const PAGE_TODAY = "ui://kotone/lol/today";

/** 统计里的英雄（没有英文 id）。 */
export interface StatChampion { id: number; label: string; short: string }

/** 数据从哪来（页面上署名）。 */
export interface StatSource { name: string; date?: string; license?: string }

/** 胜率、选用率都是 0..1。 */
export interface Matchup { champion: StatChampion; winRate: number | null }

export interface BuildOption { items: Named[]; winRate: number | null; pickRate: number | null }

export interface RunePage { primary: Named[]; secondary: Named[]; shards: Named[]; winRate: number | null; pickRate: number | null; games: number }

export interface TierRowRaw {
  rank: number | null; championId: number; tier: string; lane: string;
  winRate: number | null; pickRate: number | null; banRate: number | null; counters: number[]; rankChange: number | null;
}

export interface OpggBlock { text?: string; error?: string; attribution: string; url: string; stale?: boolean }

/** 一块数据的来源标签（ADR 043 D8，plugins/lol/src/stats_tools.rs 的 `source_tag`）。 */
export interface SourceChoice {
  kind: "rift" | "mayhemAugments";
  id: "qq101" | "opgg" | "aramhex";
  options: { id: "qq101" | "opgg" | "aramhex"; available: boolean }[];
}

export interface ChampionRift {
  mode: "rift";
  champion: StatChampion;
  lane: string; laneName: string; patch: string; date: string;
  tier: TierRowRaw | null;
  goodAgainst: Matchup[]; badAgainst: Matchup[];
  build: { starting: BuildOption[]; boots: BuildOption[]; core: BuildOption[]; fourth: BuildOption[]; fifth: BuildOption[]; sixth: BuildOption[] };
  runes: RunePage[];
  skillPriority: string[]; skillOrder: string[];
  spells: { spells: Named[]; winRate: number | null; pickRate: number | null }[];
  sources: StatSource[];
  stale: boolean;
  opgg: OpggBlock | null;
  source?: SourceChoice;
}

export interface MayhemAugment { id: number; name: string; rarity: string; games: number; winRate: number; delta: number; lowSample: boolean }

export interface ChampionMayhem {
  mode: "mayhem";
  champion: StatChampion;
  rank: number | null; winRate: number | null; pickRate: number | null;
  partners: StatChampion[];
  augments: MayhemAugment[];
  /** aramhex-data 的署名（CC BY-NC 4.0）；没读到 aramhex 时 null。 */
  attribution: string | null;
  sources: StatSource[];
  augmentsOpgg?: OpggBlock | null;
  source?: SourceChoice;
}

export type ChampionData = ChampionRift | ChampionMayhem;

export interface TierRow {
  champion: StatChampion; tier: string; rank: number | null;
  winRate: number | null; pickRate: number | null; banRate: number | null; counters: StatChampion[];
}

export interface TierRift {
  mode: "rift"; date: string;
  lanes: Record<string, TierRow[]>;
  laneNames: { id: string; name: string }[];
  sources: StatSource[];
}

export interface TierMayhem {
  mode: "mayhem"; date: string;
  rows: { champion: StatChampion; rank: number | null; rankChange: number | null; winRate: number | null; pickRate: number | null }[];
  sources: StatSource[];
}

export type TierData = TierRift | TierMayhem;

/** aramhex-data 的仓库（页面上署名链接）。 */
export const ARAMHEX_URL = "https://github.com/czgreat/aramhex-data";
export const OPGG_URL = "https://op.gg";
