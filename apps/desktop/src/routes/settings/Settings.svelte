<script lang="ts">
  /*
   * 设置窗口视图（index.html#/settings）——方向 B「中继站」：
   * 左侧导航 + 右侧页面。页面组件在 ./pages/ 下，
   * 共享 settingsStore / toast（lib/stores/ui.ts）；IPC 全部走 lib/ipc.ts。
   */
  import { onDestroy, onMount, tick } from "svelte";
  import { MonitorOff, X } from "@lucide/svelte";
  import { listen } from "@tauri-apps/api/event";
  import {
    getSettings,
    updateSettings,
    getSettingsLoadWarning,
    getStartupOptions,
    getElevationStatus,
    isTauri,
  } from "../../lib/ipc";
  import {
    settingsStore,
    fullscreenWarningStore,
    toast,
    toastWarn,
    errText,
  } from "../../lib/stores/ui";
  import { initRuntime } from "../../lib/stores/runtime";
  import { checkForUpdates } from "../../lib/updater";
  import { Sonner } from "$lib/components/ui/sonner";
  import AdminExplainDialog from "../../lib/components/AdminExplainDialog.svelte";
  import ElevationNotice from "../../lib/components/ElevationNotice.svelte";
  import type { ElevationNoticeReason } from "../../lib/ipc/contracts";
  import InjectionBlockedDialog from "../../lib/components/InjectionBlockedDialog.svelte";
  import UpdateDialog from "../../lib/components/UpdateDialog.svelte";
  import UpgradeNotesDialog from "../../lib/components/UpgradeNotesDialog.svelte";
  import CustomSetupBanner, { type CustomSetupTarget } from "../../lib/components/CustomSetupBanner.svelte";
  import { getUpgradeNotes } from "../../lib/upgradeNotes";
  import PluginGrantDialog from "../../lib/components/plugins/PluginGrantDialog.svelte";
  import { appState } from "../../lib/stores/state";
  import Onboarding from "./Onboarding.svelte";
  import type { DeepSeekSetupResult } from "../../lib/deepseekSetup";
  import { pendingPrompt, type PendingPrompt } from "../../lib/agentChat/pendingPrompt";
  import Titlebar from "./Titlebar.svelte";
  import ExternalAgentAsks from "../../lib/agentChat/ExternalAgentAsks.svelte";
  import { navigationRequest, normalizeTarget, sidebarPagesOpen, type AssistantSection, type AutomationTab, type PageTarget } from "../../lib/stores/navigation";
  import AssistantPage from "./pages/AssistantPage.svelte";
  import AutomationPage from "./pages/AutomationPage.svelte";
  import AdvancedPage from "./pages/AdvancedPage.svelte";
  import { isAdvancedSection, type AdvancedSection } from "./pages/advanced/types";
  import GameLibraryPage from "./pages/GameLibraryPage.svelte";
  import SidebarPagesDialog from "./SidebarPagesDialog.svelte";
  import AboutPage from "./pages/AboutPage.svelte";
  import CharacterPage from "./pages/CharacterPage.svelte";
  import PluginPage from "./pages/PluginPage.svelte";
  import PluginsPage from "./pages/PluginsPage.svelte";
  import { listPlugins, pluginOfPage, pluginPageId, pluginsStore } from "../../lib/plugins";
  import { bridgeOf } from "../../lib/pluginUi";
  import { chatShowing, listenUiOpen } from "../../lib/stores/uiOpen";
  import { initializeAppearance, resolvedTheme } from "../../lib/appearance/appearanceRuntime";

  import AppSidebar, { type PageId } from "./AppSidebar.svelte";
  import { AgentChat } from "../../lib/agentChat/chatController.svelte";
  import { provideAgentChat } from "../../lib/agentChat/context";
  import { m } from "$lib/paraglide/messages.js";

  /** 侧边栏：宽窗口展开 / 图标栏（记在本机）；窄窗口（< 760px）改成抽屉。 */
  const SIDEBAR_KEY = "kotone.sidebar.v1";
  let rail = $state(readRail());
  let drawerOpen = $state(false);
  let viewportWidth = $state(typeof window === "undefined" ? 1280 : window.innerWidth);
  const narrow = $derived(viewportWidth < 760);
  function readRail(): boolean {
    try { return localStorage.getItem(SIDEBAR_KEY) === "rail"; } catch { return false; }
  }
  function toggleSidebar() {
    if (narrow) { drawerOpen = !drawerOpen; return; }
    rail = !rail;
    try { localStorage.setItem(SIDEBAR_KEY, rail ? "rail" : "expanded"); } catch { /* 只是偏好 */ }
  }
  function navigate(id: PageId) {
    assistantOpen = null;
    pluginOpen = null;
    automationOpen = null;
    if (id === "advanced" && page !== "advanced") advancedAnchor = null;
    page = id;
    drawerOpen = false;
  }
  /** 侧边栏点了对话或“新对话”：切到聊天。 */
  let chatRequest = $state(0);
  /**
   * 打开角色页的某个分页（侧栏的角色入口、聊天里“去看看”）；`anchor` 是分页里的分组。普通导航清掉它，回到聊天。
   * 唤醒 · 交互 · 权限 · 用量（原「设置」的陪玩组）也在角色页（交接第十一节第 8 条）。
   */
  let assistantOpen = $state<{ section: AssistantSection; anchor?: string; n: number } | null>(null);
  /** 打开「自动化」页的指定子视图或定位某条规则（普通导航清掉它，回到默认概览）。 */
  let automationOpen = $state<{ tab?: AutomationTab; anchor?: string; n: number } | null>(null);
  let openCount = 0;
  function openCompanion(section: AssistantSection, anchor?: string) {
    page = "assistant";
    drawerOpen = false;
    assistantOpen = { section, anchor, n: ++openCount };
    if (section === "chat") chatRequest++;
  }
  function openAutomation(tab?: AutomationTab, anchor?: string) {
    assistantOpen = null;
    pluginOpen = null;
    page = "automation";
    drawerOpen = false;
    automationOpen = { tab, anchor, n: ++openCount };
  }
  // 聊天里的“去看看”等：跳到设置说明里写的位置。旧位置（设置里原来的 call / reply / permissions / usage）已在 openTarget 里落到角色页。
  const unsubscribeNavigation = navigationRequest.subscribe((request) => {
    if (!request) return;
    navigationRequest.set(null);
    const target = normalizeTarget(request.target);
    if (target.page === "assistant") openCompanion(target.section, target.anchor);
    else if (target.page === "automation") openAutomation(target.tab, target.anchor);
    else if (target.page === "sidebar-pages") sidebarPagesOpen.set(true);
    else if (target.page === "plugin") openPlugin(target);
    else if (target.page === "setup-key") onboarding = { initialStep: "key" };
    else if (target.page === "plugins") navigate("plugins");
    // 旧的「设置 → 插件」（插件搬到了左侧栏的「插件」，ADR 038）
    else if (target.page === "advanced" && target.tab === "plugins") navigate("plugins");
    else if (target.page === "advanced") openAdvanced(isAdvancedSection(target.tab) ? target.tab : "system", target.anchor);
    else {
      navigate(target.page);
      if (target.anchor) scrollToAnchor(target.anchor);
    }
  });
  onDestroy(unsubscribeNavigation);
  /** 插件 App 这次打开在哪里（`params`，例如语音输入的分页）；普通导航清掉。 */
  let pluginOpen = $state<{ params: Record<string, unknown>; n: number } | null>(null);
  let pluginOpenCount = 0;
  function openPlugin(target: Extract<PageTarget, { page: "plugin" }>) {
    navigate(pluginPageId(target.id));
    pluginOpen = target.params ? { params: target.params, n: ++pluginOpenCount } : null;
  }
  function scrollToAnchor(id: string) {
    void tick().then(() => requestAnimationFrame(() => document.getElementById(id)?.scrollIntoView({ block: "start" })));
  }
  /** 打开聊天；普通字符串只预填，带 autoSend 的在聊天页就绪后自动发出。 */
  function openChat(prompt?: PendingPrompt) {
    if (prompt) pendingPrompt.set(prompt);
    openCompanion("chat");
  }
  function openRole() {
    openCompanion("identity");
  }

  // ---------- 引导（ADR 028） ----------
  /** 正在显示的引导（大家都一样，“只用语音输入”的老用户模式删了，ADR 056）；从聊天页 Key 卡片、0.1.x 升级欢迎页或高级自定义配置回来时带起始步骤。 */
  let onboarding = $state<{
    initialStep?: "key" | "connected";
    result?: DeepSeekSetupResult | null;
    fromUpgrade?: boolean;
    customConfigured?: boolean;
  } | null>(null);
  /** 高级自定义配置引导态：用户选择自行在「设置 → API 连接 / 模型」分别配置大模型、语音合成、语音识别。 */
  let customSetup = $state<{ fromUpgrade: boolean; target: CustomSetupTarget } | null>(null);
  /** 本次环境存在 0.1.x → 0.2.0 升级记录：老用户填完 DeepSeek Key 或配完自定义连接后进入老朋友升级引导。 */
  let upgradedFromLegacy = $state(false);

  function openOnboarding() {
    customSetup = null;
    onboarding = {};
  }
  function onboardingDone(prompt?: PendingPrompt) {
    onboarding = null;
    customSetup = null;
    openChat(prompt);
  }
  /** 聊天页的 Key 卡片连好了：接着设呼叫键（引导的“已连接”页）。 */
  function keyConnected(result: DeepSeekSetupResult) {
    customSetup = null;
    onboarding = { initialStep: "connected", result, fromUpgrade: upgradedFromLegacy };
  }
  function jumpCustomSetup(target: CustomSetupTarget) {
    if (customSetup) customSetup = { ...customSetup, target };
    if (target === "llm") openAdvanced("connections");
    else openAdvanced("models", `models-${target}`);
  }
  function enterCustomSetup(fromUpgrade: boolean) {
    onboarding = null;
    upgradeNotesOpen = false;
    customSetup = { fromUpgrade, target: "llm" };
    openAdvanced("connections");
  }
  async function finishCustomSetup() {
    const fromUpgrade = customSetup?.fromUpgrade ?? upgradedFromLegacy;
    try {
      if (!$settingsStore?.ui.firstRunCompleted) {
        settingsStore.set(await updateSettings({ ui: { firstRunCompleted: true } }));
      }
    } catch {
      /* 不阻塞进入下一步 */
    }
    customSetup = null;
    onboarding = { initialStep: "connected", customConfigured: true, fromUpgrade };
  }
  async function exitCustomSetup() {
    customSetup = null;
    try {
      if (!$settingsStore?.ui.firstRunCompleted) {
        settingsStore.set(await updateSettings({ ui: { firstRunCompleted: true } }));
      }
    } catch {
      /* 静默退出 */
    }
  }

  // 侧边栏的对话列表与聊天页共用一份状态。
  const chat = provideAgentChat(new AgentChat());
  $effect(() => {
    if (loading) return;
    void chat.init();
    return () => chat.dispose();
  });

  // 外观（配色、明暗、缩放、字体）只作用于设置窗口：在这里挂上，卸载时还原。
  // 在首次绘制前应用，避免先闪一下默认配色。
  onDestroy(initializeAppearance());

  /** 打开时先显示聊天（语音输入页随语音输入删掉了，ADR 056）。 */
  let page = $state<PageId>("assistant");
  let advancedSection = $state<AdvancedSection>("models");
  const chatActive = $derived(page === "assistant" && (assistantOpen?.section ?? "chat") === "chat");
  const activePluginId = $derived(pluginOfPage(page));
  const activePluginFill = $derived(
    activePluginId ? !!bridgeOf($pluginsStore.find((p) => p.manifest.id === activePluginId))?.fill : false,
  );
  // `ui.open` 看玩家是不是正看着聊天页：不在就不切过去（stores/uiOpen.ts）
  $effect(() => { chatShowing.set(chatActive); });
  let advancedAnchor = $state<{ id: string; n: number } | null>(null);
  let anchorCount = 0;

  function openAdvanced(section: AdvancedSection = "system", anchor?: string) {
    advancedSection = section;
    advancedAnchor = anchor ? { id: anchor, n: ++anchorCount } : null;
    page = "advanced";
    drawerOpen = false;
  }
  /** 右侧滚动容器：切页时复位到顶部（角色详情页是长滚动页） */
  let mainEl = $state<HTMLElement>();
  $effect(() => {
    page;
    mainEl?.scrollTo({ top: 0 });
  });
  let loading = $state(true);
  /** 管理员身份的说明（ADR 044 D1）：还没用现在的说法问过时弹一次（窗口藏着时，等它显示出来就在那里） */
  let adminExplain = $state<{ elevated: boolean; revision: number } | null>(null);
  /** “用不了什么”：不是管理员身份而管理员身份的游戏在前面 / 打字被拦了（每次启动最多一次） */
  let elevationNotice = $state<ElevationNoticeReason | null>(null);
  let elevationNoticeShown = false;
  function showElevationNotice(reason: ElevationNoticeReason) {
    if (elevationNoticeShown) return;
    elevationNoticeShown = true;
    elevationNotice = reason;
  }
  /** “欢迎回到 Kotone 0.2.0”（ADR 072）：升级以后第一次打开时出来（记下了几笔、还没点过“知道了”）；「关于」里能再打开或直达回到旧版。 */
  let upgradeNotesOpen = $state<false | { section?: "rollback" }>(false);
  /** 模拟输入被系统拦截的排查引导弹窗（SendInput 0/N 时弹出；同一错误只弹一次） */
  let showBlockedDialog = $state(false);
  let blockedDismissedFor = $state<string | null>(null);
  let settingsReadRevision = 0;

  async function refreshSettings() {
    const revision = ++settingsReadRevision;
    const settings = await getSettings();
    if (revision === settingsReadRevision) settingsStore.set(settings);
    return settings;
  }

  $effect(() => {
    if ($appState.state === "error" && $appState.inputBlocked) {
      if (blockedDismissedFor !== ($appState.errorMessage ?? "")) {
        showBlockedDialog = true;
      }
    }
  });

  function closeBlockedDialog() {
    blockedDismissedFor = $appState.errorMessage ?? "";
    showBlockedDialog = false;
  }

  onMount(async () => {
    // “听”的 store 独立初始化（总线上的 hearing.status 订阅 + 初始拉取）
    void initRuntime();
    // 插件清单（ADR 038）：左侧栏的「插件」（卡片）、插件的 App、游戏配置页里插件给的小节都用它
    void listPlugins().catch(() => { /* 打开插件页时会再读 */ });
    try {
      const [s, startup, settingsWarning] = await Promise.all([
        refreshSettings(),
        getStartupOptions(),
        getSettingsLoadWarning(),
      ]);
      if (settingsWarning) toastWarn(settingsWarning);
      page = "assistant";
      if (startup.onboarding === "always" || (startup.onboarding === "auto" && !s.ui.firstRunCompleted)) {
        onboarding = {};
      }
      // 升级过（记下了几笔）、还没点过“知道了”：打开“欢迎回到 Kotone 0.2.0”（新装的没有记下的，不出来）
      const upgrade = await getUpgradeNotes().catch(() => null);
      if (upgrade && upgrade.notes.length > 0) {
        upgradedFromLegacy = true;
        if (!upgrade.seen) upgradeNotesOpen = {};
      }
      // 管理员身份（ADR 044 D1）：还没用现在的说法问过 → 先说明一句再弹 UAC（启动时后端没有自动重开）；
      // 不是管理员身份、这次启动已经发现用不了（窗口打开得晚）→ 补上“用不了什么”。浏览器预览里 supported = false。
      const st = await getElevationStatus().catch(() => null);
      if (st?.activeGameFullscreen === true) fullscreenWarningStore.set(true);
      if (st?.supported) {
        if ((s.adminPromptRevision ?? 0) < st.adminPromptRevision) {
          adminExplain = { elevated: st.elevated, revision: st.adminPromptRevision };
        }
        if (!st.elevated && st.notice) showElevationNotice(st.notice);
      }
    } catch (e) {
      toast(false, m.shell_settings_load_failed({ error: errText(e) }));
    } finally {
      loading = false;
    }
  });

  // 单实例转发：应用已在托盘运行时，再执行
  // `kotone.exe --onboarding=always` 会唤起现有窗口并重新打开向导。
  // 她（或外部 Agent）用 ui.open 打开一个页面（ADR 038）：插件页面在聊天页的右侧栏，设置页在这里
  onMount(() => listenUiOpen());

  onMount(() => {
    if (!isTauri) return;
    // 启动后静默检测一次更新（离线/无 release 不打扰用户）
    const updateTimer = setTimeout(() => void checkForUpdates({ auto: true }), 3000);
    let unlisten: (() => void) | undefined;
    void listen("kotone://open-onboarding", openOnboarding).then(
      (un) => (unlisten = un),
    );
    return () => {
      clearTimeout(updateTimer);
      unlisten?.();
    };
  });

  // Agent 经工具服务改了设置（settings.update / 连接 / 模型 / profile …）：
  // 重新读取，打开着的设置页不显示过期值，也不会用旧值覆盖。
  onMount(() => {
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    void listen("kotone://settings-changed", () => {
      void refreshSettings().catch(() => { /* 下次打开设置页会重新读取 */ });
    }).then((un) => (unlisten = un));
    return () => unlisten?.();
  });

  // 管理员身份的游戏在前面、或者打字 / 按键被 Windows 拦下（游戏是管理员身份、Kotone 不是）：
  // 说清楚哪些用不了，给“以管理员身份重开”（ADR 044 D1；她也会用语音说打字被拦的那次）。
  onMount(() => {
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    void listen<{ reason?: ElevationNoticeReason } | null>("kotone://elevation-needed", ({ payload }) => {
      showElevationNotice(payload?.reason ?? "blocked");
    }).then((un) => (unlisten = un));
    return () => unlisten?.();
  });

  // 游戏里不能抢焦点。提示保留到玩家回到主窗口，关闭后本次运行不再提醒。
  let fullscreenDismissed = $state(false);
  // 监听放在设置根组件，不依赖用户当时是否停留在「通用」分页。
  onMount(() => {
    if (!isTauri) return;
    const stop = listen("kotone://fullscreen-warning", () => fullscreenWarningStore.set(true));
    return () => { void stop.then((unlisten) => unlisten()); };
  });
</script>

<svelte:window bind:innerWidth={viewportWidth} />
<!-- data-ready：启动时那一串（读设置、新手引导、要不要打开“0.2.0 变了什么”、管理员身份）都做完了（e2e 等它，不靠时间） -->
<div class="flex h-full flex-col overflow-hidden bg-sidebar text-foreground" data-testid="app-frame" data-ready={loading ? undefined : "true"}>
  <!-- 外部 Agent 要做有影响的事时的确认卡片（ADR 059 第 2 期）：哪一页都看得到 -->
  <ExternalAgentAsks />
  <!-- 自绘标题栏（decorations:false）：侧边栏开关 + 本地识别状态（只在用本地识别时）+ 窗口控制 -->
  <Titlebar onOpenAsrSettings={() => openAdvanced("models", "models-asr")} onToggleSidebar={toggleSidebar}
    brandWidth={narrow ? "auto" : rail ? "3.5rem" : "14.75rem"} />
  {#if $fullscreenWarningStore && !fullscreenDismissed && !loading && !onboarding}
    <div class="flex shrink-0 items-center gap-2 border-y border-warning/25 bg-warning/10 px-4 py-1.5 text-xs leading-relaxed"
      data-testid="fullscreen-overlay-warning">
      <MonitorOff class="size-4 shrink-0 text-warning" aria-hidden="true" />
      <span role="status" class="min-w-0 flex-1">{m.shell_fullscreen_overlay_warning()}</span>
      <button type="button" aria-label={m.shell_fullscreen_overlay_dismiss()} title={m.shell_fullscreen_overlay_dismiss()}
        class="shrink-0 rounded p-1.5 text-muted-foreground hover:bg-warning/15 hover:text-foreground"
        onclick={() => (fullscreenDismissed = true)}>
        <X class="size-4" aria-hidden="true" />
      </button>
    </div>
  {/if}
  <div class="relative flex min-h-0 flex-1 overflow-hidden">
  {#if !narrow}
    <AppSidebar {page} {chatActive} {rail} onNavigate={navigate} onOpenChat={() => openChat()} onOpenRole={openRole} />
  {:else if drawerOpen}
    <!-- 窄窗口：侧边栏作为抽屉盖在内容上 -->
    <button type="button" class="absolute inset-0 z-40 bg-black/40" aria-label={m.shell_settings_close_sidebar()} onclick={() => (drawerOpen = false)}></button>
    <div class="absolute inset-y-0 left-0 z-50 shadow-2xl" data-testid="sidebar-drawer">
      <AppSidebar {page} {chatActive} onNavigate={navigate} onOpenChat={() => openChat()} onOpenRole={openRole} />
    </div>
  {/if}

  <!-- 内容区：比侧边栏亮一档的底色，左上圆角（参照 DeepSeek Harness 的 Windows 外框） -->
  <main class="relative z-10 min-w-0 flex-1 border-t border-hairline bg-background
    {activePluginFill ? 'overflow-hidden' : 'overflow-y-auto [scrollbar-gutter:stable]'}
    {narrow ? '' : 'rounded-tl-2xl border-l'}" bind:this={mainEl}>
    {#if customSetup && !loading}
      <CustomSetupBanner
        activeTarget={customSetup.target}
        onJump={jumpCustomSetup}
        onContinue={() => void finishCustomSetup()}
        onSwitchDeepSeek={() => {
          const fromUpgrade = customSetup?.fromUpgrade ?? upgradedFromLegacy;
          customSetup = null;
          onboarding = { initialStep: "key", fromUpgrade };
        }}
        onExit={() => void exitCustomSetup()}
      />
    {/if}
    {#if loading}
      <p class="px-8 py-10 text-sm text-muted-foreground">{m.shell_settings_loading()}</p>
    {:else if page === "advanced"}
      <AdvancedPage
        section={advancedSection}
        anchor={advancedAnchor}
        onSectionChange={(next) => { advancedSection = next; advancedAnchor = null; }}
        onOpenOnboarding={openOnboarding}
        onOpenCompanion={() => openCompanion("call")}
      />
    {:else if page === "assistant"}
      <AssistantPage {chatRequest} open={assistantOpen}
        onOpenConnections={() => openAdvanced("connections")} onOpenAutomation={() => openAutomation("activity")}
        onKeyConnected={keyConnected} />
    {:else if page === "automation"}
      <AutomationPage open={automationOpen}
        onOpenHotkeys={() => openAdvanced("system", "system-stop")}
        onOpenHotkeyBindings={() => openAdvanced("hotkeys", "hotkeys-add-automation")} />
    {:else if page === "game"}
      <!-- 左侧栏的「游戏库」：游戏库插件的页面（ADR 069 第 4 期） -->
      <GameLibraryPage onOpenPlugins={() => navigate("plugins")} />
    {:else if page === "character"}
      <CharacterPage onBack={() => (page = "about")} />
    {:else if page === "plugins"}
      <PluginsPage />
    {:else if pluginOfPage(page)}
      <!-- 插件的 App 占满内容区（宿主不在下面留白） -->
      {#key page}<PluginPage id={pluginOfPage(page) ?? ""} open={pluginOpen} />{/key}
    {:else}
      <AboutPage
        onOpenCharacter={() => (page = "character")}
        onOpenUpgradeNotes={() => (upgradeNotesOpen = {})}
        onOpenUpgradeRollback={() => (upgradeNotesOpen = { section: "rollback" })}
      />
    {/if}

    <!-- 底部留白（提示在右上角，见 Sonner） -->
    {#if page !== "assistant" && !pluginOfPage(page)}<div class="h-4"></div>{/if}
  </main>

  <!-- 左侧栏的“全部页面”（ADR 034 第六节）：侧栏的“⋯”、右键菜单、聊天里“去看看：左侧栏 → ⋯” -->
  <SidebarPagesDialog onOpen={(id) => (id === "assistant" ? openRole() : navigate(id))} />

  <!-- 引导覆盖层（ADR 028）：大家都一样；聊天页 Key 卡片、升级页或高级自定义配置回来后接着设呼叫键 -->
  {#if onboarding && !loading}
    {#key onboarding}
      <Onboarding
        initialStep={onboarding.initialStep}
        initialResult={onboarding.result ?? null}
        fromUpgrade={onboarding.fromUpgrade ?? false}
        customConfigured={onboarding.customConfigured ?? false}
        onCustomSetup={() => enterCustomSetup(onboarding?.fromUpgrade ?? upgradedFromLegacy)}
        onDone={onboardingDone}
      />
    {/key}
  {/if}

  <!-- 管理员身份的说明（ADR 044 D1，盖在新手引导上面：先决定要不要以管理员身份重开）；“用不了什么”等引导结束再说 -->
  {#if adminExplain && !loading}
    <AdminExplainDialog elevated={adminExplain.elevated} revision={adminExplain.revision} onClose={() => (adminExplain = null)} />
  {:else if upgradeNotesOpen && !loading && !onboarding}
    <!-- “欢迎回到 Kotone 0.2.0”（ADR 072 + 老用户升级欢迎）：管理员身份的说明先说完、新手引导走完再出来 -->
    <UpgradeNotesDialog
      initialSection={upgradeNotesOpen.section ?? null}
      onClose={() => (upgradeNotesOpen = false)}
      onOpenAutomation={(id) => openAutomation("rules", id)}
      onSetupKey={() => {
        upgradeNotesOpen = false;
        onboarding = { initialStep: "key", fromUpgrade: true };
      }}
      onCustomSetup={() => enterCustomSetup(true)}
      onOpenVoiceInput={() => {
        upgradeNotesOpen = false;
        openPlugin({ page: "plugin", id: "voice-input" });
      }}
    />
  {:else if elevationNotice && !loading && !onboarding}
    <ElevationNotice reason={elevationNotice} onClose={() => (elevationNotice = null)} />
  {/if}

  <!-- 模拟输入被系统拦截的排查引导（注入 0/N 落地时弹出，同一错误不重复打扰） -->
  {#if showBlockedDialog && !loading}
    <InjectionBlockedDialog onClose={closeBlockedDialog} />
  {/if}
  </div>

  <!-- 右上角 toast 堆叠（fixed 定位，z 高于向导） -->
  <Sonner theme={$resolvedTheme} />
  <UpdateDialog />
  <!-- 插件带的自动化能做什么（ADR 067 第 3 期）：全 Kotone 一个，第三方信任连上时、内置第一次打开时弹 -->
  <PluginGrantDialog />
</div>
