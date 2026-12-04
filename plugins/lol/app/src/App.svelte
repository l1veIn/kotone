<script lang="ts">
  // 英雄联盟 App 的外壳：和宿主握手，按 <meta name="kotone:page"> 选最先显示的页面（几个页面共用一个打包），
  // 之后在 App 里自己换页：顶栏的分页（主页 · 这局 · 战绩 · 英雄 · 强度榜）、点一个人看战绩、点一局看单局详情、点一个英雄看
  // 英雄页。在 Kotone 的插件页里和在 Claude 这类宿主里都是同一套导航（插件的设置是宿主的页面）。
  // 显示方式（inline 聊天卡片 / fullscreen 插件页）跟着宿主上下文变（docs/design/lol-app.md 第一节 2）。
  // 选英雄、文字识别模型、今天的状态、海克斯三选一、对面的装备这几页只在推送的卡片里出现（ADR 043 D7、B 轮），不在顶栏的分页里。
  // 操作客户端（`ui://lol/control`，第 4 步 8d-3）也不在分页里：插件设置里那一行、她 `ui.open` 打开它。
  import { onMount } from "svelte";
  import { TABS, type PageId } from "./components/TopBar.svelte";
  import { connect, currentPage, displayOf, type DisplayMode, type Session } from "./host";
  import { m } from "./i18n.svelte";
  import AugmentOcr from "./pages/AugmentOcr.svelte";
  import AugmentPick from "./pages/AugmentPick.svelte";
  import ChampSelect from "./pages/ChampSelect.svelte";
  import Control from "./pages/Control.svelte";
  import Champion from "./pages/Champion.svelte";
  import EnemyBuild from "./pages/EnemyBuild.svelte";
  import Game from "./pages/Game.svelte";
  import Home from "./pages/Home.svelte";
  import type { HistoryPosition } from "./pages/RecentHistory.svelte";
  import Match from "./pages/Match.svelte";
  import Player from "./pages/Player.svelte";
  import Tier from "./pages/Tier.svelte";
  import Today from "./pages/Today.svelte";

  interface View {
    page: PageId;
    args: Record<string, unknown>;
    history?: HistoryPosition;
    /** 第几次换页：0 是宿主打开的那一页（只有它用宿主推来的结果）。 */
    key: number;
  }

  const PAGES: PageId[] = [...TABS, "game", "champ-select", "augment-ocr", "today", "augment-pick", "enemy-build", "control"];
  const first = currentPage();

  let session = $state<Session | null>(null);
  let error = $state("");
  let display = $state<DisplayMode>("inline");
  let view = $state<View>({ page: PAGES.find((page) => page === first) ?? "home", args: {}, key: 0 });
  /** 点进来的页（单局详情、别的英雄）左上角“←”回到的那一页。 */
  let back = $state<View | null>(null);

  onMount(() => {
    connect()
      .then((s) => {
        display = displayOf(s.context);
        s.onContext((context) => (display = displayOf(context)));
        session = s;
      })
      .catch((e: unknown) => (error = e instanceof Error ? e.message : String(e)));
  });

  function go(page: PageId, args: Record<string, unknown> = {}) {
    back = page === "game" && (view.page === "home" || view.page === "player" || view.page === "match") ? view : null;
    view = { page, args, key: view.key + 1 };
    window.scrollTo(0, 0);
  }
  const tab = (page: PageId) => go(page);
  const player = (puuid: string) => go("player", puuid ? { puuid } : {});
  const game = (gameId: number, justEnded = false) => go("game", justEnded ? { gameId, justEnded } : { gameId });
  function homeGame(gameId: number, history: HistoryPosition) {
    view.history = history;
    game(gameId);
  }
  const champion = (args: Record<string, string>) => go("champion", args);
  const initial = $derived(session && view.key === 0 ? session.initial : null);
  function goBack() {
    if (!back) return;
    const to = back;
    back = null;
    view = { ...to, key: view.key + 1 };
  }
</script>

{#if error}
  <p class="card-line danger" role="alert">{m.plugin_lol_failed({ error })}</p>
{:else if session}
  {#key view.key}
    {#if view.page === "home"}
      <Home {session} history={view.history} onTab={tab} onGame={homeGame} />
    {:else if view.page === "match"}
      <Match {session} {initial} {display} onTab={tab} onPlayer={player} onGame={game} />
    {:else if view.page === "player"}
      <Player {session} {initial} {display} args={view.args} onTab={tab} onGame={game} />
    {:else if view.page === "game"}
      <Game {session} {initial} {display} args={view.args} onTab={tab} onPlayer={player} onBack={back ? goBack : undefined} backTo={back?.page} />
    {:else if view.page === "champion"}
      <Champion {session} {initial} {display} args={view.args} onTab={tab} onChampion={champion} />
    {:else if view.page === "champ-select"}
      <ChampSelect {session} {initial} {display} />
    {:else if view.page === "augment-ocr"}
      <AugmentOcr {session} {initial} {display} />
    {:else if view.page === "augment-pick"}
      <AugmentPick {session} {initial} {display} />
    {:else if view.page === "enemy-build"}
      <EnemyBuild {session} {initial} {display} />
    {:else if view.page === "control"}
      <Control {session} {display} onTab={tab} />
    {:else if view.page === "today"}
      <Today {session} {initial} {display} onTab={tab} />
    {:else}
      <Tier {session} {initial} {display} args={view.args} onTab={tab} onChampion={champion} />
    {/if}
  {/key}
{/if}
